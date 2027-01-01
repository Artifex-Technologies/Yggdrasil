//! The box of a log-out, restart, shutdown or hibernation that waits because something is in its way, above all an update of
//! programs: what is going on, how far it is, and what happens next; or what the last update left to repair, and the command that
//! does it. yggdrasil-logout decides everything and starts one box while it waits. It writes a line on stdin for each thing to
//! show, six fields with tabs between them (none of them holds a tab or a line break):
//!
//!   TITLE  TEXT  COMMAND  WARNING  BUTTON  PART      COMMAND: empty when there is nothing to repair
//!                                                    PART: the part that is done in thousandths, empty when it is not known
//!
//! The box draws for each line, so one comes only when there is something new. The end of stdin closes it.
//!
//! The answer is one word on stdout and the end of the box: `anyway` for the button, which does what the warning says, or
//! `cancel`. Enter alone does nothing: a line somebody was just typing must not restart the computer. Nor does the button in the
//! moment after the box has come to say something else: that click was meant for what stood there before.

use std::io::BufRead;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, OnceLock};

use eframe::egui::{self, pos2, vec2, Align, Align2, CornerRadius, FontId, Key, Layout, Margin, RichText, Sense, Stroke};
use yggdrasil_conf::PanelConf;
use yggdrasil_ui::{chrome, theme};

use crate::{quit_now, ui::ground};

#[derive(Clone, Debug, PartialEq)]
struct Shown {
    title: String,
    text: String,
    command: String,
    warning: String,
    button: String,
    /// 0 to 1.
    part: Option<f32>,
}

impl Shown {
    /// All that was waited for is done, and nothing warns of going on.
    fn ready(&self) -> bool {
        self.part == Some(1.0) && self.warning.is_empty()
    }
}

fn parse(line: &str) -> Option<Shown> {
    let f: Vec<&str> = line.split('\t').collect();
    let [title, text, command, warning, button, part] = f[..] else { return None };
    let part = part.parse::<u16>().ok().map(|p| f32::from(p.min(1000)) / 1000.0);
    let [title, text, command, warning, button] = [title, text, command, warning, button].map(String::from);
    Some(Shown { title, text, command, warning, button, part })
}

/// The box's width, and the most it is high, in points: more pixels where Settings > Accessibility makes the text larger. It is as
/// high as its words; with more of them the text can be scrolled.
const WIDTH: f32 = 480.0;
const HIGHEST: f32 = 340.0;
const MARGIN: Margin = Margin { left: 24, right: 24, top: 24, bottom: 20 };
/// The ring, and the room between it and the text.
const RING: f32 = 56.0;
const BESIDE: f32 = 10.0;
/// How long the box says something new, in seconds, before its button counts.
const READ: f64 = 0.7;
/// By when the window has the height it was asked to have, in seconds, or as much of it as there is room for.
const SOON: f64 = 1.0;

struct Wait {
    rx: Receiver<Shown>,
    shown: Shown,
    /// When it came to say something else, by egui's clock.
    new: f64,
    /// The text size, and what the box is drawn at: less on a screen without that much room.
    text: f32,
    drawn: f32,
    /// Where its height is measured, how high the window was asked to be, and when that changed last.
    unseen: egui::Context,
    high: f32,
    asked: f64,
}

/// A context to measure in (`high_for`), drawn nowhere.
fn unseen() -> egui::Context {
    let ctx = egui::Context::default();
    yggdrasil_ui::fonts::install(&ctx);
    theme::apply(&ctx, true, None);
    ctx
}

/// How high the box is that shows `s` whole.
fn high_for(ctx: &egui::Context, s: &Shown) -> f32 {
    let pal = theme::palette_with(true, None, false);
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(WIDTH, HIGHEST)));
    let mut high = HIGHEST;
    // (the fonts are there from the second time on)
    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| {
            let frame = egui::Frame::new().inner_margin(MARGIN);
            egui::CentralPanel::default().frame(frame).show(ui, |ui| high = needed(HIGHEST, draw(ui, s, &pal).1));
        });
        out.textures_delta.clear();
    }
    high
}

/// The height for a box that is `now` high and has `spare` room (less than none when its text is cut off).
fn needed(now: f32, spare: f32) -> f32 {
    (now - spare).ceil().min(HIGHEST)
}

