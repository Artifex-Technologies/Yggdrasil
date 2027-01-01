//! Log out, restart and shut down in Yggdrasil's own session ask first, with a countdown, as on Windows: a card in
//! the middle of the screen. When the time runs out (30 seconds) it goes ahead by itself, so walking away still ends the session;
//! Cancel or Escape stops it, "now" or Enter does it at once. Going ahead is yggdrasil-logout's job: it asks every window to
//! close first, so programs can save, and locks the screen instead if one does not close.

use std::time::{Duration, Instant};

use resvg::tiny_skia::Pixmap;

use crate::paint::{self, Fonts};
use crate::shell::{Action, Hit, PowerAct};
use crate::tones;

pub const WIDTH: u32 = 460;
pub const HEIGHT: u32 = 188;
pub const SECONDS: u64 = 30;

#[derive(Clone, Copy, Debug)]
pub struct Confirm {
    pub act: PowerAct,
    pub until: Instant,
}

impl Confirm {
    pub fn new(act: PowerAct) -> Confirm {
        Confirm { act, until: Instant::now() + Duration::from_secs(SECONDS) }
    }

    pub fn left(&self, now: Instant) -> u64 {
        self.until.saturating_duration_since(now).as_secs_f32().ceil() as u64
    }

    pub fn expired(&self) -> bool {
        Instant::now() >= self.until
    }

    /// What yggdrasil-logout is asked to do.
    pub fn verb(&self) -> &'static str {
        match self.act {
            PowerAct::Restart => "reboot",
            PowerAct::Shutdown => "poweroff",
            _ => "logout",
        }
    }
}

/// The question, the sentence under it, and the button that goes ahead now.
pub fn words(act: PowerAct, left: u64) -> (&'static str, String, &'static str) {
    let s = if left == 1 { "" } else { "s" };
    match act {
        PowerAct::Restart => ("Restart?", format!("Restarting in {left} second{s}."), "Restart now"),
        PowerAct::Shutdown => ("Shut down?", format!("Shutting down in {left} second{s}."), "Shut down now"),
        _ => ("Log out?", format!("Logging out in {left} second{s}."), "Log out now"),
    }
}

/// What a screen reader says of the countdown: the question, what the keys do, and the time left. That is said anew only every ten
/// seconds, or it would be news every second and nothing else be heard.
pub fn reader_words(act: PowerAct, left: u64) -> (&'static str, &'static str, String, &'static str) {
    let (title, _, at_once) = words(act, left);
    let (what, enter) = match act {
        PowerAct::Restart => ("Your computer will restart", "restart"),
        PowerAct::Shutdown => ("Your computer will shut down", "shut down"),
        _ => ("You'll be logged out", "log out"),
    };
    let tens = left.clamp(1, SECONDS).div_ceil(10) * 10;
    let within = if tens == SECONDS { "in" } else { "in less than" };
    let keys = "Your apps will be asked to close first so you can save your work.";
    (title, keys, format!("{what} {within} {tens} seconds. Press Escape to cancel, or Enter to {enter} now."), at_once)
}

