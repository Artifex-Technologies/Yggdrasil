//! "Also on DATA: 12 items", over the list of the home trash. What was deleted on another drive lies in a trash of its own there
//! (trash.rs); a line opens it, and Restore and Empty work in it as they do here.
//!
//! The drives are looked at when the home trash comes on the screen, and again when something changed while it is there. A drive
//! can take its time and a network folder may never answer, so none of it is on the window's thread, and what has not answered
//! is not asked again until it does.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use eframe::egui::{self, RichText};
use minos_core::fileops;
use minos_core::places;
use minos_core::trash::{self, Elsewhere};

use crate::{Action, Palette};

/// Where the code that draws a pane finds them.
const ID: &str = "minos-drive-trashes";

/// Every drive of this computer together, or the one network or cloud folder at this place.
type Where = Option<PathBuf>;

#[derive(Default)]
struct Found {
    trashes: BTreeMap<Where, Vec<Elsewhere>>,
    /// Being looked at now; true when it is to be looked at once more after that.
    asked: BTreeMap<Where, bool>,
}

#[derive(Default)]
pub struct DriveTrashes {
    found: Arc<Mutex<Found>>,
    shown: bool,
    /// Something was deleted, restored or plugged in since the last look.
    pub changed: bool,
}

fn lock(found: &Mutex<Found>) -> MutexGuard<'_, Found> {
    found.lock().unwrap_or_else(|e| e.into_inner())
}

impl DriveTrashes {
    /// Once a frame, told whether the home trash is on the screen.
    pub fn tick(&mut self, ctx: &egui::Context, shown: bool) {
        let look = shown && (self.changed || !self.shown);
        self.shown = shown;
        if shown {
            // (before the window's memory is taken: a look that has just ended holds the list and wants the window)
            let all = self.all();
            ctx.data_mut(|d| d.insert_temp(egui::Id::unique(ID), all));
        }
        if look {
            self.changed = false;
            let far = trash::tops(&places::mountinfo()).1;
            // a folder that is gone takes its line along
            lock(&self.found).trashes.retain(|at, _| at.as_ref().is_none_or(|p| far.contains(p)));
            self.look(ctx, None, |_| trash::elsewhere(&trash::tops(&places::mountinfo()).0));
            for p in far {
                self.look(ctx, Some(p), |at| trash::elsewhere(at.as_slice()));
            }
        }
    }

    fn look(&self, ctx: &egui::Context, at: Where, trashes: impl Fn(&Where) -> Vec<Elsewhere> + Send + 'static) {
        if let Some(again) = lock(&self.found).asked.get_mut(&at) {
            *again = true;
            return;
        }
        lock(&self.found).asked.insert(at.clone(), false);
        let (found, ctx) = (self.found.clone(), ctx.clone());
        std::thread::spawn(move || loop {
            let new = trashes(&at);
            let mut f = lock(&found);
            f.trashes.insert(at.clone(), new);
            if f.asked.insert(at.clone(), false) != Some(true) {
                f.asked.remove(&at);
                drop(f);
                ctx.request_repaint();
                return;
            }
        });
    }

    /// The trashes on other drives that hold something.
    pub fn all(&self) -> Vec<Elsewhere> {
        lock(&self.found).trashes.values().flatten().cloned().collect()
    }
}

/// Whether `dir` is where the home trash holds its items.
pub fn is_home(dir: &Path) -> bool {
    fileops::trash_root().is_some_and(|root| dir == root.join("files"))
}

/// The lines over the list of the home trash; `trash` is the layout's word for it.
pub fn lines(ui: &mut egui::Ui, pal: &Palette, trash: &str, pane: usize, actions: &mut Vec<Action>) {
    let all: Vec<Elsewhere> = ui.ctx().data(|d| d.get_temp(egui::Id::unique(ID))).unwrap_or_default();
    for e in &all {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(e.line()).color(pal.text));
            let open = ui.button("Open");
            open.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Open the {}", trash::name(&e.root, trash))));
            if open.clicked() {
                actions.push(Action::Go(pane, e.root.join("files")));
            }
        });
    }
    if !all.is_empty() {
        ui.add_space(4.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    /// The window and a look that ends never wait for each other (YGG-741). Each held its own and wanted the other's: with the trash
    /// just opened, Minos stood still for good.
    #[test]
    fn the_window_and_a_look_do_not_wait_for_each_other() {
        let ctx = egui::Context::default();
        // a look ends while the window is busy with its memory: the list is free all the same
        let t = DriveTrashes::default();
        ctx.data_mut(|_| {
            t.look(&ctx, None, |_| vec![]);
            let ended = || t.found.try_lock().is_ok_and(|f| f.trashes.contains_key(&None) && f.asked.is_empty());
            let since = Instant::now();
            while !ended() {
                assert!(since.elapsed() < Duration::from_secs(5), "the look holds the list while it waits for the window");
                std::thread::sleep(Duration::from_millis(5));
            }
            // (it waits for the window now)
            std::thread::sleep(Duration::from_millis(50));
            assert!(ended());
        });

        // the window waits for the list, and its memory is free meanwhile
        let mut t = DriveTrashes { shown: true, ..Default::default() };
        let (found, c) = (t.found.clone(), ctx.clone());
        let ((held, holds), (read, reads)) = (channel(), channel());
        let other = std::thread::spawn(move || {
            let list = lock(&found);
            held.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            std::thread::spawn(move || {
                c.data(|_| ());
                let _ = read.send(());
            });
            let free = reads.recv_timeout(Duration::from_secs(5)).is_ok();
            drop(list);
            free
        });
        holds.recv().unwrap();
        t.tick(&ctx, true);
        assert!(other.join().unwrap(), "the window holds its memory while it waits for the list");
    }
}
