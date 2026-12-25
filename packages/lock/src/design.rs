//! The lock screen's looks. Several designs share one scene (who, what was typed, the time, the wallpaper) and draw it their own way; the chosen
//! one is in ~/.config/yggdrasil/lock.conf (`design = split`) and Settings > Appearance > Lock screen changes it. `yggdrasil-lock --preview
//! DESIGN --out FILE` draws one into a picture without locking anything (that is what Settings shows).
//!
//! "Split" follows the design of the same name in Omarchy's Lock Screen Explorer (https://github.com/SirJul1337/omarchy-lock-explorer, MIT,
//! (c) 2026 SirJul1337): wallpaper on the left with the clock under it, a frosted sign-in panel on the right. Redrawn here for Yggdrasil.

use std::path::PathBuf;

use tiny_skia::{Color, FilterQuality, GradientStop, LinearGradient, Paint, Pixmap, PixmapPaint, Point, Rect, SpreadMode, Transform};

use crate::draw::{self, fill_circle, fill_rounded, Fonts, Rgba};
use crate::osk;
use crate::readable::{self, Words, LARGE, SMALL};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Design {
    Classic,
    Split,
    Zen,
    Poster,
}

pub const ALL: [(Design, &str, &str, &str); 4] = [
    (Design::Split, "split", "Split", "Wallpaper on the left, a frosted sign-in panel on the right"),
    (Design::Classic, "classic", "Classic", "Clock and password field, centred on a dark background"),
    (Design::Zen, "zen", "Zen", "The wallpaper, a small clock and a quiet password field"),
    (Design::Poster, "poster", "Poster", "A huge stacked clock, the field tucked in the corner"),
];

impl Design {
    pub fn parse(s: &str) -> Option<Design> {
        ALL.iter().find(|d| d.1 == s.trim().to_lowercase()).map(|d| d.0)
    }
}

/// The chosen design (Split unless lock.conf says otherwise).
pub fn chosen() -> Design {
    let text = yggdrasil_conf::dirs::text(&yggdrasil_conf::dirs::config().join("lock.conf")).unwrap_or_default();
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == "design")
        .and_then(|(_, v)| Design::parse(v))
        .unwrap_or(Design::Split)
}

/// Everything a design needs to draw one frame.
pub struct Scene<'a> {
    pub fonts: &'a Fonts,
    pub user: &'a str,
    pub dots: usize,
    pub waiting: bool,
    pub message: &'a str,
    /// The message is a hint (which session, which keys), not a problem: drawn quietly, not in red.
    pub hint: bool,
    pub time: String,
    pub date: String,
    pub greeting: String,
    /// The wallpaper scaled to cover the screen, and a blurred copy of it.
    pub wall: Option<&'a Pixmap>,
    pub blurred: Option<&'a Pixmap>,
    pub avatar: Option<&'a Pixmap>,
    /// The letters drawn in place of a missing picture (`initials`); None draws a person.
    pub initials: Option<&'a str>,
    pub accent: Rgba,
    /// The login screen's power buttons (the lock has none), drawn bottom right.
    pub power: &'a [PowerButton<'a>],
    /// The password field has the keyboard focus (not a power button): its accent edge is drawn bright.
    pub field_focus: bool,
    /// Bigger text, high contrast (Settings > Accessibility: the login screen's copy, the lock screen the account's own).
    pub look: Look,
}

/// How the sign-in is drawn for someone who needs it (YGG-34; the login screen reads it from its copy of Settings >
/// Accessibility, yggdrasil_conf::greeter, and the lock screen from the signed-in account's own, YGG-29): the account, the
/// field, the messages and the power buttons `text` times bigger (the clock is big already), and high contrast: black, white,
/// and the accent made bright enough to read at 7:1 on black (with black on it), fields and buttons outlined in white, no
/// wallpaper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub text: f32,
    pub high_contrast: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look { text: 1.0, high_contrast: false }
    }
}

impl Look {
    pub fn of(a: &yggdrasil_conf::greeter::Access) -> Look {
        Look { text: f32::from(a.text_scale) / 100.0, high_contrast: a.high_contrast }
    }

    /// The signed-in account's own choice (its panel.conf), as the lock screen draws it.
    pub fn own() -> Look {
        Look::of(&yggdrasil_conf::greeter::Access::of(&yggdrasil_conf::PanelConf::load()))
    }
}

/// A power button as the login screen shows it: its label (the question while it asks), and whether it has the keyboard
/// focus or is asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerButton<'a> {
    pub label: &'a str,
    pub focused: bool,
    pub asking: bool,
}

const TEXT: Rgba = (240, 236, 250, 255);
const DIM: Rgba = (190, 184, 208, 255);
const WHITE: Rgba = (255, 255, 255, 255);
const BLACK: Rgba = (0, 0, 0, 255);
/// Dim text in high contrast: 15:1 on black.
const HC_DIM: Rgba = (230, 230, 230, 255);

/// The colours of one frame: the design's own, or high contrast's.
pub struct Ink {
    hc: bool,
    pub text: Rgba,
    pub dim: Rgba,
    hint: Rgba,
    error: Rgba,
    pub accent: Rgba,
    /// Text and signs on the accent.
    on_accent: Rgba,
}

pub fn ink(s: &Scene) -> Ink {
    if s.look.high_contrast {
        // the error colour: 10:1 on black
        Ink {
            hc: true,
            text: WHITE,
            dim: HC_DIM,
            hint: HC_DIM,
            error: (255, 150, 150, 255),
            accent: readable_on_black(s.accent),
            on_accent: BLACK,
        }
    } else {
        Ink { hc: false, text: TEXT, dim: DIM, hint: (190, 184, 205, 200), error: (240, 110, 110, 255), accent: s.accent, on_accent: WHITE }
    }
}

