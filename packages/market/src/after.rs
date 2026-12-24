//! What the last update left to do, at the top of the Updates page for as long as it is so (YGG-540): the operating system's note
//! about something to repair, with the command that does it, and that a restart finishes the update. The panel says the same once,
//! when it happens (its updated.rs); both read it through yggdrasil-conf (`hold::left`, `restart::wanted`).

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, CornerRadius, Layout, Margin, RichText, Sense};

use yggdrasil_conf::hold::{self, Left};
use yggdrasil_conf::restart::{self, Wanted};
use yggdrasil_ui::theme::Palette;

/// How old what is shown may be while the page is drawn, and how long an untouched page waits before it looks again.
const FRESH: Duration = Duration::from_secs(2);
const AGAIN: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct After {
    left: Option<Left>,
    restart: Option<Wanted>,
    looked: Option<Instant>,
}

impl After {
    pub fn look(&mut self) {
        if self.looked.is_none_or(|t| t.elapsed() >= FRESH) {
            // while packages are being changed nobody knows yet how it ends
            let restart = restart::wanted().filter(|_| !restart::changing());
            *self = After { left: hold::left(), restart, looked: Some(Instant::now()) };
        }
    }

    /// For the tests: the next look looks.
    #[cfg(test)]
    pub fn looked_long_ago(&mut self) {
        self.looked = None;
    }

    /// The restart, unless this computer may not come back from it.
    fn restart(&self) -> Option<&Wanted> {
        self.restart.as_ref().filter(|_| self.left.as_ref().is_none_or(|l| l.may_restart))
    }

    /// Draws what is left to do. Whether Restart was pressed (`ask_for_the_restart`).
    pub fn cards(&self, ui: &mut egui::Ui, pal: &Palette) -> bool {
        ui.ctx().request_repaint_after(AGAIN);
        if let Some(Left { note, may_restart }) = &self.left {
            let tone = if *may_restart { pal.amber } else { pal.red };
            card(ui, tone.gamma_multiply(0.15), |ui| {
                ui.label(RichText::new(&note.title).strong());
                ui.label(&note.text);
                if !may_restart {
                    ui.label("An ordinary update does not repair this.");
                }
                if note.command.is_empty() {
                    return;
                }
                ui.add_space(4.0);
                ui.label(RichText::new("To repair it, run this in a terminal:").size(12.5).color(pal.dim));
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&note.command).monospace());
                    let copy = egui::Label::new(RichText::new("Copy").size(12.5).color(pal.accent)).sense(Sense::click());
                    if ui.add(copy).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        ui.ctx().copy_text(note.command.clone());
                    }
                });
            });
        }
        let mut pressed = false;
        if let Some(wanted) = self.restart() {
            card(ui, pal.field, |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let button = egui::Button::new(RichText::new("Restart").color(pal.on_accent()));
                        pressed = ui.add(button.fill(pal.accent).min_size(egui::vec2(96.0, 30.0))).clicked();
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.label(RichText::new(restart::TITLE).strong());
                            ui.label(RichText::new(wanted.says(self.left.is_some())).color(pal.dim));
                        });
                    });
                });
            });
        }
        pressed
    }
}

fn card(ui: &mut egui::Ui, fill: egui::Color32, inside: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(8.0);
    egui::Frame::new().fill(fill).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        inside(ui);
    });
}

/// The panel's countdown, as for Restart in the start menu, without waiting for it.
pub fn ask_for_the_restart() {
    std::thread::spawn(|| {
        ask(|program, arg| {
            let mut command = Command::new(program);
            command.arg(arg).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
        })
    });
}

