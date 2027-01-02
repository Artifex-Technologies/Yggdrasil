//! The lock screen's looks. Several designs share one scene (who, what was typed, the time, the wallpaper) and draw it their own way; the chosen
//! one is in ~/.config/yggdrasil/lock.conf (`design = split`) and Settings > Appearance > Lock screen changes it. `yggdrasil-lock --preview
//! DESIGN --out FILE` draws one into a picture without locking anything (that is what Settings shows).
//!
//! "Split" follows the design of the same name in Omarchy's Lock Screen Explorer (https://github.com/SirJul1337/omarchy-lock-explorer, MIT,
//! (c) 2026 SirJul1337): wallpaper on the left with the clock under it, a frosted sign-in panel on the right. Redrawn here for Yggdrasil.

use std::path::PathBuf;

use tiny_skia::{Color, FilterQuality, GradientStop, LinearGradient, Paint, Pixmap, PixmapPaint, Point, Rect, SpreadMode, Transform};

use crate::draw::{self, fill_circle, fill_rounded, Fonts, Rgba};
use crate::readable::{self, Words, LARGE, SMALL};
use crate::{osk, rain};
use room::{Kind, Room, Row, Sheet, Stack, EDGE, LEAST};

mod room;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Design {
    Characters,
    Doors,
    Classic,
    Split,
    Mist,
    Zen,
    Poster,
}

/// Each under its name in lock.conf (yggdrasil_conf::lock).
pub const ALL: [(&str, Design); 7] = [
    ("characters", Design::Characters),
    ("doors", Design::Doors),
    ("split", Design::Split),
    ("classic", Design::Classic),
    ("mist", Design::Mist),
    ("zen", Design::Zen),
    ("poster", Design::Poster),
];

impl Design {
    pub fn parse(name: &str) -> Option<Design> {
        let id = yggdrasil_conf::lock::of(name)?.id;
        ALL.iter().find(|d| d.0 == id).map(|d| d.1)
    }

    /// It opens to the desktop, in place of being gone at once (opening.rs).
    pub fn opens(self) -> bool {
        matches!(self, Design::Characters | Design::Doors)
    }

    /// The lock screen rests in it: the wallpaper with the clock, and the sign-in comes up when somebody is there (`rest`, rest.rs).
    pub fn rests(self) -> bool {
        matches!(self, Design::Split | Design::Classic | Design::Mist | Design::Zen)
    }

    /// It shows the wallpaper out of focus.
    pub fn softens(self) -> bool {
        matches!(self, Design::Split | Design::Mist)
    }

    /// Its field is painted on a picture that stays the same as somebody types (`ground`, `over`).
    pub fn in_two_parts(self) -> bool {
        !matches!(self, Design::Characters | Design::Doors)
    }

    /// What it draws besides the scene's own: the falling characters have to be drawn once first, in the accent, and the logo read.
    pub fn characters(self, accent: Rgba) -> Option<Characters> {
        (self == Design::Characters).then(|| Characters { atlas: rain::Atlas::new(accent), logo: rain::logo() })
    }
}

/// What the falling characters' design needs: the characters (None without a font for them), and the operating system's logo.
pub struct Characters {
    pub atlas: Option<rain::Atlas>,
    logo: Option<Pixmap>,
}

#[cfg(test)]
impl Characters {
    /// A plain logo, and no characters.
    #[allow(dead_code)] // the login screen's tests only
    pub fn with_logo() -> Characters {
        let mut logo = Pixmap::new(40, 40).unwrap();
        logo.fill(Color::WHITE);
        Characters { atlas: None, logo: Some(logo) }
    }
}

/// The chosen design (Split unless lock.conf says otherwise).
pub fn chosen() -> Design {
    Design::parse(yggdrasil_conf::lock::chosen()).unwrap_or(Design::Split)
}

/// Everything a design needs to draw one frame.
pub struct Scene<'a> {
    pub fonts: &'a Fonts,
    /// The name to show (names.rs).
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
    /// The letters drawn in place of a missing picture (`yggdrasil_conf::people::initials`); None draws a person.
    pub initials: Option<&'a str>,
    pub accent: Rgba,
    /// The login screen's power buttons (the lock has none), drawn bottom right.
    pub power: &'a [PowerButton<'a>],
    /// How far to the right and down the drop-downs in the login screen's top left corner reach (`picker::reach`), 0 without any.
    pub drops: (f32, f32),
    /// The password field has the keyboard focus (not a power button): its accent edge is drawn bright.
    pub field_focus: bool,
    /// Bigger text, high contrast (Settings > Accessibility: the login screen's copy, the lock screen the account's own).
    pub look: Look,
    /// For the design that has them (`Design::characters`).
    pub characters: Option<&'a Characters>,
    /// The characters fall by themselves under this picture (the lock draws them into each frame): where they show it stays clear.
    /// Else they stand still in it.
    pub falling: bool,
    /// The paper of the paper doors is an evening's: dark, with light ink.
    pub evening: bool,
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
    /// The colours outside high contrast.
    pub tones: Tones,
}

impl Default for Look {
    fn default() -> Self {
        Look { text: 1.0, high_contrast: false, tones: Tones::USUAL }
    }
}

impl Look {
    pub fn of(a: &yggdrasil_conf::greeter::Access) -> Look {
        Look { text: f32::from(a.text_scale) / 100.0, high_contrast: a.high_contrast, ..Look::default() }
    }

    /// The signed-in account's own choice (its panel.conf and its colour scheme), as the lock screen draws it.
    pub fn own() -> Look {
        Look::chosen(&yggdrasil_conf::PanelConf::load(), &yggdrasil_conf::appearance::load())
    }

    fn chosen(panel: &yggdrasil_conf::PanelConf, look: &yggdrasil_conf::appearance::Appearance) -> Look {
        Look { tones: Tones::of(look.scheme()), ..Look::of(&yggdrasil_conf::greeter::Access::of(panel)) }
    }
}

/// What the designs draw over a wallpaper or a dark ground of their own: the usual colours, or a colour scheme's dark ones (YGG-603).
/// What a design is a picture of has the same colours in every scheme: the doors' paper and wood, the dark that the characters fall in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tones {
    pub text: Rgba,
    dim: Rgba,
    hint: Rgba,
    /// The date beside the big clock.
    date: Rgba,
    /// Where there is no wallpaper, and beside the on-screen keyboard.
    ground: Rgba,
    /// Split's panel, laid thinly over the wallpaper, and the block under the on-screen keyboard's keys.
    pub panel: Rgba,
    /// A list or a box over the design.
    pub list: Rgba,
    /// Classic: its ground, the clock, the date, the name.
    classic: [Rgba; 4],
}

impl Tones {
    pub const USUAL: Tones = Tones {
        text: (240, 236, 250, 255),
        dim: (190, 184, 208, 255),
        hint: (190, 184, 205, 200),
        date: (230, 226, 240, 220),
        ground: (12, 9, 22, 255),
        panel: (14, 10, 26, 255),
        list: (22, 18, 36, 255),
        classic: [(10, 10, 16, 255), (240, 240, 246, 255), (160, 160, 176, 255), (200, 200, 214, 255)],
    };

    /// Those of the scheme chosen in Settings > Appearance.
    pub fn own() -> Tones {
        Tones::of(yggdrasil_conf::appearance::load().scheme())
    }

    pub fn of(scheme: &yggdrasil_conf::scheme::Scheme) -> Tones {
        if scheme.is_usual() {
            return Tones::USUAL;
        }
        let c = scheme.colours(true);
        let n = |[r, g, b]: [u8; 3]| (r, g, b, 255);
        let (text, dim, ground) = (n(c.text), n(c.dim), n(c.strip));
        Tones {
            text,
            dim,
            hint: at(dim, 225),
            date: at(text, 220),
            ground,
            panel: ground,
            list: n(c.side),
            classic: [ground, text, dim, text],
        }
    }
}

/// `c` at opacity `a`.
pub fn at((r, g, b, _): Rgba, a: u8) -> Rgba {
    (r, g, b, a)
}

/// A power button as the login screen shows it: its label, its question (shown instead while it asks), and whether it has the keyboard
/// focus or is asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerButton<'a> {
    pub label: &'a str,
    pub question: &'a str,
    pub focused: bool,
    pub asking: bool,
}

impl<'a> PowerButton<'a> {
    pub fn says(&self) -> &'a str {
        if self.asking {
            self.question
        } else {
            self.label
        }
    }
}

const WHITE: Rgba = (255, 255, 255, 255);
const BLACK: Rgba = (0, 0, 0, 255);
/// Dim text in high contrast: 15:1 on black.
const HC_DIM: Rgba = (230, 230, 230, 255);

/// The colours of one frame: the design's own, or high contrast's.
pub struct Ink {
    hc: bool,
    /// What is written stands on the picture itself: where that is too bright for it, a shade goes behind it (readable.rs).
    over: bool,
    pub text: Rgba,
    pub dim: Rgba,
    hint: Rgba,
    error: Rgba,
    pub accent: Rgba,
    /// Text and signs on the accent.
    on_accent: Rgba,
    /// What the field and the keyboard's button are filled with.
    fill: Rgba,
}

pub fn ink(s: &Scene) -> Ink {
    if s.look.high_contrast {
        // the error colour: 10:1 on black
        Ink {
            hc: true,
            over: false,
            text: WHITE,
            dim: HC_DIM,
            hint: HC_DIM,
            error: (255, 150, 150, 255),
            accent: readable_on_black(s.accent),
            on_accent: BLACK,
            fill: BLACK,
        }
    } else {
        Ink {
            hc: false,
            over: true,
            text: s.look.tones.text,
            dim: s.look.tones.dim,
            hint: s.look.tones.hint,
            error: (240, 110, 110, 255),
            accent: s.accent,
            on_accent: on(s.accent),
            fill: FILL,
        }
    }
}

const FILL: Rgba = (255, 255, 255, 30);

/// The paper of the doors by day.
const PAPER: Rgba = (243, 237, 222, 255);
/// In the evening a lamp stands behind it: this at half its height, and at its upper and lower end.
const LAMPLIT: Rgba = (104, 72, 42, 255);
const UNLIT: Rgba = (62, 41, 28, 255);

/// A red that reads on what is not quite dark.
const PALE_ERROR: Rgba = (255, 178, 168, 255);

/// What is written on the paper.
fn paper_ink(s: &Scene) -> Ink {
    let usual = ink(s);
    if usual.hc {
        return usual;
    }
    if s.evening {
        // (the lamplit paper is lighter than the grounds of the other designs, and warm; an accent for those may be too dark on it)
        let rgb = |c: Rgba| [c.0, c.1, c.2];
        let [r, g, b] = yggdrasil_conf::contrast::toward(rgb(usual.accent), &[rgb(LAMPLIT)], yggdrasil_conf::contrast::LINES);
        return Ink {
            over: false,
            text: (250, 241, 226, 255),
            dim: (235, 225, 211, 255),
            hint: (240, 231, 218, 255),
            error: PALE_ERROR,
            accent: (r, g, b, 255),
            on_accent: on((r, g, b, 255)),
            ..usual
        };
    }
    Ink {
        over: false,
        text: (42, 33, 30, 255),
        dim: (92, 78, 70, 255),
        hint: (92, 78, 70, 255),
        error: (165, 30, 36, 255),
        fill: (60, 40, 25, 30),
        ..usual
    }
}