pub fn run() -> eframe::Result {
    let mut lines = std::io::BufReader::new(std::io::stdin()).lines().map_while(Result::ok);
    let Some(shown) = lines.by_ref().find_map(|l| parse(&l)) else { return Ok(()) };
    let (tx, rx) = channel();
    let ctx: Arc<OnceLock<egui::Context>> = Arc::default();
    let wake = ctx.clone();
    std::thread::spawn(move || {
        for s in lines.filter_map(|l| parse(&l)) {
            let _ = tx.send(s);
            if let Some(c) = wake.get() {
                c.request_repaint();
            }
        }
        // whoever waited is done or gone
        quit_now(0);
    });
    let title = shown.title.clone();
    // opened at the size it stays at: the compositor centres it by that, and a window that grows later grows off the screen
    let text = f32::from(PanelConf::load().text_scale) / 100.0;
    let unseen = unseen();
    let high = high_for(&unseen, &shown);
    let options = eframe::NativeOptions {
        // a name of its own: the dock blinks for yggdrasil-polkit's, which waits for an answer; this one needs none
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(vec2(WIDTH, high) * text)
            .with_resizable(false)
            .with_decorations(false)
            .with_title(&title)
            .with_app_id("yggdrasil-logout")
            .with_always_on_top(),
        ..Default::default()
    };
    yggdrasil_ui::drawing::run_once(
        &title,
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::system_dark(), theme::system_accent());
            // before the first frame: set in it, it holds from the second one on, and the window changes its size for a moment
            cc.egui_ctx.set_zoom_factor(text);
            let _ = ctx.set(cc.egui_ctx.clone());
            Ok(Box::new(Wait { rx, shown, new: f64::NEG_INFINITY, text, drawn: text, unseen, high, asked: f64::NEG_INFINITY }))
        }),
    )
}

impl Wait {
    /// The first frame. This box may stand where the one before it was pressed a moment ago.
    fn begins(&mut self, time: f64) {
        if self.new == f64::NEG_INFINITY {
            self.new = time;
        }
    }

    fn say(&mut self, s: Shown, time: f64) {
        // (how far it is changes all the time)
        let words = |s: &Shown| [&s.title, &s.text, &s.command, &s.warning].map(|t| t.replace(|c: char| c.is_ascii_digit(), ""));
        if words(&s) != words(&self.shown) {
            self.new = time;
        }
        self.shown = s;
    }

    fn counts(&self, answer: &str, time: f64) -> bool {
        answer == "cancel" || time - self.new >= READ
    }
}

impl eframe::App for Wait {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        let now = ctx.zoom_factor();
        let time = ctx.input(|i| i.time);
        let size = vec2(WIDTH, self.high);
        if now != self.text && now != self.drawn {
            // the text size was changed while the box is open
            self.text = now;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        } else if time - self.asked > SOON {
            // a small screen gives the window less than it asked for: then all of it is smaller, and no button is out of sight
            let fits = (ctx.viewport_rect().size() * now / size).min_elem().clamp(0.5, self.text);
            if (fits - now).abs() > 0.01 {
                self.drawn = fits;
                ctx.set_zoom_factor(fits);
            }
        }
        self.begins(time);
        if let Some(s) = self.rx.try_iter().last() {
            // the dock and Alt+Tab name the window by its title
            if s.title != self.shown.title {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(s.title.clone()));
            }
            self.say(s, time);
            let high = high_for(&self.unseen, &self.shown);
            if high != self.high {
                (self.high, self.asked) = (high, time);
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(WIDTH, high) * (self.text / now)));
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(SOON + 0.05));
            }
        }
        let (dark, accent) = (theme::system_dark(), theme::system_accent());
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);
        let answer = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(MARGIN))
            .show(ui, |ui| draw(ui, &self.shown, &pal).0)
            .inner;
        chrome::outline(&ctx, &pal);
        if let Some(a) = answer.filter(|a| self.counts(a, time)) {
            println!("{a}");
            quit_now(0);
        }
    }
}

