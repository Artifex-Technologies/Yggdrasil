//! F2 with several files or folders chosen: one rule for all of their names, with every new name shown before anything is renamed.
//! How the names are made and what becomes of the files: names.rs.

use eframe::egui::{self, vec2, Align, Layout, RichText};
use minos_core::fileops::items_word;
use minos_core::names::{self, Fault, Item, Letters, Renamed, Rule, DATE, NAME, NUMBER};
use minos_core::undo::{self, Deed, Pair, Side, Step, Way};
use minos_core::{archive, fileops, places};
use std::collections::HashSet;
use std::path::PathBuf;
use yggdrasil_ui::smallwin;

use crate::theme::Palette;
use crate::App;

/// The dialog.
pub(crate) struct Renames {
    items: Vec<Item>,
    rule: Rule,
    /// What the names and faults below were made from.
    of: Option<Rule>,
    /// What is in their folders. None: the drive has not said yet.
    there: Option<HashSet<PathBuf>>,
    new: Vec<String>,
    faults: Vec<Option<Fault>>,
    fresh: bool,
}

/// What the dialog was left with.
enum Answer {
    Cancel,
    Rename,
}

impl Renames {
    fn new(items: Vec<Item>) -> Self {
        Self { items, rule: Rule::default(), of: None, there: None, new: vec![], faults: vec![], fresh: true }
    }

    /// Makes the names again when the rule is another one now.
    fn make(&mut self) {
        if self.of.as_ref() != Some(&self.rule) {
            self.new = self.rule.names(&self.items);
            self.faults = names::faults(&self.items, &self.new, self.there.as_ref().unwrap_or(&HashSet::new()));
            self.of = Some(self.rule.clone());
        }
    }

    /// How many get another name, and how many of the names cannot be.
    fn counts(&self) -> (usize, usize) {
        let other = self.items.iter().zip(&self.new).filter(|(i, n)| i.name() != Some(n)).count();
        (other, self.faults.iter().flatten().count())
    }

