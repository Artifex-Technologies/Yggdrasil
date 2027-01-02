//! `minos trash: --empty-trash` (the dock's Empty Trash): only a small pop-up with the question and Delete permanently / Cancel, no file window.
//! Nothing of the file window is loaded (no state, listing, thumbnails or icons): the items are only listed. The items in the
//! trash when the pop-up opens are the ones counted in the question and the only ones Delete permanently deletes (something trashed while the
//! pop-up is open stays), with the same code as the button inside Minos (`fileops::empty_trash`); Cancel, Esc or closing the
//! pop-up changes nothing. From a few seconds on it shows how far it is. When something could not be deleted, or the trash is not one that is
//! emptied (its folder is a link), the pop-up says so (OK closes it). The panel watches the trash, so the dock's icon turns empty by itself.

use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering::Relaxed, mpsc, Arc};
use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, Key, Margin, RichText};
use minos_core::fileops::{self, Asked, Work};
use yggdrasil_ui::{chrome, theme};

/// So long nothing is said about how far it is: most trashes are empty by then.
const SOON: Duration = Duration::from_secs(2);

/// The items the trash at `root` holds, when there is something to ask about.
fn items_to_ask(root: Option<&Path>) -> Option<Vec<Asked>> {
    root.map(fileops::trash_items).filter(|items| !items.is_empty())
}

/// Why there is nothing to ask about, when that is not because the trash called `name` is empty.
fn refusal(root: &Path, name: &str) -> Option<(String, Vec<String>)> {
    let why = fileops::refused(root);
    (!why.is_empty()).then(|| (format!("The {name} can't be emptied:"), why))
}

/// How far it is with `of` items: the words, and the part that is done, which one item alone does not tell.
fn progress(work: &Work, of: usize) -> (String, Option<f32>) {
    let (items, entries) = (work.items.load(Relaxed), work.entries.load(Relaxed));
    let so_far = format!("{entries} {} so far", if entries == 1 { "file or folder" } else { "files and folders" });
    if of < 2 {
        return (so_far, None);
    }
    (format!("Item {} of {of}, {so_far}", (items + 1).min(of)), Some(items as f32 / of as f32))
}

/// The lines of the follow-up pop-up after emptying, or None when everything went.
fn failure_report(done: &fileops::Emptied) -> Option<(String, Vec<String>)> {
    if done.failed.is_empty() {
        return None;
    }
    let n = done.failed.len();
    let head = format!(
        "Permanently deleted {}. {} couldn't be deleted:",
        if done.removed == 1 { "1 item".to_string() } else { format!("{} items", done.removed) },
        if n == 1 { "1 item".to_string() } else { format!("{n} items") }
    );
    Some((head, done.failed.clone()))
}

enum Stage {
    Ask,
    Deleting(Deleting),
    Failed(String, Vec<String>),
}

struct Deleting {
    done: mpsc::Receiver<fileops::Emptied>,
    work: Arc<Work>,
    items: usize,
    since: Instant,
}

struct Dialog {
    title: &'static str,
    question: String,
    root: PathBuf,
    items: Vec<Asked>,
    stage: Stage,
}

impl Dialog {
    /// Delete the asked-about items away from the window's thread; the window is woken when it is done.
    fn start(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let (root, items, c) = (self.root.clone(), std::mem::take(&mut self.items), ctx.clone());
        let work = Arc::new(Work::default());
        let deleting = Deleting { done: rx, work: work.clone(), items: items.len(), since: Instant::now() };
        std::thread::spawn(move || {
            let _ = tx.send(fileops::empty_trash_seen(&root, &items, &work));
            c.request_repaint();
        });
        self.stage = Stage::Deleting(deleting);
    }
}

impl eframe::App for Dialog {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        let dark = theme::system_dark();
        let accent = theme::system_accent();
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);
        if let Stage::Deleting(d) = &self.stage {
            if let Ok(done) = d.done.try_recv() {
                if !done.failed.is_empty() {
                    eprintln!("minos: {}", fileops::emptied_status(&done));
                }
                match failure_report(&done) {
                    None => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        return;
                    }
                    Some((head, lines)) => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(WITH_LINES[0], WITH_LINES[1])));
                        self.stage = Stage::Failed(head, lines);
                    }
                }
            }
        }
        let deleting = matches!(self.stage, Stage::Deleting(_));
        // closing is refused while deleting: the result has to be seen
        if !deleting && ui.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if deleting && ui.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin::same(22))).show(ui, |ui| {
            ui.label(RichText::new(self.title).strong().size(16.0));
            ui.add_space(6.0);
            match &self.stage {
                Stage::Ask => {
                    ui.label(&self.question);
                    ui.label("This can't be undone.");
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        // Enter chooses Cancel unless the other button was moved to
                        let cancel = ui.add(egui::Button::new("Cancel").min_size(vec2(90.0, 30.0)));
                        if ctx.memory(|m| m.focused().is_none()) {
                            cancel.request_focus();
                        }
                        if cancel.clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.add(egui::Button::new("Delete permanently").min_size(vec2(90.0, 30.0))).clicked() {
                            self.start(&ctx);
                        }
                    });
                }
                Stage::Deleting(d) => {
                    ui.label("Deleting…");
                    let more = d.since.elapsed();
                    if more >= SOON {
                        let (words, part) = progress(&d.work, d.items);
                        ui.add_space(4.0);
                        ui.label(words);
                        if let Some(part) = part {
                            ui.add_space(4.0);
                            yggdrasil_ui::widgets::progress(ui, egui::ProgressBar::new(part));
                        }
                    }
                    ctx.request_repaint_after(SOON.saturating_sub(more).max(Duration::from_millis(250)));
                }
                Stage::Failed(head, lines) => {
                    ui.label(head);
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
                        for l in lines {
                            ui.label(l);
                        }
                    });
                    ui.add_space(10.0);
                    let ok = ui.add(egui::Button::new("OK").min_size(vec2(90.0, 30.0)));
                    if ctx.memory(|m| m.focused().is_none()) {
                        ok.request_focus();
                    }
                    if ok.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        });
        chrome::outline(&ctx, &pal);
    }
}

