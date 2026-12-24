//! `minos trash: --empty-trash` (the dock's Empty Trash): only a small pop-up with the question and OK / Cancel, no file window.
//! Nothing of the file window is loaded (no state, listing, thumbnails or icons): the items are only listed. The items in the
//! trash when the pop-up opens are the ones counted in the question and the only ones OK deletes (something trashed while the
//! pop-up is open stays), with the same code as the button inside Minos (`fileops::empty_trash`); Cancel, Esc or closing the
//! pop-up changes nothing. When something could not be deleted, the pop-up stays and names it (OK closes it). The panel watches
//! the trash, so the dock's icon turns empty by itself.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use eframe::egui::{self, vec2, Key, Margin, RichText};
use minos_core::fileops::{self, Asked};
use yggdrasil_ui::{chrome, theme};

/// The items the trash at `root` holds, when there is something to ask about.
fn items_to_ask(root: Option<&Path>) -> Option<Vec<Asked>> {
    root.map(fileops::trash_items).filter(|items| !items.is_empty())
}

/// The lines of the follow-up pop-up after emptying, or None when everything went.
fn failure_report(done: &fileops::Emptied) -> Option<(String, Vec<String>)> {
    if done.failed.is_empty() {
        return None;
    }
    let n = done.failed.len();
    let head = format!(
        "Deleted {} for good. {} could not be deleted:",
        if done.removed == 1 { "1 item".to_string() } else { format!("{} items", done.removed) },
        if n == 1 { "1 item".to_string() } else { format!("{n} items") }
    );
    Some((head, done.failed.clone()))
}

enum Stage {
    Ask,
    Deleting(mpsc::Receiver<fileops::Emptied>),
    Failed(String, Vec<String>),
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
        std::thread::spawn(move || {
            let _ = tx.send(fileops::empty_trash(&root, &items));
            c.request_repaint();
        });
        self.stage = Stage::Deleting(rx);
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
        if let Stage::Deleting(rx) = &self.stage {
            if let Ok(done) = rx.try_recv() {
                if !done.failed.is_empty() {
                    eprintln!("minos: {}", fileops::emptied_status(&done));
                }
                match failure_report(&done) {
                    None => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        return;
                    }
                    Some((head, lines)) => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(460.0, 280.0)));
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
                    ui.label("This cannot be undone.");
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
                        if ui.add(egui::Button::new("OK").min_size(vec2(90.0, 30.0))).clicked() {
                            self.start(&ctx);
                        }
                    });
                }
                Stage::Deleting(_) => {
                    ui.label("Deleting…");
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

/// Ask, and on OK delete the items that were in the trash when asking; name what could not be deleted. Without anything in the
/// trash nothing is shown at all.
pub fn run(layout: yggdrasil_conf::DesktopLayout) -> eframe::Result {
    let Some(root) = fileops::trash_root() else { return Ok(()) };
    let Some(items) = items_to_ask(Some(&root)) else { return Ok(()) };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([380.0, 170.0])
            .with_resizable(false)
            .with_decorations(false)
            .with_title(layout.empty_trash_label())
            .with_app_id("minos-empty-trash")
            .with_always_on_top(),
        ..Default::default()
    };
    eframe::run_native(
        layout.empty_trash_label(),
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            let question = crate::delete_question(items.len(), None);
            Ok(Box::new(Dialog { title: layout.empty_trash_label(), question, root, items, stage: Stage::Ask }))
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
        assert_eq!(crate::delete_question(asked.len(), None), "Delete 3 items for good?");
        // trashed while the pop-up was open: not in the count, so not deleted
        std::fs::write(d.join("files/late"), "x").unwrap();
        let done = fileops::empty_trash(&d, &asked);
        assert_eq!((done.removed, done.failed.len()), (3, 0));
        assert_eq!(failure_report(&done), None);
        assert_eq!(items_to_ask(Some(&d)), Some(vec![Asked::about(d.join("files/late"))]));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn what_could_not_be_deleted_is_named_to_the_user() {
        let done = fileops::Emptied { removed: 2, failed: vec!["locked: Permission denied".into()] };
        let (head, lines) = failure_report(&done).unwrap();
        assert_eq!(head, "Deleted 2 items for good. 1 item could not be deleted:");
        assert_eq!(lines, vec!["locked: Permission denied".to_string()]);
    }
}
