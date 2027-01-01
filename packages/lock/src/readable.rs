//! The words of the lock and the login screen over a bright picture: where a picture is too bright for them, and only there, a soft
//! shade lies behind them, as dark as they need. A dark picture stays as it is.

use crate::draw::{self, Rgba};
use ab_glyph::FontVec;
use tiny_skia::Pixmap;
use yggdrasil_conf::contrast;

/// What small text needs (WCAG AA), and what a clock in large figures does.
pub const SMALL: f32 = contrast::STATUS;
pub const LARGE: f32 = contrast::LINES;

/// A line of text, its middle at `cy`.
#[derive(Clone)]
pub struct Words<'a> {
    pub font: &'a FontVec,
    pub size: f32,
    pub x: f32,
    pub cy: f32,
    pub ink: Rgba,
    pub text: &'a str,
    /// The contrast it needs.
    pub least: f32,
}

type Area = (f32, f32, f32, f32);

impl Words<'_> {
    pub fn area(&self) -> Area {
        (self.x, self.cy - self.size / 2.0, draw::text_width(self.font, self.size, self.text), self.size)
    }

    /// As wide as the line, and as high as its letters are.
    pub fn letters(&self) -> Area {
        let (above, below) = draw::letters(self.font, self.size, self.text);
        let (top, bottom) = ((self.cy - above).floor(), (self.cy + below).ceil());
        (self.x, top, draw::text_width(self.font, self.size, self.text), bottom - top)
    }

    pub fn draw(&self, pix: &mut Pixmap) {
        draw::draw_text(pix, self.font, self.size, self.x, self.cy, self.ink, self.text);
    }
}

/// Draws lines that stand together, with one shade behind them where they need it.
pub fn say(pix: &mut Pixmap, words: &[Words]) {
    shade_behind(pix, &words.iter().collect::<Vec<_>>());
    words.iter().for_each(|w| w.draw(pix));
}

/// The shade alone.
pub fn shade_behind(pix: &mut Pixmap, words: &[&Words]) {
    let dark = words.iter().map(|w| shade_for(pix, w.area(), w.ink, 0, w.least)).max().unwrap_or(0);
    let areas = words.iter().map(|w| w.area());
    let Some(all) = areas.reduce(|a, b| {
        let (x, y) = (a.0.min(b.0), a.1.min(b.1));
        (x, y, (a.0 + a.2).max(b.0 + b.2) - x, (a.1 + a.3).max(b.1 + b.3) - y)
    }) else {
        return;
    };
    let size = words.iter().map(|w| w.size).fold(0.0, f32::max);
    let soft = (size * 1.6).min(pix.height() as f32 * 0.16).max(24.0);
    shade(pix, all, dark, soft);
}

/// How dark a shade has to be (black at 0 to 255) for `ink` to read at `least` on the part `r` of the picture, with white at
/// `veil` over the shade, as a field has.
pub fn shade_for(pix: &Pixmap, r: Area, ink: Rgba, veil: u8, least: f32) -> u8 {
    let Some(bright) = brightest(pix, r) else { return 0 };
    let mix = |under: u8, c: u8, a: u8| ((u32::from(c) * u32::from(a) + u32::from(under) * (255 - u32::from(a)) + 127) / 255) as u8;
    // (a little more than it needs: not every point under the letters was asked)
    let reads = |dark: u8| {
        let under = bright.map(|v| mix(mix(v, 0, dark), 255, veil));
        contrast::ratio([mix(under[0], ink.0, ink.3), mix(under[1], ink.1, ink.3), mix(under[2], ink.2, ink.3)], under) >= least * 1.03
    };
    (0..=255).step_by(3).find(|&dark| reads(dark)).unwrap_or(255)
}

/// `c`, or a lighter one of its kind that reads as large figures on the part `r` of the picture.
pub fn lighter(pix: &Pixmap, r: Area, c: Rgba) -> Rgba {
    let Some(bright) = brightest(pix, r) else { return c };
    let [r, g, b] = contrast::toward([c.0, c.1, c.2], &[bright], LARGE * 1.03);
    (r, g, b, c.3)
}