/// The window's size with the question, and with lines to read.
const WITH_QUESTION: [f32; 2] = [380.0, 170.0];
const WITH_LINES: [f32; 2] = [460.0, 280.0];

/// Ask, and on OK delete the items that were in the trash when asking; name what could not be deleted. Without anything in the
/// trash nothing is shown at all, unless it is not one that is emptied: then why.
pub fn run(layout: yggdrasil_conf::DesktopLayout) -> eframe::Result {
    let Some(root) = fileops::trash_root() else { return Ok(()) };
    let (items, stage, size) = match (items_to_ask(Some(&root)), refusal(&root, layout.trash_name())) {
        (Some(items), _) => (items, Stage::Ask, WITH_QUESTION),
        (None, Some((head, lines))) => (vec![], Stage::Failed(head, lines), WITH_LINES),
        (None, None) => return Ok(()),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(size)
            .with_resizable(false)
            .with_decorations(false)
            .with_title(layout.empty_trash_label())
            .with_app_id("minos-empty-trash")
            .with_always_on_top(),
        ..Default::default()
    };
    yggdrasil_ui::drawing::run(
        layout.empty_trash_label(),
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            let question = crate::delete_question(items.len(), None);
            Ok(Box::new(Dialog { title: layout.empty_trash_label(), question, root, items, stage }))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bin(tag: &str, items: usize) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("minos-trashask-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("files")).unwrap();
        std::fs::create_dir_all(d.join("info")).unwrap();
        for i in 0..items {
            std::fs::write(d.join("files").join(format!("f{i}")), "x").unwrap();
            std::fs::write(d.join("info").join(format!("f{i}.trashinfo")), "[Trash Info]\nPath=/x\n").unwrap();
        }
        d
    }

    #[test]
    fn nothing_is_asked_while_the_trash_is_empty_or_missing() {
        let empty = bin("empty", 0);
        assert_eq!(items_to_ask(Some(&empty)), None);
        assert_eq!(items_to_ask(Some(&empty.join("missing"))), None);
        assert_eq!(items_to_ask(None), None);
        let _ = std::fs::remove_dir_all(empty);
    }

    #[test]
    fn ok_deletes_exactly_the_items_the_question_counted() {
        let d = bin("full", 3);
        let asked = items_to_ask(Some(&d)).unwrap();
        assert_eq!(crate::delete_question(asked.len(), None), "Delete 3 items permanently?");
        // trashed while the pop-up was open: not in the count, so not deleted
        std::fs::write(d.join("files/late"), "x").unwrap();
        let done = fileops::empty_trash(&d, &asked);
        assert_eq!((done.removed, done.failed.len()), (3, 0));
        assert_eq!(failure_report(&done), None);
        assert_eq!(items_to_ask(Some(&d)), Some(vec![Asked::about(d.join("files/late"))]));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_trash_that_is_a_link_says_why_nothing_goes() {
        let d = bin("link", 1);
        assert_eq!(refusal(&d, "Trash"), None);
        std::fs::rename(d.join("files"), d.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join("files")).unwrap();
        assert_eq!(items_to_ask(Some(&d)), None);
        let (head, lines) = refusal(&d, "Recycle Bin").unwrap();
        assert_eq!(head, "The Recycle Bin can't be emptied:");
        assert!(lines.len() == 1 && lines[0].contains("a link to somewhere else"), "{lines:?}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn how_far_it_is_in_words() {
        let work = Work::default();
        work.entries.store(1204, Relaxed);
        assert_eq!(progress(&work, 1), ("1204 files and folders so far".into(), None));
        work.items.store(1, Relaxed);
        assert_eq!(progress(&work, 4), ("Item 2 of 4, 1204 files and folders so far".into(), Some(0.25)));
        work.items.store(4, Relaxed);
        assert_eq!(progress(&work, 4).0, "Item 4 of 4, 1204 files and folders so far");
        work.entries.store(1, Relaxed);
        assert_eq!(progress(&work, 1).0, "1 file or folder so far");
    }

    #[test]
    fn what_could_not_be_deleted_is_named_to_the_user() {
        let done = fileops::Emptied { removed: 2, failed: vec!["locked: Permission denied".into()] };
        let (head, lines) = failure_report(&done).unwrap();
        assert_eq!(head, "Permanently deleted 2 items. 1 item couldn't be deleted:");
        assert_eq!(lines, vec!["locked: Permission denied".to_string()]);
    }
}
