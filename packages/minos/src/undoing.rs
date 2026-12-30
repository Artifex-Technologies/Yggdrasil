//! Ctrl+Z and Ctrl+Shift+Z in the window, the two entries in the menus, and the list of recent changes. What a step is and how it is
//! kept for all windows: undo.rs.

use eframe::egui::{self, vec2, Align, Layout, RichText};
use minos_core::undo::{self, Pair, Side, Step, Way};
use minos_core::{fileops, trash};
use std::time::{Duration, UNIX_EPOCH};

use crate::transfers::Going;
use crate::{Action, App, State};

/// "Undo: notes.txt moved to Documents" and the same for what can be done again, where there is something.
pub fn menu(ui: &mut egui::Ui, st: &State, actions: &mut Vec<Action>) {
    for (what, word, keys, side) in [(&st.undo, "Undo", "Ctrl+Z", Side::Undo), (&st.redo, "Redo", "Ctrl+Shift+Z", Side::Redo)] {
        let Some(what) = what else { continue };
        if ui.button(format!("{word}: {}", short(what))).on_hover_text(keys).clicked() {
            actions.push(Action::Step(side));
            ui.close();
        }
    }
}

/// A long file name would make the menu as wide.
fn short(what: &str) -> String {
    const LONGEST: usize = 48;
    if what.chars().count() <= LONGEST {
        return what.into();
    }
    what.chars().take(LONGEST - 1).chain(['…']).collect()
}

impl App {
    /// Reads the steps again when any window changed them.
    pub(crate) fn read_steps(&mut self) {
        let as_of = self.journal.version();
        if self.steps_as_of == Some(as_of) {
            return;
        }
        self.steps_as_of = Some(as_of);
        self.steps = self.journal.steps();
        let what = |side| undo::next(&self.steps, side).map(|i| self.steps[i].what.clone());
        (self.st.undo, self.st.redo) = (what(Side::Undo), what(Side::Redo));
    }

    /// Takes back what was done last, or does again what was taken back.
    pub(crate) fn step(&mut self, ctx: &egui::Context, side: Side) {
        let step = match self.journal.begin(side) {
            Ok(step) => step,
            Err(no) => return self.status = no.said(side),
        };
        let what = format!("{}: {}", if side == Side::Undo { "Undoing" } else { "Doing again" }, step.what);
        let c = ctx.clone();
        match step.way.clone() {
            // a new name only: it needs no line among the transfers
            Way::Move(ways, _) if matches!(&ways[..], [w] if w.from.parent() == w.to.parent()) => {
                let way = ways[0].clone();
                let rename = move || fileops::rename(&way.from, &way.to.file_name().unwrap_or_default().to_string_lossy());
                self.ask_drive(ctx, &what, rename, move |app, renamed| app.renamed_back(&c, step, side, ways, renamed));
            }
            Way::Move(ways, made) => self.transfers.push_back(ctx, ways, Going { step, side, made, back: vec![], failed: vec![] }),
            Way::Names(ways) => self.names_back(ctx, &what, step, side, ways),
            Way::Trash(paths) => {
                let Some(home) = fileops::trash_root() else { return self.journal.keep(step.id) };
                self.ask_drive(ctx, &what, move || trash::to_trash(&paths, &home), move |app, t| app.trashed_back(step, side, t));
            }
            Way::Restore(items) => self.ask_drive(
                ctx,
                &what,
                move || undo::restore(&items),
                move |app, r| {
                    let going = Going { step, side, made: vec![], back: r.back, failed: r.failed };
                    if r.taken.is_empty() {
                        app.went(&c, going, Default::default());
                    } else {
                        // each is asked about, as when files are moved
                        app.transfers.push_back(&c, r.taken, going);
                    }
                },
            ),
            Way::Never(_) => self.journal.end(step.id, None),
        }
    }

    fn renamed_back(&mut self, ctx: &egui::Context, step: Step, side: Side, ways: Vec<Pair>, renamed: std::io::Result<std::path::PathBuf>) {
        use std::io::ErrorKind::{AlreadyExists, NotFound};
        match renamed {
            Ok(new) => {
                let from = ways[0].from.clone();
                self.st.rekey(&from, &new);
                self.drawer.follow(&[Pair { from: from.clone(), to: new.clone() }]);
                self.dirty = true;
                self.stepped(&step, side, Some(Way::Move(vec![Pair { from: new, to: from }], vec![])), &[], false);
            }
            Err(e) if e.kind() == AlreadyExists => {
                self.transfers.push_back(ctx, ways, Going { step, side, made: vec![], back: vec![], failed: vec![] })
            }
            Err(e) if e.kind() == NotFound => self.stepped(&step, side, None, &["it is not there any more".into()], true),
            Err(e) => self.stepped(&step, side, None, &[e.to_string()], false),
        }
    }