/// The brightest colour in a part of the picture, but for a few points of it (a star, a lit window). Some of the points are asked.
fn brightest(pix: &Pixmap, (x, y, w, h): Area) -> Option<[u8; 3]> {
    const ASKED: usize = 64;
    let at = |from: f32, len: f32, i: usize, end: u32| {
        let v = from + len * (i as f32 + 0.5) / ASKED as f32;
        (v >= 0.0 && v < end as f32).then_some(v as u32)
    };
    let mut all: Vec<(f32, [u8; 3])> = (0..ASKED * ASKED)
        .filter_map(|i| pix.pixel(at(x, w, i % ASKED, pix.width())?, at(y, h, i / ASKED, pix.height())?))
        .map(|p| [p.red(), p.green(), p.blue()])
        .map(|c| (contrast::luminance(c), c))
        .collect();
    let n = all.len().checked_sub(1 + all.len() / 200)?;
    Some(all.select_nth_unstable_by(n, |a, b| a.0.total_cmp(&b.0)).1 .1)
}

/// Black at `dark` over a part of the picture, going out softly over `soft` points around it.
fn shade(pix: &mut Pixmap, (x, y, w, h): Area, dark: u8, soft: f32) {
    if dark == 0 {
        return;
    }
    let (pw, ph) = (pix.width() as usize, pix.height() as usize);
    let part =
        |from: f32, len: f32, end: usize| ((from - soft).max(0.0) as usize).min(end)..((from + len + soft).max(0.0) as usize).min(end);
    // how far a point is outside, of the soft edge's width, squared; and what is left of the light there
    let out = |v: usize, from: f32, len: f32| ((from - v as f32).max(v as f32 - from - len).max(0.0) / soft).powi(2);
    let left: Vec<u32> = (0..=255u8)
        .map(|i| {
            let t = 1.0 - (f32::from(i) / 255.0).sqrt();
            256 - (f32::from(dark) / 255.0 * t * t * (3.0 - 2.0 * t) * 256.0) as u32
        })
        .collect();
    let across: Vec<f32> = part(x, w, pw).map(|i| out(i, x, w)).collect();
    let first = part(x, w, pw).start;
    let data = pix.data_mut();
    for row in part(y, h, ph) {
        let down = out(row, y, h);
        for (p, a) in data[(row * pw + first) * 4..].as_chunks_mut::<4>().0.iter_mut().zip(&across) {
            let left = left[((a + down) * 255.0) as u8 as usize];
            for v in &mut p[..3] {
                *v = ((u32::from(*v) * left + 128) >> 8) as u8;
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::design::{self, Look, Scene};
    use crate::draw::Fonts;
    use crate::osk;
    use std::cell::RefCell;
    use tiny_skia::Color;

    type Said = (String, f32, Rgba, Vec<[u8; 3]>);

    thread_local! {
        /// Every text that was drawn: its size, its colour, and what was under its letters.
        pub static UNDER: RefCell<Vec<Said>> = const { RefCell::new(Vec::new()) };
        /// While there is a list, a text is not painted but put into it: its size, and where its letters are. So are the picture of
        /// the account and the logo, without a size.
        pub static PLACES: RefCell<Option<Vec<(String, f32, Area)>>> = const { RefCell::new(None) };
    }

    pub fn placed(what: &str, size: f32, area: Area) {
        PLACES.with_borrow_mut(|all| all.iter_mut().for_each(|all| all.push((what.into(), size, area))));
    }

    /// How well a text reads: its least contrast to what is under its letters, a fiftieth of it left out.
    pub fn reads((_, _, c, under): &Said) -> f32 {
        let mut all: Vec<f32> = under
            .iter()
            .map(|&u| {
                let over = |i: usize, v: u8| ((u32::from(v) * u32::from(c.3) + u32::from(u[i]) * (255 - u32::from(c.3))) / 255) as u8;
                contrast::ratio([over(0, c.0), over(1, c.1), over(2, c.2)], u)
            })
            .collect();
        all.sort_by(f32::total_cmp);
        all.get(all.len() / 50).copied().unwrap_or(f32::INFINITY)
    }

    /// Every text of every design over this picture: which design, the text and how well it reads.
    pub fn on(fonts: &Fonts, wall: &Pixmap, look: Look) -> Vec<(&'static str, String, f32)> {
        let blurred = design::blur(wall).unwrap();
        let mut all = Vec::new();
        for (name, d) in design::ALL {
            let scene = Scene {
                fonts,
                user: "example",
                dots: 0,
                waiting: false,
                message: "Wrong password",
                hint: false,
                time: "12:46".into(),
                date: "Saturday, 24 October 2026".into(),
                greeting: "Good afternoon,".into(),
                wall: Some(wall),
                blurred: Some(&blurred),
                avatar: None,
                initials: None,
                accent: (124, 84, 214, 255),
                power: &[],
                drops: (0.0, 0.0),
                field_focus: true,
                look,
                characters: None,
                falling: false,
                evening: false,
            };
            UNDER.take();
            design::paint_all(d, &mut Pixmap::new(wall.width(), wall.height()).unwrap(), &scene, &osk::Keyboard::default());
            all.extend(UNDER.take().iter().map(|said| (name, said.0.clone(), reads(said))));
        }
        all
    }

    /// Small text at 4.5 : 1 and the clock at 3 : 1, in every design.
    pub fn everything_reads(fonts: &Fonts, wall: &Pixmap, what: &str) {
        reads_in(fonts, wall, what, &[Look::default(), Look { text: 1.5, ..Look::default() }]);
    }

    fn reads_in(fonts: &Fonts, wall: &Pixmap, what: &str, looks: &[Look]) {
        for &look in looks {
            let all = on(fonts, wall, look);
            for word in ["12", "46", "12:46", "Saturday, 24 October 2026", "example", "Password", "Wrong password"] {
                assert!(all.iter().any(|(_, text, _)| text == word), "{word} is drawn");
            }
            for (design, text, ratio) in all {
                let least = if ["12", "46", "12:46"].contains(&&*text) { LARGE } else { SMALL };
                assert!(ratio >= least, "{design}, {text} over {what}: {ratio:.2}:1");
            }
        }
    }

    fn plain(c: Color) -> Pixmap {
        let mut wall = Pixmap::new(1280, 720).unwrap();
        wall.fill(c);
        wall
    }

    #[test]
    fn every_design_reads_over_a_bright_picture() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        everything_reads(&fonts, &plain(Color::WHITE), "white");
        let schemes = yggdrasil_conf::scheme::SCHEMES[1..].iter().map(|s| Look { tones: design::Tones::of(s), ..Look::default() });
        reads_in(&fonts, &plain(Color::WHITE), "white, in a colour scheme", &schemes.collect::<Vec<_>>());
        everything_reads(&fonts, &plain(Color::from_rgba8(150, 190, 230, 255)), "a blue sky");
        // white and black in turn, as a tree before a bright sky has them
        let mut mixed = plain(Color::BLACK);
        for (i, p) in mixed.pixels_mut().iter_mut().enumerate() {
            if (i % 1280 / 9 + i / 1280 / 9) % 2 == 0 {
                *p = tiny_skia::PremultipliedColorU8::from_rgba(255, 255, 255, 255).unwrap();
            }
        }
        everything_reads(&fonts, &mixed, "white and black");
        // (upright, with large text, Split's clock stands on its pane, over the sky)
        let mut sky = Pixmap::new(768, 1024).unwrap();
        sky.fill(Color::BLACK);
        sky.pixels_mut()[..768 * 340].fill(tiny_skia::PremultipliedColorU8::from_rgba(255, 255, 255, 255).unwrap());
        everything_reads(&fonts, &sky, "a white sky over dark land");
    }

    #[test]
    fn a_dark_picture_gets_no_shade() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let dark = plain(Color::from_rgba8(24, 28, 52, 255));
        let mut pix = dark.clone();
        let words = Words { font: &fonts.regular, size: 20.0, x: 200.0, cy: 300.0, ink: (190, 184, 208, 255), text: "words", least: SMALL };
        shade_behind(&mut pix, &[&words]);
        assert!(pix == dark);
        let accent = (180, 150, 250, 255);
        assert_eq!(lighter(&pix, words.area(), accent), accent);
        // a bright one does, where the words are and softly around them
        let bright = plain(Color::from_rgba8(230, 230, 230, 255));
        pix = bright.clone();
        shade_behind(&mut pix, &[&words]);
        let at = |x, y| pix.pixel(x, y).unwrap().red();
        assert!(at(210, 300) < 90 && at(210, 300) < at(210, 324) && at(210, 324) < 230 && at(210, 400) == 230, "{:?}", at(210, 324));
        // words beyond the edge of the screen
        shade_behind(&mut pix, &[&Words { x: 5000.0, ..words }]);
    }
}