/// Text and signs on the accent, outside high contrast.
pub fn on((r, g, b, _): Rgba) -> Rgba {
    let [r, g, b] = yggdrasil_conf::contrast::text_on([r, g, b]);
    (r, g, b, 255)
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

/// The accent moved toward white until it reads at 7:1 on black (and black text on it at 7:1 too), as Settings' high
/// contrast does for the egui apps.
pub fn readable_on_black((r, g, b, _): Rgba) -> Rgba {
    let [r, g, b] = yggdrasil_conf::contrast::toward([r, g, b], &[[0; 3]], 7.0);
    (r, g, b, 255)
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
    behind(pix, s, s.wall, dim);
}

/// A picture as the ground, black at `dim` over it.
fn behind(pix: &mut Pixmap, s: &Scene, wall: Option<&Pixmap>, dim: u8) {
    if s.look.high_contrast {
        pix.fill(Color::BLACK);
        return;
    }
    let same = |w: &&Pixmap| (w.width(), w.height()) == (pix.width(), pix.height());
    let opaque = |w: &&Pixmap| w.pixels().iter().fold(255, |a, p| a & p.alpha()) == 255;
    if let Some(w) = wall.filter(same).filter(opaque) {
        // (copied, in a tenth of the time, which pays for the shades behind the words)
        pix.data_mut().copy_from_slice(w.data());
    } else {
        let (r, g, b, _) = s.look.tones.ground;
        pix.fill(Color::from_rgba8(r, g, b, 255));
        if let Some(w) = wall {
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

fn avatar(pix: &mut Pixmap, s: &Scene, ink: &Ink, cx: f32, cy: f32, r: f32) {
    fill_circle(pix, cx, cy, r + 3.0, ink.or((255, 255, 255, 60), WHITE));
    #[cfg(test)]
    readable::tests::placed("(picture)", 0.0, (cx - r - 3.0, cy - r - 3.0, 2.0 * r + 6.0, 2.0 * r + 6.0));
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

/// The password field: dots, or a hint. In high contrast: black, outlined in white.
fn field(pix: &mut Pixmap, s: &Scene, ink: &Ink, (x, y, w, h): Area) {
    let text = if s.waiting { "Please wait…" } else { "Password" };
    let hint = Words { font: &s.fonts.regular, size: h * 0.36, x: x + h * 0.5, cy: y + h / 2.0, ink: ink.dim, text, least: SMALL };
    if ink.hc {
        fill_rounded(pix, x, y, w, h, h / 2.6, BLACK);
        draw::stroke_rounded(pix, (x + 1.0, y + 1.0, w - 2.0, h - 2.0), h / 2.6, 2.0, WHITE);
    } else {
        if ink.over {
            // (a bright spot can lie under the words alone)
            let dark = [(x, y, w, h), hint.area()].map(|r| readable::shade_for(pix, r, ink.dim, ink.fill.3, SMALL));
            fill_rounded(pix, x, y, w, h, h / 2.6, (0, 0, 0, dark[0].max(dark[1])));
        }
        fill_rounded(pix, x, y, w, h, h / 2.6, ink.fill);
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
        // (between the round corners: under them it would stick out)
        (false, focus) => {
            let color = (a.0, a.1, a.2, if focus { 200 } else { 60 });
            fill_rounded(pix, x + h / 2.6, y + h - 2.0, w - h / 1.3, 2.0, 1.0, color)
        }
        (true, true) => fill_rounded(pix, x + h / 4.0, y + h - 4.0, w - h / 2.0, 4.0, 2.0, a),
        (true, false) => {}
    }
}

/// What there is to say, in the designs that have it in the picture with the rest.
fn message(pix: &mut Pixmap, s: &Scene, ink: &Ink, said: &Said) {
    if !s.message.is_empty() {
        say_line(pix, &said.lines(&s.fonts.regular, s.message, if s.hint { ink.hint } else { ink.error }), ink);
    }
}

/// A place in the picture: x, y, w, h.
pub type Area = (f32, f32, f32, f32);

/// Where a design has what changes as somebody types, for `typed` to paint it over the rest.
pub struct Place {
    ink: Ink,
    pub field: Area,
    /// None: the field and the message are in the picture already.
    said: Option<Said>,
    /// The part of the picture they lie in begins here: Split's pane.
    left: f32,
}

/// The line under the field.
struct Said {
    at: Side,
    cy: f32,
    size: f32,
    /// It begins no further to the left than here, and is no longer than this: it gets smaller then.
    from: f32,
    room: f32,
    /// There is room for a second line under it, which comes first.
    two: bool,
    /// With nothing to say it says what the keys do: on the lock screen alone.
    help: bool,
}

impl Said {
    /// At `size`, with all the width of a picture `w` wide.
    fn new(at: Side, cy: f32, size: f32, w: f32) -> Said {
        Said { at, cy, size, from: 8.0, room: if let Side::Left(x) = at { w - 8.0 - x } else { w - 16.0 }, two: false, help: false }
    }

    /// `text` in one line, or in two.
    fn lines<'a>(&self, font: &'a ab_glyph::FontVec, text: &'a str, ink: Rgba) -> Vec<Words<'a>> {
        let room = self.room;
        let whole = fitting(font, self.size, text, room);
        let in_two = |size: f32| {
            let fits = |part: &str| draw::text_width(font, size, part) <= room;
            let (first, second) = text.rmatch_indices(' ').map(|(i, _)| text.split_at(i)).find(|(first, _)| fits(first))?;
            // (a dot between two things said is not needed where the line ends)
            let (first, second) = (first.trim_end_matches([' ', '\u{b7}']), second.trim_start_matches([' ', '\u{b7}']));
            fits(second).then(|| vec![first, second])
        };
        let sizes = std::iter::successors(Some(self.size), |size| Some(size * 0.96)).take_while(|size| self.two && *size > whole);
        let (size, lines) = sizes.filter_map(|size| Some((size, in_two(size)?))).next().unwrap_or_else(|| (whole, vec![text]));
        let line = |(i, text): (usize, &'a str)| {
            let long = draw::text_width(font, size, text);
            let x = match self.at {
                Side::Left(x) => x,
                Side::Middle(cx) => (cx - long / 2.0).min(self.from + room - long).max(self.from),
            };
            Words { font, size, x, cy: self.cy + i as f32 * 1.2 * size, ink, text, least: SMALL }
        };
        lines.into_iter().enumerate().map(line).collect()
    }
}

#[derive(Clone, Copy)]
enum Side {
    Left(f32),
    Middle(f32),
}

impl Place {
    /// All that `typed`, the keyboard's button and the keyboard paint lies in this part of a picture `w` x `h`.
    pub fn part(&self, w: f32, h: f32) -> Area {
        // (on a very low screen the shade behind what is said reaches further up than the field)
        let shade = self.said.as_ref().map_or(f32::MAX, |l| l.cy - l.size / 2.0 - (l.size * 1.6).max(24.0));
        let top = (self.field.1 - 8.0).min(shade).clamp(0.0, h).floor();
        (self.left, top, w - self.left, h - top)
    }

    /// Split's pane in a picture `w` x `h`; None: the design has none.
    pub fn pane(&self, w: f32, h: f32) -> Option<Area> {
        (self.left > 0.0).then_some((self.left, 0.0, w - self.left, h))
    }
}

/// Everything of a design but the field, what is said and the power buttons.
fn still(d: Design, pix: &mut Pixmap, s: &Scene) -> Place {
    let drawn = |ink, field| Place { ink, field, said: None, left: 0.0 };
    match d {
        Design::Characters => drawn(ink(s), characters(pix, s)),
        Design::Doors => drawn(paper_ink(s), doors(pix, s)),
        Design::Split => split(pix, s),
        Design::Classic => classic(pix, s),
        Design::Mist => mist(pix, s, false),
        Design::Zen => zen(pix, s),
        Design::Poster => poster(pix, s),
    }
}

/// The field and what is said, over `still`.
fn typed(pix: &mut Pixmap, s: &Scene, p: &Place) {
    let Some(said) = &p.said else { return };
    field(pix, s, &p.ink, p.field);
    let help = said.help && s.message.is_empty();
    let text = if help { "Press Enter to unlock, Escape to clear" } else { s.message };
    if text.is_empty() {
        return;
    }
    let ink = if help || s.hint { p.ink.hint } else { p.ink.error };
    say_line(pix, &said.lines(&s.fonts.regular, text, ink), &p.ink);
}

/// What is said under the field.
fn say_line(pix: &mut Pixmap, lines: &[Words], ink: &Ink) {
    if ink.over {
        readable::shade_behind(pix, &lines.iter().collect::<Vec<_>>());
    }
    lines.iter().for_each(|l| l.draw(pix));
}

/// The lock screen at rest: the wallpaper, sharp and whole, with the time and the date where the design has them, and nothing of the
/// sign-in.
pub fn rest(d: Design, pix: &mut Pixmap, s: &Scene) {
    match d {
        Design::Split => split_rest(pix, s),
        Design::Classic => classic_rest(pix, s),
        Design::Mist => drop(mist(pix, s, true)),
        Design::Zen => zen_rest(pix, s),
        // (these have none: `Design::rests`)
        Design::Poster | Design::Characters | Design::Doors => {}
    }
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
    let place = ground(d, pix, s, kb);
    over(pix, s, kb, &place)
}

/// The height a design has in a picture `w` x `h`: all of it, or what the keyboard leaves while it shows.
fn design_height(s: &Scene, kb: &osk::Keyboard, w: u32, h: u32) -> u32 {
    if kb.shown {
        (kb.area(w as f32, h as f32, s.look.text).1.floor() as u32).clamp(1, h)
    } else {
        h
    }
}

/// `paint_all`'s first part: what stays the same as somebody types.
pub fn ground(d: Design, pix: &mut Pixmap, s: &Scene, kb: &osk::Keyboard) -> Place {
    let (w, h) = (pix.width(), pix.height());
    let top = design_height(s, kb, w, h);
    let upper = (top < h).then(|| Pixmap::new(w, top)).flatten();
    let Some(mut upper) = upper else { return still(d, pix, s) };
    // (the keyboard lies under all of it)
    let place = Place { left: 0.0, ..still(d, &mut upper, s) };
    pix.data_mut()[..upper.data().len()].copy_from_slice(upper.data());
    place
}

/// Where the field of a design goes whose `ground` is its `rest` (Zen, without the keyboard); None: it is another picture.
pub fn place_on_rest(d: Design, s: &Scene, kb: &osk::Keyboard, w: u32, h: u32) -> Option<Place> {
    (d == Design::Zen && !kb.shown).then(|| zen_place(s, w as f32, h as f32))
}

/// `paint_all`'s second part, over the picture that `ground` painted: the field, what is said, the keyboard and its button.
pub fn over(pix: &mut Pixmap, s: &Scene, kb: &osk::Keyboard, place: &Place) -> Hits {
    let (w, h, k) = (pix.width(), pix.height(), s.look.text);
    let top = design_height(s, kb, w, h);
    let colours = keyboard_colours(&place.ink, &s.look.tones);
    let mut hits = Hits { design_h: top as f32, ..Default::default() };
    typed(pix, s, place);
    power_buttons(pix, s, top as f32);
    if kb.shown {
        let bg = place.ink.or(s.look.tones.ground, BLACK);
        if let Some(strip) = Rect::from_xywh(0.0, top as f32, w as f32, (h - top) as f32) {
            pix.fill_rect(strip, &flat(bg.0, bg.1, bg.2, 255), Transform::identity(), None);
        }
        hits.keys = kb.layout(w as f32, h as f32, k);
        osk::draw(pix, s.fonts, kb, &hits.keys, k, &colours);
    }
    hits.osk_button = osk::button_rect(place.field, w as f32, k);
    osk::draw_button(pix, hits.osk_button, kb.shown, &colours);
    hits
}

fn keyboard_colours(ink: &Ink, tones: &Tones) -> osk::Colours {
    let block = ink.or(at(tones.panel, 235), BLACK);
    // (the block is dark by day too, where the doors have the accent for light paper)
    let [r, g, b] = yggdrasil_conf::contrast::toward(
        [ink.accent.0, ink.accent.1, ink.accent.2],
        &[[block.0, block.1, block.2]],
        yggdrasil_conf::contrast::LINES,
    );
    let accent = (r, g, b, 255);
    osk::Colours { high_contrast: ink.hc, accent, on_accent: ink.or(on(accent), BLACK), block, button: (ink.fill, ink.text) }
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

/// Where the power buttons' room begins in a picture `w` x `h`, a gap before the first and above the row, also while one of them asks
/// its question, which is wider: what makes room for them stays where it is then.
fn power_reach(s: &Scene, w: f32, h: f32) -> Option<(f32, f32)> {
    let k = power_scale(&s.look);
    (0..s.power.len())
        .filter_map(|asks| {
            let labels: Vec<&str> = s.power.iter().enumerate().map(|(i, b)| if i == asks { b.question } else { b.label }).collect();
            let first = *power_layout(s.fonts, w, h, &labels, k).first()?;
            Some((first.0 - POWER_GAP, first.1 - POWER_GAP))
        })
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
}

fn power_buttons(pix: &mut Pixmap, s: &Scene, height: f32) {
    if s.power.is_empty() {
        return;
    }
    let labels: Vec<&str> = s.power.iter().map(PowerButton::says).collect();
    let ink = ink(s);
    let a = ink.accent;
    let k = power_scale(&s.look);
    let places = power_layout(s.fonts, pix.width() as f32, height, &labels, k);
    const VEIL: u8 = 26;
    // (over a bright picture as dark as their words need, all of them the same)
    let shade = |r: &Area| readable::shade_for(pix, *r, ink.text, VEIL, SMALL);
    let dark = if ink.hc { 0 } else { places.iter().map(shade).max().unwrap_or(0) };
    for (b, (x, y, w, h)) in s.power.iter().zip(places) {
        let fill = match (b.asking, ink.hc) {
            (true, false) => (a.0, a.1, a.2, 235),
            (true, true) => a,
            (false, false) => (255, 255, 255, VEIL),
            (false, true) => BLACK,
        };
        if s.characters.is_some() {
            // (or the characters behind it run into its word)
            fill_rounded(pix, x, y, w, h, h / 2.0, QUIET);
        } else if dark > 0 {
            fill_rounded(pix, x, y, w, h, h / 2.0, (0, 0, 0, dark));
        }
        fill_rounded(pix, x, y, w, h, h / 2.0, fill);
        if ink.hc && !b.asking {
            draw::stroke_rounded(pix, (x + 1.0, y + 1.0, w - 2.0, h - 2.0), (h - 2.0) / 2.0, 2.0, WHITE);
        }
        if b.focused {
            let (o, width) = if ink.hc { (5.0, 3.0) } else { (3.0, 2.0) };
            draw::stroke_rounded(pix, (x - o, y - o, w + 2.0 * o, h + 2.0 * o), (h + 2.0 * o) / 2.0, width, (a.0, a.1, a.2, 255));
        }
        let font = if b.asking { &s.fonts.bold } else { &s.fonts.regular };
        let tw = draw::text_width(font, POWER_TEXT * k, b.says());
        let color = if b.asking { ink.on_accent } else { ink.text };
        draw::draw_text(pix, font, POWER_TEXT * k, x + (w - tw) / 2.0, y + h / 2.0, color, b.says());
    }
}

/// How wide Split's pane is, and the clock and the date beside it. Where not even smaller ones have room there, the pane takes the whole
/// picture, and they stand in it.
fn beside_pane<'a>(s: &'a Scene, ink: &Ink, w: f32, h: f32) -> (f32, Option<Vec<Words<'a>>>) {
    let t = text_scale(s, h);
    let wide = (w * 0.34 * t).clamp(420.0 * t, 560.0 * t).min(w);
    // on a whole pixel: the 1-pixel edge at a fractional place trips tiny-skia's anti-aliasing (a debug assertion in
    // hairline_aa, found by the compositor's headless test at 1280x720), and a whole pixel is crisper anyway
    let left = (w - wide).round();
    let clock = split_clock(s, ink, w, h, left);
    (if clock.is_some() { left } else { 0.0 }, clock)
}

/// Split's clock with the date under it, at the bottom left, no further to the right than `end`; None: there is no room for them.
fn split_clock<'a>(s: &'a Scene, ink: &Ink, w: f32, h: f32, end: f32) -> Option<Vec<Words<'a>>> {
    let big = (h * 0.13).max(48.0);
    let small = (h * 0.028).max(16.0) * text_scale(s, h).min(1.5);
    let (bold, regular) = (&s.fonts.bold, &s.fonts.regular);
    let clock = |size, cy| Words { font: bold, size, x: 72.0 * h / 1080.0 + 8.0, cy, ink: ink.text, text: &s.time, least: LARGE };
    let date = |size, cy, text| Words {
        font: regular,
        size,
        x: 76.0 * h / 1080.0 + 8.0,
        cy,
        ink: ink.or(s.look.tones.date, HC_DIM),
        text,
        least: SMALL,
    };
    let mut lines =
        vec![clock(big, h - 64.0 * h / 1080.0 - big * 0.9), date(small, h - 64.0 * h / 1080.0 - big * 0.25 + 4.0, s.date.as_str())];
    // (as wide as any time is: the clock does not change its size or its place with the minute)
    let widest = at_widest(bold, &s.time);
    let long = |l: &Words| l.x + draw::text_width(l.font, l.size, if l.text == s.time { &widest } else { l.text });
    if end < w && lines.iter().any(|l| long(l) > end) {
        // narrow: nearer to the edge, the clock smaller and the date in two lines
        let x = lines[0].x.min(end * 0.08);
        let room = end * 0.94 - x;
        let (day, rest) = s.date.split_once(", ").unwrap_or(("", &s.date));
        let of_date = fitting(regular, fitting(regular, small, day, room), rest, room);
        let of_clock = fitting(bold, big, &widest, room);
        if of_date < LEAST.max(small * 0.6) || of_clock < 40.0 {
            return None;
        }
        let last = lines[1].cy;
        lines = vec![
            clock(of_clock, last - 1.9 * of_date - of_clock * 0.5),
            date(of_date, last - 1.2 * of_date, day),
            date(of_date, last, rest),
        ];
        lines.iter_mut().for_each(|l| l.x = x);
    }
    // above the power buttons, and not under the drop-downs
    let room = Room::of(s, w, h);
    let to = lines.iter().map(long).fold(0.0, f32::max);
    let (last, first) = (lines.last()?.letters(), Words { text: &widest, ..lines[0].clone() }.letters());
    let up = (last.1 + last.3 - room.floor(to)).max(0.0);
    let top = first.1 - up;
    lines.iter_mut().for_each(|l| l.cy -= up);
    (top >= room.ceiling(lines[0].x)).then_some(lines)
}

/// Split without its pane.
fn split_rest(pix: &mut Pixmap, s: &Scene) {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let ink = ink(s);
    background(pix, s, 0);
    shade_top_bottom(pix, s, 64, 115);
    // (as they are beside the pane, where they are, so that it comes in over the rest)
    if let Some(lines) = beside_pane(s, &ink, w, h).1.or_else(|| split_clock(s, &ink, w, h, w)) {
        readable::say(pix, &lines);
    }
}

fn split(pix: &mut Pixmap, s: &Scene) -> Place {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let ink = ink(s);
    let (px, clock) = beside_pane(s, &ink, w, h);
    if clock.is_some() {
        split_rest(pix, s);
    } else {
        background(pix, s, 0);
        shade_top_bottom(pix, s, 64, 115);
    }
    let sheet = split_sheet(s, &ink, (w, h), px, clock.is_none());
    // the panel: the wallpaper blurred and darkened, a dark wash over it, a thin edge on its left (high contrast: black, the
    // edge white)
    let pw = w - px;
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
        let (r, g, b, _) = s.look.tones.panel;
        let panel = Rect::from_xywh(px, 0.0, pw, h).unwrap();
        pix.fill_rect(panel, &flat(r, g, b, 150), Transform::identity(), None);
        // (darker over a bright picture: all that stands on it has to read, also in the field, which stays lighter than the panel)
        let (from, to) = sheet.column();
        let said = (px, from, pw, to - from);
        let dark = readable::shade_for(pix, said, ink.dim, ink.fill.3, SMALL);
        pix.fill_rect(panel, &flat(0, 0, 0, dark), Transform::identity(), None);
    }
    if px > 0.0 {
        let edge = ink.or((255, 255, 255, 36), WHITE);
        pix.fill_rect(Rect::from_xywh(px, 0.0, 1.0, h).unwrap(), &flat(edge.0, edge.1, edge.2, edge.3), Transform::identity(), None);
    }
    // who, and the field
    if let Some((cx, cy, r)) = sheet.face {
        avatar(pix, s, &ink, cx, cy, r - 3.0);
    }
    sheet.clock.iter().chain(&sheet.names).for_each(|l| l.draw(pix));
    Place { ink, field: sheet.field, said: Some(sheet.said), left: px }
}

/// What stands on Split's pane, which begins at `px`.
fn split_sheet<'a>(s: &'a Scene, ink: &Ink, (w, h): (f32, f32), px: f32, with_clock: bool) -> Sheet<'a> {
    let t = text_scale(s, h);
    let (regular, bold) = (&s.fonts.regular, &s.fonts.bold);
    let wide = (w * 0.34 * t).clamp(420.0 * t, 560.0 * t).min(w);
    // the field with the keyboard's button beside it stands in the middle of the pane, which may be the whole picture
    let across = wide - 112.0 * t;
    let left = px + (w - px - across) / 2.0;
    let button = osk::button_rect((0.0, 0.0, 0.0, 54.0 * t), f32::INFINITY, s.look.text);
    let field = across - button.0 - button.2;
    let line = |font, size, cy, ink, text| Words { font, size, x: left, cy, ink, text, least: SMALL };
    let mut usual = Sheet {
        clock: vec![],
        names: vec![
            line(regular, 17.0 * t, h / 2.0 - 52.0 * t, ink.dim, s.greeting.as_str()),
            line(bold, fitting(bold, 30.0 * t, s.user, w - room::EDGE - left), h / 2.0 - 18.0 * t, ink.text, s.user),
        ],
        face: Some((left + 42.0 * t, h / 2.0 - 130.0 * t, 42.0 * t + 3.0)),
        logo: None,
        field: (left, h / 2.0 + 26.0 * t, field, 54.0 * t),
        said: Said::new(Side::Left(left), h / 2.0 + 110.0 * t, 16.0 * t, w),
    };
    let room = Room::of(s, w, h);
    usual.keep_apart(s, &room);
    if !with_clock && room.holds(s, &usual) {
        return usual;
    }
    let mut rows = vec![
        Row { kind: Kind::Picture, high: 104.0, line: None },
        Row { kind: Kind::Greeting, high: 24.0, line: Some(line(regular, 17.0, 0.0, ink.dim, s.greeting.as_str())) },
        Row { kind: Kind::Name, high: 46.0, line: Some(line(bold, 30.0, 0.0, ink.text, s.user)) },
    ];
    if with_clock {
        rows.splice(0..0, clock_rows(s, ink, (h * 0.13).max(48.0), (h * 0.028).max(16.0) * t.min(1.5)));
    }
    let stack = Stack { rows, field: (field / t, 54.0), text: 16.0, scale: t, near: (Side::Left(left), usual.field.1) };
    let Some(mut sheet) = stack.put(s, (left, 0.0, w - left, h), &room) else { return usual };
    // smaller text has no shorter field: it still goes to where the pane's other margin begins
    let (x, y, short, high) = sheet.field;
    let button = osk::button_rect((0.0, 0.0, 0.0, high), f32::INFINITY, s.look.text);
    sheet.field.2 = short.max(left + across - button.0 - button.2 - x);
    if !room.holds(s, &sheet) {
        sheet.field = (x, y, short, high);
    }
    sheet
}

