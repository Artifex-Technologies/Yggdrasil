//! The drawer (YGG-706): a place at the bottom of the window for files from different folders, which are then copied or moved to one
//! place together. It holds where they are, not copies of them, for as long as the window is open. Empty, it is not on the screen;
//! while files are dragged it shows where they can be let go for it.

use eframe::egui::{self, vec2, Align, Align2, CornerRadius, Layout, Rect, RichText, Sense};
use minos_core::undo::Pair;
use minos_core::{archive, fileops, places};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::icons::{self, Icon};
use crate::springs::{self, Opens, Spot};
use crate::theme::Palette;
use crate::{Action, App, DragPaths};

/// So many are drawn; how many more there are is said in words.
const DRAWN: usize = 60;
const HEIGHT: f32 = 44.0;

struct Item {
    path: PathBuf,
    is_dir: bool,
    /// It is not where it was, as of the last look.
    gone: bool,
}

#[derive(Default)]
pub(crate) struct Drawer {
    items: Vec<Item>,
    /// Those that go out of it once they are moved: taken out by hand, or by its own button.
    out: HashSet<PathBuf>,
    /// A look at where they are is on its way.
    looks: bool,
    /// Something changed: look at them again.
    pub again: bool,
}

/// Whether it is still there, and a folder. Of something inside an archive the archive is asked about.
fn look(path: &Path) -> Option<bool> {
    let file = archive::item(path).map(|(file, _)| file);
    let meta = std::fs::symlink_metadata(file.as_deref().unwrap_or(path)).ok()?;
    Some(file.is_none() && meta.is_dir())
}

impl Drawer {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn has(&self, p: &Path) -> bool {
        self.items.iter().any(|i| i.path == p)
    }

    /// A transfer moved these: what was taken out of the drawer for it is gone from it now, the rest is followed.
    pub(crate) fn moved(&mut self, done: &[Pair]) {
        self.items.retain(|i| !(self.out.contains(&i.path) && done.iter().any(|w| w.from == i.path)));
        self.follow(done);
    }

    /// Tags follow a file that was renamed or moved, and so does this.
    pub(crate) fn follow(&mut self, done: &[Pair]) {
        // (at once: names can change places)
        for i in &mut self.items {
            if let Some(w) = done.iter().find(|w| i.path.starts_with(&w.from)) {
                // what is in a folder goes with it
                i.path = match i.path.strip_prefix(&w.from) {
                    Ok(rest) if rest.as_os_str().is_empty() => w.to.clone(),
                    Ok(rest) => w.to.join(rest),
                    Err(_) => continue,
                };
            }
        }
        self.out.retain(|p| !done.iter().any(|w| w.from == *p));
    }

    #[cfg(test)]
    pub(crate) fn paths(&self) -> Vec<(&Path, bool)> {
        self.items.iter().map(|i| (i.path.as_path(), i.gone)).collect()
    }
}

impl App {
    pub(crate) fn keep_in_drawer(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let new: Vec<PathBuf> = paths.into_iter().filter(|p| !self.drawer.has(p)).collect();
        if new.is_empty() {
            return self.status = "Already in the drawer".into();
        }
        self.status = format!("{} added to the drawer", fileops::items_word(new.len()));
        // a picture for a folder and one for a file: until the drive has said, as the lists have it
        let shown = |p: &Path| self.panes.iter().flat_map(|q| &q.tabs).flat_map(|t| t.shown()).any(|e| e.is_dir && e.path == p);
        let items: Vec<Item> = new.into_iter().map(|path| Item { is_dir: shown(&path), path, gone: false }).collect();
        self.drawer.items.extend(items);
        self.look_in_drawer(ctx);
    }

    /// Whether everything is still where it was, asked on a thread.
    pub(crate) fn look_in_drawer(&mut self, ctx: &egui::Context) {
        if self.drawer.items.is_empty() || self.drawer.looks {
            return;
        }
        self.drawer.looks = true;
        let paths: Vec<PathBuf> = self.drawer.items.iter().map(|i| i.path.clone()).collect();
        self.ask_drive(
            ctx,
            "",
            move || paths.into_iter().map(|p| (look(&p), p)).collect::<Vec<_>>(),
            |app, said| {
                app.drawer.looks = false;
                for (is, path) in said {
                    if let Some(i) = app.drawer.items.iter_mut().find(|i| i.path == path) {
                        i.gone = is.is_none();
                        i.is_dir = is.unwrap_or(i.is_dir);
                    }
                }
            },
        );
    }

    /// All of it into the open folder.
    pub(crate) fn bring_here(&mut self, ctx: &egui::Context, mv: bool) {
        let pane = &self.panes[self.focus];
        let dest = pane.tabs[pane.active].dir();
        // what is in this folder already does not move, and no folder goes into itself
        let may = |p: &Path| !dest.starts_with(p) && !(mv && p.parent() == Some(&dest));
        let there = self.drawer.items.iter().filter(|i| !i.gone);
        let paths: Vec<PathBuf> = there.map(|i| i.path.clone()).filter(|p| may(p)).collect();
        if paths.is_empty() {
            return self.status = format!("There's nothing in the drawer to {} here", if mv { "move" } else { "copy" });
        }
        if mv {
            self.drawer.out.extend(paths.iter().cloned());
        }
        self.start_transfer(ctx, paths, dest, mv);
    }

