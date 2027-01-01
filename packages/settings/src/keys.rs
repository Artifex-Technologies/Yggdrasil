//! Settings with the keyboard alone (YGG-553). What opens has the keyboard at its start, before its first control: no key presses
//! anything there, so an Enter that is held down does not answer the question it has just opened, and Tab goes on from there. When
//! it closes, what opened it has the keyboard again. (The ring around what has it, and the page that follows it, are yggdrasil-ui's
//! `focus`.)

use std::collections::HashMap;

use eframe::egui::{self, Id, Key, Rect, Response, Sense, Vec2};

/// The start of what is drawn in `ui` from here on: a stop only as long as it has the keyboard.
fn start(ui: &mut egui::Ui, id: Id) {
    if ui.memory(|m| m.has_focus(id)) {
        ui.interact(Rect::from_min_size(ui.cursor().min, Vec2::ZERO), id, Sense::focusable_noninteractive());
    }
}

/// Whether the control was drawn in this frame.
fn there(ctx: &egui::Context, id: Id) -> bool {
    ctx.viewport(|v| v.this_pass.widgets.get(id).is_some())
}

// ---------------------------------------------------------------- windows over the page

/// A window over the page, and what had the keyboard before it.
#[derive(Clone)]
struct Over {
    id: Id,
    before: Option<Id>,
    /// The frames in which it was first and last drawn.
    first: u64,
    last: u64,
}

/// Those that are open, the last one opened at the end.
fn windows<R>(ctx: &egui::Context, change: impl FnOnce(&mut Vec<Over>) -> R) -> R {
    ctx.data_mut(|d| change(d.get_temp_mut_or_default(Id::unique("windows-over-the-page"))))
}

/// Begins the inside of a window over the page. True when it has just opened.
pub fn window(ui: &mut egui::Ui, id: Id) -> bool {
    let ctx = ui.ctx().clone();
    let (now, held) = (ctx.cumulative_frame_nr(), ctx.memory(|m| m.focused()));
    let opened = windows(&ctx, |all| {
        if let Some(w) = all.iter_mut().find(|w| w.id == id && w.last + 1 >= now) {
            w.last = now;
            return w.first == now;
        }
        all.retain(|w| w.id != id);
        all.push(Over { id, before: held, first: now, last: now });
        true
    });
    if opened {
        // (drawn from the next frame on: in its first one a window is only measured, and what is in it cannot have the keyboard)
        ctx.memory_mut(|m| m.request_focus(id));
    } else {
        start(ui, id);
    }
    opened
}

/// Whether the window that is drawn now has just opened: a field that is typed in first takes the keyboard then.
pub fn opened(ctx: &egui::Context) -> bool {
    let now = ctx.cumulative_frame_nr();
    windows(ctx, |all| all.iter().rev().find(|w| w.last == now).is_some_and(|w| w.first == now))
}

/// Call it when all is drawn: what had the keyboard before a window that is gone has it again.
pub fn windows_closed(ctx: &egui::Context) {
    let now = ctx.cumulative_frame_nr();
    let gone: Vec<Over> = windows(ctx, |all| all.extract_if(.., |w| w.last != now).collect());
    // (of two that go together, the one that was there first)
    let Some(before) = gone.first().and_then(|w| w.before) else { return };
    if ctx.memory(|m| m.focused()).is_none_or(|id| !there(ctx, id)) {
        ctx.memory_mut(|m| m.request_focus(before));
    }
}

// ---------------------------------------------------------------- pages

/// The levels of a page: each opens at its start, and Back returns to the row that opened the one left.
#[derive(Default)]
pub struct Levels {
    /// What had the keyboard on each level as another was opened from it.
    left: HashMap<Vec<String>, Id>,
    /// What had it on the level before, and where it goes when that is not there any more.
    moves: Option<(Id, Id)>,
}

const PAGE: &str = "start-of-the-page";

impl Levels {
    /// Begins a page. `was`: the level that was shown in the frame before.
    pub fn page(&mut self, ui: &mut egui::Ui, was: &[String], now: &[String]) {
        let page = Id::unique(PAGE);
        if was != now {
            let held = ui.memory(|m| m.focused());
            let back = was.starts_with(now);
            if let Some(held) = held.filter(|_| !back) {
                self.left.insert(was.to_vec(), held);
            }
            let to = if back { self.left.remove(now) } else { None };
            self.moves = held.map(|held| (held, to.unwrap_or(page)));
        }
        start(ui, page);
    }