/// The clock and the date over a sign-in that stands by itself.
fn clock_rows<'a>(s: &'a Scene, ink: &Ink, big: f32, small: f32) -> [Row<'a>; 2] {
    let (ink, of_date) = (ink.text, ink.or(s.look.tones.date, HC_DIM));
    let time = Words { font: &s.fonts.bold, size: big, x: 0.0, cy: 0.0, ink, text: &s.time, least: LARGE };
    let date = Words { font: &s.fonts.regular, size: small, x: 0.0, cy: 0.0, ink: of_date, text: &s.date, least: SMALL };
    [Row { kind: Kind::Clock, high: 0.9 * big, line: Some(time) }, Row { kind: Kind::Clock, high: 1.9 * small, line: Some(date) }]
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

/// Classic's clock, on the wallpaper.
fn classic_rest(pix: &mut Pixmap, s: &Scene) {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let ink = ink(s);
    background(pix, s, 0);
    let line = |font, size: f32, cy, ink, text, least| Words {
        font,
        size,
        x: (w - draw::text_width(font, size, text)) / 2.0,
        cy,
        ink,
        text,
        least,
    };
    let k = h / 720.0;
    let clock = line(&s.fonts.bold, 104.0 * k, h * 0.26, ink.text, &s.time, LARGE);
    let date = line(&s.fonts.regular, 24.0 * k, h * 0.26 + 76.0 * k, ink.or(s.look.tones.date, HC_DIM), &s.date, SMALL);
    readable::say(pix, &[clock, date]);
}

fn classic(pix: &mut Pixmap, s: &Scene) -> Place {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let ink = ink(s);
    let t = text_scale(s, h);
    let [ground, clock, date, name] = s.look.tones.classic;
    let bg = ink.or(ground, BLACK);
    pix.fill(Color::from_rgba8(bg.0, bg.1, bg.2, 255));
    let f = s.fonts;
    let k = h / 720.0;
    let line = |font, size: f32, cy, ink, text, least| {
        let x = (w - draw::text_width(font, size, text)) / 2.0;
        Words { font, size, x, cy, ink, text, least }
    };
    let (clock, date, name) = (ink.or(clock, WHITE), ink.or(date, HC_DIM), ink.or(name, WHITE));
    let (fw, fh) = ((380.0 * k * t).min(w - 40.0), 52.0 * k * t);
    let (fx, fy) = ((w - fw) / 2.0, h * 0.58);
    let mut usual = Sheet {
        clock: vec![
            line(&f.bold, 104.0 * k, h * 0.26, clock, s.time.as_str(), LARGE),
            line(&f.regular, 24.0 * k, h * 0.26 + 76.0 * k, date, s.date.as_str(), SMALL),
        ],
        names: vec![line(&f.bold, fitting(&f.bold, 18.0 * k * t, s.user, w - 2.0 * room::EDGE), fy - 26.0 * k * t, name, s.user, SMALL)],
        face: None,
        logo: None,
        field: (fx, fy, fw, fh),
        said: Said::new(Side::Middle(w / 2.0), fy + fh + 34.0 * k * t, 16.0 * t, w),
    };
    let room = Room::of(s, w, h);
    usual.keep_apart(s, &room);
    let sheet = if room.holds(s, &usual) {
        usual
    } else {
        let k = k.max(1.0);
        let mut rows = Vec::from(clock_rows(s, &ink, 104.0 * k, 24.0 * k));
        for (row, ink) in rows.iter_mut().zip([clock, date]) {
            row.line.iter_mut().for_each(|l| l.ink = ink);
        }
        rows.push(Row { kind: Kind::Name, high: 34.0 * k, line: Some(line(&f.bold, 18.0 * k, 0.0, name, s.user, SMALL)) });
        let stack = Stack { rows, field: (380.0 * k, 52.0 * k), text: 16.0, scale: t, near: (Side::Middle(w / 2.0), fy) };
        stack.put(s, (0.0, 0.0, w, h), &room).unwrap_or(usual)
    };
    sheet.clock.iter().chain(&sheet.names).for_each(|l| l.draw(pix));
    Place { ink, field: sheet.field, said: Some(sheet.said), left: 0.0 }
}

/// Black over the whole width of the picture, `dark` from its upper edge to `to` (or from its lower edge up to there), and from there on
/// less and less over `soft` points.
fn band(pix: &mut Pixmap, to: f32, soft: f32, dark: u8, below: bool) {
    if dark == 0 {
        return;
    }
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let (whole, clear) = (Color::from_rgba8(0, 0, 0, dark), Color::from_rgba8(0, 0, 0, 0));
    let (from, long) = if below { (to - soft, h - to + soft) } else { (0.0, to + soft) };
    gradient(
        pix,
        0.0,
        from,
        w,
        long,
        (Point::from_xy(0.0, to), whole),
        (Point::from_xy(0.0, if below { to - soft } else { to + soft }), clear),
    );
}

/// The wallpaper out of focus and a little darker, the date and a large clock at the top, and who and the field at the bottom.
/// At `rest` only the wallpaper as it is, with the date and the clock where they stay.
fn mist(pix: &mut Pixmap, s: &Scene, rest: bool) -> Place {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let (mut ink, t) = (ink(s), text_scale(s, h));
    if !ink.hc {
        ink.error = PALE_ERROR;
    }
    if rest {
        background(pix, s, 0);
    } else {
        behind(pix, s, s.blurred.or(s.wall), 70);
        shade_top_bottom(pix, s, 60, 130);
    }
    let (regular, bold) = (&s.fonts.regular, &s.fonts.bold);
    // (on the login screen under its drop-downs)
    let drops = s.drops.1;
    let row = if drops > 0.0 { drops + POWER_GAP } else { 0.0 };
    // (no smaller than reads well, as long as the name, the field and the message have room)
    let k = (h / 900.0).max(((h - row) / (34.0 + 122.0 * t)).min(0.8)).clamp(0.5, 2.0);
    let (face, name, at_field, said) = (84.0 * k * t, 36.0 * k * t, 48.0 * k * t, 38.0 * k * t);
    let lower = name + at_field + said;
    let (date, clock) = (34.0 * t.min(1.5), 134.0);
    let upper = |k: f32| row.max(44.0 * k) + (date + clock + 16.0) * k;
    // (what the on-screen keyboard's button takes beside the field, osk.rs)
    let button = 48.0 * s.look.text.clamp(1.0, 2.5);
    let mut fw = (320.0 * k * t).min(w - 40.0 - 2.0 * button);
    // where the power buttons reach to the lower part it goes above them, or beside them when there is too little height for that
    let half = (fw / 2.0 + button).max(230.0 * k * t);
    let (mut cx, mut bottom, mut end) = (w / 2.0, h - 34.0 * k, w - 20.0);
    if let Some((left, above)) = power_reach(s, w, h) {
        let its = osk::button_rect((0.0, 0.0, fw, at_field), f32::INFINITY, s.look.text);
        // (the widest field that has room beside them)
        let room = left - (its.0 + its.2 - fw) - 20.0;
        let on_drops = above - lower < row;
        if cx + half <= left {
            end = left;
        } else if upper(k) + lower <= above || room < if on_drops { 80.0 } else { fw } {
            bottom = above;
        } else {
            fw = fw.min(room);
            (cx, end) = ((20.0 + room - fw / 2.0).min(cx), left);
        }
    }
    // with little height the picture is left out first, then the clock gets smaller, down to half its size, or is left out, and at last
    // the name
    let with_face = upper(k) + face + lower <= bottom;
    let fits = |free: f32| k.min(free / (44.0 + date + clock + 16.0)).min((free - row) / (date + clock + 16.0));
    let mut of_clock = fits(bottom - lower);
    if rest && of_clock < 0.5 {
        of_clock = fits(h);
    }
    let with_clock = of_clock >= 0.5;
    let y = bottom - said - at_field;
    let line = |font, size: f32, cy, ink, text, least| {
        let size = fitting(font, size, text, 2.0 * cx - 40.0);
        Words { font, size, x: cx - draw::text_width(font, size, text) / 2.0, cy, ink, text, least }
    };
    // (the drop-downs' words are as light as these)
    let mut dark = if ink.hc { 0 } else { readable::shade_for(pix, (0.0, 0.0, w, drops), s.look.tones.text, ink.fill.3, SMALL) };
    if !with_clock {
        band(pix, drops, h * 0.25, dark, false);
    } else {
        let k = of_clock;
        let top = row.max(44.0 * k);
        let day = line(regular, 22.0 * k * t.min(1.5), top + date * k / 2.0, ink.or(s.look.tones.date, HC_DIM), &s.date, SMALL);
        let time = line(bold, 128.0 * k, top + (date + clock / 2.0) * k, ink.text, &s.time, LARGE);
        if !ink.hc {
            for l in [&day, &time] {
                dark = dark.max(readable::shade_for(pix, l.area(), l.ink, 0, l.least));
            }
            band(pix, upper(k), h * 0.25, dark, false);
        }
        readable::say(pix, &[day, time]);
    }
    // under the field what there is to say, on the lock else what the keys do
    let at = (cx - fw / 2.0, y.max(0.0), fw, at_field);
    let mut below = Said {
        at: Side::Middle(cx),
        cy: at.1 + at_field + said / 2.0 + 2.0,
        size: 16.0 * k.max(0.9) * t,
        from: EDGE,
        room: end - EDGE,
        two: false,
        help: s.power.is_empty(),
    };
    if fitting(regular, below.size, room::longest(s), below.room) < LEAST {
        // (beside the power buttons: two lines that can be read, in the height of one)
        below = Said { cy: below.cy - 0.6 * LEAST, size: LEAST, two: true, ..below };
    }
    let place = |ink| Place { ink, field: at, said: Some(below), left: 0.0 };
    if rest {
        return place(ink);
    }
    if !ink.hc {
        // (as dark as an error needs, also when nothing is said: it does not get darker with a wrong password; and as the field needs,
        // which then stays lighter than what is around it)
        let from = (y - name).max(0.0);
        let to = if s.power.is_empty() { cx + half } else { w };
        let part = (cx - half, from, to - cx + half, h - from);
        let dark = [(ink.error, 0), (ink.dim, ink.fill.3)].map(|(c, veil)| readable::shade_for(pix, part, c, veil, SMALL));
        band(pix, from, h * 0.25, dark[0].max(dark[1]), true);
    }
    if y - name >= 0.0 {
        // (a long one moves aside where the power buttons are beside it)
        let size = fitting(bold, 19.0 * k * t, s.user, end - EDGE);
        let long = draw::text_width(bold, size, s.user);
        let x = (cx - long / 2.0).min(end - long).max(EDGE);
        readable::say(pix, &[Words { font: bold, size, x, cy: y - name / 2.0 - 2.0 * k, ink: ink.text, text: s.user, least: SMALL }]);
    }
    if with_face {
        avatar(pix, s, &ink, cx, y - name - face / 2.0, face / 2.0 - 7.0 * k * t);
    }
    place(ink)
}

/// Zen without its field.
fn zen_rest(pix: &mut Pixmap, s: &Scene) {
    background(pix, s, 90);
    shade_top_bottom(pix, s, 40, 90);
    readable::say(pix, &zen_sheet(s, pix.width() as f32, pix.height() as f32).clock);
}

fn zen(pix: &mut Pixmap, s: &Scene) -> Place {
    zen_rest(pix, s);
    zen_place(s, pix.width() as f32, pix.height() as f32)
}

fn zen_place(s: &Scene, w: f32, h: f32) -> Place {
    let Sheet { field, said, .. } = zen_sheet(s, w, h);
    Place { ink: ink(s), field, said: Some(said), left: 0.0 }
}

fn zen_sheet<'a>(s: &'a Scene, w: f32, h: f32) -> Sheet<'a> {
    let (ink, t, font) = (ink(s), text_scale(s, h), &s.fonts.regular);
    let line = |size: f32, cy, ink, text, least| {
        let x = (w - draw::text_width(font, size, text)) / 2.0;
        Words { font, size, x, cy, ink, text, least }
    };
    let (big, small) = (h * 0.1, (h * 0.024).max(15.0));
    let fw = (300.0 * t).min(w - 40.0);
    let mut usual = Sheet {
        clock: vec![
            line(big, h * 0.38, ink.text, s.time.as_str(), LARGE),
            line(small, h * 0.38 + h * 0.07, ink.dim, s.date.as_str(), SMALL),
        ],
        names: vec![],
        face: None,
        logo: None,
        field: ((w - fw) / 2.0, h * 0.58, fw, 44.0 * t),
        said: Said::new(Side::Middle(w / 2.0), h * 0.58 + 76.0 * t, 16.0 * t, w),
    };
    let room = Room::of(s, w, h);
    usual.keep_apart(s, &room);
    if room.holds(s, &usual) {
        return usual;
    }
    let mut rows = clock_rows(s, &ink, big.max(40.0), small);
    for (row, ink) in rows.iter_mut().zip([ink.text, ink.dim]) {
        row.line.iter_mut().for_each(|l| (l.font, l.ink) = (font, ink));
    }
    let near = (Side::Middle(w / 2.0), usual.field.1);
    Stack { rows: rows.into(), field: (300.0, 44.0), text: 16.0, scale: t, near }.put(s, (0.0, 0.0, w, h), &room).unwrap_or(usual)
}