/// Draws the card into `pix` (physical pixels, `s` the scale); returns the buttons (physical pixels).
pub fn paint(pix: &mut Pixmap, s: f32, c: &Confirm, now: Instant, hover: Option<usize>, fonts: &Fonts) -> Vec<Hit> {
    pix.fill(paint::color((0, 0, 0, 0)));
    let (w, h) = (pix.width() as f32 / s, pix.height() as f32 / s);
    paint::fill_rounded(pix, 0.0, 0.0, w * s, h * s, 18.0 * s, paint::hc_or(tones::at(tones::night().raised, 248), tones::BLACK));
    paint::stroke_rounded(pix, 0.5 * s, 0.5 * s, (w - 1.0) * s, (h - 1.0) * s, 18.0 * s, s, paint::hc_or(tones::white(30), paint::HC_LINE));
    let (title, line, at_once) = words(c.act, c.left(now));
    paint::draw_text(pix, &fonts.bold, 19.0 * s, 26.0 * s, 40.0 * s, tones::of(true).text, title);
    paint::draw_text(pix, &fonts.regular, 13.5 * s, 26.0 * s, 72.0 * s, tones::night().body, &line);
    paint::draw_text(
        pix,
        &fonts.regular,
        12.0 * s,
        26.0 * s,
        96.0 * s,
        paint::hc_or(tones::night().dim, paint::HC_DIM),
        "Your apps will be asked to close first so you can save your work.",
    );
    // the time left, as a thin bar
    let frac = (c.until.saturating_duration_since(now).as_secs_f32() / SECONDS as f32).clamp(0.0, 1.0);
    paint::fill_rounded(pix, 26.0 * s, 114.0 * s, (w - 52.0) * s, 4.0 * s, 2.0 * s, tones::white(26));
    if frac > 0.0 {
        paint::fill_rounded(pix, 26.0 * s, 114.0 * s, ((w - 52.0) * frac).max(4.0) * s, 4.0 * s, 2.0 * s, paint::night_accent(255));
    }
    let (bh, by) = (36.0, h - 36.0 - 22.0);
    let now_w = paint::text_width(&fonts.bold, 13.0 * s, at_once) / s + 36.0;
    let cancel_w = paint::text_width(&fonts.regular, 13.0 * s, "Cancel") / s + 36.0;
    let now_r = (w - 26.0 - now_w, by, now_w, bh);
    let cancel_r = (now_r.0 - 10.0 - cancel_w, by, cancel_w, bh);
    let phys = |r: (f32, f32, f32, f32)| (r.0 * s, r.1 * s, r.2 * s, r.3 * s);
    let hits = vec![Hit { rect: phys(cancel_r), action: Action::ConfirmCancel }, Hit { rect: phys(now_r), action: Action::ConfirmNow }];
    paint::fill_rounded(
        pix,
        cancel_r.0 * s,
        by * s,
        cancel_w * s,
        bh * s,
        10.0 * s,
        match (hover == Some(0), paint::high_contrast()) {
            (true, false) => tones::white(40),
            (false, false) => tones::white(18),
            (true, true) => paint::HC_HOVER,
            (false, true) => paint::HC_TILE,
        },
    );
    if paint::high_contrast() {
        paint::stroke_rounded(
            pix,
            (cancel_r.0 + 0.5) * s,
            (by + 0.5) * s,
            (cancel_w - 1.0) * s,
            (bh - 1.0) * s,
            10.0 * s,
            s,
            paint::HC_LINE,
        );
    }
    paint::draw_text(pix, &fonts.regular, 13.0 * s, (cancel_r.0 + 18.0) * s, (by + bh / 2.0) * s, tones::night().soft, "Cancel");
    paint::fill_rounded(pix, now_r.0 * s, by * s, now_w * s, bh * s, 10.0 * s, paint::night_button(hover == Some(1)));
    paint::draw_text(pix, &fonts.bold, 13.0 * s, (now_r.0 + 18.0) * s, (by + bh / 2.0) * s, paint::on_night_accent(), at_once);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_and_when() {
        assert_eq!(words(PowerAct::Logout, 30).1, "Logging out in 30 seconds.");
        assert_eq!(words(PowerAct::Shutdown, 1).1, "Shutting down in 1 second.");
        assert_eq!(words(PowerAct::Restart, 5).2, "Restart now");
        assert_eq!(Confirm::new(PowerAct::Shutdown).verb(), "poweroff");
        assert_eq!(Confirm::new(PowerAct::Logout).verb(), "logout");
        let c = Confirm::new(PowerAct::Logout);
        assert!(!c.expired() && (29..=30).contains(&c.left(Instant::now())));
    }

    #[test]
    fn a_reader_hears_the_time_left_every_ten_seconds() {
        let says = |act, left| reader_words(act, left).2;
        assert_eq!(
            says(PowerAct::Restart, 30),
            "Your computer will restart in 30 seconds. Press Escape to cancel, or Enter to restart now."
        );
        assert_eq!(says(PowerAct::Restart, 30), says(PowerAct::Restart, 21));
        assert!(says(PowerAct::Shutdown, 20).starts_with("Your computer will shut down in less than 20 seconds."));
        assert!(says(PowerAct::Logout, 10).starts_with("You'll be logged out in less than 10 seconds."));
        assert_eq!(says(PowerAct::Logout, 10), says(PowerAct::Logout, 0));
    }

    /// Writes the card to a picture, to look at it: YGG_CONFIRM_PNG=/path/card.png cargo test confirm -- --ignored
    #[test]
    #[ignore]
    fn picture() {
        let Some(out) = std::env::var_os("YGG_CONFIRM_PNG") else { return };
        let fonts = Fonts::load().expect("fonts");
        let s = 2.0;
        let mut pix = Pixmap::new((WIDTH as f32 * s) as u32, (HEIGHT as f32 * s) as u32).unwrap();
        let c = Confirm { act: PowerAct::Logout, until: Instant::now() + Duration::from_secs(21) };
        paint(&mut pix, s, &c, Instant::now(), Some(0), &fonts);
        pix.save_png(out).unwrap();
    }
}
