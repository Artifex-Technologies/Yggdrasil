//! The foot of the left pane (YGG-748): the trash and Minos's settings, below a line. The places above it scroll, these two do not.

use eframe::egui::{self, pos2, UiBuilder};
use minos_core::{fileops, trash};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

use crate::icons::Icon;
use crate::springs::Opens;
use crate::theme::Palette;
use crate::{drop_on, folder_changed, side_row, Action, App};

/// The line with the room around it, and the two rows.
const LINE: f32 = 9.0;
const ROW: f32 = 28.0;

/// What is known of the home trash.
#[derive(Default)]
pub(crate) struct Foot {
    /// Something is in it.
    full: Arc<AtomicBool>,
    /// Tells of changes by other programs. None before the folder is there.
    watch: Option<RecommendedWatcher>,
    /// It was looked at since something here may have changed it.
    pub(crate) seen: bool,
    /// It is being looked at.
    looks: bool,
}

/// Where the home trash has what was deleted.
fn files() -> Option<PathBuf> {
    fileops::trash_root().map(|r| r.join("files"))
}

fn holds_something(files: &Path) -> bool {
    std::fs::read_dir(files).is_ok_and(|mut d| d.next().is_some())
}

/// Keeps `full` as the folder is, and has the window drawn when that changes: not for each of a thousand files.
fn watch(files: &Path, full: Arc<AtomicBool>, ctx: egui::Context) -> Option<RecommendedWatcher> {
    let dir = files.to_path_buf();
    let mut w = notify::recommended_watcher(move |r: notify::Result<notify::Event>| {
        if r.is_ok_and(|e| folder_changed(&e.kind)) {
            let now = holds_something(&dir);
            if full.swap(now, Relaxed) != now {
                ctx.request_repaint();
            }
        }
    })
    .ok()?;
    w.watch(files, RecursiveMode::NonRecursive).ok()?;
    Some(w)
}

#[cfg(test)]
impl Foot {
    pub(crate) fn is_full(&self) -> bool {
        self.full.load(Relaxed)
    }
}

impl App {
    /// Looks whether the trash holds something, when that was asked for. Once it is there a watch tells the rest.
    pub(crate) fn look_in_trash(&mut self, ctx: &egui::Context) {
        if self.st.sidebar_hidden || self.foot.looks || std::mem::replace(&mut self.foot.seen, true) {
            return;
        }
        let Some(files) = files() else { return };
        self.foot.looks = true;
        let (full, watched, c) = (self.foot.full.clone(), self.foot.watch.is_some(), ctx.clone());
        let look = move || {
            // (the watch first: what comes between the two is not missed)
            let there = files.is_dir();
            let new = if there && !watched { watch(&files, full.clone(), c) } else { None };
            full.store(holds_something(&files), Relaxed);
            (there, new)
        };
        self.ask_drive(ctx, "", look, |app, (there, new)| {
            app.foot.looks = false;
            if !there {
                app.foot.watch = None;
            } else if new.is_some() {
                app.foot.watch = new;
            }
        });
    }

    /// Opens the home trash, which is made where nothing was deleted yet.
    pub(crate) fn open_trash(&mut self, ctx: &egui::Context, in_tab: bool) {
        let Some(root) = fileops::trash_root() else {
            self.status = format!("Can't use the {} because there's no home folder", self.st.layout.trash_name());
            return;
        };
        let (pane, files, c) = (self.focus, root.join("files"), ctx.clone());
        self.ask_drive(
            ctx,
            "",
            move || trash::make_home(&root).map(|_| ()),
            move |app, made| match made {
                Ok(()) if in_tab => app.apply(&c, vec![Action::OpenTab(pane, files)]),
                Ok(()) => app.apply(&c, vec![Action::Go(pane, files)]),
                Err(e) => app.status = format!("Couldn't open the {}: {}", app.st.layout.trash_name(), fileops::reason(&e)),
            },
        );
    }

    /// The left pane: the places in what the foot leaves of it.
    pub(crate) fn side_pane(&self, ui: &mut egui::Ui, pal: &Palette, actions: &mut Vec<Action>) {
        let all = ui.available_rect_before_wrap();
        let height = LINE + 2.0 * ROW + ui.spacing().item_spacing.y;
        let line = (all.bottom() - height).max(all.top());
        ui.scope_builder(UiBuilder::new().max_rect(egui::Rect::from_min_max(all.min, pos2(all.right(), line))), |ui| {
            self.sidebar(ui, pal, actions);
        });
        ui.painter().hline(all.x_range(), line + LINE / 2.0, egui::Stroke::new(1.0, pal.border));
        let rows = egui::Rect::from_min_max(pos2(all.left(), line + LINE), pos2(all.right(), line + height));
        ui.scope_builder(UiBuilder::new().max_rect(rows), |ui| {
            self.trash_row(ui, pal, actions);
            if side_row(ui, pal, Icon::Settings, pal.drive, &[], "Settings", false, None).clicked() {
                actions.push(Action::OpenSettings);
            }
        });
    }

    fn trash_row(&self, ui: &mut egui::Ui, pal: &Palette, actions: &mut Vec<Action>) {
        let Some(files) = files() else { return };
        let full = self.foot.full.load(Relaxed);
        let selected = {
            let p = &self.panes[self.focus];
            p.tabs[p.active].dir() == files
        };
        let icon = if full { Icon::TrashFull } else { Icon::Trash };
        let r = side_row(ui, pal, icon, pal.drive, &[], self.st.layout.trash_name(), selected, None);
        r.ctx.accesskit_node_builder(r.id, |node| node.set_description(if full { "Has deleted items" } else { "Empty" }));
        if r.clicked() {
            actions.push(Action::OpenTrash { in_tab: false });
        }
        if r.middle_clicked() {
            actions.push(Action::OpenTrash { in_tab: true });
        }
        if let Some(p) = drop_on(&r, &files, Opens::InFocus) {
            actions.push(Action::Move(p, files.clone()));
        }
        r.context_menu(|ui| {
            if ui.button("Open").clicked() {
                actions.push(Action::OpenTrash { in_tab: false });
                ui.close();
            }
            if ui.button("Open in new tab").clicked() {
                actions.push(Action::OpenTrash { in_tab: true });
                ui.close();
            }
            if full && ui.button(self.st.layout.empty_trash_label()).clicked() {
                actions.push(Action::EmptyTrash(files));
                ui.close();
            }
        });
    }
}