    /// What became of things that a step sent to the trash.
    fn trashed_back(&mut self, step: Step, side: Side, mut t: trash::Trashed) {
        let items = std::mem::take(&mut t.items);
        if !items.is_empty() {
            self.stepped(&step, side, Some(Way::Restore(items)), &t.failed, false);
        } else if t.failed.is_empty() && t.refused.is_empty() {
            self.stepped(&step, side, None, &["it is not there any more".into()], true);
        } else {
            self.stepped(&step, side, None, &t.failed, false);
        }
        if !t.refused.is_empty() {
            // the drive has no trash: the user is asked, and the step is gone when all of it goes for good
            t.failed.clear();
            t.taken.clear();
            self.trashed(t, Some(step.id));
        }
    }

    /// The move for a step has ended.
    pub(crate) fn went(&mut self, ctx: &egui::Context, going: Going, out: fileops::Outcome) {
        let Going { step, side, back, failed, .. } = going;
        // the tags of what was moved follow it
        let moved: Vec<_> = out.placed.iter().map(|p| (p.src.clone(), p.dst.clone())).collect();
        if matches!(step.way, Way::Move(..)) && !moved.is_empty() {
            let gone = move || moved.into_iter().filter(|(src, _)| !src.exists()).collect::<Vec<_>>();
            self.ask_drive(ctx, "", gone, |app, gone| {
                gone.iter().for_each(|(src, new)| app.st.rekey(src, new));
                app.drawer.follow(&gone.into_iter().map(|(from, to)| Pair { from, to }).collect::<Vec<_>>());
                app.dirty = true;
            });
        }
        let mut problems: Vec<String> = failed.iter().chain(&out.stats.errors).cloned().collect();
        problems.extend((out.stats.skipped > 0).then(|| format!("{} skipped", fileops::items_word(out.stats.skipped))));
        problems.extend(fileops::unwritten_status(&out.stats));
        // nothing is left that a second try could find
        let lost = match &step.way {
            Way::Restore(items) => failed.len() == items.len(),
            way => way.count() == out.gone,
        };
        let way = step.moved(back, &out.placed, out.made);
        self.stepped(&step, side, way, &problems, lost);
    }

    /// The end of a step: `way` goes back again. Without one nothing came of it, and it stays on the list unless it is `lost`.
    pub(crate) fn stepped(&mut self, step: &Step, side: Side, way: Option<Way>, problems: &[String], lost: bool) {
        self.status = if way.is_some() { undo::status(step, side, problems) } else { undo::status_not(step, side, problems) };
        if way.is_some() || lost {
            self.journal.end(step.id, way);
        } else {
            self.journal.keep(step.id);
        }
        self.reload_all();
    }

    /// The list, the newest first. Only the last thing done can be taken back, so that each comes back to where it was.
    pub(crate) fn recent_changes(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !self.recent {
            return;
        }
        let [last, again] = [Side::Undo, Side::Redo].map(|side| undo::next(&self.steps, side));
        let mut open = true;
        egui::Window::new("Recent changes")
            .collapsible(false)
            .resizable(true)
            .default_size(vec2(520.0, 320.0))
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .show(ctx, |ui| {
                yggdrasil_ui::theme::edges(ui);
                if self.steps.is_empty() {
                    ui.label("Nothing was moved, renamed, copied or deleted since you signed in.");
                }
                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    for (i, s) in self.steps.iter().enumerate().rev() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(minos_core::fmt::local(UNIX_EPOCH + Duration::from_secs(s.at))).weak());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let button = if Some(i) == last {
                                    Some(("Undo", "Ctrl+Z", Side::Undo))
                                } else {
                                    (Some(i) == again).then_some(("Redo", "Ctrl+Shift+Z", Side::Redo))
                                };
                                match (&s.way, button) {
                                    (Way::Never(why), _) => {
                                        ui.label(RichText::new("cannot be undone").weak()).on_hover_text(why);
                                    }
                                    (_, Some((word, keys, side))) => {
                                        if ui.button(word).on_hover_text(keys).clicked() {
                                            actions.push(Action::Step(side));
                                        }
                                    }
                                    _ => {}
                                }
                                if button.is_some()
                                    && ui.button("Forget").on_hover_text("Take it off this list; the files stay as they are").clicked()
                                {
                                    actions.push(Action::Forget(s.id));
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let what = RichText::new(&s.what);
                                    let what = if s.undone { what.weak().strikethrough() } else { what };
                                    let shown = ui.add(egui::Label::new(what).truncate());
                                    if s.undone {
                                        shown.on_hover_text("Undone");
                                    }
                                });
                            });
                        });
                    }
                    yggdrasil_ui::focus::follow(ui);
                });
            });
        self.recent = open;
    }
}