    fn show(&mut self, ctx: &egui::Context, pal: &Palette) -> Option<Answer> {
        let mut answer = None;
        // in a small window the list gives way, and then the rest scrolls
        let high = smallwin::room(ctx).y;
        let shown = smallwin::window(egui::Id::unique("minos-renames"), format!("Rename {}", items_word(self.items.len())))
            .width(620.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height((high - 40.0).max(60.0)).show(ui, |ui| {
                    self.fields(ui);
                    self.make();
                    ui.add_space(6.0);
                    self.list(ui, pal, (high - 260.0).clamp(90.0, 260.0));
                });
                self.make();
                ui.add_space(8.0);
                let (other, bad) = self.counts();
                let ready = other > 0 && bad == 0 && self.there.is_some();
                ui.horizontal(|ui| {
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter)) && crate::stop::free(ctx);
                    if ui.add_enabled(ready, egui::Button::new("Rename")).clicked() || (enter && ready) {
                        answer = Some(Answer::Rename);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = Some(Answer::Cancel);
                    }
                    let said = match (other, bad) {
                        (_, 1) => "1 name cannot be used".into(),
                        (_, 2..) => format!("{bad} names cannot be used"),
                        (0, _) => "All names stay as they are".into(),
                        _ if self.there.is_none() => "Looking at the folder...".into(),
                        _ if other < self.items.len() => format!("{} of {} get a new name", other, self.items.len()),
                        _ => String::new(),
                    };
                    ui.label(RichText::new(said).color(if bad > 0 { pal.amber } else { pal.dim }));
                });
            });
        answer.or(shown.is_some_and(|s| s.escaped).then_some(Answer::Cancel))
    }

    /// The rule.
    fn fields(&mut self, ui: &mut egui::Ui) {
        let Self { rule, fresh, .. } = self;
        let field = |ui: &mut egui::Ui, label: &str, text: &mut String| {
            let l = ui.label(label);
            let r = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY)).labelled_by(l.id);
            ui.end_row();
            r
        };
        egui::Grid::new("minos-renames-rule").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
            let find = field(ui, "Find", &mut rule.find);
            if std::mem::take(fresh) {
                find.request_focus();
            }
            field(ui, "Replace with", &mut rule.with);
            field(ui, "New name", &mut rule.form).on_hover_text(format!(
                "{NAME} is the name with the changes above, {NUMBER} counts, {DATE} is the day it was last changed"
            ));
            ui.label("");
            ui.horizontal_wrapped(|ui| {
                for (part, word) in [(NAME, "Name"), (NUMBER, "Number"), (DATE, "Date")] {
                    let there = rule.form.contains(part);
                    if ui.add_enabled(!there, egui::Button::new(format!("Add {}", word.to_lowercase()))).clicked() {
                        if !rule.form.is_empty() && !rule.form.ends_with(' ') {
                            rule.form.push(' ');
                        }
                        rule.form.push_str(part);
                    }
                }
                if rule.form.contains(NUMBER) {
                    let l = ui.label("First number");
                    ui.add(egui::DragValue::new(&mut rule.from).range(0..=1_000_000)).labelled_by(l.id);
                }
            });
            ui.end_row();
            let l = ui.label("Letters");
            egui::ComboBox::from_id_salt("minos-renames-letters")
                .selected_text(rule.letters.label())
                .show_ui(ui, |ui| {
                    for l in Letters::ALL {
                        ui.selectable_value(&mut rule.letters, l, l.label());
                    }
                })
                .response
                .labelled_by(l.id);
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut rule.exact, "Match capital letters");
            ui.checkbox(&mut rule.extension, "Change the extension too");
        });
    }

    /// Every name, and what it will be.
    fn list(&self, ui: &mut egui::Ui, pal: &Palette, height: f32) {
        let row = ui.text_style_height(&egui::TextStyle::Body).max(18.0);
        egui::Frame::new().fill(pal.field).stroke(egui::Stroke::new(1.0, pal.border)).inner_margin(6.0).corner_radius(6.0).show(ui, |ui| {
            // its own bar, also when the rest scrolls too
            egui::ScrollArea::vertical().id_salt("minos-renames-list").max_height(height).auto_shrink([false, true]).show_rows(
                ui,
                row,
                self.items.len(),
                |ui, rows| {
                    for i in rows {
                        let old = self.items[i].path.file_name().unwrap_or_default().to_string_lossy();
                        let (new, fault) = (&self.new[i], self.faults[i]);
                        let half = vec2((ui.available_width() - 10.0) / 2.0, row);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.allocate_ui_with_layout(half, Layout::left_to_right(Align::Center), |ui| {
                                ui.set_min_size(half);
                                ui.add(egui::Label::new(RichText::new(&*old).color(pal.dim)).truncate());
                            });
                            ui.allocate_ui_with_layout(half, Layout::right_to_left(Align::Center), |ui| {
                                ui.set_min_size(half);
                                if let Some(fault) = fault {
                                    ui.label(RichText::new(fault.said()).color(pal.amber));
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let color = if *new == old { pal.dim } else { pal.text };
                                    ui.add(egui::Label::new(RichText::new(new).color(color)).truncate());
                                });
                            });
                        });
                    }
                },
            );
        });
    }
}

impl App {
    /// Opens the dialog for `paths`, in the order that the list on the screen has them: they are numbered so.
    pub(crate) fn rename_several(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let pane = &self.panes[self.focus];
        let tab = &pane.tabs[pane.active];
        if places::is_virtual(&tab.dir()) {
            return self.status = "Drives cannot be renamed here".into();
        }
        if paths.iter().any(|p| archive::inside(p)) {
            return self.status = "Items inside an archive cannot be renamed".into();
        }
        if paths.iter().any(|p| fileops::trash_of(p).is_some()) {
            return;
        }
        let paths: HashSet<PathBuf> = paths.into_iter().collect();
        let shown = tab.shown();
        let items: Vec<Item> = tab
            .order(self.st.show_hidden, self.st.group_in(&tab.dir()))
            .into_iter()
            .map(|i| &shown[i])
            .filter(|e| paths.contains(&e.path))
            .map(|e| Item { path: e.path.clone(), is_dir: e.is_dir, modified: e.modified })
            .collect();
        if items.is_empty() {
            return;
        }
        self.renames = Some(Renames::new(items.clone()));
        self.ask_drive(
            ctx,
            "",
            move || (names::all_there(&items), items),
            |app, (there, items)| {
                // (another dialog can be open by then)
                if let Some(r) = app.renames.as_mut().filter(|r| r.items == items) {
                    (r.there, r.of) = (Some(there), None);
                }
            },
        );
    }