/// Where no panel answers (the one that runs may be older than this Agora: the update has just replaced it), the programs are asked to
/// close at once. `run`: whether that program did it.
fn ask(run: impl Fn(&str, &str) -> bool) {
    if !run("yggdrasil-panelctl", "restart") {
        run("yggdrasil-logout", "reboot");
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use yggdrasil_conf::hold::Note;

    const NO_UPDATE: &str = "An ordinary update does not repair this.";

    /// Made-up things left to do, which no look at this computer replaces.
    pub fn after(note: Option<(&str, bool)>, restart: bool) -> After {
        let left = note.map(|(command, may_restart)| Left {
            note: Note { title: "Made-up title".into(), text: "What happened.".into(), command: command.into() },
            may_restart,
        });
        let restart = restart.then_some(Wanted { kernel: Some("7.3.8-1-made-up".into()), driver: None });
        After { left, restart, looked: Some(Instant::now() + Duration::from_secs(3600)) }
    }

    /// One frame of the cards, 700 wide: their texts with where each is, whether Restart was pressed, and what was copied.
    fn frame(ctx: &egui::Context, after: &After, events: Vec<egui::Event>) -> (Vec<(String, egui::Rect)>, bool, Vec<String>) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(700.0, 500.0));
        let pal = yggdrasil_ui::theme::palette_with(true, None, false);
        let mut pressed = false;
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| pressed |= after.cards(ui, &pal));
        out.textures_delta.clear();
        let texts = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
            _ => None,
        });
        let copied = out.platform_output.commands.iter().filter_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        });
        (texts.collect(), pressed, copied.collect())
    }

    fn words(after: &After) -> Vec<String> {
        frame(&egui::Context::default(), after, vec![]).0.into_iter().map(|(t, _)| t).collect()
    }

    /// Presses the text `label`: whether that was Restart, and what was copied.
    fn press(after: &After, label: &str) -> (bool, Vec<String>) {
        let ctx = egui::Context::default();
        let at = frame(&ctx, after, vec![]).0.iter().find(|(t, _)| t == label).expect("the button").1.center();
        let button = |pressed| {
            let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
            vec![egui::Event::PointerButton { pos: at, button, pressed, modifiers }]
        };
        let (mut pressed, mut copied) = (false, vec![]);
        for events in [vec![egui::Event::PointerMoved(at)], button(true), button(false)] {
            let (_, p, c) = frame(&ctx, after, events);
            pressed |= p;
            copied.extend(c);
        }
        (pressed, copied)
    }

    #[test]
    fn nothing_left_to_do_shows_nothing() {
        assert_eq!(words(&after(None, false)), Vec::<String>::new());
    }

    #[test]
    fn a_new_kernel_offers_the_restart() {
        let after = after(None, true);
        let shown = words(&after);
        assert!(shown.contains(&restart::TITLE.to_string()) && shown.contains(&"Restart".to_string()), "{shown:?}");
        assert!(shown.iter().any(|t| t.ends_with("A restart changes that.")), "{shown:?}");
        assert_eq!(press(&after, "Restart"), (true, vec![]));
        assert_eq!(press(&after, restart::TITLE), (false, vec![]), "only its button");
    }

    #[test]
    fn a_computer_that_may_not_start_again_shows_the_repair_and_no_restart() {
        let after = after(Some(("run0 made-up repair", false)), true);
        let shown = words(&after);
        let repair = "To repair it, run this in a terminal:";
        for text in ["Made-up title", "What happened.", NO_UPDATE, repair, "run0 made-up repair", "Copy"] {
            assert!(shown.iter().any(|t| t == text), "{text}: {shown:?}");
        }
        assert!(!shown.iter().any(|t| t.contains("Restart")), "{shown:?}");
        assert_eq!(press(&after, "Copy"), (false, vec!["run0 made-up repair".to_string()]));
    }

    #[test]
    fn unfinished_files_that_the_computer_starts_without_offer_both() {
        let shown = words(&after(Some(("run0 made-up repair", true)), true));
        assert!(shown.iter().any(|t| t == "run0 made-up repair") && shown.iter().any(|t| t == "Restart"), "{shown:?}");
        assert!(shown.iter().any(|t| t.ends_with("do that first, then restart.")) && !shown.iter().any(|t| t == NO_UPDATE), "{shown:?}");
    }

    #[test]
    fn a_note_without_a_command_offers_none() {
        let shown = words(&after(Some(("", false)), false));
        assert_eq!(shown, ["Made-up title", "What happened.", NO_UPDATE]);
    }

    /// What is on the page is read again once it is two seconds old, not with every frame.
    #[test]
    fn a_look_reads_again_only_what_is_old() {
        let mut after = after(None, false);
        let young = after.looked;
        after.look();
        assert_eq!(after.looked, young);
        let start = Instant::now();
        after.looked = start.checked_sub(FRESH);
        after.look();
        assert!(after.looked.is_some_and(|t| t >= start));
    }

    /// Nobody touches the page, and what has come or gone meanwhile shows all the same.
    #[test]
    fn an_open_page_looks_again_by_itself() {
        let (ctx, pal) = (egui::Context::default(), yggdrasil_ui::theme::palette_with(true, None, false));
        let draws = || {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| _ = after(None, false).cards(ui, &pal));
            out.textures_delta.clear();
            out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap()
        };
        // (the first frames of a window come at once)
        let waits = (0..10).map(|_| draws()).max().unwrap();
        assert_eq!(waits, AGAIN);
    }

    /// A long text and a large font size keep everything on the page.
    #[test]
    fn long_words_stay_on_the_page() {
        let mut after =
            after(Some(("run0 made-up repair --with a-very-long-list of-packages-that-does-not-fit on-a-line at-all", false)), false);
        after.left.as_mut().unwrap().note.text = "many words ".repeat(80);
        let (texts, ..) = frame(&egui::Context::default(), &after, vec![]);
        assert!(texts.iter().all(|(_, at)| at.right() <= 700.0), "{texts:?}");
    }

    #[test]
    fn the_panel_asks_first_and_the_programs_close_where_none_answers() {
        let asked = |panel: bool| {
            let calls = std::cell::RefCell::new(vec![]);
            ask(|program, arg| {
                calls.borrow_mut().push(format!("{program} {arg}"));
                panel
            });
            calls.into_inner()
        };
        assert_eq!(asked(true), ["yggdrasil-panelctl restart"]);
        assert_eq!(asked(false), ["yggdrasil-panelctl restart", "yggdrasil-logout reboot"]);
    }
}