    pub(crate) fn drawer_bar(&mut self, ui: &mut egui::Ui, pal: &Palette, actions: &mut Vec<Action>) {
        if self.drawer.items.is_empty() {
            return;
        }
        let pane = &self.panes[self.focus];
        let dir = pane.tabs[pane.active].dir();
        let here = !places::is_virtual(&dir) && archive::split(&dir).is_none() && !fileops::in_trash_tree(&dir);
        let frame = egui::Frame::new().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(8, 0));
        let shown = egui::Panel::bottom("drawer").exact_size(HEIGHT).frame(frame).show(ui, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Empty").on_hover_text("Removes everything from the drawer. Your files aren't affected.").clicked() {
                    actions.push(Action::EmptyDrawer);
                }
                for (word, mv) in [("Copy here", false), ("Move here", true)] {
                    if ui.add_enabled(here, egui::Button::new(word)).on_hover_text(dir.display().to_string()).clicked() {
                        actions.push(Action::FromDrawer(mv));
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let n = self.drawer.items.len();
                    let all = ui.add(egui::Label::new(RichText::new(format!("Drawer ({n})")).strong()).sense(Sense::click_and_drag()));
                    let all = all.on_hover_text("Drag to take everything");
                    if all.drag_started() {
                        self.take_out(ui.ctx(), self.drawer.items.iter().filter(|i| !i.gone).map(|i| i.path.clone()).collect());
                    }
                    egui::ScrollArea::horizontal().id_salt("minos-drawer").auto_shrink([false, true]).show(ui, |ui| {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            for i in 0..n.min(DRAWN) {
                                self.drawer_item(ui, pal, i, actions);
                            }
                            if n > DRAWN {
                                ui.label(RichText::new(format!("and {} more", n - DRAWN)).color(pal.dim));
                            }
                        });
                    });
                });
            });
        });
        springs::here(ui.ctx(), Spot { rect: shown.response.rect, dest: PathBuf::new(), opens: Opens::Drawer });
    }

    fn take_out(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.drawer.out.extend(paths.iter().cloned());
            egui::DragAndDrop::set_payload(ctx, DragPaths(paths));
        }
    }

    fn drawer_item(&mut self, ui: &mut egui::Ui, pal: &Palette, i: usize, actions: &mut Vec<Action>) {
        const CLOSE: f32 = 18.0;
        let item = &self.drawer.items[i];
        let (gone, path) = (item.gone, item.path.clone());
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        let color = if gone { pal.dim } else { pal.text };
        let mut words = RichText::new(&name).color(color);
        if gone {
            words = words.strikethrough();
        }
        let galley = egui::WidgetText::from(words).into_galley(ui, Some(egui::TextWrapMode::Truncate), 150.0, egui::TextStyle::Body);
        let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 32.0 + CLOSE, 28.0), Sense::click_and_drag());
        let p = ui.painter().clone();
        p.rect(rect, CornerRadius::same(7), pal.field, egui::Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
        let left = rect.left_center();
        let at = Rect::from_center_size(left + vec2(15.0, 0.0), vec2(16.0, 16.0));
        match (item.is_dir, gone) {
            (true, false) => crate::folder_icon(&p, pal, &path, at),
            (true, true) => icons::paint(&p, at, Icon::Folder, pal.dim),
            (false, _) => icons::paint(&p, at, Icon::File, if gone { pal.dim } else { pal.folder }),
        }
        p.galley(egui::pos2(left.x + 27.0, left.y - galley.size().y / 2.0), galley, color);
        let said = if gone { format!("{name}, no longer there") } else { name.clone() };
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !gone, &said));
        let r = r.on_hover_text(if gone { format!("No longer there: {}", path.display()) } else { path.display().to_string() });
        if r.drag_started() && !gone {
            self.take_out(ui.ctx(), vec![path.clone()]);
        }
        if r.clicked() && !gone {
            // the folder it is in
            if let Some(dir) = path.parent() {
                actions.push(Action::Go(self.focus, dir.to_path_buf()));
            }
        }
        let x = Rect::from_center_size(rect.right_center() - vec2(12.0, 0.0), vec2(CLOSE, CLOSE));
        let close = ui.interact(x, r.id.with("close"), Sense::click()).on_hover_text("Remove from drawer");
        close.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Remove {name} from the drawer")));
        if close.hovered() {
            p.circle_filled(x.center(), 8.0, pal.hover);
        }
        icons::paint(&p, x.shrink(4.0), Icon::Close, pal.dim);
        if close.clicked() {
            actions.push(Action::OutOfDrawer(path));
        }
    }

    /// While files are in the hand and it is empty: where to let them go for it. Over the list, so that nothing moves for it.
    pub(crate) fn drawer_target(&self, ctx: &egui::Context, pal: &Palette) {
        let outside = self.dnd.as_ref().is_some_and(|d| d.dragging_out()) || self.ext_hover.is_some();
        if !self.drawer.items.is_empty() || !(outside || egui::DragAndDrop::has_payload_of_type::<DragPaths>(ctx)) {
            return;
        }
        let shown = egui::Area::new(egui::Id::unique("minos-drawer-target"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -crate::statusbar::HEIGHT - 12.0))
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(300.0, HEIGHT), Sense::hover());
                let p = ui.painter();
                let line = egui::Stroke::new(1.0, pal.accent);
                p.rect(rect, CornerRadius::same(10), pal.field.to_opaque(), line, egui::StrokeKind::Inside);
                let font = egui::TextStyle::Body.resolve(ui.style());
                p.text(rect.center(), Align2::CENTER_CENTER, "Drop here to add to the drawer", font, pal.text);
            });
        springs::here(ctx, Spot { rect: shown.response.rect, dest: PathBuf::new(), opens: Opens::Drawer });
    }

    /// Takes one of them out, or all.
    pub(crate) fn out_of_drawer(&mut self, path: Option<&Path>) {
        self.drawer.items.retain(|i| path.is_some_and(|p| i.path != p));
        self.drawer.out.clear();
    }
}