    pub(crate) fn renames_dialog(&mut self, ctx: &egui::Context, pal: &Palette) {
        let Some(answer) = self.renames.as_mut().and_then(|r| r.show(ctx, pal)) else { return };
        let Some(r) = self.renames.take() else { return };
        if matches!(answer, Answer::Cancel) {
            return;
        }
        let ways = names::ways(&r.items, &r.new);
        let what = format!("Renaming {}", items_word(ways.len()));
        let asked: HashSet<PathBuf> = ways.iter().map(|w| w.from.clone()).collect();
        self.ask_drive(
            ctx,
            &what,
            move || names::rename_with_drawings(&ways),
            move |app, r| {
                app.renamed(&r.done);
                let asked = r.done.iter().filter(|w| asked.contains(&w.from)).count();
                let mut parts = vec![format!("{} renamed", items_word(asked))];
                parts.extend(undo::trouble(&r.problems()));
                app.status = parts.join("; ");
                app.journal.add(Deed::renamed(&r.done, asked));
                app.reload_all();
            },
        );
    }

    /// The same for a step that is taken back or done again.
    pub(crate) fn names_back(&mut self, ctx: &egui::Context, what: &str, step: Step, side: Side, ways: Vec<Pair>) {
        self.ask_drive(
            ctx,
            what,
            move || names::rename_with_drawings(&ways),
            move |app, r: Renamed| {
                app.renamed(&r.done);
                let way = (!r.done.is_empty()).then(|| Way::Names(Renamed::back(&r.done)));
                app.stepped(&step, side, way, &r.problems(), r.gone == step.way.count());
            },
        );
    }

    /// Tags, colors and what is chosen follow the names.
    pub(crate) fn renamed(&mut self, done: &[Pair]) {
        self.st.rekey_all(done);
        self.drawer.follow(done);
        self.dirty = true;
        let to: std::collections::HashMap<&PathBuf, &PathBuf> = done.iter().map(|w| (&w.from, &w.to)).collect();
        for tab in self.panes.iter_mut().flat_map(|p| &mut p.tabs) {
            tab.selected = tab.selected.iter().map(|p| (*to.get(p).unwrap_or(&p)).clone()).collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names have a ground of their own with a line around it: in light high contrast all grounds are white.
    #[test]
    fn the_list_is_told_from_the_dialog() {
        for (dark, high) in [(true, false), (false, false), (true, true), (false, true)] {
            let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette_with(dark, None, high));
            ctx.all_styles_mut(|s| s.visuals.panel_fill = pal.bg);
            let item = |n| Item { path: format!("/nowhere/{n}.txt").into(), is_dir: false, modified: None };
            let mut dialog = Renames::new((0..3).map(item).collect());
            let mut grounds = vec![];
            for n in 0..4 {
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 700.0)));
                let input = egui::RawInput { screen_rect, time: Some(f64::from(n)), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| _ = dialog.show(ui.ctx(), &pal));
                out.textures_delta.clear();
                let filled = |s: egui::epaint::ClippedShape| match s.shape {
                    egui::Shape::Rect(r) if (616.0..=620.0).contains(&r.rect.width()) && r.fill.a() > 0 => Some((r.fill, r.stroke)),
                    _ => None,
                };
                grounds = out.shapes.into_iter().filter_map(filled).collect();
            }
            assert_eq!(grounds, [(pal.field, egui::Stroke::new(1.0, pal.border))], "dark {dark}, high contrast {high}");
        }
    }
}
