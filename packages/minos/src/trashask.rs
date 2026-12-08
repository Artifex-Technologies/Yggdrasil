//! `minos trash: --empty-trash` (the dock's Empty Trash): only a small pop-up with the question and OK / Cancel, no file window.
//! Nothing of the file window is loaded (no state, listing, thumbnails or icons): the items are only counted. OK empties the
//! trash with the same code as the button inside Minos (`fileops::empty_trash`); Cancel, Esc or closing the pop-up changes
//! nothing. The panel watches the trash, so the dock's icon turns empty by itself.

use std::path::Path;

use eframe::egui::{self, vec2, Key, Margin, RichText};
use minos_core::fileops;
use yggdrasil_ui::{chrome, theme};

/// How many items the trash at `root` holds, when there is something to ask about.
fn items_to_ask(root: Option<&Path>) -> Option<usize> {
    root.map(fileops::trash_count).filter(|n| *n > 0)
}

struct Dialog {
    title: &'static str,
    question: String,
    ok: std::rc::Rc<std::cell::Cell<bool>>,
}

impl eframe::App for Dialog {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        let dark = theme::system_dark();
        let accent = theme::system_accent();
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);
        if ui.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin::same(22))).show(ui, |ui| {
            ui.label(RichText::new(self.title).strong().size(16.0));
            ui.add_space(6.0);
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
                    self.ok.set(true);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
        chrome::outline(&ctx, &pal);
    }
}

/// Ask, and on OK empty the trash. Without anything in the trash nothing is shown at all.
pub fn run(layout: yggdrasil_conf::DesktopLayout) -> eframe::Result {
    let Some(root) = fileops::trash_root() else { return Ok(()) };
    let Some(n) = items_to_ask(Some(&root)) else { return Ok(()) };
    let answer = std::rc::Rc::new(std::cell::Cell::new(false));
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
    let ok = answer.clone();
    eframe::run_native(
        layout.empty_trash_label(),
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            Ok(Box::new(Dialog { title: layout.empty_trash_label(), question: crate::delete_question(n, None), ok }))
        }),
    )?;
    if answer.get() {
        let done = fileops::empty_trash(&root);
        if !done.failed.is_empty() {
            eprintln!("minos: {}", fileops::emptied_status(&done));
        }
    }
    Ok(())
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
    fn the_ask_counts_the_items_and_ok_empties_with_the_shared_code() {
        let d = bin("full", 3);
        assert_eq!(items_to_ask(Some(&d)), Some(3));
        assert_eq!(crate::delete_question(3, None), "Delete 3 items for good?");
        let done = fileops::empty_trash(&d);
        assert_eq!((done.removed, done.failed.len()), (3, 0));
        assert_eq!(items_to_ask(Some(&d)), None);
        assert_eq!(std::fs::read_dir(d.join("info")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(d);
    }
}