/// The box: what was answered, and how much room its text leaves.
fn draw(ui: &mut egui::Ui, s: &Shown, pal: &theme::Palette) -> (Option<&'static str>, f32) {
    let (mut answer, mut spare) = (None, 0.0);
    if ground(ui) || ui.input(|i| i.key_pressed(Key::Escape)) {
        answer = Some("cancel");
    }
    // from the bottom up: the buttons, above them what the left one can do and the command; the rest of the room is the text's,
    // which can be scrolled when there is more of it
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        let row = vec2(ui.available_width(), 36.0);
        // (at the right, as in every question of ours)
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            let button = |text, w| egui::Button::new(text).corner_radius(CornerRadius::same(8)).min_size(vec2(w, 36.0));
            // (nothing is in the way any more: it is what happens anyway, and not in red)
            let does = match s.ready() {
                true => button(RichText::new(&s.button).size(14.5).color(pal.on_accent()), 120.0).fill(pal.accent),
                false => button(RichText::new(&s.button).size(14.5).color(pal.red), 140.0),
            };
            if ui.add(does).clicked() {
                answer = Some("anyway");
            }
            if ui.add(button(RichText::new("Cancel").size(14.5), 96.0)).clicked() {
                answer = Some("cancel");
            }
        });
        if !s.warning.is_empty() || !s.command.is_empty() {
            ui.add_space(8.0);
            // (below the text, not below the ring)
            let words =
                egui::Frame::new().inner_margin(Margin { left: (RING + BESIDE + ui.spacing().item_spacing.x) as i8, ..Margin::ZERO });
            words.show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&s.warning).size(13.0).color(pal.dim)).wrap());
                if !s.command.is_empty() {
                    ui.add_space(8.0);
                    // (it can be marked and copied, and copied by hand)
                    ui.add(egui::Label::new(RichText::new(&s.command).monospace().size(14.0)).wrap().selectable(true));
                    ui.label(RichText::new(yggdrasil_conf::hold::TO_FIX).size(13.0).color(pal.dim));
                }
            });
        }
        ui.add_space(8.0);
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            let high = ring(ui, s.part, pal);
            ui.add_space(BESIDE);
            // (of itself it says it is 64 points high at least, also where it is not)
            let text = egui::ScrollArea::vertical().auto_shrink(false).min_scrolled_height(0.0).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(&s.title).size(19.0).strong()).wrap());
                    ui.add(egui::Label::new(RichText::new(&s.text).size(14.0)).wrap());
                });
            });
            spare = text.inner_rect.height() - text.content_size.y.max(high);
        });
    });
    (answer, spare)
}