impl Ink {
    /// The design's own colour, or `hc` in high contrast.
    pub fn or(&self, own: Rgba, hc: Rgba) -> Rgba {
        if self.hc {
            hc
        } else {
            own
        }
    }
}

/// The relative luminance of a colour (WCAG 2).
fn luminance(c: Rgba) -> f32 {
    let lin = |v: u8| {
        let s = f32::from(v) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

/// The accent moved toward white until it reads at 7:1 on black (and black text on it at 7:1 too), as Settings' high
/// contrast does for the egui apps.
pub fn readable_on_black(c: Rgba) -> Rgba {
    (0..=20)
        .map(|i| {
            let k = i as f32 / 20.0;
            let mix = |v: u8| (f32::from(v) + (255.0 - f32::from(v)) * k).round() as u8;
            (mix(c.0), mix(c.1), mix(c.2), 255)
        })
        .find(|&m| (luminance(m) + 0.05) / 0.05 >= 7.0)
        .unwrap_or(WHITE)
}

/// The text size factor for a picture `h` high: the look's, as far as the sign-in still fits (Split's column is about 320
/// times it tall).
fn text_scale(s: &Scene, h: f32) -> f32 {
    s.look.text.clamp(1.0, 2.5).min((h / 320.0).max(1.0))
}

fn gradient(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, from: (Point, Color), to: (Point, Color)) {
    let Some(shader) = LinearGradient::new(
        from.0,
        to.0,
        vec![GradientStop::new(0.0, from.1), GradientStop::new(1.0, to.1)],
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        return;
    };
    let paint = Paint { shader, ..Paint::default() };
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        pix.fill_rect(r, &paint, Transform::identity(), None);
    }
}

fn shade_top_bottom(pix: &mut Pixmap, s: &Scene, top: u8, bottom: u8) {
    if s.look.high_contrast {
        return; // black already
    }
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    gradient(
        pix,
        0.0,
        0.0,
        w,
        h * 0.35,
        (Point::from_xy(0.0, 0.0), Color::from_rgba8(0, 0, 0, top)),
        (Point::from_xy(0.0, h * 0.35), Color::from_rgba8(0, 0, 0, 0)),
    );
    gradient(
        pix,
        0.0,
        h * 0.55,
        w,
        h * 0.45,
        (Point::from_xy(0.0, h * 0.55), Color::from_rgba8(0, 0, 0, 0)),
        (Point::from_xy(0.0, h), Color::from_rgba8(0, 0, 0, bottom)),
    );
}

fn background(pix: &mut Pixmap, s: &Scene, dim: u8) {
    if s.look.high_contrast {
        pix.fill(Color::BLACK);
        return;
    }
    let same = |w: &&Pixmap| (w.width(), w.height()) == (pix.width(), pix.height());
    let opaque = |w: &&Pixmap| w.pixels().iter().fold(255, |a, p| a & p.alpha()) == 255;
    if let Some(w) = s.wall.filter(same).filter(opaque) {
        // (copied, in a tenth of the time, which pays for the shades behind the words)
        pix.data_mut().copy_from_slice(w.data());
    } else {
        pix.fill(Color::from_rgba8(12, 9, 22, 255));
        if let Some(w) = s.wall {
            pix.draw_pixmap(0, 0, w.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
    if dim > 0 {
        pix.fill_rect(
            Rect::from_xywh(0.0, 0.0, pix.width() as f32, pix.height() as f32).unwrap(),
            &flat(0, 0, 0, dim),
            Transform::identity(),
            None,
        );
    }
}

fn flat(r: u8, g: u8, b: u8, a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(r, g, b, a));
    p
}

fn avatar(pix: &mut Pixmap, s: &Scene, cx: f32, cy: f32, r: f32) {
    let ink = ink(s);
    fill_circle(pix, cx, cy, r + 3.0, ink.or((255, 255, 255, 60), WHITE));
    match (s.avatar, s.initials) {
        (None, Some(letters)) => {
            fill_circle(pix, cx, cy, r, ink.accent);
            let size = if letters.chars().count() > 1 { r * 0.85 } else { r * 1.1 };
            let tw = draw::text_width(&s.fonts.bold, size, letters);
            draw::draw_text(pix, &s.fonts.bold, size, cx - tw / 2.0, cy, ink.on_accent, letters);
        }
        (picture, _) => {
            // drawn on a square of its own and cut to a circle there: tiny-skia draws nothing through a mask of another
            // size than the picture it draws on
            let size = (r * 2.0).round() as u32;
            let Some(mut round) = Pixmap::new(size, size) else { return };
            match picture {
                Some(a) => {
                    // the middle of the picture, covering the circle
                    let sc = size as f32 / a.width().min(a.height()) as f32;
                    let (tx, ty) = ((size as f32 - a.width() as f32 * sc) / 2.0, (size as f32 - a.height() as f32 * sc) / 2.0);
                    let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
                    round.draw_pixmap(0, 0, a.as_ref(), &paint, Transform::from_scale(sc, sc).post_translate(tx, ty), None);
                }
                None => {
                    fill_circle(&mut round, r, r, r, ink.accent);
                    person(&mut round, r, r, r, ink.on_accent);
                }
            }
            let Some(mut mask) = tiny_skia::Mask::new(size, size) else { return };
            let mut pb = tiny_skia::PathBuilder::new();
            pb.push_circle(r, r, r);
            if let Some(path) = pb.finish() {
                mask.fill_path(&path, tiny_skia::FillRule::Winding, true, Transform::identity());
                round.apply_mask(&mask);
                pix.draw_pixmap((cx - r) as i32, (cy - r) as i32, round.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }
        }
    }
}

/// A plain person, head and shoulders, in white, for a circle of radius `r` at (cx, cy): the picture of an account whose
/// names have no letter to show. The shoulders reach past the circle; the caller cuts them to it.
fn person(pix: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Rgba) {
    fill_circle(pix, cx, cy - r * 0.22, r * 0.3, c);
    let mut pb = tiny_skia::PathBuilder::new();
    if let Some(oval) = Rect::from_xywh(cx - r * 0.62, cy + r * 0.2, r * 1.24, r * 1.1) {
        pb.push_oval(oval);
    }
    if let Some(path) = pb.finish() {
        let mut paint = flat(c.0, c.1, c.2, c.3);
        paint.anti_alias = true;
        pix.fill_path(&path, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
    }
}

/// The letters for an account without a picture: the first letters of the first and the last word of its full name
/// ("Example User": "EU"), else the first letter of the account's name ("example": "E"), in capitals. Only letters and
/// digits count; None when neither name has one (a person is drawn then).
pub fn initials(full_name: &str, account: &str) -> Option<String> {
    let first_letter = |w: &str| w.chars().find(|c| c.is_alphanumeric());
    let words: Vec<&str> = full_name.split_whitespace().filter(|w| first_letter(w).is_some()).collect();
    let letters: Vec<char> = match words.as_slice() {
        [] => first_letter(account).into_iter().collect(),
        [one] => first_letter(one).into_iter().collect(),
        [first, .., last] => [first_letter(first), first_letter(last)].into_iter().flatten().collect(),
    };
    let s: String = letters.into_iter().flat_map(char::to_uppercase).collect();
    (!s.is_empty()).then_some(s)
}

/// An account's full name: the first part of its comment in /etc/passwd ("Example User,,,": "Example User"), else "".
pub fn full_name(account: &str) -> String {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    passwd
        .lines()
        .map(|l| l.split(':').collect::<Vec<_>>())
        .find(|p| p.len() > 4 && p[0] == account)
        .map(|p| p[4].split(',').next().unwrap_or("").trim().to_string())
        .unwrap_or_default()
}

/// The white that a field is laid over the picture with.
const FILL: u8 = 30;

/// The password field: dots, or a hint. In high contrast: black, outlined in white.
fn field(pix: &mut Pixmap, s: &Scene, x: f32, y: f32, w: f32, h: f32) {
    let ink = ink(s);
    let text = if s.waiting { "Please wait..." } else { "Password" };
    let hint = Words { font: &s.fonts.regular, size: h * 0.36, x: x + h * 0.5, cy: y + h / 2.0, ink: ink.dim, text, least: SMALL };
    if ink.hc {
        fill_rounded(pix, x, y, w, h, h / 2.6, BLACK);
        draw::stroke_rounded(pix, (x + 1.0, y + 1.0, w - 2.0, h - 2.0), h / 2.6, 2.0, WHITE);
    } else {
        // (a bright spot can lie under the words alone)
        let dark = [(x, y, w, h), hint.area()].map(|r| readable::shade_for(pix, r, ink.dim, FILL, SMALL));
        fill_rounded(pix, x, y, w, h, h / 2.6, (0, 0, 0, dark[0].max(dark[1])));
        fill_rounded(pix, x, y, w, h, h / 2.6, (255, 255, 255, FILL));
    }
    if s.dots == 0 {
        hint.draw(pix);
    } else {
        let shown = s.dots.min(20);
        let step = (h * 0.42).min((w - h) / shown.max(1) as f32);
        let total = shown as f32 * step;
        for i in 0..shown {
            fill_circle(pix, x + (w - total) / 2.0 + i as f32 * step + step / 2.0, y + h / 2.0, h * 0.1, ink.text);
        }
    }
    // the edge in the accent: bright while typing goes here, faint while a power button has the keyboard (in high contrast:
    // a thick one, or none)
    let a = ink.accent;
    match (ink.hc, s.field_focus) {
        (false, focus) => fill_rounded(pix, x, y + h - 2.0, w, 2.0, 1.0, (a.0, a.1, a.2, if focus { 200 } else { 60 })),
        (true, true) => fill_rounded(pix, x + h / 4.0, y + h - 4.0, w - h / 2.0, 4.0, 2.0, a),
        (true, false) => {}
    }
}

fn message(pix: &mut Pixmap, s: &Scene, x: f32, y: f32, size: f32) {
    if !s.message.is_empty() {
        let ink = ink(s);
        let ink = if s.hint { ink.hint } else { ink.error };
        readable::say(pix, &[Words { font: &s.fonts.regular, size, x, cy: y, ink, text: s.message, least: SMALL }]);
    }
}

/// Draws a design; where its password field is (x, y, w, h), for the on-screen keyboard's button beside it (osk.rs).
pub fn paint(d: Design, pix: &mut Pixmap, s: &Scene) -> (f32, f32, f32, f32) {
    let field = match d {
        Design::Split => split(pix, s),
        Design::Classic => classic(pix, s),
        Design::Zen => zen(pix, s),
        Design::Poster => poster(pix, s),
    };
    power_buttons(pix, s);
    field
}

/// Where the parts a pointer or a finger can press were drawn (in the picture's pixels).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hits {
    /// The button beside the field that shows or hides the on-screen keyboard.
    pub osk_button: (f32, f32, f32, f32),
    /// The keyboard's keys, while it shows.
    pub keys: Vec<osk::Placed>,
    /// The height the design was drawn in: the picture's, less the keyboard while it shows (the power buttons go above it).
    pub design_h: f32,
}

/// A design with the on-screen keyboard's button beside its field and, while `kb` shows, the keyboard: the design is drawn in
/// the room above it (the field stays in sight, whatever the design), the keyboard on a dark strip at the bottom.
pub fn paint_all(d: Design, pix: &mut Pixmap, s: &Scene, kb: &osk::Keyboard) -> Hits {
    let (w, h) = (pix.width(), pix.height());
    let k = s.look.text;
    let ink = ink(s);
    let colours = osk::Colours { high_contrast: ink.hc, accent: ink.accent, on_accent: ink.on_accent };
    let mut hits = Hits { design_h: h as f32, ..Default::default() };
    let field = match kb.shown.then(|| kb.area(w as f32, h as f32, k)) {
        Some((_, top, _, _)) => {
            let top_h = (top.floor() as u32).clamp(1, h);
            let Some(mut upper) = Pixmap::new(w, top_h) else { return hits };
            let field = paint(d, &mut upper, s);
            let bg = ink.or((12, 9, 22, 255), BLACK);
            pix.fill(Color::from_rgba8(bg.0, bg.1, bg.2, 255));
            pix.draw_pixmap(0, 0, upper.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            hits.keys = kb.layout(w as f32, h as f32, k);
            hits.design_h = top_h as f32;
            osk::draw(pix, s.fonts, kb, &hits.keys, k, &colours);
            field
        }
        None => paint(d, pix, s),
    };
    hits.osk_button = osk::button_rect(field, w as f32, k);
    osk::draw_button(pix, hits.osk_button, kb.shown, &colours);
    hits
}

/// The power buttons' height, the room around them and between them, and their text size (the login screen's drop-downs,
/// picker.rs, have the same).
pub const POWER_H: f32 = 40.0;
pub const POWER_MARGIN: f32 = 28.0;
pub const POWER_GAP: f32 = 10.0;
pub const POWER_TEXT: f32 = 15.0;

/// How much bigger the power buttons are drawn for `look` (with bigger text, but at most 1.75 times: they stay in a corner).
pub fn power_scale(look: &Look) -> f32 {
    look.text.clamp(1.0, 1.75)
}

/// Where the power buttons go in a picture `w` x `h`: a row at the bottom right, the last one in the corner, `k` times their
/// size. (x, y, w, h) each, in the order of `labels`; what a click hits, as well as what is drawn.
pub fn power_layout(fonts: &Fonts, w: f32, h: f32, labels: &[&str], k: f32) -> Vec<(f32, f32, f32, f32)> {
    // measured in bold: a button asking its question draws it in bold
    let widths: Vec<f32> = labels.iter().map(|l| (draw::text_width(&fonts.bold, POWER_TEXT * k, l) + 36.0 * k).ceil()).collect();
    let mut x = w - POWER_MARGIN * k - (widths.iter().sum::<f32>() + POWER_GAP * k * widths.len().saturating_sub(1) as f32);
    let y = h - (POWER_MARGIN + POWER_H) * k;
    widths
        .into_iter()
        .map(|bw| {
            let r = (x.round(), y.round(), bw, (POWER_H * k).round());
            x += bw + POWER_GAP * k;
            r
        })
        .collect()
}

fn power_buttons(pix: &mut Pixmap, s: &Scene) {
    if s.power.is_empty() {
        return;
    }
    let labels: Vec<&str> = s.power.iter().map(|b| b.label).collect();
    let ink = ink(s);
    let a = ink.accent;
    let k = power_scale(&s.look);
    for (b, (x, y, w, h)) in s.power.iter().zip(power_layout(s.fonts, pix.width() as f32, pix.height() as f32, &labels, k)) {
        let fill = match (b.asking, ink.hc) {
            (true, false) => (a.0, a.1, a.2, 235),
            (true, true) => a,
            (false, false) => (255, 255, 255, 26),
            (false, true) => BLACK,
        };
        fill_rounded(pix, x, y, w, h, h / 2.0, fill);
        if ink.hc && !b.asking {
            draw::stroke_rounded(pix, (x + 1.0, y + 1.0, w - 2.0, h - 2.0), (h - 2.0) / 2.0, 2.0, WHITE);
        }
        if b.focused {
            let (o, width) = if ink.hc { (5.0, 3.0) } else { (3.0, 2.0) };
            draw::stroke_rounded(pix, (x - o, y - o, w + 2.0 * o, h + 2.0 * o), (h + 2.0 * o) / 2.0, width, (a.0, a.1, a.2, 255));
        }
        let font = if b.asking { &s.fonts.bold } else { &s.fonts.regular };
        let tw = draw::text_width(font, POWER_TEXT * k, b.label);
        let color = if b.asking { ink.on_accent } else { ink.text };
        draw::draw_text(pix, font, POWER_TEXT * k, x + (w - tw) / 2.0, y + h / 2.0, color, b.label);
    }
}

fn split(pix: &mut Pixmap, s: &Scene) -> (f32, f32, f32, f32) {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let ink = ink(s);
    let t = text_scale(s, h);
    background(pix, s, 0);
    shade_top_bottom(pix, s, 64, 115);
    // the clock, bottom left
    let big = (h * 0.13).max(48.0);
    let clock = Words {
        font: &s.fonts.bold,
        size: big,
        x: 72.0 * h / 1080.0 + 8.0,
        cy: h - 64.0 * h / 1080.0 - big * 0.9,
        ink: ink.text,
        text: &s.time,
        least: LARGE,
    };
    let date = Words {
        font: &s.fonts.regular,
        size: (h * 0.028).max(16.0) * t.min(1.5),
        x: 76.0 * h / 1080.0 + 8.0,
        cy: h - 64.0 * h / 1080.0 - big * 0.25 + 4.0,
        ink: ink.or((230, 226, 240, 220), HC_DIM),
        text: &s.date,
        least: SMALL,
    };
    readable::say(pix, &[clock, date]);
    // the panel: the wallpaper blurred and darkened, a dark wash over it, a thin edge on its left (high contrast: black, the
    // edge white)
    let pw = (w * 0.34 * t).clamp(420.0 * t, 560.0 * t).min(w);
    // on a whole pixel: the 1-pixel edge below at a fractional place trips tiny-skia's anti-aliasing (a debug assertion in
    // hairline_aa, found by the compositor's headless test at 1280x720), and a whole pixel is crisper anyway
    let px = (w - pw).round();
    if !ink.hc {
        if let Some(b) = s.blurred {
            pix.draw_pixmap(
                0,
                0,
                b.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                Some(&panel_mask(pix.width(), pix.height(), px)),
            );
        }
        let panel = Rect::from_xywh(px, 0.0, pw, h).unwrap();
        pix.fill_rect(panel, &flat(14, 10, 26, 150), Transform::identity(), None);
        // (darker over a bright picture: all that stands on it has to read, also in the field, which stays lighter than the panel)
        let said = (px, h / 2.0 - 62.0 * t, pw, 142.0 * t);
        let dark = readable::shade_for(pix, said, ink.dim, FILL, SMALL);
        pix.fill_rect(panel, &flat(0, 0, 0, dark), Transform::identity(), None);
    }
    let edge = ink.or((255, 255, 255, 36), WHITE);
    pix.fill_rect(Rect::from_xywh(px, 0.0, 1.0, h).unwrap(), &flat(edge.0, edge.1, edge.2, edge.3), Transform::identity(), None);
    // who, and the field
    let margin = 56.0 * t;
    let left = px + margin;
    avatar(pix, s, left + 42.0 * t, h / 2.0 - 130.0 * t, 42.0 * t);
    draw::draw_text(pix, &s.fonts.regular, 17.0 * t, left, h / 2.0 - 52.0 * t, ink.dim, &s.greeting);
    draw::draw_text(pix, &s.fonts.bold, 30.0 * t, left, h / 2.0 - 18.0 * t, ink.text, s.user);
    let at = (left, h / 2.0 + 26.0 * t, pw - margin * 2.0, 54.0 * t);
    field(pix, s, at.0, at.1, at.2, at.3);
    message(pix, s, left, h / 2.0 + 110.0 * t, 16.0 * t);
    at
}

fn panel_mask(w: u32, h: u32, from_x: f32) -> tiny_skia::Mask {
    let mut m = tiny_skia::Mask::new(w, h).unwrap();
    let mut pb = tiny_skia::PathBuilder::new();
    pb.push_rect(Rect::from_xywh(from_x, 0.0, w as f32 - from_x, h as f32).unwrap());
    if let Some(path) = pb.finish() {
        m.fill_path(&path, tiny_skia::FillRule::Winding, false, Transform::identity());
    }
    m
}

fn classic(pix: &mut Pixmap, s: &Scene) -> (f32, f32, f32, f32) {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let ink = ink(s);
    let t = text_scale(s, h);
    let bg = ink.or((10, 10, 16, 255), BLACK);
    pix.fill(Color::from_rgba8(bg.0, bg.1, bg.2, 255));
    let f = s.fonts;
    let k = h / 720.0;
    let tw = draw::text_width(&f.bold, 104.0 * k, &s.time);
    draw::draw_text(pix, &f.bold, 104.0 * k, (w - tw) / 2.0, h * 0.26, ink.or((240, 240, 246, 255), WHITE), &s.time);
    let dw = draw::text_width(&f.regular, 24.0 * k, &s.date);
    draw::draw_text(pix, &f.regular, 24.0 * k, (w - dw) / 2.0, h * 0.26 + 76.0 * k, ink.or((160, 160, 176, 255), HC_DIM), &s.date);
    let (fw, fh) = ((380.0 * k * t).min(w - 40.0), 52.0 * k * t);
    let (fx, fy) = ((w - fw) / 2.0, h * 0.58);
    let uw = draw::text_width(&f.bold, 18.0 * k * t, s.user);
    draw::draw_text(pix, &f.bold, 18.0 * k * t, (w - uw) / 2.0, fy - 26.0 * k * t, ink.or((200, 200, 214, 255), WHITE), s.user);
    field(pix, s, fx, fy, fw, fh);
    let mw = draw::text_width(&f.regular, 16.0 * t, s.message);
    message(pix, s, (w - mw) / 2.0, fy + fh + 34.0 * k * t, 16.0 * t);
    (fx, fy, fw, fh)
}

fn zen(pix: &mut Pixmap, s: &Scene) -> (f32, f32, f32, f32) {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let ink = ink(s);
    let t = text_scale(s, h);
    background(pix, s, 90);
    shade_top_bottom(pix, s, 40, 90);
    let tw = draw::text_width(&s.fonts.regular, h * 0.1, &s.time);
    let font = &s.fonts.regular;
    let clock = Words { font, size: h * 0.1, x: (w - tw) / 2.0, cy: h * 0.38, ink: ink.text, text: &s.time, least: LARGE };
    let size = (h * 0.024).max(15.0);
    let dw = draw::text_width(font, size, &s.date);
    let date = Words { font, size, x: (w - dw) / 2.0, cy: h * 0.38 + h * 0.07, ink: ink.dim, text: &s.date, least: SMALL };
    readable::say(pix, &[clock, date]);
    let fw = (300.0 * t).min(w - 40.0);
    let at = ((w - fw) / 2.0, h * 0.58, fw, 44.0 * t);
    field(pix, s, at.0, at.1, at.2, at.3);
    let mw = draw::text_width(&s.fonts.regular, 16.0 * t, s.message);
    message(pix, s, (w - mw) / 2.0, h * 0.58 + 76.0 * t, 16.0 * t);
    at
}

fn poster(pix: &mut Pixmap, s: &Scene) -> (f32, f32, f32, f32) {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let ink = ink(s);
    let t = text_scale(s, h);
    background(pix, s, 70);
    shade_top_bottom(pix, s, 50, 110);
    let (hh, mm) = s.time.split_once(':').unwrap_or(("--", "--"));
    let size = h * 0.34;
    let hw = draw::text_width(&s.fonts.bold, size, hh);
    let mwid = draw::text_width(&s.fonts.bold, size, mm);
    // (a shade for more than the hour needs: the accent under it stays one)
    let figures = |x: f32, cy: f32, text| Words { font: &s.fonts.bold, size, x, cy, ink: ink.text, text, least: SMALL };
    let hour = figures(w - 90.0 - hw, h * 0.30, hh);
    let mut minutes = figures(w - 90.0 - mwid, h * 0.30 + size * 0.95, mm);
    readable::shade_behind(pix, &[&hour, &minutes]);
    minutes.ink = readable::lighter(pix, minutes.area(), ink.accent);
    hour.draw(pix);
    minutes.draw(pix);
    let size = (h * 0.022).max(14.0) * t;
    let date = Words { font: &s.fonts.regular, size, x: 72.0, cy: h - 150.0 * t, ink: ink.dim, text: &s.date, least: SMALL };
    readable::say(pix, &[date]);
    let at = (72.0, h - 110.0 * t, (340.0 * t).min(w - 144.0), 46.0 * t);
    field(pix, s, at.0, at.1, at.2, at.3);
    message(pix, s, 72.0, h - 40.0 * t, 16.0 * t);
    at
}

/// A wallpaper picture, scaled to cover `w` x `h` (cropped from the middle).
pub fn cover(img: &Pixmap, w: u32, h: u32) -> Option<Pixmap> {
    let mut out = Pixmap::new(w, h)?;
    let sc = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
    let (tx, ty) = ((w as f32 - img.width() as f32 * sc) / 2.0, (h as f32 - img.height() as f32 * sc) / 2.0);
    let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
    out.draw_pixmap(0, 0, img.as_ref(), &paint, Transform::from_scale(sc, sc).post_translate(tx, ty), None);
    Some(out)
}

/// A soft copy: shrunk, box-blurred a few times, grown back.
pub fn blur(src: &Pixmap) -> Option<Pixmap> {
    let (w, h) = (src.width(), src.height());
    let (sw, sh) = ((w / 8).max(2), (h / 8).max(2));
    let mut small = Pixmap::new(sw, sh)?;
    let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
    small.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_scale(sw as f32 / w as f32, sh as f32 / h as f32), None);
    for _ in 0..3 {
        box_blur(&mut small, 3);
    }
    let mut out = Pixmap::new(w, h)?;
    out.draw_pixmap(0, 0, small.as_ref(), &paint, Transform::from_scale(w as f32 / sw as f32, h as f32 / sh as f32), None);
    Some(out)
}

fn blur_line(src: &[u8], dst: &mut [u8], start: usize, stride: usize, len: usize, c: usize, r: i32) {
    let at = |i: i32| src[(start + (i.clamp(0, len as i32 - 1) as usize) * stride) * 4 + c] as i32;
    let n = 2 * r + 1;
    let mut acc: i32 = (-r..=r).map(at).sum();
    for i in 0..len as i32 {
        dst[(start + i as usize * stride) * 4 + c] = (acc / n) as u8;
        acc += at(i + r + 1) - at(i - r);
    }
}

fn box_blur(p: &mut Pixmap, r: i32) {
    let (w, h) = (p.width() as usize, p.height() as usize);
    let a = p.data().to_vec();
    let mut b = vec![0u8; a.len()];
    for y in 0..h {
        for c in 0..4 {
            blur_line(&a, &mut b, y * w, 1, w, c, r);
        }
    }
    let mut out = vec![0u8; a.len()];
    for x in 0..w {
        for c in 0..4 {
            blur_line(&b, &mut out, x, w, h, c, r);
        }
    }
    p.data_mut().copy_from_slice(&out);
}

/// A picture file (PNG or JPEG ...) as a pixmap.
pub fn load_picture(path: &std::path::Path) -> Option<Pixmap> {
    let img = image::open(path).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let mut pm = Pixmap::new(w, h)?;
    for (dst, src) in pm.pixels_mut().iter_mut().zip(img.pixels()) {
        let a = src[3] as u32;
        let pm_ = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        *dst = tiny_skia::PremultipliedColorU8::from_rgba(pm_(src[0]), pm_(src[1]), pm_(src[2]), src[3]).unwrap_or(*dst);
    }
    Some(pm)
}

/// The wallpaper named in ~/.config/yggdrasil/wallpaper.
pub fn wallpaper_path() -> Option<PathBuf> {
    let p = PathBuf::from(yggdrasil_conf::dirs::text(&yggdrasil_conf::dirs::config().join("wallpaper")).ok()?.trim());
    p.is_file().then_some(p)
}

pub fn avatar_path() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    [home.join(".face"), home.join(".face.icon")].into_iter().find(|p| p.is_file())
}

pub fn greeting(hour: u32) -> String {
    match hour {
        5..=11 => "Good morning,",
        12..=17 => "Good afternoon,",
        _ => "Good evening,",
    }
    .to_string()
}

/// The time ("14:05") and date ("Friday, 16 October 2026") in the user's locale and time zone.
pub fn clock_text() -> (String, String) {
    let fmt = |f: &str| -> String {
        let mut buf = [0u8; 96];
        unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            // tzset: glibc keeps the zone it first read; this notices a new /etc/localtime (the time zone changed)
            unsafe extern "C" {
                fn tzset();
            }
            tzset();
            libc::localtime_r(&t, &mut tm);
            let cf = std::ffi::CString::new(f).unwrap();
            let n = libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), cf.as_ptr(), &tm);
            String::from_utf8_lossy(&buf[..n]).into_owned()
        }
    };
    (fmt("%H:%M"), fmt("%A, %-d %B %Y"))
}