    /// Call it when all is drawn. What is still there, a row of the side list or the Back button, keeps the keyboard.
    pub fn drawn(&mut self, ctx: &egui::Context) {
        if let Some((held, to)) = self.moves.take() {
            if ctx.memory(|m| m.focused()) == Some(held) && !there(ctx, held) {
                ctx.memory_mut(|m| m.request_focus(to));
            }
        }
    }
}

/// Whether Enter was pressed in the text field `r` (it gives the keyboard up with it).
pub fn entered(r: &Response) -> bool {
    r.lost_focus() && r.ctx.input(|i| i.key_pressed(Key::Enter))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{vec2, Modifiers};
    use yggdrasil_netjoin::join::Request;
    use yggdrasil_ui::{smallwin, testing::Window};

    /// A page with rows; one opens a level, which has a question.
    #[derive(Default)]
    struct Pages {
        level: bool,
        text: String,
        asks: bool,
        removed: bool,
        last: Vec<String>,
        levels: Levels,
    }

    impl eframe::App for Pages {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            let pal = yggdrasil_ui::theme::palette_with(true, None, false);
            let ctx = ui.ctx().clone();
            let _ = ui.button("Side list");
            self.level &= !crate::App::back_pressed(&ctx);
            let path: Vec<String> = ["Page", "Level"].iter().take(1 + self.level as usize).map(|s| s.to_string()).collect();
            self.levels.page(ui, &self.last, &path);
            if self.level && ui.button("Back").clicked() {
                self.level = false;
            }
            ui.push_id(&path, |ui| {
                if path.len() == 1 {
                    let _ = ui.button("First row");
                    self.level |= ui.button("Opens a level").clicked();
                } else {
                    let _ = ui.button("In the level");
                    self.asks |= ui.button("Remove…").clicked();
                    ui.text_edit_singleline(&mut self.text);
                    crate::ui::menu(ui, "More for it", "More…".into(), |ui| {
                        if ui.button("Remove in the menu…").clicked() {
                            self.asks = true;
                            ui.close();
                        }
                    });
                }
            });
            self.last = path;
            if self.asks {
                let mut answer = None;
                let escaped = crate::ui::dialog("Remove it?").show(&ctx, |ui| {
                    answer = smallwin::answers(ui, &pal, [smallwin::quiet("Cancel", false), smallwin::dangerous("Remove", true)]);
                });
                (self.removed, self.asks) = (answer == Some(true), answer.is_none() && !escaped);
            }
            self.levels.drawn(&ctx);
            windows_closed(&ctx);
            yggdrasil_ui::focus::ring(&ctx, &pal);
        }
    }

    /// What a menu opens gives the keyboard back to the menu's button: the entry that opened it is gone.
    #[test]
    fn a_question_from_a_menu_gives_the_keyboard_back_to_its_button() {
        let mut w = Window::open(Pages { level: true, ..Default::default() }, vec2(500.0, 400.0));
        w.tab_to("More for it");
        w.press(Key::Enter);
        w.tab_to("Remove in the menu…");
        w.press(Key::Enter);
        assert!(w.app.asks);
        w.tab_to("Cancel");
        w.press(Key::Enter);
        w.rest();
        assert_eq!((w.app.asks, w.at()), (false, "More for it".into()));
    }

    #[test]
    fn escape_answers_a_question_as_cancel_does() {
        let mut w = Window::open(Pages { level: true, asks: true, ..Default::default() }, vec2(500.0, 400.0));
        w.press(Key::Escape);
        assert_eq!((w.app.asks, w.app.removed), (false, false));
    }

    fn enter_again(w: &mut Window<Pages>) {
        // held down: the key repeats
        let key = egui::Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: true, modifiers: Modifiers::NONE };
        (0..5).for_each(|_| w.frame(vec![key.clone()]));
    }

    #[test]
    fn what_opens_has_the_keyboard_at_its_start_and_gives_it_back() {
        let mut w = Window::open(Pages::default(), vec2(500.0, 400.0));
        w.tab_to("Opens a level");
        w.press(Key::Enter);
        assert!(w.app.level);
        enter_again(&mut w);
        assert!(w.app.level && !w.app.asks, "Enter held down presses nothing on the level");
        w.press(Key::Tab);
        assert_eq!(w.at(), "Back");
        w.press(Key::Tab);
        assert_eq!(w.at(), "In the level");
        w.press(Key::Tab);
        w.press(Key::Enter);
        assert!(w.app.asks);
        enter_again(&mut w);
        assert!(w.app.asks && !w.app.removed, "nor does it answer the question");
        w.press(Key::Tab);
        assert_eq!(w.at(), "Cancel", "the answer that changes nothing comes first");
        w.press(Key::Enter);
        assert!(!w.app.asks && !w.app.removed);
        assert_eq!(w.at(), "Remove…", "back where it was before the question");
        w.press_with(Modifiers::SHIFT, Key::Tab);
        w.press_with(Modifiers::SHIFT, Key::Tab);
        assert_eq!(w.at(), "Back");
        w.press(Key::Enter);
        assert!(!w.app.level);
        assert_eq!(w.at(), "Opens a level", "back on the row that opened the level");
        // Alt+Left is Back wherever the keyboard is, but in a text box, where it is the text's own
        w.press(Key::Enter);
        w.tab_to("Remove…");
        w.press(Key::Tab);
        w.press_with(Modifiers::ALT, Key::ArrowLeft);
        assert!(w.app.level, "in the box");
        w.press_with(Modifiers::SHIFT, Key::Tab);
        assert_eq!(w.at(), "Remove…");
        w.press_with(Modifiers::ALT, Key::ArrowLeft);
        assert!(!w.app.level);
        assert_eq!(w.at(), "Opens a level");
        // what stays keeps it
        w.tab_to("Side list");
        w.app.level = true;
        w.rest();
        assert_eq!(w.at(), "Side list");
    }

    /// The window that joins a network, and how it was left.
    struct Join(Request, crate::sys::Network, Option<bool>);

    impl eframe::App for Join {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            let pal = yggdrasil_ui::theme::palette_with(true, None, false);
            let _ = ui.button("On the page");
            if self.2.is_none() {
                self.2 = crate::wifi_ui::password_window(ui.ctx(), &pal, &mut self.0, &self.1);
            }
            windows_closed(ui.ctx());
            yggdrasil_ui::focus::ring(ui.ctx(), &pal);
        }
    }

    fn join(r: Request) -> Window<Join> {
        Window::open(Join(r, crate::sys::Network { private_wifi: true, ..Default::default() }, None), vec2(700.0, 500.0))
    }

    const REAL: &str = "Use your computer's real address (for networks that reserve or allow specific addresses)";

    #[test]
    fn the_window_for_a_networks_password_can_be_used_and_left_with_the_keyboard() {
        let mut w = join(Request::new("Example", ""));
        assert_eq!(w.at(), "Password");
        // Enter with nothing typed: the keyboard stays
        w.press(Key::Enter);
        assert_eq!((w.at().as_str(), w.app.2), ("Password", None));
        // and Connect cannot be pressed yet
        for _ in 0..6 {
            w.press(Key::Tab);
            assert_ne!(w.at(), "Connect");
        }
        w.tab_to("Password");
        w.type_text("a password");
        for name in [REAL, "Cancel", "Connect"] {
            w.press(Key::Tab);
            assert_eq!(w.at(), name);
        }
        // Enter on Cancel is Cancel
        w.tab_to("Cancel");
        w.press(Key::Enter);
        assert_eq!(w.app.2, Some(false));

        let mut w = join(Request::new("Example", ""));
        w.type_text("a password");
        w.press(Key::Enter);
        assert_eq!((w.app.2, w.app.0.password.as_str()), (Some(true), "a password"));
        let mut w = join(Request::new("Example", ""));
        w.press(Key::Escape);
        assert_eq!(w.app.2, Some(false));
    }

    #[test]
    fn a_hidden_networks_name_comes_first_and_then_its_password() {
        let mut w = join(Request { hidden: true, secured: true, ..Request::default() });
        assert_eq!(w.at(), "Network name");
        w.press(Key::Enter);
        assert_eq!(w.at(), "Network name");
        w.type_text("Example");
        w.press(Key::Enter);
        assert_eq!((w.at().as_str(), w.app.2), ("Password", None));
        w.type_text("a password");
        w.press(Key::Enter);
        assert_eq!(w.app.2, Some(true));
        // without a password
        let mut w = join(Request { hidden: true, secured: true, ..Request::default() });
        w.type_text("Example");
        w.tab_to("None");
        w.press(Key::Space);
        w.tab_to("Network name");
        w.press(Key::Enter);
        assert_eq!((w.app.2, w.app.0.secured), (Some(true), false));
    }
}