/// How far it is: a ring that fills up with the percentage in it, or three dots while that is not known. Its height.
fn ring(ui: &mut egui::Ui, part: Option<f32>, pal: &theme::Palette) -> f32 {
    let (r, _) = ui.allocate_exact_size(vec2(RING, RING), Sense::hover());
    let (p, c, rad) = (ui.painter(), r.center(), 24.0);
    p.circle_stroke(c, rad, Stroke::new(5.0, pal.border));
    let Some(part) = part else {
        for x in [-9.0, 0.0, 9.0] {
            p.circle_filled(c + vec2(x, 0.0), 2.6, pal.accent);
        }
        return r.height();
    };
    let steps = (64.0 * part).ceil() as usize;
    let at = |k: usize| {
        let a = std::f32::consts::TAU * part * k as f32 / steps as f32;
        pos2(c.x + rad * a.sin(), c.y - rad * a.cos())
    };
    if steps > 0 {
        p.add(egui::Shape::line((0..=steps).map(at).collect(), Stroke::new(5.0, pal.accent)));
    }
    p.text(c, Align2::CENTER_CENTER, format!("{:.0}%", (part * 100.0).floor()), FontId::proportional(13.0), pal.text);
    r.height()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_what_the_box_shows() {
        let s = parse("Updates in progress\t61 of 290 complete.\t\tCareful.\tRestart anyway\t210").unwrap();
        assert_eq!((s.title.as_str(), s.button.as_str(), s.part), ("Updates in progress", "Restart anyway", Some(0.21)));
        assert_eq!((s.command.as_str(), s.warning.as_str()), ("", "Careful."));
        let left = parse("a\tb\trun0 repair\td\te\t").unwrap();
        assert_eq!((left.command.as_str(), left.part), ("run0 repair", None), "not known");
        assert_eq!(parse("a\tb\tc\td\te\t9000").unwrap().part, Some(1.0));
        assert!(parse("").is_none() && parse("a\tb\tc\td\t1").is_none() && parse("a\tb\tc\td\te\t1\t2").is_none());
    }

    /// The click that comes as the box goes on to other words was meant for the old ones.
    #[test]
    fn the_button_counts_once_new_words_can_have_been_read() {
        let line = |text: &str| parse(text).unwrap();
        let shown = line("A program is still busy\tMinos\t\tCan stop it.\tRestart anyway\t");
        let mut w = Wait {
            rx: channel().1,
            shown,
            new: f64::NEG_INFINITY,
            text: 1.0,
            drawn: 1.0,
            unseen: egui::Context::default(),
            high: HIGHEST,
            asked: 0.0,
        };
        w.begins(20.0);
        assert!(!w.counts("anyway", 20.0) && !w.counts("anyway", 20.6) && w.counts("cancel", 20.0), "a box that has just come");
        w.begins(20.7);
        assert!(w.counts("anyway", 20.8), "only the first frame begins it");
        w.say(line("Updates in progress\t1 of 9\t\tCareful.\tRestart anyway\t111"), 60.0);
        assert!(!w.counts("anyway", 60.0) && !w.counts("anyway", 60.5) && w.counts("cancel", 60.0));
        w.say(line("Updates in progress\t2 of 9\t\tCareful.\tRestart anyway\t222"), 61.0);
        assert!(w.counts("anyway", 61.0), "only how far it is");
        // another program, and another note, with the same title and warning
        for (one, other) in [
            (
                "Waiting for Minos\tCopying 3 files.\t\tCareful.\tLog out anyway\t",
                "Waiting for Minos\tMoving 3 files.\t\tCareful.\tLog out anyway\t",
            ),
            (
                "May not start\tThe kernel linux.\trepair\tCareful.\tLog out anyway\t",
                "May not start\tCut short in the middle of glibc.\trepair\tCareful.\tLog out anyway\t",
            ),
        ] {
            w.say(line(one), 70.0);
            w.say(line(other), 80.0);
            assert!(!w.counts("anyway", 80.0) && w.counts("anyway", 81.0), "{other}");
        }
    }

    /// As high as its words, up to a height from which on they are scrolled.
    #[test]
    fn the_box_is_as_high_as_its_words() {
        let ctx = unseen();
        let line = |text: &str, command: &str| {
            high_for(&ctx, &parse(&format!("Updates in progress\t{text}\t{command}\tCareful.\tRestart anyway\t210")).unwrap())
        };
        let short = line("61 of 290 complete.", "");
        assert!((150.0..200.0).contains(&short), "{short}");
        let lines = line(&"Also waiting for another app. ".repeat(4), "");
        assert!(short + 10.0 < lines && lines < HIGHEST, "{lines}");
        assert!(line("61 of 290 complete.", "run0 repair") > short + 30.0);
        assert_eq!(line(&"word ".repeat(400), ""), HIGHEST);
        // drawn that high it wants no other height, and the ring beside a single line keeps clear of the warning
        let s = parse("Updates in progress\tShort.\t\tCareful.\tRestart anyway\t").unwrap();
        let high = high_for(&ctx, &s);
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(WIDTH, high)));
        let mut wants = 0.0;
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| {
                egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(MARGIN)).show(ui, |ui| {
                    wants = needed(high, draw(ui, &s, &theme::palette_with(true, None, false)).1);
                });
            });
            out.textures_delta.clear();
        }
        assert!((wants - high).abs() <= 1.0, "{wants} instead of {high}");
    }

    /// One frame of the box: the texts in it with where they are, and the answer.
    fn frame(ctx: &egui::Context, s: &Shown, events: Vec<egui::Event>) -> (Vec<(String, egui::Rect)>, Option<&'static str>) {
        let pal = theme::palette_with(true, None, false);
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(WIDTH, HIGHEST)));
        let mut answer = None;
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
            egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(MARGIN)).show(ui, |ui| answer = draw(ui, s, &pal).0);
        });
        out.textures_delta.clear();
        let text = |c: egui::epaint::ClippedShape| match c.shape {
            egui::Shape::Text(t) => Some((t.galley.job.text.clone(), t.visual_bounding_rect().intersect(c.clip_rect))),
            _ => None,
        };
        (out.shapes.into_iter().filter_map(text).collect(), answer)
    }

    /// However long the words are: the command, what the button can do and both buttons are whole and in sight, and the text
    /// keeps some lines of its own.
    #[test]
    fn long_words_leave_the_command_and_the_buttons_in_sight() {
        let short = "To fix this, run this command in a terminal:";
        for (text, command) in
            [("Repair it first. ", "run0 labyrinth-package-hold repair"), (&"A word more. ".repeat(80), &"repair it ".repeat(20))]
        {
            let s = Shown {
                title: "This computer may not start again ".repeat(2).trim().into(),
                text: text.trim().into(),
                command: command.trim().into(),
                warning: "If you shut down now, your computer might not start again. Only an administrator can shut down now.".into(),
                button: "Shut down anyway".into(),
                part: None,
            };
            let ctx = egui::Context::default();
            frame(&ctx, &s, vec![]);
            let (texts, _) = frame(&ctx, &s, vec![]);
            let at = |t: &str| texts.iter().find(|(text, _)| text == t).unwrap_or_else(|| panic!("{t}: {texts:?}")).1;
            let order = [&s.title, &s.text, short, &s.command, &s.warning, &s.button].map(at);
            for (above, below) in order.iter().zip(&order[1..]) {
                assert!(above.bottom() <= below.top() + 1.0, "{texts:?}");
            }
            assert!(order.iter().all(|r| r.left() >= 0.0 && r.right() <= WIDTH && r.bottom() <= HIGHEST), "{texts:?}");
            assert!(order[1].height() >= 14.0, "the text: {texts:?}");
            // each answers where it is
            for (button, answer) in [(s.button.as_str(), "anyway"), ("Cancel", "cancel")] {
                let pos = at(button).center();
                let click = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                assert_eq!(frame(&ctx, &s, vec![egui::Event::PointerMoved(pos), click(true)]).1, None);
                assert_eq!(frame(&ctx, &s, vec![click(false)]).1, Some(answer));
            }
        }
    }
}