fn poster(pix: &mut Pixmap, s: &Scene) -> Place {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let ink = ink(s);
    let t = text_scale(s, h);
    background(pix, s, 70);
    shade_top_bottom(pix, s, 50, 110);
    let day = Words { font: &s.fonts.regular, size: 0.0, x: 72.0, cy: h - 150.0 * t, ink: ink.dim, text: &s.date, least: SMALL };
    let small = (h * 0.022).max(14.0);
    let mut usual = Sheet {
        clock: vec![],
        names: vec![Words { size: small * t, ..day.clone() }],
        face: None,
        logo: None,
        field: (72.0, h - 110.0 * t, (340.0 * t).min(w - 144.0), 46.0 * t),
        said: Said::new(Side::Left(72.0), h - 40.0 * t, 16.0 * t, w),
    };
    let room = Room::of(s, w, h);
    usual.keep_apart(s, &room);
    let sheet = if room.holds(s, &usual) {
        usual
    } else {
        let rows = vec![Row { kind: Kind::Name, high: 2.0 * small, line: Some(Words { size: small, ..day }) }];
        let stack = Stack { rows, field: (340.0, 46.0), text: 16.0, scale: t, near: (Side::Left(72.0), usual.field.1) };
        stack.put(s, (0.0, 0.0, w, h), &room).unwrap_or(usual)
    };
    // the hour and the minutes, as large as the rest leaves room for
    let (hh, mm) = s.time.split_once(':').unwrap_or(("--", "--"));
    let (font, text_ink) = (&s.fonts.bold, ink.text);
    // (a shade for more than the hour needs: the accent under it stays one)
    let figure = |size: f32, cy: f32, text| {
        let x = w - 90.0 - draw::text_width(font, size, text);
        Words { font, size, x, cy, ink: text_ink, text, least: SMALL }
    };
    let full = h * 0.34;
    let sizes = std::iter::successors(Some(full), |size| Some(size * 0.97)).take_while(|size| *size > 40.0);
    // (where they are, else as near to it as there is room, a gap to the rest included)
    let places = sizes.flat_map(|size| (0..20).map(move |i| (size, h * (0.30 - 0.015 * i as f32), POWER_GAP))).skip(1);
    let mut places = std::iter::once((full, h * 0.30, 0.0)).chain(places);
    let taken = sheet.parts(s, w);
    // (as wide as any time is: they do not change their size with the minute)
    let widest = at_widest(font, hh);
    let fits = |&(size, top, gap): &(f32, f32, f32)| {
        let around = |(x, y, w, h): Area| (x - gap, y - gap, w + 2.0 * gap, h + 2.0 * gap);
        [top, top + size * 0.95].iter().all(|cy| room.fits(around(figure(size, *cy, &widest).letters()), &taken))
    };
    if let Some((size, top, _)) = places.find(fits) {
        let (hour, mut minutes) = (figure(size, top, hh), figure(size, top + size * 0.95, mm));
        readable::shade_behind(pix, &[&hour, &minutes]);
        minutes.ink = readable::lighter(pix, minutes.area(), ink.accent);
        hour.draw(pix);
        minutes.draw(pix);
    }
    readable::say(pix, &sheet.names);
    Place { ink, field: sheet.field, said: Some(sheet.said), left: 0.0 }
}

/// The size at which `text` takes no more than `room`, `size` at most.
fn fitting(font: &ab_glyph::FontVec, size: f32, text: &str, room: f32) -> f32 {
    size.min(size * room / draw::text_width(font, size, text).max(1.0))
}

/// A time or a date with the widest figure in the place of each: no other one takes more room.
fn at_widest(font: &ab_glyph::FontVec, time: &str) -> String {
    let wide = |c: &char| draw::text_width(font, 100.0, c.encode_utf8(&mut [0; 4]));
    let widest = ('0'..='9').max_by(|a, b| wide(a).total_cmp(&wide(b))).unwrap_or('0');
    time.chars().map(|c| if c.is_ascii_digit() { widest } else { c }).collect()
}

/// A ground of colour `c`, whole within its corners of radius `r`, and fainter and fainter over the `wide` pixels around it. Pixel by
/// pixel: many layers over each other took most of the picture's time, which every typed letter needs again.
fn soft_ground(pix: &mut Pixmap, (x, y, w, h): Area, r: f32, wide: f32, c: Rgba) {
    let shade = |alpha: f32| [c.0, c.1, c.2, 255].map(|v| (f32::from(v) * alpha).round() as u8);
    let shades: Vec<[u8; 4]> = (0..=256).map(|i| shade(1.0 - 0.026f32.powf(1.0 - i as f32 / 256.0))).collect();
    let across = |at: u32, from: f32, long: f32| (at as f32 + 0.5 - from - long / 2.0).abs() - long / 2.0 + r;
    // (on a very narrow screen there may be nothing of it)
    let part = |from: f32, long: f32, all: u32| {
        let end = ((from + long + wide).ceil() as usize).min(all as usize);
        ((from - wide).max(0.0) as usize).min(end)..end
    };
    let (width, columns, rows) = (pix.width() as usize, part(x, w, pix.width()), part(y, h, pix.height()));
    for row in rows {
        let down = across(row as u32, y, h);
        let line = &mut pix.data_mut()[row * width * 4..][..width * 4];
        for (i, d) in line.as_chunks_mut::<4>().0[columns.clone()].iter_mut().enumerate() {
            let side = across((columns.start + i) as u32, x, w);
            let out = if side > 0.0 && down > 0.0 { side.hypot(down) } else { side.max(down) } - r;
            if out <= 0.0 {
                *d = shade(1.0);
            } else if out < wide {
                rain::over(d, &shades[(out / wide * 256.0) as usize]);
            }
        }
    }
}

/// The ground of what is written among the falling characters.
const QUIET: Rgba = (5, 3, 10, 255);

/// The falling characters, and in the middle a quiet dark ground with the logo, the clock and the field: they fade out toward it.
fn characters(pix: &mut Pixmap, s: &Scene) -> Area {
    // (what the on-screen keyboard's button takes beside the field, osk.rs)
    let button = 48.0 * s.look.text.clamp(1.0, 2.5);
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let (ink, t) = (ink(s), text_scale(s, h));
    let extra = s.characters;
    let ground = ink.or(QUIET, BLACK);
    let colour = |(r, g, b, a): Rgba| Color::from_rgba8(r, g, b, a);
    if ink.hc {
        pix.fill(colour(ground));
    } else if s.falling {
        pix.fill(Color::TRANSPARENT);
    } else {
        pix.fill(colour((ground.2, ground.1, ground.0, 255))); // (they are in the buffer's order of bytes)
        if let Some(atlas) = extra.and_then(|e| e.atlas.as_ref()) {
            let size = (pix.width(), pix.height());
            rain::Rain::new(atlas, size, 1).draw(atlas, pix.data_mut(), size, None);
        }
        for p in pix.pixels_mut() {
            *p = tiny_skia::PremultipliedColorU8::from_rgba(p.blue(), p.green(), p.red(), p.alpha()).unwrap_or(*p);
        }
    }
    // from top to bottom, each part with the room above it
    // (no smaller than reads well, as long as there is room for all but the logo)
    let k = (h / 900.0).clamp(0.5, 1.6).max(0.8f32.min(h / (164.0 + 184.0 * t)));
    let pad = 30.0 * k;
    let (time, date, name, at_field, said) = (104.0 * k, 34.0 * k * t, 58.0 * k * t, 50.0 * k * t, 42.0 * k * t);
    let texts = time + date + name + at_field + said;
    // (the logo gives way first, and the clock next: the field is always there)
    let logo = extra.and_then(|e| e.logo.as_ref()).filter(|_| texts + 2.0 * pad + 120.0 * k <= h);
    let logo_h = if logo.is_some() { 120.0 * k } else { 0.0 };
    let fw = (330.0 * k * t).min(w - 40.0 - 2.0 * button);
    let cw = (fw + 2.0 * pad + 96.0 * k * t).min(w);
    let ch = (logo_h + texts + 2.0 * pad).min(h);
    let top = (h - ch) / 2.0;
    // (as far as the power buttons, when it is so high that what is said comes beside them)
    let labels: Vec<&str> = s.power.iter().map(PowerButton::says).collect();
    let end = match power_layout(s.fonts, w, h, &labels, power_scale(&s.look)).first() {
        Some(first) if top + ch - pad > first.1 - POWER_GAP => first.0 - POWER_GAP,
        _ => w,
    };
    let cx = (w / 2.0).min(end - button - fw / 2.0).max(20.0 + fw / 2.0);
    let across = cw - 2.0 * pad;
    let line = |font, size: f32, cy, ink, text, least| {
        let size = fitting(font, size, text, across);
        Words { font, size, x: cx - draw::text_width(font, size, text) / 2.0, cy, ink, text, least }
    };
    // (as high as its light part: around the logo is a faint glow, which may reach under the clock)
    let logo = logo.map(|l| {
        let light = l.pixels().chunks(l.width() as usize).map(|row| row.iter().any(|p| p.red().max(p.green()).max(p.blue()) > 120));
        let rows: Vec<usize> = light.enumerate().filter(|(_, light)| *light).map(|(i, _)| i).collect();
        (l, rows.first().map_or(0, |r| *r) as f32, rows.last().map_or(l.height() as usize, |r| r + 1) as f32)
    });
    let logo_at = |(l, from, to): (&Pixmap, f32, f32), cx: f32, y: f32, high: f32, across: f32| {
        let sc = (high / (to - from)).min(across / l.width() as f32);
        (sc, (cx - l.width() as f32 * sc / 2.0, y, l.width() as f32 * sc, (to - from) * sc))
    };
    let mut y = top + pad + logo_h;
    // (with little height the clock is what is left out)
    let mut clock = vec![];
    if y + texts <= h {
        clock.push(line(&s.fonts.bold, 88.0 * k, y + time / 2.0, ink.text, s.time.as_str(), LARGE));
        clock.push(line(&s.fonts.regular, 19.0 * k * t, y + time + date / 2.0, ink.dim, s.date.as_str(), SMALL));
        y += time + date;
    }
    let at = (cx - fw / 2.0, y + name, fw, at_field);
    let longest = cw.min(2.0 * (end - cx)).min(2.0 * cx - 20.0);
    let said = Said {
        from: cx - longest / 2.0,
        room: longest,
        ..Said::new(Side::Middle(cx), at.1 + at.3 + said / 2.0 + 2.0, 16.0 * k.max(0.9) * t, w)
    };
    let names = vec![line(&s.fonts.bold, 18.0 * k * t, y + name - 20.0 * k * t, ink.text, s.user, SMALL)];
    let usual =
        Sheet { clock, names, face: None, logo: logo.map(|l| logo_at(l, cx, top + pad, logo_h - 16.0 * k, across).1), field: at, said };
    let room = Room::of(s, w, h);
    let (sheet, on) = if room.now(s).holds(s, &usual) {
        (usual, (cx - cw / 2.0, top, cw, ch))
    } else {
        let k = k.max(0.9);
        let mut rows = Vec::from(clock_rows(s, &ink, 88.0 * k, 19.0 * k * t.min(1.5)));
        if logo.is_some() {
            rows.insert(0, Row { kind: Kind::Picture, high: 110.0 * k / t, line: None });
        }
        // (in its full size: the stack makes a long one fit)
        let name = Words { size: 18.0 * k, ..line(&s.fonts.bold, 18.0 * k, 0.0, ink.text, s.user, SMALL) };
        rows.push(Row { kind: Kind::Name, high: 36.0 * k, line: Some(name) });
        let stack = Stack { rows, field: (330.0 * k, 50.0 * k), text: 16.0, scale: t, near: (Side::Middle(w / 2.0), at.1) };
        match stack.put(s, (0.0, 0.0, w, h), &room) {
            None => (usual, (cx - cw / 2.0, top, cw, ch)),
            Some(mut sheet) => {
                let (from, to) = sheet.column();
                let top = sheet.face.map_or(from, |f| f.1 - f.2).min(from);
                sheet.logo = sheet.face.take().zip(logo).map(|((cx, cy, r), l)| logo_at(l, cx, cy - r, 2.0 * r, across).1);
                let to = to + sheet.said.size * if sheet.said.two { 3.1 } else { 1.9 };
                // (as wide as what stands on it: a long name is wider than the field)
                let field = (sheet.field.0, sheet.field.0 + sheet.field.2);
                let ends = sheet.clock.iter().chain(&sheet.names).map(Words::letters).map(|(x, _, wide, _)| (x, x + wide));
                let (left, right) = ends.fold(field, |a, b| (a.0.min(b.0), a.1.max(b.1)));
                let on = (left - pad, top - pad, right - left + 2.0 * pad, to - top + 2.0 * pad);
                (sheet, on)
            }
        }
    };
    if !ink.hc {
        soft_ground(pix, on, 24.0 * k, 90.0 * k, ground);
    }
    if let (Some((l, from, _)), Some(at)) = (logo, sheet.logo) {
        let sc = at.2 / l.width() as f32;
        let paint = PixmapPaint { quality: FilterQuality::Bicubic, ..Default::default() };
        let place = Transform::from_scale(sc, sc).post_translate(at.0, at.1 - from * sc);
        pix.draw_pixmap(0, 0, l.as_ref(), &paint, place, None);
        #[cfg(test)]
        readable::tests::placed("(logo)", 0.0, at);
    }
    sheet.clock.iter().chain(&sheet.names).for_each(|l| l.draw(pix));
    field(pix, s, &ink, sheet.field);
    message(pix, s, &ink, &sheet.said);
    sheet.field
}

