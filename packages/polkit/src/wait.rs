//! The box of a log-out, restart or shutdown that waits because something holds it, above all an update of programs: what is going
//! on, how far it is, and what happens next. yggdrasil-logout decides everything and starts one box while it waits. It writes a
//! line on stdin for each thing to show, five fields with tabs between them (none of them holds a tab or a line break):
//!
//!   TITLE  TEXT  WARNING  BUTTON  PART      PART: the part that is done in thousandths, empty when it is not known
//!
//! The box draws for each line, so one comes only when there is something new. The end of stdin closes it.
//!
//! The answer is one word on stdout and the end of the box: `anyway` for the button, which does what the warning says, or
//! `cancel`. Enter alone does nothing: a line somebody was just typing must not restart the computer.

use std::io::BufRead;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, OnceLock};

use eframe::egui::{self, pos2, vec2, Align, Align2, CornerRadius, FontId, Key, Layout, Margin, RichText, Sense, Stroke};
use yggdrasil_ui::{chrome, theme};

use crate::{quit_now, ui::strip};

#[derive(Clone, Debug, PartialEq)]
struct Shown {
    title: String,
    text: String,
    warning: String,
    button: String,
    /// 0 to 1.
    part: Option<f32>,
}

fn parse(line: &str) -> Option<Shown> {
    let f: Vec<&str> = line.split('\t').collect();
    let [title, text, warning, button, part] = f[..] else { return None };
    let part = part.parse::<u16>().ok().map(|p| f32::from(p.min(1000)) / 1000.0);
    Some(Shown { title: title.into(), text: text.into(), warning: warning.into(), button: button.into(), part })
}

/// The box's size, in points: more pixels where Settings > Accessibility makes the text larger.
const SIZE: egui::Vec2 = vec2(480.0, 270.0);

struct Wait {
    rx: Receiver<Shown>,
    shown: Shown,
    zoom: f32,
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
    let options = eframe::NativeOptions {
        // a name of its own: the dock blinks for yggdrasil-polkit's, which waits for an answer; this one needs none
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(SIZE)
            .with_resizable(false)
            .with_decorations(false)
            .with_title(&title)
            .with_app_id("yggdrasil-logout")
            .with_always_on_top(),
        ..Default::default()
    };
    eframe::run_native(
        &title,
        options,
        Box::new(move |cc| {
            yggdrasil_ui::fonts::install(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::system_dark(), theme::system_accent());
            let _ = ctx.set(cc.egui_ctx.clone());
            Ok(Box::new(Wait { rx, shown, zoom: 1.0 }))
        }),
    )
}

impl eframe::App for Wait {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        if ctx.zoom_factor() != self.zoom {
            self.zoom = ctx.zoom_factor();
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(SIZE));
        }
        if let Some(s) = self.rx.try_iter().last() {
            // the dock and Alt+Tab name the window by its title
            if s.title != self.shown.title {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(s.title.clone()));
            }
            self.shown = s;
        }
        let (dark, accent) = (theme::system_dark(), theme::system_accent());
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);
        let answer = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin { left: 26, right: 26, top: 6, bottom: 20 }))
            .show(ui, |ui| draw(ui, &self.shown, &pal))
            .inner;
        chrome::outline(&ctx, &pal);
        if let Some(a) = answer {
            println!("{a}");
            quit_now(0);
        }
    }
}

fn draw(ui: &mut egui::Ui, s: &Shown, pal: &theme::Palette) -> Option<&'static str> {
    let mut answer = None;
    if strip(ui) || ui.input(|i| i.key_pressed(Key::Escape)) {
        answer = Some("cancel");
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ring(ui, s.part, pal);
        ui.add_space(10.0);
        ui.vertical(|ui| {
            ui.add(egui::Label::new(RichText::new(&s.title).size(19.0).strong()).wrap());
            ui.add(egui::Label::new(RichText::new(&s.text).size(14.0)).wrap());
        });
    });
    // from the bottom up: the buttons, and above them what the left one can do
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        let row = vec2(ui.available_width(), 36.0);
        ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
            let button = |text, w| egui::Button::new(text).corner_radius(CornerRadius::same(8)).min_size(vec2(w, 36.0));
            if ui.add(button(RichText::new(&s.button).size(14.5).color(pal.red), 140.0)).clicked() {
                answer = Some("anyway");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(button(RichText::new("Cancel").size(14.5), 96.0)).clicked() {
                    answer = Some("cancel");
                }
            });
        });
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new(&s.warning).size(13.0).color(pal.dim)).wrap());
    });
    answer
}

/// How far it is: a ring that fills up with the percentage in it, or three dots while that is not known.
fn ring(ui: &mut egui::Ui, part: Option<f32>, pal: &theme::Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
    let (p, c, rad) = (ui.painter(), r.center(), 24.0);
    p.circle_stroke(c, rad, Stroke::new(5.0, pal.border));
    let Some(part) = part else {
        for x in [-9.0, 0.0, 9.0] {
            p.circle_filled(c + vec2(x, 0.0), 2.6, pal.accent);
        }
        return;
    };
    let steps = (64.0 * part).ceil() as usize;
    let at = |k: usize| {
        let a = std::f32::consts::TAU * part * k as f32 / steps as f32;
        pos2(c.x + rad * a.sin(), c.y - rad * a.cos())
    };
    if steps > 0 {
        p.add(egui::Shape::line((0..=steps).map(at).collect(), Stroke::new(5.0, pal.accent)));
    }
    p.text(c, Align2::CENTER_CENTER, format!("{:.0} %", (part * 100.0).floor()), FontId::proportional(13.0), pal.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_what_the_box_shows() {
        let s = parse("Programs are being updated\t61 of 290 are done.\tCareful.\tRestart anyway\t210").unwrap();
        assert_eq!((s.title.as_str(), s.button.as_str(), s.part), ("Programs are being updated", "Restart anyway", Some(0.21)));
        assert_eq!(parse("a\tb\tc\td\t").unwrap().part, None, "not known");
        assert_eq!(parse("a\tb\tc\td\t9000").unwrap().part, Some(1.0));
        assert!(parse("").is_none() && parse("a\tb\tc\td").is_none() && parse("a\tb\tc\td\t1\t2").is_none());
    }
}
