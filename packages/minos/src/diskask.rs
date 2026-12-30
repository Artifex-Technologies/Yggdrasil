//! The pop-up about a disk that was not opened because of a hibernated system (YGG-560): one has it open, which opening the disk
//! here would damage, or nobody can tell whether one has, and then the person decides.

use eframe::egui::{self, style::ScrollStyle, vec2, Align2, Event, Key, RichText};
use minos_core::devices::Device;
use minos_core::hibernated::Doubt;
use std::time::Duration;

/// For so long nothing must have been typed or clicked before a yes counts. The pop-up can come nine seconds after the click that
/// was to open the disk, while somebody types or clicks somewhere else.
const PAUSE: Duration = Duration::from_millis(700);

pub struct DiskAsk {
    /// The pane it was to be opened in.
    pub pane: usize,
    /// What it is called: "PHOTOS (sdb1)".
    pub name: String,
    pub device: Device,
    doubt: Doubt,
    /// Its first button has not had the keyboard yet.
    fresh: bool,
    /// Since when nothing was typed or clicked, in egui's seconds, until `PAUSE` is over.
    since: Option<f64>,
    listens: bool,
}

impl DiskAsk {
    pub fn new(pane: usize, name: String, device: Device, doubt: Doubt) -> Self {
        Self { pane, name, device, doubt, fresh: true, since: None, listens: false }
    }

    /// Notes that time goes by without a key or a click. A yes counts from the first frame on that comes after the pause and brings
    /// none of them: one may have been pressed while the last frame was still being drawn.
    fn pause(&mut self, ctx: &egui::Context) {
        if self.listens {
            return;
        }
        let early = |e: &Event| matches!(e, Event::Key { pressed: true, .. } | Event::PointerButton { pressed: true, .. });
        let (now, early) = ctx.input(|i| (i.time, i.events.iter().any(early)));
        let since = self.since.filter(|_| !early).unwrap_or(now);
        self.since = Some(since);
        let left = PAUSE.as_secs_f64() - (now - since);
        self.listens = left <= 0.0;
        if !self.listens {
            ctx.request_repaint_after(Duration::from_secs_f64(left));
        }
    }

    /// Shows it in the middle of the window. Returns the answer once there is one: whether to open the disk all the same.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<bool> {
        self.pause(ctx);
        let (title, words, why, no) = match &self.doubt {
            Doubt::InUse(why) => (
                "This disk cannot be opened",
                [
                    "A hibernated system has this disk open. Opening it here would damage that system.",
                    "Start that system and shut it down. Then you can open the disk here.",
                ],
                why,
                "Close",
            ),
            Doubt::Unknown(why) => (
                "Open this disk?",
                [
                    "Minos could not find out whether a hibernated system has this disk open.",
                    "If one does, opening the disk here damages that system, and files can be lost.",
                ],
                why,
                "Cancel",
            ),
        };
        let mut answer = ctx.input(|i| i.key_pressed(Key::Escape)).then_some(false);
        // in a small window, or with large text, the words scroll and the buttons stay in sight
        let room = ctx.content_rect().size() - vec2(40.0, 100.0);
        let width = room.x.min(400.0);
        egui::Window::new(title)
            .id(egui::Id::unique("minos-disk-ask"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .default_width(width)
            .show(ctx, |ui| {
                yggdrasil_ui::theme::edges(ui);
                ui.set_max_width(width);
                // a bar shows that there is more to read, in the text's colour: egui's usual one is the pop-up's own here
                ui.spacing_mut().scroll = ScrollStyle { foreground_color: true, ..ScrollStyle::solid() };
                egui::ScrollArea::vertical().max_height(room.y).show(ui, |ui| {
                    ui.label(RichText::new(&self.name).strong());
                    for w in words {
                        ui.add_space(4.0);
                        ui.label(w);
                    }
                    if !why.is_empty() {
                        ui.add_space(4.0);
                        ui.label(format!("Reason: {why}"));
                    }
                    yggdrasil_ui::focus::follow(ui);
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let stay = ui.button(no);
                    // it has the keyboard, also when something else had it, so an Enter too many opens nothing
                    if std::mem::take(&mut self.fresh) || ctx.memory(|m| m.focused().is_none()) {
                        stay.request_focus();
                    }
                    if stay.clicked() {
                        answer = Some(false);
                    }
                    if matches!(self.doubt, Doubt::Unknown(_)) && ui.button("Open anyway").clicked() && self.listens {
                        answer = Some(true);
                    }
                });
            });
        answer
    }
}
