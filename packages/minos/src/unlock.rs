//! The pop-up that asks for the password of an encrypted disk (YGG-580).

use eframe::egui::{self, Key, RichText};
use minos_core::devices::Device;
use yggdrasil_ui::smallwin;
use zeroize::Zeroize;

pub struct UnlockAsk {
    /// The pane it is to be opened in.
    pub pane: usize,
    /// What it is called: "PHOTOS (sdb1)".
    pub name: String,
    pub device: Device,
    /// It is from Windows, which also gives out a recovery key.
    windows: bool,
    /// (with room from the start, so that growing leaves no copy behind)
    password: String,
    /// The last password did not open it.
    wrong: bool,
    /// The field has not had the keyboard yet.
    fresh: bool,
}

impl Drop for UnlockAsk {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

impl UnlockAsk {
    pub fn new(pane: usize, name: String, device: Device, windows: bool) -> Self {
        Self { pane, name, device, windows, password: String::with_capacity(256), wrong: false, fresh: true }
    }

    /// Takes what was typed.
    pub fn password(&mut self) -> String {
        std::mem::replace(&mut self.password, String::with_capacity(256))
    }

    /// It is asked again, as that was the wrong one.
    pub fn again(mut self) -> Self {
        (self.wrong, self.fresh) = (true, true);
        self
    }

    /// Shows it in the middle of the window. Returns the answer once there is one: whether to open the disk with what was typed.
    pub fn show(&mut self, ctx: &egui::Context, red: egui::Color32) -> Option<bool> {
        let mut answer = None;
        let shown = smallwin::window(egui::Id::unique("minos-unlock"), "This disk is encrypted").width(360.0).show(ctx, |ui| {
            ui.label(RichText::new(&self.name).strong());
            ui.add_space(6.0);
            let what = ui.label(if self.windows { "Password or recovery key" } else { "Password" });
            let field = egui::TextEdit::singleline(&mut self.password).desired_width(f32::INFINITY);
            let field = yggdrasil_ui::widgets::password(ui, field).labelled_by(what.id);
            if std::mem::take(&mut self.fresh) {
                field.request_focus();
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if self.wrong {
                ui.add_space(4.0);
                ui.colored_label(red, "That password does not open it.");
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let some = !self.password.is_empty();
                if ui.add_enabled(some, egui::Button::new("Open")).clicked() || (enter && some) {
                    answer = Some(true);
                } else if enter {
                    field.request_focus();
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
            });
        });
        answer.or(shown.is_some_and(|s| s.escaped).then_some(false))
    }
}