/// The parts of the paper doors in a picture this size: they slide away when the right password was typed (opening.rs).
pub struct Doors {
    /// The leaf that carries the clock and the field, at the right (the login screen has its drop-downs at the top left), and the
    /// narrow one at the left edge (none on a narrow screen).
    pub wide: Area,
    pub narrow: Option<Area>,
}

/// The beam above, and the floor boards below.
fn beam_and_floor(h: f32) -> (f32, f32) {
    ((h * 0.045).max(16.0).round(), (h * 0.10).max(40.0).round())
}

impl Doors {
    pub fn of(w: f32, h: f32, t: f32) -> Doors {
        let (beam, floor) = beam_and_floor(h);
        let (y, dh) = (beam, h - beam - floor);
        let wide = (w * 0.34 * t).clamp(420.0 * t, 560.0 * t).min(w).round();
        let narrow = (w * 0.075).round();
        // (some of the wallpaper is always to be seen between the two)
        let other = (w - wide > 5.0 * narrow).then_some((0.0, y, narrow, dh));
        Doors { wide: (w - wide, y, wide, dh), narrow: other }
    }
}

fn block(pix: &mut Pixmap, (x, y, w, h): Area, c: Rgba) {
    if let Some(r) = Rect::from_xywh(x.round(), y.round(), w.round(), h.round()) {
        pix.fill_rect(r, &flat(c.0, c.1, c.2, c.3), Transform::identity(), None);
    }
}

const WOOD: Rgba = (74, 51, 38, 255);
const DARK_WOOD: Rgba = (44, 30, 23, 255);

/// One leaf: paper in a wooden frame, with a lattice of fine strips above and below `quiet` (the part, from its top, that is written on).
fn leaf(pix: &mut Pixmap, s: &Scene, (x, y, w, h): Area, quiet: Option<(f32, f32)>) {
    let frame = (h * 0.014).clamp(8.0, 18.0).round();
    if s.look.high_contrast {
        block(pix, (x, y, w, h), BLACK);
        draw::stroke_rounded(pix, (x + 1.0, y + 1.0, w - 2.0, h - 2.0), 0.0, 2.0, WHITE);
        return;
    }
    block(pix, (x, y, w, h), if s.evening { DARK_WOOD } else { WOOD });
    let (px, py, pw, ph) = (x + frame, y + frame, w - 2.0 * frame, h - 2.0 * frame);
    if s.evening {
        let (at, c) = (|y: f32| Point::from_xy(0.0, y), |c: Rgba| Color::from_rgba8(c.0, c.1, c.2, c.3));
        let half = (ph / 2.0).round();
        gradient(pix, px, py, pw, half, (at(py), c(UNLIT)), (at(py + half), c(LAMPLIT)));
        gradient(pix, px, py + half, pw, ph - half, (at(py + half), c(LAMPLIT)), (at(py + ph), c(UNLIT)));
    } else {
        block(pix, (px, py, pw, ph), PAPER);
    }
    // a shoji's strips: cells a little higher than wide, four beside each other in the wide leaf
    let strip = if s.evening { (38, 27, 20, 255) } else { (150, 118, 92, 255) };
    let columns = (pw / 130.0).round().max(1.0);
    let rows = (ph / (pw / columns * 1.05)).round().max(1.0);
    let cell = ph / rows;
    let (from, to) = quiet.map_or((ph, ph), |(a, b)| ((a / cell).floor().max(0.0) * cell, ph - ((ph - b) / cell).floor().max(0.0) * cell));
    for (top, bottom) in [(0.0, from), (to, ph)] {
        if bottom - top < 1.0 {
            continue;
        }
        for c in 1..columns as u32 {
            block(pix, (px + pw * c as f32 / columns - 1.0, py + top, 2.0, bottom - top), strip);
        }
        let mut row = top;
        while row <= bottom + 0.5 {
            // (the frame is there at the leaf's own ends)
            if row > 0.5 && row < ph - 0.5 {
                block(pix, (px, py + row - 1.0, pw, 2.0), strip);
            }
            row += cell;
        }
    }
}

/// Paper doors that stand open to the wallpaper, as to a garden: a beam above, floor boards below. What is written stands on the paper
/// of the right one, which is plain there. Rectangles only, so that it costs little.
fn doors(pix: &mut Pixmap, s: &Scene) -> Area {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let (ink, t) = (paper_ink(s), text_scale(s, h));
    outside(pix, s);
    let parts = Doors::of(w, h, t);
    if !ink.hc {
        shades(pix, &parts);
    }
    leaves(pix, s, &parts, &ink, t)
}

/// What the doors stand open to: the wallpaper, the beam above it and the floor boards.
fn outside(pix: &mut Pixmap, s: &Scene) {
    background(pix, s, 0);
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let (beam, floor) = beam_and_floor(h);
    if !s.look.high_contrast {
        block(pix, (0.0, 0.0, w, beam), DARK_WOOD);
        block(pix, (0.0, h - floor, w, floor), WOOD);
        // three boards, and the groove that the doors run in
        for i in 0..3 {
            block(pix, (0.0, h - floor + floor * i as f32 / 3.0, w, 2.0), DARK_WOOD);
        }
    }
}

/// How far the doors' shadow falls on what lies outside.
fn shade(h: f32) -> f32 {
    (h * 0.02).max(10.0).round()
}

fn shades(pix: &mut Pixmap, parts: &Doors) {
    let wide = shade(pix.height() as f32);
    let (to, y, _, h) = parts.wide;
    let from = parts.narrow.map(|n| (n.2, 110, 0));
    for (x, a, b) in [Some((to - wide, 0, 110)), from].into_iter().flatten() {
        let at = |x: f32| Point::from_xy(x, 0.0);
        let ends = ((at(x), Color::from_rgba8(0, 0, 0, a)), (at(x + wide), Color::from_rgba8(0, 0, 0, b)));
        gradient(pix, x, y, wide, h, ends.0, ends.1);
    }
}

/// One of the paper doors with its shadow, and where it stands.
pub type DoorPicture = ((u32, u32), Pixmap);

/// The paper doors for opening them, as `paint_all` draws them without the on-screen keyboard: what they stand open to, and each.
pub fn doors_apart(s: &Scene, w: u32, h: u32) -> Option<(Pixmap, Vec<DoorPicture>)> {
    let (mut rest, mut all) = (Pixmap::new(w, h)?, Pixmap::new(w, h)?);
    outside(&mut rest, s);
    let t = text_scale(s, h as f32);
    let parts = Doors::of(w as f32, h as f32, t);
    shades(&mut all, &parts);
    let ink = paper_ink(s);
    let field = leaves(&mut all, s, &parts, &ink, t);
    osk::draw_button(&mut all, osk::button_rect(field, w as f32, s.look.text), false, &keyboard_colours(&ink, &s.look.tones));
    let wide = shade(h as f32) as u32;
    let (top, high) = (parts.wide.1 as u32, parts.wide.3 as u32);
    let cut = |x: u32, to: u32| Some(((x, top), all.clone_rect(tiny_skia::IntRect::from_xywh(x as i32, top as i32, to - x, high)?)?));
    let mut leaves = vec![cut((parts.wide.0 as u32).saturating_sub(wide), w)?];
    if let Some(n) = parts.narrow {
        leaves.push(cut(0, n.2 as u32 + wide)?);
    }
    Some((rest, leaves))
}

/// The doors themselves, and what is written on the wide one, around its middle.
fn leaves(pix: &mut Pixmap, s: &Scene, parts: &Doors, ink: &Ink, t: f32) -> Area {
    let h = pix.height() as f32;
    let free = Room::of(s, pix.width() as f32, h);
    let (x, top, lw, lh) = parts.wide;
    let clock = (h * 0.11).clamp(44.0, 150.0);
    let margin = 56.0 * t.min(lw / 420.0);
    let (left, room) = (x + margin, lw - 2.0 * margin);
    // (what is written has this much above its middle and below it: with little height it goes down, then the time takes the greeting's
    // place, and at last only the name is left above the field)
    let (above, below) = (200.0 * t + clock * 1.35, 135.0 * t);
    let small = lh < above + below;
    let mid = top + if small { lh / 2.0 } else { above.max(lh / 2.0) };
    let clock_y = mid - 190.0 * t - clock * 0.75;
    let (regular, bold) = (&s.fonts.regular, &s.fonts.bold);
    let line = |font, size: f32, x: f32, cy, ink, text, least| {
        let size = fitting(font, size, text, left + room - x);
        Words { font, size, x, cy, ink, text, least }
    };
    // (with a time in it: in a size that does not change with the minute)
    let timed = |font, size: f32, x: f32, cy, ink, text, least| {
        let size = fitting(font, size, &at_widest(font, text), left + room - x);
        Words { font, size, x, cy, ink, text, least }
    };
    let low = lh / 2.0 < 140.0 * t;
    let (beside, name_y, said_y) =
        if low { (left, mid - 42.0 * t, mid + 50.0 * t) } else { (left + 88.0 * t, mid - 78.0 * t, mid + 62.0 * t) };
    let over = if small { format!("{}  {}", s.time, s.date) } else { s.greeting.clone() };
    let mut names = vec![line(bold, 26.0 * t, beside, name_y, ink.text, s.user, SMALL)];
    if !low {
        names.insert(0, timed(regular, 16.0 * t, beside, mid - 108.0 * t, ink.dim, over.as_str(), SMALL));
    }
    let usual = Sheet {
        clock: if small {
            vec![]
        } else {
            vec![
                timed(bold, clock, left, clock_y, ink.text, s.time.as_str(), LARGE),
                line(regular, 19.0 * t, left, clock_y + clock * 0.72, ink.dim, s.date.as_str(), SMALL),
            ]
        },
        names,
        face: (!low).then_some((left + 36.0 * t, mid - 92.0 * t, 36.0 * t + 3.0)),
        logo: None,
        // (the on-screen keyboard's button stands beside it, on the paper too)
        field: (left, mid - 22.0 * t, room - 48.0 * t, 54.0 * t),
        said: Said { room, ..Said::new(Side::Left(left), said_y, 16.0 * t, 0.0) },
    };
    // (beside the picture is less room for a long name than under it)
    let long = usual.names.last().is_some_and(|l| l.size < room::LEAST);
    let (sheet, quiet) = if !long && free.holds(s, &usual) {
        (usual, if small { (0.0, lh) } else { (clock_y - clock * 0.6 - top, mid + below - top) })
    } else {
        let mut rows = Vec::from(clock_rows(s, ink, clock, 19.0 * t.min(1.5)));
        rows[1].line.iter_mut().for_each(|l| l.ink = ink.dim);
        let line = |font, size, ink, text| Some(Words { font, size, x: 0.0, cy: 0.0, ink, text, least: SMALL });
        rows.push(Row { kind: Kind::Greeting, high: 24.0, line: line(regular, 16.0, ink.dim, s.greeting.as_str()) });
        rows.push(Row { kind: Kind::Name, high: 42.0, line: line(bold, 26.0, ink.text, s.user) });
        let stack = Stack { rows, field: (room / t - 48.0, 54.0), text: 16.0, scale: t, near: (Side::Left(left), usual.field.1) };
        // (within the frame)
        (stack.put(s, (x + 26.0, top + 20.0, lw - 52.0, lh - 40.0), &free).unwrap_or(usual), (0.0, lh))
    };
    leaf(pix, s, parts.wide, Some(quiet));
    if let Some(n) = parts.narrow {
        leaf(pix, s, n, None);
    }
    if let Some((cx, cy, r)) = sheet.face {
        avatar(pix, s, ink, cx, cy, r - 3.0);
    }
    sheet.clock.iter().chain(&sheet.names).for_each(|l| l.draw(pix));
    field(pix, s, ink, sheet.field);
    message(pix, s, ink, &sheet.said);
    sheet.field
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
    let p = PathBuf::from(yggdrasil_conf::conffile::text(&yggdrasil_conf::dirs::config().join("wallpaper")).trim());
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

/// Now, in the user's time zone.
fn now() -> libc::tm {
    // tzset: glibc keeps the zone it first read; this notices a new /etc/localtime (the time zone changed)
    unsafe extern "C" {
        fn tzset();
    }
    // (not time(2), which can still give the second before when a timer has just fired on the full minute)
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Realtime).tv_sec as libc::time_t;
    // SAFETY: tm is plain numbers, and localtime_r fills it in
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tzset();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}

/// The time ("14:05") and the date as the region writes it ("Friday, October 16, 2026" or "Friday, 16 October 2026"), in the user's
/// time zone.
pub fn clock_text() -> (String, String) {
    clock_words(&now(), yggdrasil_conf::dates::long())
}

fn clock_words(tm: &libc::tm, date: &str) -> (String, String) {
    let fmt = |f: &std::ffi::CStr| -> String {
        let mut buf = [0u8; 96];
        // SAFETY: strftime writes no more than it is given room for
        let n = unsafe { libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), f.as_ptr(), tm) };
        String::from_utf8_lossy(&buf[..n]).into_owned()
    };
    (fmt(c"%H:%M"), fmt(&std::ffi::CString::new(date).unwrap_or_default()))
}

pub fn current_hour() -> u32 {
    now().tm_hour as u32
}

/// The desktop's accent colour (Settings > Appearance), else the operating system's default (its branding), else Yggdrasil's: for the lock
/// screen's design D, or for a dark ground, which the login screen, the start messages and every design but the doors by day have whatever
/// the style is.
pub fn accent(d: Option<Design>) -> Rgba {
    accent_of(&yggdrasil_conf::appearance::load(), d)
}