pub fn current_hour() -> u32 {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        // tzset: glibc keeps the zone it first read; this notices a new /etc/localtime (the time zone changed)
        unsafe extern "C" {
            fn tzset();
        }
        tzset();
        libc::localtime_r(&t, &mut tm);
        tm.tm_hour as u32
    }
}

/// The desktop's accent colour (Settings > Appearance), else the operating system's default (its branding), else Yggdrasil's.
pub fn accent() -> (u8, u8, u8, u8) {
    let a = yggdrasil_conf::appearance::load().accent.unwrap_or_else(yggdrasil_conf::integrations::default_accent);
    (a[0], a[1], a[2], 255)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_come_from_the_full_name_else_the_account() {
        assert_eq!(initials("Example User", "example").as_deref(), Some("EU"));
        assert_eq!(initials("Example Middle User", "example").as_deref(), Some("EU"), "first and last word");
        assert_eq!(initials("example", "x").as_deref(), Some("E"));
        assert_eq!(initials("", "example").as_deref(), Some("E"), "no full name: the account's first letter");
        assert_eq!(initials("- (example) user", "x").as_deref(), Some("EU"), "only letters and digits count");
        assert_eq!(initials("  ", "ñandú").as_deref(), Some("Ñ"));
        assert_eq!(initials("", "_1x").as_deref(), Some("1"));
        assert_eq!(initials("--", "___"), None, "no letter at all: a person is drawn");
    }

    /// A Split scene without a wallpaper, for `user`'s picture or initials.
    fn split_with(fonts: &Fonts, avatar: Option<&Pixmap>, initials: Option<&str>, look: Look) -> Pixmap {
        let mut pix = Pixmap::new(1280, 720).unwrap();
        let scene = Scene {
            fonts,
            user: "example",
            dots: 0,
            waiting: false,
            message: "",
            hint: false,
            time: "12:00".into(),
            date: "Monday".into(),
            greeting: "Good morning,".into(),
            wall: None,
            blurred: None,
            avatar,
            initials,
            accent: (40, 160, 120, 255),
            power: &[],
            field_focus: true,
            look,
        };
        paint(Design::Split, &mut pix, &scene);
        pix
    }

    #[test]
    fn an_account_without_a_picture_gets_its_initials_or_a_person_and_a_picture_shows() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        // where Split puts the picture at 1280x720: the panel is 435 wide at the right, the circle 42 across its middle
        let (cx, cy) = ((1280.0f32 - 1280.0 * 0.34).round() as u32 + 56 + 42, 360 - 130);
        let at = |p: &Pixmap, x: u32, y: u32| {
            let c = p.pixel(x, y).unwrap();
            (c.red(), c.green(), c.blue())
        };
        let accent = (40, 160, 120);
        // the initials on the accent: the accent left of the letters and above them, white in them somewhere
        let p = split_with(&fonts, None, Some("EU"), Look::default());
        assert_eq!(at(&p, cx - 34, cy), accent);
        assert_eq!(at(&p, cx, cy - 32), accent);
        assert!((cx - 20..cx + 20).any(|x| at(&p, x, cy) == (255, 255, 255)), "the letters are drawn");
        // no letters: a person, head and shoulders, on the accent
        let p = split_with(&fonts, None, None, Look::default());
        assert_eq!(at(&p, cx, cy - 9), (255, 255, 255), "the head");
        assert_eq!(at(&p, cx, cy + 32), (255, 255, 255), "the shoulders");
        assert_eq!(at(&p, cx - 34, cy - 20), accent);
        // a picture is drawn, cut to the circle (it was not before: a mask of another size draws nothing)
        let mut red = Pixmap::new(80, 60).unwrap();
        red.fill(Color::from_rgba8(220, 30, 30, 255));
        let p = split_with(&fonts, Some(&red), Some("EU"), Look::default());
        assert_eq!(at(&p, cx, cy), (220, 30, 30));
        assert_eq!(at(&p, cx - 34, cy), (220, 30, 30));
        assert_ne!(at(&p, cx - 41, cy - 41), (220, 30, 30), "the corner is outside the circle");
    }

    #[test]
    fn with_the_on_screen_keyboard_every_design_keeps_its_field_and_button_above_it() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        for (d, ..) in ALL {
            for look in [Look::default(), Look { text: 1.5, high_contrast: true }] {
                for (w, h) in [(1280, 720), (1920, 1080), (800, 1280)] {
                    let mut pix = Pixmap::new(w, h).unwrap();
                    let scene = Scene {
                        fonts: &fonts,
                        user: "example",
                        dots: 3,
                        waiting: false,
                        message: "",
                        hint: false,
                        time: "12:00".into(),
                        date: "Monday".into(),
                        greeting: "Good morning,".into(),
                        wall: None,
                        blurred: None,
                        avatar: None,
                        initials: Some("E"),
                        accent: (40, 160, 120, 255),
                        power: &[],
                        field_focus: true,
                        look,
                    };
                    let hidden = paint_all(d, &mut pix, &scene, &osk::Keyboard::default());
                    assert!(hidden.keys.is_empty() && hidden.design_h == h as f32);
                    let kb = osk::Keyboard { shown: true, ..Default::default() };
                    let hits = paint_all(d, &mut pix, &scene, &kb);
                    let (_, top, ..) = kb.area(w as f32, h as f32, look.text);
                    let b = hits.osk_button;
                    assert!(b.1 + b.3 <= top && b.0 >= 0.0 && b.0 + b.2 <= w as f32, "{d:?} {look:?} {w}x{h}: {b:?} above {top}");
                    assert!(hits.design_h <= top && !hits.keys.is_empty());
                    // the keys are drawn: a key's middle is not the strip's colour
                    let k = hits.keys[0].rect;
                    let c = pix.pixel((k.0 + 4.0) as u32, (k.1 + 4.0) as u32).unwrap();
                    let strip = pix.pixel(1, h - 2).unwrap();
                    assert!(look.high_contrast || c != strip, "{d:?}: the first key is drawn");
                }
            }
        }
    }

    #[test]
    fn the_accent_in_high_contrast_reads_at_seven_to_one_on_black() {
        for a in [(40, 160, 120, 255), (124, 84, 214, 255), (0, 0, 0, 255), (200, 30, 30, 255), (20, 40, 200, 255)] {
            let r = readable_on_black(a);
            assert!((luminance(r) + 0.05) / 0.05 >= 7.0, "{a:?} became {r:?}");
        }
        assert_eq!(readable_on_black((250, 250, 250, 255)), (250, 250, 250, 255), "bright enough already");
        assert_eq!(
            Look::of(&yggdrasil_conf::greeter::Access { text_scale: 150, high_contrast: true }),
            Look { text: 1.5, high_contrast: true }
        );
    }

    #[test]
    fn high_contrast_and_bigger_text_change_the_sign_in() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let at = |p: &Pixmap, x: u32, y: u32| {
            let c = p.pixel(x, y).unwrap();
            (c.red(), c.green(), c.blue())
        };
        let p = split_with(&fonts, None, Some("EU"), Look { text: 1.5, high_contrast: true });
        // no wallpaper, no shades: black; the panel's edge white
        assert_eq!(at(&p, 10, 10), (0, 0, 0));
        assert_eq!(at(&p, 600, 700), (0, 0, 0));
        // 1.5 times: the panel 653 wide (its edge at 627), the picture's circle 63 across at (774, 165), in the readable
        // accent with the letters in black
        assert_eq!(at(&p, 627, 300), (255, 255, 255));
        let (cx, cy) = (774, 165);
        let a = readable_on_black((40, 160, 120, 255));
        assert_eq!(at(&p, cx - 52, cy), (a.0, a.1, a.2));
        assert_eq!(at(&p, cx, cy - 50), (a.0, a.1, a.2));
        assert!((cx - 30..cx + 30).any(|x| at(&p, x, cy) == (0, 0, 0)), "black letters on the accent");
        // the usual look at the same place: no circle there (it is smaller and lower)
        let usual = split_with(&fonts, None, Some("EU"), Look::default());
        assert_ne!(at(&usual, cx, cy - 50), (40, 160, 120));
    }

    /// Copied or drawn, the wallpaper is the same to the last point, also one that is see-through in places.
    #[test]
    fn a_wallpaper_is_copied_as_it_would_be_drawn() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let mut wall = Pixmap::new(64, 40).unwrap();
        for (i, p) in wall.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p.copy_from_slice(&[(i * 7) as u8, (i * 13) as u8, (i * 29) as u8, 255]);
        }
        let mut seen_through = wall.clone();
        seen_through.pixels_mut()[70] = tiny_skia::PremultipliedColorU8::from_rgba(20, 10, 0, 100).unwrap();
        for wall in [wall, seen_through] {
            let mut drawn = Pixmap::new(64, 40).unwrap();
            drawn.fill(Color::from_rgba8(12, 9, 22, 255));
            drawn.draw_pixmap(0, 0, wall.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            let scene = Scene {
                fonts: &fonts,
                user: "example",
                dots: 0,
                waiting: false,
                message: "",
                hint: false,
                time: "12:00".into(),
                date: "Monday".into(),
                greeting: "Good morning,".into(),
                wall: Some(&wall),
                blurred: None,
                avatar: None,
                initials: None,
                accent: (40, 160, 120, 255),
                power: &[],
                field_focus: true,
                look: Look::default(),
            };
            let mut pix = Pixmap::new(64, 40).unwrap();
            background(&mut pix, &scene, 0);
            assert!(pix == drawn);
        }
    }
}