fn accent_of(look: &yggdrasil_conf::appearance::Appearance, d: Option<Design>) -> Rgba {
    let [r, g, b] = look.accent_on(look.dark || d != Some(Design::Doors));
    (r, g, b, 255)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A design without the keyboard's button; where its field is.
    fn paint(d: Design, pix: &mut Pixmap, s: &Scene) -> Area {
        let place = still(d, pix, s);
        typed(pix, s, &place);
        power_buttons(pix, s, pix.height() as f32);
        place.field
    }

    /// (what the falling characters ask for on a screen 64 points wide at 250 % text)
    #[test]
    fn a_ground_that_lies_beside_the_picture_is_left_out() {
        let mut pix = Pixmap::new(64, 48).unwrap();
        soft_ground(&mut pix, (128.0, 0.0, -192.0, 48.0), 19.0, 72.0, QUIET);
        assert!(pix.data().iter().all(|b| *b == 0));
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
            drops: (0.0, 0.0),
            field_focus: true,
            look,
            characters: None,
            falling: false,
            evening: true,
        };
        paint(Design::Split, &mut pix, &scene);
        pix
    }

    #[test]
    fn an_account_without_a_picture_gets_its_initials_or_a_person_and_a_picture_shows() {
        let Some(fonts) = Fonts::for_tests() else { return };
        // where Split puts the picture at 1280x720: the panel is 435 wide at the right, the circle 42 across its middle
        let (cx, cy) = ((1280.0f32 - 1280.0 * 0.34).round() as u32 + 56 + 42, 360 - 130);
        let at = |p: &Pixmap, x: u32, y: u32| {
            let c = p.pixel(x, y).unwrap();
            (c.red(), c.green(), c.blue())
        };
        let accent = (40, 160, 120);
        let [r, g, b] = yggdrasil_conf::contrast::INK;
        // the initials on the accent: the accent left of the letters and above them, near-black (it reads better on this one than
        // white does) in them somewhere
        let p = split_with(&fonts, None, Some("EU"), Look::default());
        assert_eq!(at(&p, cx - 34, cy), accent);
        assert_eq!(at(&p, cx, cy - 32), accent);
        assert!((cx - 20..cx + 20).any(|x| at(&p, x, cy) == (r, g, b)), "the letters are drawn");
        // no letters: a person, head and shoulders, on the accent
        let p = split_with(&fonts, None, None, Look::default());
        assert_eq!(at(&p, cx, cy - 9), (r, g, b), "the head");
        assert_eq!(at(&p, cx, cy + 32), (r, g, b), "the shoulders");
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
        let Some(fonts) = Fonts::for_tests() else { return };
        for (_, d) in ALL {
            for look in [Look::default(), Look { text: 1.5, high_contrast: true, ..Look::default() }] {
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
                        drops: (0.0, 0.0),
                        field_focus: true,
                        look,
                        characters: None,
                        falling: false,
                        evening: true,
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
            assert!(yggdrasil_conf::contrast::ratio([r.0, r.1, r.2], [0; 3]) >= 7.0, "{a:?} became {r:?}");
        }
        assert_eq!(readable_on_black((250, 250, 250, 255)), (250, 250, 250, 255), "bright enough already");
        assert_eq!(
            Look::of(&yggdrasil_conf::greeter::Access { text_scale: 150, high_contrast: true, ..Default::default() }),
            Look { text: 1.5, high_contrast: true, ..Look::default() }
        );
    }

    #[test]
    fn high_contrast_and_bigger_text_change_the_sign_in() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let at = |p: &Pixmap, x: u32, y: u32| {
            let c = p.pixel(x, y).unwrap();
            (c.red(), c.green(), c.blue())
        };
        let p = split_with(&fonts, None, Some("EU"), Look { text: 1.5, high_contrast: true, ..Look::default() });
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

    fn usual(fonts: &Fonts, look: Look) -> Scene<'_> {
        Scene {
            fonts,
            user: "example",
            dots: 4,
            waiting: false,
            message: "Wrong password",
            hint: false,
            time: "23:58".into(),
            date: "Wednesday, September 30, 2026".into(),
            greeting: "Good afternoon,".into(),
            wall: None,
            blurred: None,
            avatar: None,
            initials: Some("E"),
            accent: (40, 160, 120, 255),
            power: &[],
            drops: (0.0, 0.0),
            field_focus: true,
            look,
            characters: None,
            falling: false,
            evening: false,
        }
    }

    #[test]
    fn the_line_under_the_field_stays_between_its_round_corners() {
        let Some(fonts) = Fonts::for_tests() else { return };
        for field_focus in [true, false] {
            let s = Scene { field_focus, ..usual(&fonts, Look::default()) };
            let (mut drawn, mut shape) = (Pixmap::new(300, 80).unwrap(), Pixmap::new(300, 80).unwrap());
            field(&mut drawn, &s, &ink(&s), (10.0, 10.0, 280.0, 54.0));
            fill_rounded(&mut shape, 10.0, 10.0, 280.0, 54.0, 54.0 / 2.6, BLACK);
            let outside = drawn.pixels().iter().zip(shape.pixels()).filter(|(d, s)| d.alpha() > 0 && s.alpha() == 0).count();
            assert_eq!(outside, 0, "focus {field_focus}");
        }
    }

    /// Copied or drawn, the wallpaper is the same to the last point, also one that is see-through in places.
    #[test]
    fn a_wallpaper_is_copied_as_it_would_be_drawn() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let mut wall = Pixmap::new(64, 40).unwrap();
        for (i, p) in wall.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p.copy_from_slice(&[(i * 7) as u8, (i * 13) as u8, (i * 29) as u8, 255]);
        }
        let mut seen_through = wall.clone();
        seen_through.pixels_mut()[70] = tiny_skia::PremultipliedColorU8::from_rgba(20, 10, 0, 100).unwrap();
        let (r, g, b, _) = Tones::USUAL.ground;
        for wall in [wall, seen_through] {
            let mut drawn = Pixmap::new(64, 40).unwrap();
            drawn.fill(Color::from_rgba8(r, g, b, 255));
            drawn.draw_pixmap(0, 0, wall.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            let mut pix = Pixmap::new(64, 40).unwrap();
            background(&mut pix, &Scene { wall: Some(&wall), ..usual(&fonts, Look::default()) }, 0);
            assert!(pix == drawn);
        }
    }

    /// (the last two are what the on-screen keyboard leaves of 1280x720 and of 640x360)
    const SIZES: [(u32, u32); 8] = [(3440, 1440), (1920, 1080), (1366, 768), (1024, 600), (800, 1280), (640, 360), (1280, 440), (640, 198)];

    fn looks() -> impl Iterator<Item = Look> {
        [1.0, 1.5, 2.5].into_iter().flat_map(|text| [false, true].map(|high_contrast| Look { text, high_contrast, ..Look::default() }))
    }

    /// YGG-603: a scheme gives the lock screen its dark colours, whatever the desktop's style; every text reads on what it can stand on.
    #[test]
    fn a_colour_scheme_reads_on_the_lock_screen() {
        use yggdrasil_conf::contrast::{ratio, LINES, STATUS, TEXT};
        use yggdrasil_conf::scheme::{mix, SCHEMES};
        assert_eq!(Tones::of(&SCHEMES[0]), Tones::USUAL);
        let Some(fonts) = Fonts::for_tests() else { return };
        for s in &SCHEMES[1..] {
            let t = Tones::of(s);
            let rgb = |c: Rgba| [c.0, c.1, c.2];
            for ground in [t.ground, t.panel, t.list, t.classic[0]].map(rgb) {
                // (thin text lets its ground through)
                let least = |what: &str, c: Rgba, level: f32| {
                    let r = ratio(mix(ground, rgb(c), f32::from(c.3) / 255.0), ground);
                    assert!(r >= level, "{}: {what} on {ground:?} is {r:.2}:1", s.id);
                };
                least("text", t.text, TEXT);
                least("the date", t.date, TEXT);
                least("Classic's clock", t.classic[1], TEXT);
                least("Classic's name", t.classic[3], TEXT);
                least("dim text", t.dim, STATUS);
                least("Classic's date", t.classic[2], STATUS);
                // (the field lies over the ground)
                let field = mix(ground, [255; 3], f32::from(FILL.3) / 255.0);
                assert!(ratio(rgb(t.dim), field) >= STATUS, "{}: the field's words, {:.2}:1", s.id, ratio(rgb(t.dim), field));
                least("a hint", t.hint, STATUS);
                // the accent, in both of the desktop's styles
                for dark in [true, false] {
                    let look = yggdrasil_conf::appearance::Appearance { dark, scheme: s.id, ..Default::default() };
                    for d in [None, Some(Design::Split), Some(Design::Characters)] {
                        least("the accent", accent_of(&look, d), LINES);
                    }
                    let scene = Scene { evening: dark, accent: accent_of(&look, Some(Design::Doors)), ..usual(&fonts, Look::default()) };
                    let ink = paper_ink(&scene);
                    assert_eq!(ink.on_accent, on(ink.accent));
                    for paper in if dark { [LAMPLIT, UNLIT] } else { [PAPER; 2] } {
                        let r = ratio(rgb(ink.accent), rgb(paper));
                        assert!(r >= LINES, "{}, dark {dark}: the accent on the doors' paper {paper:?}, {r:.2}:1", s.id);
                    }
                }
            }
        }
    }

    #[test]
    fn the_designs_are_drawn_in_the_scheme_s_colours() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let ai = Tones::of(yggdrasil_conf::scheme::of("aizome"));
        let corner = |d: Design, look: Look| {
            let mut pix = Pixmap::new(1280, 720).unwrap();
            paint(d, &mut pix, &usual(&fonts, look));
            let c = pix.pixel(4, 360).unwrap();
            (c.red(), c.green(), c.blue(), 255)
        };
        let look = Look { tones: ai, ..Look::default() };
        let account = yggdrasil_conf::PanelConf { high_contrast: true, ..Default::default() };
        let own = Look::chosen(&account, &yggdrasil_conf::appearance::parse("scheme = aizome\nstyle = light\n"));
        assert_eq!((own.tones, own.high_contrast), (ai, true));
        assert_eq!((corner(Design::Split, look), corner(Design::Split, Look::default())), (ai.ground, Tones::USUAL.ground));
        assert_eq!((corner(Design::Classic, look), corner(Design::Classic, Look::default())), (ai.classic[0], Tones::USUAL.classic[0]));
        // high contrast goes before it
        assert_eq!(corner(Design::Split, Look { high_contrast: true, ..look }), BLACK);
        let drawn = ink(&usual(&fonts, look));
        assert_eq!((drawn.text, drawn.dim, drawn.hint), (ai.text, ai.dim, ai.hint));
        // Split's panel lies over a wallpaper
        let split = |look: Look, wallpaper: u8| {
            let (mut wall, mut pix) = (Pixmap::new(1280, 720).unwrap(), Pixmap::new(1280, 720).unwrap());
            wall.fill(Color::from_rgba8(wallpaper, wallpaper, wallpaper, 255));
            paint(Design::Split, &mut pix, &Scene { wall: Some(&wall), blurred: Some(&wall), ..usual(&fonts, look) });
            // (between the field and the screen's edge)
            let c = pix.pixel(1270, 360).unwrap();
            [c.red(), c.green(), c.blue()]
        };
        for look in [look, Look::default()] {
            let (p, seen) = (look.tones.panel, split(look, 70));
            let want = |wallpaper| yggdrasil_conf::scheme::mix([wallpaper; 3], [p.0, p.1, p.2], 150.0 / 255.0);
            assert!(seen.iter().zip(want(70)).all(|(a, b)| a.abs_diff(b) <= 2), "the panel over grey: {seen:?}, not {:?}", want(70));
            // (over a bright one it is darker, or its words would not read: readable.rs)
            assert!(split(look, 255).iter().zip(want(255)).all(|(a, b)| *a < b));
        }
        // beside and under the on-screen keyboard
        let mut pix = Pixmap::new(1280, 720).unwrap();
        let kb = osk::Keyboard { shown: true, ..Default::default() };
        paint_all(Design::Split, &mut pix, &usual(&fonts, look), &kb);
        let c = pix.pixel(1, 718).unwrap();
        assert_eq!((c.red(), c.green(), c.blue(), 255), ai.ground);
        let ink = ink(&usual(&fonts, look));
        assert_eq!(keyboard_colours(&ink, &look.tones).block, at(ai.panel, 235));
    }

    #[test]
    fn what_stands_on_the_paper_reads_by_day_and_in_the_evening() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let schemes = yggdrasil_conf::scheme::SCHEMES.iter().map(|s| (s.id, Look { tones: Tones::of(s), ..Look::default() }));
        for ((scheme, look), (evening, paper)) in schemes.flat_map(|s| [(false, PAPER), (true, LAMPLIT), (true, UNLIT)].map(|p| (s, p))) {
            let ink = paper_ink(&Scene { evening, ..usual(&fonts, look) });
            // (some of what lies under a colour shows through it: the field's ground lies over the paper)
            let over =
                |under: u8, c: u8, alpha: u8| ((u32::from(c) * u32::from(alpha) + u32::from(under) * (255 - u32::from(alpha))) / 255) as u8;
            let f = ink.fill;
            let field = (over(paper.0, f.0, f.3), over(paper.1, f.1, f.3), over(paper.2, f.2, f.3), 255);
            for (what, c, ground) in [
                ("the time", ink.text, paper),
                ("the date", ink.dim, paper),
                ("a message", ink.error, paper),
                ("a hint", ink.hint, paper),
                ("the field's words", ink.dim, field),
                ("the dots", ink.text, field),
            ] {
                let c = [over(ground.0, c.0, c.3), over(ground.1, c.1, c.3), over(ground.2, c.2, c.3)];
                let ratio = yggdrasil_conf::contrast::ratio(c, [ground.0, ground.1, ground.2]);
                assert!(ratio >= 4.5, "{what} on {paper:?}, {scheme}: {ratio:.2}");
            }
        }
    }

    #[test]
    fn the_doors_keep_their_words_and_opened_they_are_the_same_picture() {
        let Some(fonts) = Fonts::for_tests() else { return };
        for look in looks() {
            for (w, h) in SIZES {
                for evening in [false, true] {
                    let s = Scene { evening, ..usual(&fonts, look) };
                    let (mut pix, mut blank) = (Pixmap::new(w, h).unwrap(), Pixmap::new(w, h).unwrap());
                    let nothing = Scene {
                        user: "",
                        dots: 0,
                        message: "",
                        time: String::new(),
                        date: String::new(),
                        greeting: String::new(),
                        initials: None,
                        field_focus: false,
                        evening,
                        ..usual(&fonts, look)
                    };
                    paint_all(Design::Doors, &mut pix, &s, &osk::Keyboard::default());
                    let field = doors(&mut blank, &nothing);
                    osk::draw_button(
                        &mut blank,
                        osk::button_rect(field, w as f32, look.text),
                        false,
                        &keyboard_colours(&paper_ink(&s), &s.look.tones),
                    );
                    let Doors { wide: paper, narrow } = Doors::of(w as f32, h as f32, text_scale(&s, h as f32));
                    let what = format!("{look:?} {w}x{h}");
                    // what is to be seen between the two is at least four times the narrow one
                    assert!(narrow.is_none_or(|n| paper.0 - n.2 >= 4.0 * n.2), "{what}: {narrow:?} beside {paper:?}");
                    assert!(narrow.is_some() || w < 1920 || look.text > 1.0, "{what}");
                    assert!(field.0 > paper.0 && field.0 + field.2 < w as f32 && field.1 > paper.1, "{what}: {field:?} in {paper:?}");
                    assert!(field.1 + field.3 < paper.1 + paper.3, "{what}: {field:?} in {paper:?}");
                    // (18: the widest frame)
                    let b = osk::button_rect(field, w as f32, look.text);
                    assert!(b.0 > paper.0 && b.0 + b.2 <= w as f32 - 18.0 && b.1 + b.3 < paper.1 + paper.3, "{what}: {b:?} in {paper:?}");
                    // all that is said stands on the paper, within the frame
                    let (x, y, right, bottom) = differs(&pix, &blank).unwrap();
                    let inside = x as f32 >= paper.0 + 8.0 && y as f32 >= paper.1 + 8.0 && right as f32 <= w as f32 - 8.0;
                    assert!(inside && bottom as f32 <= paper.1 + paper.3 - 8.0, "{what}: {:?} in {paper:?}", (x, y, right, bottom));
                    // and the time is there as long as there is room for more than the name
                    let mut later = Pixmap::new(w, h).unwrap();
                    paint_all(
                        Design::Doors,
                        &mut later,
                        &Scene { time: "11:11".into(), evening, ..usual(&fonts, look) },
                        &osk::Keyboard::default(),
                    );
                    let room = paper.3 / 2.0 >= 140.0 * text_scale(&s, h as f32);
                    assert_eq!(differs(&pix, &later).is_some(), room, "{what}");
                    assert!(room || h == 198 || look.text > 1.0, "{what}");
                    if look.high_contrast {
                        continue; // (it is not opened there)
                    }
                    let (mut rest, leaves) = doors_apart(&s, w, h).unwrap();
                    for ((x, y), p) in &leaves {
                        rest.draw_pixmap(*x as i32, *y as i32, p.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                    }
                    // (their shadow is drawn over what lies outside in one step or in two: a shade of rounding)
                    let far = rest.data().iter().zip(pix.data()).map(|(a, b)| a.abs_diff(*b)).enumerate().max_by_key(|d| d.1).unwrap();
                    let at = (far.0 / 4 % w as usize, far.0 / 4 / w as usize);
                    assert!(far.1 <= 2, "{what}, evening {evening}: {} at {at:?}", far.1);
                }
            }
        }
    }

    /// The part of two pictures of one size in which they are not the same: from where to where.
    fn differs(a: &Pixmap, b: &Pixmap) -> Option<(u32, u32, u32, u32)> {
        let places = a.pixels().iter().zip(b.pixels()).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i as u32);
        places.map(|i| (i % a.width(), i / a.width())).fold(None, |r, (x, y)| {
            let (x0, y0, x1, y1) = r.unwrap_or((x, y, x, y));
            Some((x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)))
        })
    }

    /// The falling characters' login screen: the field, its button and the message beside the power buttons, and no character runs
    /// into a button's word.
    #[test]
    fn the_quiet_middle_makes_room_for_the_power_buttons() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let power = POWER;
        let labels = power.each_ref().map(|b| b.label);
        let ch = Design::Characters.characters((40, 160, 120, 255)).unwrap();
        // (with the on-screen keyboard too: what is left of 1366x768, 1280x720 and 1024x768)
        for (w, h) in [(1366u32, 768u32), (1280, 720), (1024, 600), (800, 1280), (1080, 1920), (1366, 422), (1280, 440), (1024, 428)] {
            for text in [1.0, 1.5, 1.75, 2.0, 2.5] {
                let look = Look { text, high_contrast: false, ..Look::default() };
                let hint = "Yggdrasil session \u{b7} F2 to change \u{b7} Up/Down: switch user";
                let of = |message, characters| Scene { message, characters, power: &power, ..usual(&fonts, look) };
                let (mut said, mut silent, mut plain) =
                    (Pixmap::new(w, h).unwrap(), Pixmap::new(w, h).unwrap(), Pixmap::new(w, h).unwrap());
                let field = characters(&mut said, &of(hint, Some(&ch)));
                characters(&mut silent, &of("", Some(&ch)));
                let message = differs(&said, &silent).map(|(x, y, r, b)| (x as f32, y as f32, (r - x) as f32, (b - y) as f32)).unwrap();
                let button = osk::button_rect(field, w as f32, text);
                let apart = |a: Area, b: Area| a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1;
                let what = format!("{w}x{h}, text {text}");
                assert!(apart(message, button), "{what}: {message:?} and the keyboard's button {button:?}");
                paint(Design::Characters, &mut said, &of("", Some(&ch)));
                paint(Design::Characters, &mut plain, &of("", None));
                for b in power_layout(&fonts, w as f32, h as f32, &labels, power_scale(&look)) {
                    for part in [field, button, message] {
                        assert!(apart(part, b), "{what}: {part:?} and the power button {b:?}");
                    }
                    for y in b.1 as u32 + 1..(b.1 + b.3) as u32 - 1 {
                        for x in (b.0 + b.3 / 2.0) as u32..(b.0 + b.2 - b.3 / 2.0) as u32 {
                            // (the quiet ground fades out in steps, each rounded)
                            let c = |p: &Pixmap| p.pixel(x, y).map(|c| [c.red(), c.green(), c.blue()]).unwrap();
                            let near = c(&said).iter().zip(c(&plain)).all(|(a, b)| a.abs_diff(b) <= 4);
                            assert!(near, "{what}: a character shows in {b:?}: {:?} for {:?}", c(&said), c(&plain));
                        }
                    }
                }
            }
        }
    }

    const POWER: [PowerButton; 3] = [
        PowerButton { label: "Sleep", question: "Sleep now?", focused: false, asking: false },
        PowerButton { label: "Restart", question: "Restart now?", focused: false, asking: false },
        PowerButton { label: "Shut down", question: "Shut down now?", focused: false, asking: false },
    ];

    /// The labels were white on next to nothing where the picture is white.
    #[test]
    fn the_power_buttons_read_over_a_bright_picture() {
        let Some(fonts) = Fonts::for_tests() else { return };
        for (name, bright) in [("white", (255, 255, 255)), ("a blue sky", (150, 190, 230)), ("dark", (24, 28, 52))] {
            let mut wall = Pixmap::new(1280, 720).unwrap();
            wall.fill(Color::from_rgba8(bright.0, bright.1, bright.2, 255));
            let blurred = blur(&wall).unwrap();
            for (design, d) in ALL {
                for text in [1.0, 1.5] {
                    let look = Look { text, ..Look::default() };
                    let scene = Scene { wall: Some(&wall), blurred: Some(&blurred), power: &POWER, ..usual(&fonts, look) };
                    readable::tests::UNDER.take();
                    paint_all(d, &mut wall.clone(), &scene, &osk::Keyboard::default());
                    for said in readable::tests::UNDER.take().iter().filter(|said| POWER.iter().any(|b| b.label == said.0)) {
                        let ratio = readable::tests::reads(said);
                        assert!(ratio >= SMALL, "{design}, {} over {name}, text {text}: {ratio:.2}:1", said.0);
                    }
                }
            }
        }
    }

    /// The lock screen unlocks, and the login screen signs in: what Mist says under its field is the lock's. (YGG-856)
    #[test]
    fn the_lock_says_that_enter_unlocks() {
        use crate::readable::tests::PLACES;
        let Some(fonts) = Fonts::for_tests() else { return };
        let words = |power: &[PowerButton]| {
            PLACES.set(Some(vec![]));
            paint(Design::Mist, &mut Pixmap::new(1280, 720).unwrap(), &Scene { message: "", power, ..usual(&fonts, Look::default()) });
            PLACES.take().unwrap().into_iter().map(|(text, ..)| text).filter(|text| text.contains("Enter")).collect::<Vec<_>>()
        };
        assert_eq!(words(&[]), ["Press Enter to unlock, Escape to clear"]);
        assert_eq!(words(&POWER), [""; 0]);
    }

    /// Both ways a region writes the date, and the clock takes the one of this region.
    #[test]
    fn the_date_is_written_as_the_region_does() {
        // SAFETY: tm is plain numbers, all of them set or zero
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        (tm.tm_year, tm.tm_mon, tm.tm_mday, tm.tm_wday, tm.tm_hour, tm.tm_min) = (127, 0, 1, 5, 14, 5);
        let said = |date| clock_words(&tm, date);
        assert_eq!(said("%A, %B %-d, %Y"), ("14:05".into(), "Friday, January 1, 2027".into()));
        assert_eq!(said("%A, %-d %B %Y").1, "Friday, 1 January 2027");
        let (date, comma) = (clock_text().1, if yggdrasil_conf::dates::month_first() { 2 } else { 1 });
        assert_eq!(date.matches(',').count(), comma, "{date}");
    }

    /// Mist, on the lock and on the login screen: the field, its button and the message stay in the picture, apart from each other and from
    /// the power buttons.
    #[test]
    fn the_lower_part_of_mist_makes_room_for_the_power_buttons() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let labels = POWER.map(|b| b.label);
        for (w, h) in SIZES.into_iter().chain([(1280, 720), (1080, 1920), (1366, 422), (1024, 428)]) {
            for (text, power) in [1.0, 1.5, 2.0, 2.5].into_iter().flat_map(|t| [(t, &POWER[..]), (t, &[])]) {
                let look = Look { text, ..Look::default() };
                let drawn = |message| {
                    let mut pix = Pixmap::new(w, h).unwrap();
                    let field = paint(Design::Mist, &mut pix, &Scene { message, power, ..usual(&fonts, look) });
                    (pix, field)
                };
                let ((said, field), (silent, same)) =
                    (drawn("Yggdrasil session \u{b7} F2 to change \u{b7} Up/Down: switch user"), drawn(""));
                assert_eq!(field, same, "the field stays where it is, whatever is said");
                let what = format!("{w}x{h}, text {text}, {} power buttons", power.len());
                for asks in 0..power.len() {
                    let mut asked = POWER;
                    asked[asks].asking = true;
                    let scene = Scene { power: &asked, ..usual(&fonts, look) };
                    assert_eq!(field, paint(Design::Mist, &mut Pixmap::new(w, h).unwrap(), &scene), "{what}: button {asks} asks");
                }
                let message = differs(&said, &silent).map(|(x, y, r, b)| (x as f32, y as f32, (r - x) as f32, (b - y) as f32));
                let message = message.unwrap_or_else(|| panic!("{what}: the message is not seen"));
                let button = osk::button_rect(field, w as f32, text);
                let apart = |a: Area, b: Area| a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1;
                for part in [field, button, message] {
                    let inside = part.0 >= 0.0 && part.1 >= 0.0 && part.0 + part.2 <= w as f32 && part.1 + part.3 <= h as f32;
                    assert!(inside, "{what}: {part:?} leaves the picture");
                }
                assert!(
                    apart(field, button) && apart(message, button) && apart(message, field),
                    "{what}: {field:?} {button:?} {message:?}"
                );
                for b in power_layout(&fonts, w as f32, h as f32, &labels, power_scale(&look)).into_iter().take(power.len()) {
                    for part in [field, button, message] {
                        assert!(apart(part, b), "{what}: {part:?} and the power button {b:?}");
                    }
                }
            }
        }
    }

    /// Mist on a screen that gets lower: the picture of the account goes first, then the clock, and the name last.
    #[test]
    fn what_mist_leaves_out_on_a_low_screen() {
        let Some(fonts) = Fonts::for_tests() else { return };
        for (h, face, clock, name) in [
            (600, true, true, true),
            (380, true, true, true),
            (330, false, true, true),
            (240, false, true, true),
            (180, false, false, true),
            (60, false, false, false),
        ] {
            let drawn = |initials, time: &str, user| {
                let mut pix = Pixmap::new(1024, h).unwrap();
                let scene = Scene { initials: Some(initials), time: time.into(), user, ..usual(&fonts, Look::default()) };
                paint(Design::Mist, &mut pix, &scene);
                pix
            };
            let all = drawn("E", "11:11", "example");
            let seen = [drawn("X", "11:11", "example"), drawn("E", "22:22", "example"), drawn("E", "11:11", "another")].map(|p| p != all);
            assert_eq!(seen, [face, clock, name], "the picture, the clock and the name at {h}");
        }
    }

    /// Mist shows the soft copy of the wallpaper, darker than it is; a bright one gets its bands over the whole width, and the power
    /// buttons' words read over it, too.
    #[test]
    fn mist_lies_over_the_soft_wallpaper() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let plain = |c: u8| {
            let mut p = Pixmap::new(1280, 720).unwrap();
            p.fill(Color::from_rgba8(c, c, c, 255));
            p
        };
        let (black, grey, white) = (plain(0), plain(120), plain(255));
        let drawn = |wall, blurred| {
            let mut pix = Pixmap::new(1280, 720).unwrap();
            readable::tests::UNDER.take();
            let field = paint(Design::Mist, &mut pix, &Scene { wall, blurred, power: &POWER, ..usual(&fonts, Look::default()) });
            (pix, field)
        };
        let at = |p: &Pixmap, x, y| p.pixel(x, y).unwrap().red();
        let soft = at(&drawn(Some(&black), Some(&grey)).0, 5, 330);
        assert!(soft > 60 && soft < 100, "the soft copy, a little darker: {soft}");
        assert!(at(&drawn(Some(&grey), None).0, 5, 330) == soft, "the wallpaper itself where there is no soft copy");
        let (bright, (x, y, _, h)) = drawn(Some(&white), Some(&white));
        for y in [60, 700] {
            assert!(at(&bright, 5, y) == at(&bright, 330, y) && at(&bright, 5, y) + 60 < at(&bright, 5, 360), "a band across at {y}");
        }
        let (field, beside) = [x + h, x - h].map(|x| at(&bright, x as u32, (y + h * 0.2) as u32)).into();
        assert!(field > beside + 15, "the field is lighter than what is around it: {field} and {beside}");
        let said = readable::tests::UNDER.take();
        for b in POWER {
            let ratio = said.iter().find(|w| w.0 == b.label).map(readable::tests::reads).unwrap();
            assert!(ratio >= SMALL, "{}: {ratio:.2}:1", b.label);
        }
    }

    /// Whole in its middle, nothing beyond its edge, and fainter all the way between, also where it leaves the picture.
    #[test]
    fn the_soft_ground_fades_outward() {
        for at in [(100.0, 80.0, 120.0, 60.0), (-30.0, -20.0, 200.0, 90.0)] {
            let mut pix = Pixmap::new(300, 200).unwrap();
            pix.fill(Color::WHITE);
            soft_ground(&mut pix, at, 16.0, 40.0, QUIET);
            let (x, y, w, h) = at;
            let red = |x: f32, y: f32| pix.pixel(x as u32, y as u32).unwrap().red();
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            assert_eq!((red(cx, cy), red(x + w - 1.0, cy), red(cx, y + h - 1.0)), (QUIET.0, QUIET.0, QUIET.0), "{at:?}");
            assert_eq!((red(x + w + 41.0, cy), red(cx, y + h + 41.0), red(x + w + 30.0, y + h + 30.0)), (255, 255, 255), "{at:?}");
            for way in [|d: f32| (d, 0.0), |d: f32| (0.0, d)] {
                let shades: Vec<u8> = (0..40)
                    .map(|d| way(d as f32))
                    .map(|(a, b)| red(if a > 0.0 || b == 0.0 { x + w + a } else { cx }, if b > 0.0 { y + h + b } else { cy }))
                    .collect();
                assert!(shades.windows(2).all(|s| s[0] <= s[1] && s[1] - s[0] < 40), "{at:?}: {shades:?}");
            }
        }
    }

    /// Nothing that a design says is cut off or runs into something else: the same picture with other words differs only there.
    #[test]
    fn the_quiet_middle_holds_all_that_is_said() {
        let Some(fonts) = Fonts::for_tests() else { return };
        for look in looks() {
            for (w, h) in SIZES {
                let picture = |s: &Scene| {
                    let mut pix = Pixmap::new(w, h).unwrap();
                    let field = characters(&mut pix, s);
                    (pix, field)
                };
                let s = usual(&fonts, look);
                let (all, field) = picture(&s);
                assert!(field.0 >= 0.0 && field.0 + field.2 <= w as f32 && field.1 + field.3 <= h as f32, "{look:?} {w}x{h}: {field:?}");
                let (none, _) = picture(&Scene {
                    user: "",
                    dots: 0,
                    message: "",
                    time: String::new(),
                    date: String::new(),
                    field_focus: false,
                    ..usual(&fonts, look)
                });
                let row = |p: &Pixmap, y: usize| p.data().chunks(w as usize * 4).nth(y).unwrap().to_vec();
                let ends =
                    |p: &Pixmap| p.data().chunks(w as usize * 4).flat_map(|r| [r[0], r[1], r[2], r[r.len() - 4]]).collect::<Vec<_>>();
                let last = h as usize - 1;
                let edges = row(&all, 0) != row(&none, 0) || row(&all, last) != row(&none, last) || ends(&all) != ends(&none);
                assert!(!edges, "{look:?} {w}x{h}: something stands at the edge");
            }
        }
    }

    /// A long name can be wider than the field: all of it stands on the quiet ground.
    #[test]
    fn the_quiet_ground_is_as_wide_as_the_name() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let user = "Maximiliana Wilhelmina Montgomery-Wolkenstein von Hohenwalde";
        let button = |label| PowerButton { label, question: "Shut down now?", focused: false, asking: false };
        let power = ["Sleep", "Restart", "Shut down"].map(button);
        let logo = Characters::with_logo();
        let mut wider = 0;
        for ((w, h), text) in SIZES.into_iter().chain([(1366, 768)]).flat_map(|at| [1.0, 1.5, 1.75, 2.5].map(|t| (at, t))) {
            let look = Look { text, ..Look::default() };
            // (while they fall there is nothing in the picture beside the ground)
            let s = Scene { user, falling: true, power: &power, characters: Some(&logo), ..usual(&fonts, look) };
            let mut pix = Pixmap::new(w, h).unwrap();
            readable::tests::PLACES.set(Some(vec![]));
            let field = characters(&mut pix, &s);
            let words = readable::tests::PLACES.take().unwrap();
            for (_, _, (x, y, wide, high)) in words.iter().filter(|(text, ..)| !text.is_empty() && user.contains(text.as_str())) {
                wider += usize::from(*x < field.0 - 60.0);
                for x in [*x, x + wide - 1.0] {
                    let ground = pix.pixel(x as u32, (y + high / 2.0) as u32).unwrap();
                    assert_eq!(ground.alpha(), 255, "{w}x{h}, text {text}: the name's end at {x}, field {field:?}");
                }
            }
        }
        assert!(wider > 0, "no name was wider than the field");
    }

    #[test]
    fn the_characters_fall_under_what_is_said_or_stand_still_in_it() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let accent = (40, 160, 120, 255);
        let mut its = Design::Characters.characters(accent).unwrap();
        assert!(its.atlas.is_some() && Design::Split.characters(accent).is_none());
        // (a logo of the test's own: not every system has one, and the quiet ground is as high as what stands on it)
        let mut logo = Pixmap::new(40, 40).unwrap();
        logo.fill(Color::WHITE);
        its.logo = Some(logo);
        let picture = |falling: bool, high_contrast: bool| {
            let look = Look { high_contrast, ..Look::default() };
            let mut pix = Pixmap::new(1280, 720).unwrap();
            pix.fill(Color::WHITE); // (what was drawn there before)
            characters(&mut pix, &Scene { characters: Some(&its), falling, ..usual(&fonts, look) });
            pix
        };
        let at = |p: &Pixmap, x: u32, y: u32| p.pixel(x, y).unwrap();
        // under them there is nothing at the edges, and nothing shows through in the middle
        let p = picture(true, false);
        assert_eq!((at(&p, 0, 0).alpha(), at(&p, 1279, 719).alpha(), at(&p, 100, 360).alpha()), (0, 0, 0));
        assert_eq!((at(&p, 640, 360).alpha(), at(&p, 640, 200).alpha()), (255, 255));
        // nor when the on-screen keyboard has the lower part
        let mut p = Pixmap::new(1280, 720).unwrap();
        p.fill(Color::WHITE);
        let kb = osk::Keyboard { shown: true, ..Default::default() };
        let scene = Scene { characters: Some(&its), falling: true, ..usual(&fonts, Look::default()) };
        paint_all(Design::Characters, &mut p, &scene, &kb);
        assert_eq!((at(&p, 0, 0).alpha(), at(&p, 1279, 0).alpha(), at(&p, 1, 718).alpha()), (0, 0, 255));
        // still: the same ones each time, in the accent's green, over the dark ground
        let p = picture(false, false);
        assert!(p == picture(false, false));
        let edge: Vec<_> = (0..720).flat_map(|y| (0..200).map(move |x| (x, y))).map(|(x, y)| at(&p, x, y)).collect();
        assert!(edge.iter().all(|c| c.alpha() == 255));
        assert!(edge.iter().filter(|c| c.green() > 100 && c.green() > c.red().saturating_add(40)).count() > 500, "green characters");
        assert!(edge.iter().filter(|c| (c.red(), c.green(), c.blue()) == (5, 3, 10)).count() > 50_000, "on the dark ground");
        // high contrast has none
        let p = picture(false, true);
        assert!((0..200).all(|x| (0..720).all(|y| (at(&p, x, y).red(), at(&p, x, y).green()) == (0, 0))));
    }

    /// The account's name, the time, the date and what the lock says: each of them is seen in these designs, the logo among the
    /// characters, and behind the clock the paper is plain.
    #[test]
    fn all_that_is_said_is_seen() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let of = |c: Color| {
            let mut logo = Pixmap::new(40, 40).unwrap();
            logo.fill(c);
            Characters { atlas: None, logo: Some(logo) }
        };
        // (one that is clear takes the same room)
        let (with, without) = (of(Color::WHITE), of(Color::TRANSPARENT));
        for d in [Design::Characters, Design::Doors, Design::Mist] {
            let usual = || Scene { characters: Some(&without), ..usual(&fonts, Look::default()) };
            let drawn = |s: Scene| {
                let mut pix = Pixmap::new(1280, 720).unwrap();
                paint(d, &mut pix, &s);
                pix
            };
            let all = drawn(usual());
            assert!(all != drawn(Scene { user: "another", ..usual() }), "{d:?}: the name");
            assert!(all != drawn(Scene { message: "", ..usual() }), "{d:?}: what is said");
            assert!(all != drawn(Scene { time: "11:11".into(), ..usual() }), "{d:?}: the time");
            assert!(all != drawn(Scene { date: "today".into(), ..usual() }), "{d:?}: the date");
            let logo = all != drawn(Scene { characters: Some(&with), ..usual() });
            assert_eq!(logo, d == Design::Characters, "{d:?}: the logo");
        }
        let mut pix = Pixmap::new(1280, 720).unwrap();
        paint(Design::Doors, &mut pix, &Scene { time: String::new(), date: String::new(), ..usual(&fonts, Look::default()) });
        let (x, y, w, h) = Doors::of(1280.0, 720.0, 1.0).wide;
        let row = |y: f32| {
            (x as u32 + 20..(x + w) as u32 - 20).map(move |x| (x, y as u32)).filter(|&(x, y)| {
                let c = pix.pixel(x, y).unwrap();
                (c.red(), c.green(), c.blue()) != (PAPER.0, PAPER.1, PAPER.2)
            })
        };
        assert_eq!((100..150).map(|down| row(y + down as f32).count()).sum::<usize>(), 0, "plain paper behind the clock");
        assert!(row(y + h - 60.0).count() > 0, "and its lattice below");
    }

    #[test]
    fn the_quiet_ground_fades_out_alike_on_every_side() {
        let mut pix = Pixmap::new(200, 200).unwrap();
        soft_ground(&mut pix, (70.0, 70.0, 60.0, 60.0), 10.0, 40.0, QUIET);
        let at = |x: u32, y: u32| pix.pixel(x, y).unwrap().alpha();
        for away in [35, 45, 55, 65] {
            let sides = [at(away, 100), at(199 - away, 100), at(100, away), at(100, 199 - away)];
            assert!(sides[0] > 0 && sides[0] < 255 && sides.iter().all(|a| *a == sides[0]), "{away}: {sides:?}");
        }
        assert_eq!((at(100, 100), at(20, 100), at(100, 20)), (255, 0, 0));
    }

    #[test]
    fn the_doors_wood_is_darker_in_the_evening() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let (x, y, _, h) = Doors::of(1280.0, 720.0, 1.0).wide;
        let frame = |evening| {
            let mut pix = Pixmap::new(1280, 720).unwrap();
            paint(Design::Doors, &mut pix, &Scene { evening, ..usual(&fonts, Look::default()) });
            let c = pix.pixel(x as u32 + 4, (y + h / 2.0) as u32).unwrap();
            (c.red(), c.green(), c.blue(), c.alpha())
        };
        assert_eq!((frame(false), frame(true)), (WOOD, DARK_WOOD));
    }

    /// On a low screen the logo among the characters is left out first, then the clock; the field never is.
    #[test]
    fn what_a_low_screen_has_no_room_for_is_left_out() {
        let Some(fonts) = Fonts::for_tests() else { return };
        let with = |c: Color| {
            let mut logo = Pixmap::new(40, 40).unwrap();
            logo.fill(c);
            Characters { atlas: None, logo: Some(logo) }
        };
        let (seen, clear) = (with(Color::WHITE), with(Color::TRANSPARENT));
        for (h, logo, clock) in [(400, true, true), (360, false, true), (150, false, false)] {
            let drawn = |characters, time: &str| {
                let mut pix = Pixmap::new(800, h).unwrap();
                let scene = Scene { characters: Some(characters), time: time.into(), ..usual(&fonts, Look::default()) };
                let field = paint(Design::Characters, &mut pix, &scene);
                assert!(field.1 >= 0.0 && field.1 + field.3 <= h as f32, "the field at {h}: {field:?}");
                assert!(field.3 > 39.9 || !clock, "the field at {h} is too small to read: {field:?}");
                pix
            };
            let all = drawn(&clear, "11:11");
            assert_eq!(all != drawn(&seen, "11:11"), logo, "the logo at {h}");
            assert_eq!(all != drawn(&clear, "22:22"), clock, "the clock at {h}");
        }
    }

    #[test]
    fn the_characters_and_the_doors_open_and_no_other_does() {
        assert_eq!(ALL.map(|(_, d)| d).into_iter().filter(|d| d.opens()).collect::<Vec<_>>(), [Design::Characters, Design::Doors]);
    }

    #[test]
    fn every_design_there_is_can_be_drawn() {
        assert_eq!(ALL.map(|d| d.0), yggdrasil_conf::lock::DESIGNS.map(|d| d.id));
        for (id, d) in ALL {
            assert_eq!(Design::parse(id), Some(d));
        }
        assert_eq!(Design::parse(" Doors "), Some(Design::Doors));
        assert_eq!(Design::parse("no-such-design"), None);
    }

    /// A picture full of small things, and its soft copy.
    fn busy(w: u32, h: u32) -> (Pixmap, Pixmap) {
        let mut wall = Pixmap::new(w, h).unwrap();
        for (i, p) in wall.pixels_mut().iter_mut().enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            let v = if (x / 3 + y / 3) % 2 == 0 { 30 } else { 150 };
            *p = tiny_skia::PremultipliedColorU8::from_rgba(v, 180 - v, (x * 255 / w) as u8, 255).unwrap();
        }
        let soft = blur(&wall).unwrap();
        (wall, soft)
    }

    /// The points that differ from picture to picture: from (x, y) to (x, y), the second not among them.
    fn changed(a: &Pixmap, b: &Pixmap) -> Area {
        differs(a, b).map_or((0.0, 0.0, 0.0, 0.0), |(x0, y0, x1, y1)| (x0 as f32, y0 as f32, x1 as f32, y1 as f32))
    }

    /// At rest there is the wallpaper as it is with the clock, and nothing of the sign-in: no name, no field, no pane.
    #[test]
    fn at_rest_there_is_only_the_wallpaper_and_the_clock() {
        let Some(fonts) = Fonts::for_tests() else { return };
        for (w, h) in SIZES {
            let (wall, soft) = busy(w, h);
            for (d, look) in ALL.iter().map(|d| d.1).filter(|d| d.rests()).flat_map(|d| looks().map(move |l| (d, l))) {
                let what = format!("{d:?} {w}x{h} {look:?}");
                let of = |time: &str, date: &str, user, greeting: &str| {
                    let words = (time.to_string(), date.to_string(), greeting.to_string());
                    let s = Scene {
                        user,
                        time: words.0,
                        date: words.1,
                        greeting: words.2,
                        wall: Some(&wall),
                        blurred: Some(&soft),
                        ..usual(&fonts, look)
                    };
                    let mut pix = Pixmap::new(w, h).unwrap();
                    rest(d, &mut pix, &s);
                    pix
                };
                let (with, without) = (of("23:58", "Wednesday", "example", "Hello,"), of("", "", "example", "Hello,"));
                assert!(with == of("23:58", "Wednesday", "somebody else", "Good evening,"), "{what}: who");
                assert!(with != without, "{what}: the clock is there");
                if look.high_contrast {
                    assert!(without.pixels().iter().all(|p| (p.red(), p.green(), p.blue()) == (0, 0, 0)), "{what}: black");
                } else if d == Design::Classic {
                    // (below the clock and the shade behind it)
                    let below = (h as usize * 3 / 5) * w as usize * 4;
                    assert!(without.data()[below..] == wall.data()[below..], "{what}: the wallpaper, to the last point");
                } else {
                    // (a shade over it at most: a quarter down, where the shades of Split and Zen are light, it is as sharp as it was)
                    let sharp = |p: &Pixmap| {
                        (1..w).map(|x| p.pixel(x, h / 2).unwrap().red().abs_diff(p.pixel(x - 1, h / 2).unwrap().red()) as u32).sum::<u32>()
                    };
                    assert!(sharp(&without) * 2 > sharp(&wall) && sharp(&soft) * 4 < sharp(&wall), "{what}: out of focus");
                }
            }
        }
    }

    /// Painted in two parts: what is typed and said changes only the part that the lock screen tells the compositor of; and what does
    /// not change as the sign-in comes in is the same in both pictures.
    #[test]
    fn what_changes_lies_in_its_part() {
        let Some(fonts) = Fonts::for_tests() else { return };
        for (w, h) in SIZES {
            let (wall, soft) = busy(w, h);
            for (d, look) in ALL.iter().map(|d| d.1).filter(|d| d.in_two_parts()).flat_map(|d| looks().map(move |l| (d, l))) {
                for shown in [false, true] {
                    let kb = osk::Keyboard { shown, ..Default::default() };
                    let s = Scene { wall: Some(&wall), blurred: Some(&soft), message: "", dots: 0, ..usual(&fonts, look) };
                    let mut under = Pixmap::new(w, h).unwrap();
                    let place = ground(d, &mut under, &s, &kb);
                    let mut full = under.clone();
                    over(&mut full, &Scene { dots: 20, message: "Wrong password. Wait 16 s", ..s }, &kb, &place);
                    let within = |(x0, y0, x1, y1): Area, (x, y, pw, ph): Area| x0 >= x && y0 >= y && x1 <= x + pw && y1 <= y + ph;
                    let (part, hit) = (place.part(w as f32, h as f32), changed(&under, &full));
                    assert!(within(hit, part), "{d:?} {w}x{h} {look:?} {shown}: {hit:?} in {part:?}");
                    if !d.rests() || shown {
                        continue;
                    }
                    let mut at_rest = Pixmap::new(w, h).unwrap();
                    rest(d, &mut at_rest, &Scene { wall: Some(&wall), blurred: Some(&soft), ..usual(&fonts, look) });
                    let hit = changed(&at_rest, &full);
                    match d {
                        Design::Zen => {
                            assert!(at_rest == under, "{w}x{h} {look:?}: the rest is the ground");
                            let its = place_on_rest(d, &usual(&fonts, look), &kb, w, h).unwrap();
                            assert_eq!((its.field, its.left), (place.field, place.left));
                        }
                        Design::Split => {
                            let whole = (0.0, 0.0, w as f32, h as f32);
                            let pane = place.pane(whole.2, whole.3).unwrap_or(whole);
                            assert!(within(hit, pane), "{w}x{h} {look:?}: {hit:?} in {pane:?}");
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}
