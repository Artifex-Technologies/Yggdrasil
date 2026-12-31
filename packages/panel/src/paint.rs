//! Drawing: rounded shapes, text and icons into a tiny-skia pixmap. Everything is done on the CPU:
//! the bar and dock are mostly still, so there is no GPU context to keep alive and no wgpu memory.

use crate::iconwork::{Done, From, Index, Job, Work};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ab_glyph::{Font, PxScale, ScaleFont};
use resvg::tiny_skia::{self, Color, FillRule, IntRect, Paint, Path as SkPath, PathBuilder, Pixmap, Transform};

pub use crate::letters::{text_width, Face, Width};
use crate::tones;
use yggdrasil_conf::password_icon;

pub type Rgba = (u8, u8, u8, u8);

/// The accent, and the one for what is dark in both styles.
static ACCENT_RGB: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0x007c_54d6) }; 2];

thread_local! {
    /// Settings > Accessibility's High contrast and Reduce motion as last read from panel.conf (`set_access`). Kept per thread:
    /// the panel draws on its main thread only, and each test then draws with its own.
    static ACCESS: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
    /// What the painter at work asked about the pointer so far (`asking`); None while nobody listens.
    static ASKED: std::cell::RefCell<Option<Vec<Asked>>> = const { std::cell::RefCell::new(None) };
    /// How large the units of the painter at work are, in the surface's own (`in_units`).
    static UNIT: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

/// While a painter works in units `fit` times as large as the surface's (`in_units`).
pub struct Units {
    was: f32,
}

impl Drop for Units {
    fn drop(&mut self) {
        UNIT.set(self.was);
    }
}

/// For a painter that draws all of its card smaller or larger: its scale and the pointer in units `fit` times as large as the surface's.
/// Until what comes with them goes, `over` takes places in those units, and is remembered in the surface's.
pub fn in_units(fit: f32, s: f32, pointer: (f32, f32)) -> (Units, f32, (f32, f32)) {
    let was = UNIT.get();
    UNIT.set(was * fit);
    (Units { was }, s * fit, (pointer.0 / fit, pointer.1 / fit))
}

/// How much bigger the panel draws its text and the controls around it for `c`'s text size (1 to `yggdrasil_conf::PANEL_ZOOM_MAX`).
pub fn zoom(c: &yggdrasil_conf::PanelConf) -> f32 {
    c.panel_zoom()
}

/// Takes up high contrast and reduce motion (or calm mode) from `c`.
pub fn set_access(c: &yggdrasil_conf::PanelConf) {
    ACCESS.with(|a| a.set((c.high_contrast, c.still())));
}

/// High contrast is on: the panel is black and white (whatever the style), its accent brightened to read at 7:1 on black.
pub fn high_contrast() -> bool {
    ACCESS.with(|a| a.get().0)
}

/// A question a painter asked about the pointer (`over`): whether it is on `rect`, in the surface's units, and the answer it was drawn with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Asked {
    pub rect: (f32, f32, f32, f32),
    pub answer: bool,
}

impl Asked {
    pub fn on(&self, p: (f32, f32)) -> bool {
        let r = self.rect;
        p.0 >= r.0 && p.0 < r.0 + r.2 && p.1 >= r.1 && p.1 < r.1 + r.3
    }
}

/// Whether a painter draws `r` as pointed at with the pointer at `p`. Every painter asks here, so that `asking` hears of it.
pub fn over(p: (f32, f32), r: (f32, f32, f32, f32)) -> bool {
    let mut asked = Asked { rect: r, answer: false };
    asked.answer = asked.on(p);
    let unit = UNIT.get();
    asked.rect = (r.0 * unit, r.1 * unit, r.2 * unit, r.3 * unit);
    ASKED.with_borrow_mut(|a| a.iter_mut().for_each(|a| a.push(asked)));
    asked.answer
}

/// Draws, and tells what was asked about the pointer meanwhile (`drawn::Shown::asked`).
pub fn asking<R>(draw: impl FnOnce() -> R) -> (R, Vec<Asked>) {
    ASKED.set(Some(vec![]));
    let r = draw();
    (r, ASKED.take().unwrap_or_default())
}

/// Reduce motion or calm mode is on: what slides or grows is shown at its end at once.
pub fn reduce_motion() -> bool {
    ACCESS.with(|a| a.get().1)
}

/// `own`, or `hc` while high contrast is on.
pub fn hc_or(own: Rgba, hc: Rgba) -> Rgba {
    if high_contrast() {
        hc
    } else {
        own
    }
}

/// High contrast's colours (on black): white text, dim text at 14:1, lines at 12:1, what is lit under the pointer.
pub const HC_TEXT: Rgba = (255, 255, 255, 255);
pub const HC_DIM: Rgba = (214, 214, 222, 255);
pub const HC_LINE: Rgba = (200, 200, 210, 255);
pub const HC_HOVER: Rgba = (44, 44, 52, 255);
/// A tile or field inside a black card.
pub const HC_TILE: Rgba = (16, 16, 20, 255);

/// The accent color (the system's, from Settings > Appearance) at opacity `a`; with high contrast, moved toward white until it
/// reads at 7:1 on black (as the egui apps' high contrast does).
pub fn accent(a: u8) -> Rgba {
    accent_of(0, a)
}

/// `accent` on what is dark in both styles (`tones::night`): a colour scheme's own accent is another one there in the light style.
pub fn night_accent(a: u8) -> Rgba {
    accent_of(1, a)
}

/// The accent, or the night's, without high contrast's change.
fn accent_in_use(which: usize) -> [u8; 3] {
    let v = ACCENT_RGB[which].load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(test)]
    let v = crate::readable::accent(which).unwrap_or(v);
    [((v >> 16) & 255) as u8, ((v >> 8) & 255) as u8, (v & 255) as u8]
}

fn accent_of(which: usize, a: u8) -> Rgba {
    let rgb = accent_in_use(which);
    let [r, g, b] = if high_contrast() { hc_accent(rgb) } else { rgb };
    (r, g, b, a)
}

/// An accent as high contrast draws it: moved toward white until it reads at 7:1 on black and on a tile.
pub fn hc_accent(rgb: [u8; 3]) -> [u8; 3] {
    yggdrasil_conf::contrast::toward(rgb, &[[0, 0, 0], [HC_TILE.0, HC_TILE.1, HC_TILE.2]], yggdrasil_conf::contrast::TEXT)
}

/// Text on an accent with high contrast: black or white, whichever stands out more.
pub fn hc_on_accent(c: [u8; 3]) -> Rgba {
    let ratio = |t: [u8; 3]| yggdrasil_conf::contrast::ratio(t, c);
    if ratio([0, 0, 0]) >= ratio([255, 255, 255]) {
        tones::BLACK
    } else {
        HC_TEXT
    }
}

/// What is chosen in a list with high contrast: the accent mixed into black as strongly as white text on it still reads at 7:1.
pub fn hc_select() -> Rgba {
    let (r, g, b, _) = accent(255);
    hc_select_for([r, g, b])
}

/// `hc_select` for an accent.
pub fn hc_select_for([r, g, b]: [u8; 3]) -> Rgba {
    (0..=10)
        .map(|i| {
            let k = 0.55 * (10 - i) as f32 / 10.0;
            let m = |v: u8| (f32::from(v) * k).round() as u8;
            [m(r), m(g), m(b)]
        })
        .find(|c| yggdrasil_conf::contrast::ratio(*c, [255, 255, 255]) >= yggdrasil_conf::contrast::TEXT)
        .map(|[r, g, b]| (r, g, b, 255))
        .unwrap_or(tones::BLACK)
}

/// Text on the accent color: white or near-black, whichever stands out more; with high contrast, black or white.
pub fn on_accent() -> Rgba {
    on(accent(255))
}

/// The same on `night_accent`.
pub fn on_night_accent() -> Rgba {
    on(night_accent(255))
}

fn on((r, g, b, _): Rgba) -> Rgba {
    if high_contrast() {
        return hc_on_accent([r, g, b]);
    }
    let [r, g, b] = yggdrasil_conf::contrast::text_on([r, g, b]);
    (r, g, b, 255)
}

/// `c`, `by` levels lighter in each channel: what goes with something in the accent.
pub fn lighter((r, g, b, a): Rgba, by: u8) -> Rgba {
    (r.saturating_add(by), g.saturating_add(by), b.saturating_add(by), a)
}

/// The ground of a button in the accent, a step quieter until the pointer is on it. It gets lighter from the accent where its text is dark,
/// and comes up to it where the text is white: so neither step takes from the text.
pub fn button(hot: bool) -> Rgba {
    button_in(accent(255), hot)
}

/// `button` in `night_accent`.
pub fn night_button(hot: bool) -> Rgba {
    button_in(night_accent(255), hot)
}

fn button_in(accent: Rgba, hot: bool) -> Rgba {
    match (on(accent) == tones::WHITE, hot) {
        (true, false) => deeper(accent),
        (true, true) | (false, false) => accent,
        (false, true) => lighter(accent, 16),
    }
}

/// The ground of what is chosen, in the full accent; under the pointer it gives way to the side its text is not on.
pub fn chosen(hot: bool) -> Rgba {
    match (on_accent() == tones::WHITE, hot) {
        (_, false) => accent(255),
        (true, true) => deeper(accent(255)),
        (false, true) => lighter(accent(255), 16),
    }
}

/// An accent a step nearer to black. (Let through instead, it would be paler on a light card, and white text on it hard to read.)
fn deeper(accent: Rgba) -> Rgba {
    mix(tones::BLACK, accent, 0.86)
}

/// The night's accent with `share` of white in it: paler, where `lighter` is brighter.
pub fn accent_pale(share: f32) -> Rgba {
    mix(night_accent(255), tones::WHITE, share)
}

/// `share` of the night's accent over `ground`.
pub fn accent_over(ground: Rgba, share: f32) -> Rgba {
    mix(ground, night_accent(255), share)
}

/// Words in the accent on `grounds`: as much lighter or darker than it as they need to be read there. With high contrast they are
/// `text`.
pub fn accent_words(text: Rgba, grounds: &[Rgba]) -> Rgba {
    if high_contrast() {
        return text;
    }
    let (r, g, b, _) = accent(255);
    let grounds: Vec<[u8; 3]> = grounds.iter().map(|g| [g.0, g.1, g.2]).collect();
    let [r, g, b] = yggdrasil_conf::contrast::toward([r, g, b], &grounds, yggdrasil_conf::contrast::STATUS);
    (r, g, b, 255)
}

/// What `over`, which may let its ground through, looks like on `ground`.
pub fn seen(over: Rgba, ground: Rgba) -> Rgba {
    mix(ground, over, f32::from(over.3) / 255.0)
}

fn mix(ground: Rgba, over: Rgba, share: f32) -> Rgba {
    let m = |under: u8, over: u8| (f32::from(under) + (f32::from(over) - f32::from(under)) * share).round() as u8;
    (m(ground.0, over.0), m(ground.1, over.1), m(ground.2, over.2), 255)
}

/// The contrast of two colours, as if they were opaque.
fn ratio(a: Rgba, b: Rgba) -> f32 {
    yggdrasil_conf::contrast::ratio([a.0, a.1, a.2], [b.0, b.1, b.2])
}

/// Whether `text` on `ground` can be read: 4.5:1 (WCAG's AA level for text).
fn reads(text: Rgba, ground: Rgba) -> bool {
    ratio(text, ground) >= yggdrasil_conf::contrast::STATUS
}

/// What is chosen in a list on `ground` with `text` on it: `most` of the accent, or as much less as leaves the text readable.
pub fn select(ground: Rgba, text: Rgba, most: f32) -> Rgba {
    select_for(accent(255), ground, text, most)
}

/// `c`, or `plain` where `c` would not be seen on `ground`: an accent may be as light or as dark as the ground itself.
pub fn seen_or(c: Rgba, ground: Rgba, plain: Rgba) -> Rgba {
    if stands_off(c, ground) {
        c
    } else {
        plain
    }
}

/// Whether `c` is seen as an area on `ground`: one channel at least 24 levels away.
fn stands_off(c: Rgba, ground: Rgba) -> bool {
    [(c.0, ground.0), (c.1, ground.1), (c.2, ground.2)].iter().any(|(a, b)| a.abs_diff(*b) >= 24)
}

/// The accent as a sign on `ground`: moved toward white or black until it is to be seen there (3:1).
pub fn accent_sign(ground: Rgba) -> Rgba {
    let (c, back) = (accent(255), [ground.0, ground.1, ground.2]);
    let [r, g, b] = yggdrasil_conf::contrast::toward([c.0, c.1, c.2], &[back], yggdrasil_conf::contrast::LINES);
    (r, g, b, 255)
}

/// `select` for an accent.
fn select_for(accent: Rgba, ground: Rgba, text: Rgba, most: f32) -> Rgba {
    (0..10).map(|i| mix(ground, accent, most * (10 - i) as f32 / 10.0)).find(|c| reads(text, *c)).unwrap_or(ground)
}

/// The tile that stands for a program without an icon, a deep shade of the accent, and its letter.
pub fn letter_tile() -> (Rgba, Rgba) {
    letter_tile_for(accent(255))
}

/// `letter_tile` for an accent: as deep as it must be for the letter, light or dark, to be read (with high contrast at its 7:1).
fn letter_tile_for(accent: Rgba) -> (Rgba, Rgba) {
    use yggdrasil_conf::contrast::{STATUS, TEXT};
    let (light, level) = (tones::of(true).shelf_text, if high_contrast() { TEXT } else { STATUS });
    let on = |tile: Rgba| {
        let [r, g, b] = yggdrasil_conf::contrast::text_on([tile.0, tile.1, tile.2]);
        [light, (r, g, b, 255)].into_iter().find(|letter| ratio(*letter, tile) >= level).map(|letter| (tile, letter))
    };
    (0..10).find_map(|i| on(mix(tones::BLACK, accent, 0.68 * (10 - i) as f32 / 10.0))).unwrap_or((tones::BLACK, light))
}

/// Read the colour scheme and the accent (Settings > Appearance, `~/.config/yggdrasil/appearance.conf`; the scheme's own accent or the
/// operating system's when none was chosen); true when one of them changed.
pub fn refresh_colours() -> bool {
    let look = yggdrasil_conf::appearance::load();
    let scheme = tones::set_scheme(look.scheme);
    let changed = |i: usize, accent: [u8; 3]| {
        let [r, g, b] = yggdrasil_conf::contrast::with_text(accent);
        let packed = u32::from_be_bytes([0, r, g, b]);
        ACCENT_RGB[i].swap(packed, std::sync::atomic::Ordering::Relaxed) != packed
    };
    let accents = [look.accent(), look.accent_on(true)];
    accents.into_iter().enumerate().fold(scheme, |any, (i, a)| changed(i, a) || any)
}

/// The icon pack chosen in Settings > Appearance > Icons (None: Liki).
pub fn selected_icon_theme() -> Option<String> {
    yggdrasil_conf::appearance::icon_pack()
}

pub fn color(c: Rgba) -> Color {
    Color::from_rgba8(c.0, c.1, c.2, c.3)
}

/// A rounded rectangle path (x, y, w, h, radius).
pub fn rounded_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<SkPath> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let k = 0.552_284_8 * r; // circle approximated by cubic curves
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    p.close();
    p.finish()
}

/// A filled rounded rectangle: to the last bit what tiny-skia's `fill_path` draws (a test compares them), which mixes every point of
/// it by itself. Here only the corners are its work, on a small mask; what is between them are the same rows over and over.
pub fn fill_rounded(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba) {
    let Some(path) = rounded_path(x, y, w, h, r) else { return };
    if !fill_in_rows(pix, &path, r.min(w / 2.0).min(h / 2.0).max(0.0), color(c)) {
        fill_by_points(pix, &path, c);
    }
}

fn fill_by_points(pix: &mut Pixmap, path: &SkPath, c: Rgba) {
    let mut paint = Paint::default();
    paint.set_color(color(c));
    paint.anti_alias = true;
    pix.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
}

/// `fill_rounded` with the middle of the shape taken out of the mask. False for a shape that is not wholly on the picture.
fn fill_in_rows(pix: &mut Pixmap, path: &SkPath, r: f32, c: Color) -> bool {
    use tiny_skia::PathSegment;
    let b = path.bounds();
    let (left, top, right, bottom) = (b.left().floor(), b.top().floor(), b.right().ceil(), b.bottom().ceil());
    // (not a number is not on the picture either)
    if !(left >= 0.0 && top >= 0.0 && right <= pix.width() as f32 && bottom <= pix.height() as f32) {
        return false;
    }
    // the points of a corner; one more is the middle's
    let cap = r.ceil() as usize + 2;
    let (left, top, right, bottom) = (left as usize, top as usize, right as usize, bottom as usize);
    let (wide, high) = (right - left, bottom - top);
    let (cut_x, cut_y) = (wide.saturating_sub(2 * cap + 1), high.saturating_sub(2 * cap + 1));
    let (small_w, small_h) = (wide - cut_x, high - cut_y);
    let Some(mut mask) = tiny_skia::Mask::new(small_w as u32, small_h as u32) else { return false };
    // whole points are taken off, so every place between two of them stays the same
    let (mid_x, mid_y) = (f32::midpoint(b.left(), b.right()), f32::midpoint(b.top(), b.bottom()));
    let near = |v: f32, mid: f32, from: usize, cut: usize| v - (from + if v > mid { cut } else { 0 }) as f32;
    let at = |p: tiny_skia::Point| (near(p.x, mid_x, left, cut_x), near(p.y, mid_y, top, cut_y));
    let mut small = PathBuilder::new();
    for s in path.segments() {
        match s {
            PathSegment::MoveTo(p) => small.move_to(at(p).0, at(p).1),
            PathSegment::LineTo(p) => small.line_to(at(p).0, at(p).1),
            PathSegment::QuadTo(a, p) => small.quad_to(at(a).0, at(a).1, at(p).0, at(p).1),
            PathSegment::CubicTo(a, b, p) => small.cubic_to(at(a).0, at(a).1, at(b).0, at(b).1, at(p).0, at(p).1),
            PathSegment::Close => small.close(),
        }
    }
    let Some(small) = small.finish() else { return false };
    mask.fill_path(&small, FillRule::Winding, true, Transform::identity());

    let ink = Ink::of(c);
    let stride = pix.width() as usize;
    let rows = pix.data_mut().as_chunks_mut::<4>().0.chunks_exact_mut(stride);
    for (n, row) in rows.skip(top).take(high).enumerate() {
        let from = if n < cap { n } else { n.saturating_sub(cut_y).max(cap) };
        let covers = &mask.data()[from * small_w..][..small_w];
        let row = &mut row[left..right];
        if cut_x == 0 {
            ink.points(row, covers);
            continue;
        }
        let (one, rest) = row.split_at_mut(cap);
        let (middle, two) = rest.split_at_mut(cut_x + 1);
        ink.points(one, &covers[..cap]);
        ink.run(middle, covers[cap]);
        ink.points(two, &covers[cap + 1..]);
    }
    true
}

/// A colour that is laid over points, reckoned as tiny-skia does.
struct Ink {
    lanes: u64,
    alpha: u32,
}

impl Ink {
    fn of(c: Color) -> Ink {
        let c = c.premultiply().to_color_u8();
        Ink { lanes: lanes::of([c.red(), c.green(), c.blue(), c.alpha()]), alpha: u32::from(c.alpha()) }
    }

    /// Points that are covered each by its own share, runs of the same share together.
    fn points(&self, points: &mut [[u8; 4]], covers: &[u8]) {
        let mut at = 0;
        for same in covers.chunk_by(|a, b| a == b) {
            self.run(&mut points[at..at + same.len()], same[0]);
            at += same.len();
        }
    }

    fn run(&self, points: &mut [[u8; 4]], cover: u8) {
        let share = u32::from(cover);
        if share == 0 {
            return;
        }
        if self.alpha == 255 {
            if share == 255 {
                return points.fill(lanes::pixel(self.lanes));
            }
            for p in points {
                *p = lanes::pixel(lanes::shares(lanes::of(*p), 255 - share, self.lanes, share));
            }
            return;
        }
        let ink = if share == 255 { self.lanes } else { lanes::shares(self.lanes, share, 0, 0) };
        let (ink, through) = (lanes::pixel(ink), 255 - (ink >> 48) as u16);
        let over = |p: u8, i: u8| i + ((u16::from(p) * through + 255) >> 8) as u8;
        // (four points at a time in lanes of a fixed length: the compiler makes one step of each)
        let ink4: [u8; 16] = std::array::from_fn(|n| ink[n % 4]);
        let (fours, rest) = points.as_flattened_mut().as_chunks_mut::<16>();
        for four in fours {
            for (p, i) in four.iter_mut().zip(ink4) {
                *p = over(*p, i);
            }
        }
        for (p, i) in rest.iter_mut().zip(ink4) {
            *p = over(*p, i);
        }
    }
}

#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn stroke_rounded(pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, c: Rgba) {
    if let Some(path) = rounded_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(color(c));
        paint.anti_alias = true;
        let stroke = tiny_skia::Stroke { width, ..Default::default() };
        pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// A long rounded bar with its edge on an empty picture: the same as `fill_rounded` and `stroke_rounded` one after the other, but only
/// its two ends are drawn. What is between them is one line of pixels across the bar, over and over.
pub fn long_bar(pix: &mut Pixmap, (x, y, w, h): (f32, f32, f32, f32), r: f32, ground: Rgba, edge: (f32, Rgba)) {
    let draw = |pix: &mut Pixmap, dx: f32, dy: f32| {
        fill_rounded(pix, x - dx, y - dy, w, h, r, ground);
        stroke_rounded(pix, x - dx, y - dy, w, h, r, edge.0, edge.1);
    };
    let (wide, high) = (pix.width() as usize, pix.height() as usize);
    let along = w > h;
    // the pixels of an end, and where the second one starts
    let cap = (r + edge.0).ceil() as usize + 2;
    let (from, to, all) = if along { (x, x + w, wide) } else { (y, y + h, high) };
    let (first, last) = ((from - edge.0).floor().max(0.0) as usize, ((to + edge.0).ceil().max(0.0) as usize).min(all));
    let second = last.saturating_sub(cap);
    if first + 2 * cap >= second {
        return draw(pix, 0.0, 0.0);
    }
    let end = |at: usize| {
        let mut p = if along { Pixmap::new(cap as u32, high as u32) } else { Pixmap::new(wide as u32, cap as u32) }?;
        if along {
            draw(&mut p, at as f32, 0.0);
        } else {
            draw(&mut p, 0.0, at as f32);
        }
        Some(p)
    };
    let (Some(one), Some(two)) = (end(first), end(second)) else { return };
    let (one, two) = (one.data().as_chunks::<4>().0, two.data().as_chunks::<4>().0);
    let data = pix.data_mut().as_chunks_mut::<4>().0;
    if along {
        for ((line, one), two) in data.chunks_exact_mut(wide).zip(one.chunks_exact(cap)).zip(two.chunks_exact(cap)) {
            line[first..first + cap].copy_from_slice(one);
            line[first + cap..second].fill(one[cap - 1]);
            line[second..last].copy_from_slice(two);
        }
    } else {
        for (at, line) in data.chunks_exact_mut(wide).enumerate().take(last).skip(first) {
            let (end, row) = if at >= second { (two, at - second) } else { (one, (at - first).min(cap - 1)) };
            line.copy_from_slice(&end[row * wide..][..wide]);
        }
    }
}

/// A ring segment: from the top, clockwise, `frac` of the way round (1.0 is the whole circle).
pub fn stroke_arc(pix: &mut Pixmap, cx: f32, cy: f32, r: f32, width: f32, frac: f32, c: Rgba) {
    let frac = frac.clamp(0.0, 1.0);
    if frac <= 0.0 {
        return;
    }
    let n = ((frac * 96.0).ceil() as usize).max(2);
    let mut pb = PathBuilder::new();
    for i in 0..=n {
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac * (i as f32 / n as f32);
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(c));
        paint.anti_alias = true;
        let stroke = tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
        pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// A line through `pts` (not closed), with round ends and joins: a tick, a chevron.
pub fn stroke_lines(pix: &mut Pixmap, pts: &[(f32, f32)], width: f32, c: Rgba) {
    let mut pb = PathBuilder::new();
    for (i, &(x, y)) in pts.iter().enumerate() {
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(c));
        paint.anti_alias = true;
        let stroke =
            tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
        pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

pub fn fill_circle(pix: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Rgba) {
    fill_rounded(pix, cx - r, cy - r, r * 2.0, r * 2.0, r, c);
}

/// A filled shape through `pts` (closed), such as the battery's charging bolt.
pub fn fill_polygon(pix: &mut Pixmap, pts: &[(f32, f32)], c: Rgba) {
    let mut pb = PathBuilder::new();
    for (i, &(x, y)) in pts.iter().enumerate() {
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color(c));
        paint.anti_alias = true;
        pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

// ---------------------------------------------------------------- fonts

pub struct Fonts {
    pub regular: Face,
    pub bold: Face,
    /// Another one each time they are loaded, for the keys (drawn.rs).
    pub id: u64,
}

pub fn fc_match(pattern: &str) -> Option<PathBuf> {
    let out = std::process::Command::new("fc-match").args(["-f", "%{file}", pattern]).output().ok()?;
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim().to_string());
    p.is_file().then_some(p)
}

impl Fonts {
    /// The system's sans-serif font (the chosen one, or Atkinson Hyperlegible by default), regular and bold.
    pub fn load() -> Option<Fonts> {
        let regular = Face::load("sans-serif", false)?;
        let bold = Face::load("sans-serif:bold", true).or_else(|| Face::load("sans-serif", false))?;
        Some(Fonts { regular, bold, id: crate::drawn::next() })
    }

    /// Whether every letter of a text can be drawn, with this font or another that is installed (else there are boxes).
    pub fn can_draw(&self, text: &str) -> bool {
        self.regular.has(text)
    }
}

/// Draw `s` with its left edge at `x` and the text vertically centred on `cy`. Returns the width.
pub fn draw_text(pix: &mut Pixmap, font: &Face, size: f32, x: f32, cy: f32, c: Rgba, s: &str) -> f32 {
    #[cfg(test)]
    crate::readable::look(pix, (x, cy, text_width(font, size, s), size), c, s);
    let f = font.as_scaled(PxScale::from(size));
    let baseline = cy + (f.ascent() + f.descent()) / 2.0;
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    crate::letters::outlines(font, size, (x, baseline), s, &mut |o| {
        let b = o.px_bounds();
        let pixels = pix.pixels_mut();
        o.draw(|gx, gy, cov| {
            let px = b.min.x as i32 + gx as i32;
            let py = b.min.y as i32 + gy as i32;
            if px < 0 || py < 0 || px >= pw || py >= ph || cov <= 0.0 {
                return;
            }
            let a = cov * c.3 as f32 / 255.0;
            let idx = (py * pw + px) as usize;
            let d = pixels[idx];
            let blend = |src: u8, dst: u8| ((src as f32 * a) + dst as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
            let na = ((a * 255.0) + d.alpha() as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
            // The pixmap stores premultiplied colour: premultiply the source by `a` (done in blend).
            let r = blend(c.0, d.red()).min(na);
            let g2 = blend(c.1, d.green()).min(na);
            let bl = blend(c.2, d.blue()).min(na);
            pixels[idx] = tiny_skia::PremultipliedColorU8::from_rgba(r, g2, bl, na).unwrap_or(d);
        });
    })
}

// ---------------------------------------------------------------- icons

/// The kinds of icon an icon pack's folders are looked in for (named "apps/48", "48x48/apps", "apps/scalable", ...).
pub const ICON_CONTEXTS: [&str; 5] = ["apps", "places", "status", "actions", "devices"];

/// Loose icon files, looked in when no pack has the icon.
pub const LOOSE_ICONS: &str = "/usr/share/pixmaps";

/// What the drawn icons may weigh together before the least recently used go: about 2,000 icons of 48 px, or 450 of 96 px
/// (a 2x screen), many times what is on show at once (the start menu shows each app at up to four sizes; a hundred apps at 2x
/// are about 5 MB). It bounds what used to stay for good: every notification picture (a file each) and every size and colour
/// ever drawn (YGG-88).
const ICONS_KEPT_BYTES: usize = 16 << 20;

/// Between the path and the time in the name of a picture that is not of the pack (`Icons::get_own`).
const OWN: char = '\0';

/// An icon drawn (or found missing) and when it was last used.
struct Drawn {
    pix: Option<Pixmap>,
    used: u64,
    state: Stand,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stand {
    /// It is what it is: drawn, or found missing.
    Here,
    /// The panel's own picture, not from a file.
    Own,
    /// From before the folders changed: it stands until it is asked for, and then until the new one comes.
    Old,
    /// Asked for ahead of its being needed.
    Ahead,
    /// A picture was drawn without it (`new`), or with the one from before.
    Late { new: bool },
}

impl Drawn {
    /// Its weight in the cache: the pixels and the key and entry around them.
    fn weight(&self, key: &(String, u32)) -> usize {
        self.pix.as_ref().map(|p| p.data().len()).unwrap_or(0) + key.0.len() + 64
    }
}

pub struct Icons {
    cache: HashMap<(String, u32), Drawn>,
    /// What the cache weighs (`Drawn::weight`), and a count that orders the uses.
    weight: usize,
    uses: u64,
    themes: Vec<String>,
    /// What the icon folders looked like when the cache was filled (see `refresh_if_changed`).
    fp: u64,
    /// Another one each time the icons are looked for anew, for the keys (drawn.rs).
    pub id: u64,
    /// The person's own picture for the start button (`read_start_picture`).
    start: Option<Pixmap>,
    /// The operating system's logo for it, a drawing (SVG) (`read_mark`).
    mark: Option<Vec<u8>>,
    /// The threads that draw the icons (iconwork.rs). Without them (`new`) each is drawn when it is asked for.
    work: Option<Work>,
    /// Without them: the icon files.
    index: std::cell::OnceCell<Index>,
    /// Icons that came while another was waited for: taken up by `arrived`, between two pictures.
    late: Vec<Done>,
    patience: Patience,
    /// The icon asked for last is on its way, so nothing is known of it yet: no other one takes its place.
    pub waiting: bool,
    /// The icons on their way that were asked for since this was emptied: what a surface was drawn without (`drawn::Surface`).
    pub missed: Vec<(String, u32)>,
}

/// How long the thread that draws may wait for icons: a few usually come at once.
struct Patience {
    since: std::time::Instant,
    left: std::time::Duration,
}

impl Patience {
    const EVERY: std::time::Duration = std::time::Duration::from_millis(100);
    const EACH: std::time::Duration = std::time::Duration::from_millis(8);

    /// While the panel starts there is nothing on the screen yet that would stand still: its first picture is a whole one.
    fn at_start() -> Patience {
        Patience { since: std::time::Instant::now() + std::time::Duration::from_secs(1), left: std::time::Duration::from_millis(400) }
    }

    fn left(&mut self) -> std::time::Duration {
        let now = std::time::Instant::now();
        if now > self.since + Self::EVERY {
            *self = Patience { since: now, left: Self::EACH };
        }
        self.left
    }
}

/// Draws an icon from its file.
pub fn icon_from_file(index: &Index, job: &Job) -> Option<Pixmap> {
    let size = job.key.1;
    match &job.from {
        From::Pack(name, None) => render(&icon_file(index, name, size)?, size),
        From::Pack(name, Some(color)) => render_tinted(&icon_file(index, name, size)?, size, *color),
        From::File(path) => crate::fylgja::load_image(&path.display().to_string(), size, size, 0.0),
    }
}

/// The file for an icon name (or an absolute path), best match for `size`.
fn icon_file(index: &Index, name: &str, size: u32) -> Option<PathBuf> {
    if name.starts_with('/') {
        return Path::new(name).is_file().then(|| PathBuf::from(name));
    }
    let loose = || ["svg", "svgz", "png"].iter().map(|e| Path::new(LOOSE_ICONS).join(format!("{name}.{e}"))).find(|p| p.is_file());
    // an X11 program's own icon, kept by Yggdrasil's compositor for its window class (a window no desktop entry matches
    // is drawn with its class as the icon name)
    let own = || yggdrasil_conf::dirs::window_icons().zip(yggdrasil_conf::dirs::window_icon_file(name)).map(|(d, f)| d.join(f));
    index.find(name, size).or_else(loose).or_else(|| own().filter(|p| p.is_file()))
}

fn render(path: &Path, size: u32) -> Option<Pixmap> {
    let data = std::fs::read(path).ok()?;
    if path.extension().map(|e| e == "png").unwrap_or(false) {
        let src = Pixmap::decode_png(&data).ok()?;
        return fitted(&src, size);
    }
    svg_fitted(&data, size)
}

/// An icon drawn in one colour (`color`, like the text beside it), whatever colours its file names.
fn render_tinted(path: &Path, size: u32, color: Rgba) -> Option<Pixmap> {
    let svg = std::fs::read_to_string(path).ok()?;
    // line icons draw in currentColor; solid ones take the colour as their fill
    svg_fitted(recolor(&svg, &format!("#{:02x}{:02x}{:02x}", color.0, color.1, color.2)).as_bytes(), size)
}

fn svg_fitted(data: &[u8], size: u32) -> Option<Pixmap> {
    let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).ok()?;
    let sz = tree.size();
    let mut pm = Pixmap::new(size, size)?;
    let scale = (size as f32 / sz.width()).min(size as f32 / sz.height());
    let tx = (size as f32 - sz.width() * scale) / 2.0;
    let ty = (size as f32 - sz.height() * scale) / 2.0;
    resvg::render(&tree, Transform::from_scale(scale, scale).post_translate(tx, ty), &mut pm.as_mut());
    Some(pm)
}

impl Icons {
    /// With threads of its own that draw the icons; `tell` is called when some have come, and then `arrived` is to be.
    pub fn drawn_apart(tell: impl Fn() + Send + Sync + 'static) -> Icons {
        let i = Icons::new();
        Icons { work: Some(Work::new(i.theme_dirs(), icon_from_file, tell)), ..i }
    }

    pub fn new() -> Icons {
        let mut i = Icons {
            cache: HashMap::new(),
            weight: 0,
            uses: 0,
            themes: Self::chain(selected_icon_theme().as_deref()),
            fp: 0,
            id: crate::drawn::next(),
            start: None,
            mark: None,
            work: None,
            index: Default::default(),
            late: vec![],
            patience: Patience::at_start(),
            waiting: false,
            missed: vec![],
        };
        i.fp = i.fingerprint();
        i
    }

    /// With threads that draw with `draw` instead, and a panel that has started.
    #[cfg(test)]
    pub fn drawn_by(draw: crate::iconwork::Draw) -> Icons {
        let mut i = Icons { work: Some(Work::new(vec![], draw, || {})), ..Icons::none() };
        i.started();
        i
    }

    /// As in a panel that has started.
    #[cfg(test)]
    pub fn started(&mut self) {
        self.patience = Patience { since: std::time::Instant::now(), left: Patience::EACH };
    }

    /// Without any pack: what the panel draws where an icon is missing.
    #[cfg(test)]
    pub fn none() -> Icons {
        Icons { themes: vec![], ..Icons::new() }
    }

    /// An icon of a test's own.
    #[cfg(test)]
    pub fn put(&mut self, name: &str, size: u32, pix: Pixmap) {
        self.cached((name.into(), size), |_| Some(pix));
    }

    /// A number that changes when files appear in, or leave, the icon folders of the packs in use (looked at every 4 s only when
    /// the folders cannot be watched).
    fn fingerprint(&self) -> u64 {
        let mut h: u64 = 1469598103934665603;
        for root in Self::roots() {
            for theme in &self.themes {
                for sub in ["", "apps/scalable", "scalable/apps", "places/scalable", "apps", "256x256/apps", "192x192/apps", "128x128/apps"]
                {
                    let t = std::fs::metadata(root.join(theme).join(sub))
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos() as u64)
                        .unwrap_or(0);
                    h = (h ^ t).wrapping_mul(1099511628211);
                }
            }
        }
        h
    }

    /// Forget every icon found so far when the icon pack's files changed (an app's icon added or replaced); true when that happened.
    pub fn refresh_if_changed(&mut self) -> bool {
        let fp = self.fingerprint();
        if fp != self.fp {
            self.fp = fp;
            self.clear();
            return true;
        }
        false
    }

    /// The lookup order: the icon pack chosen in Settings first (if it is not one of ours already), then
    /// Liki, the desktop's own pack, which fills in whatever the chosen pack has no icon for.
    fn chain(chosen: Option<&str>) -> Vec<String> {
        const BASE: [&str; 2] = ["Liki", "hicolor"];
        let mut v: Vec<String> = vec![];
        if let Some(c) = chosen {
            if c != "Liki" {
                // another pack: then hicolor, where Minos's icon for that pack is put (the pack's own
                // file-manager icon if it has no Minos one), then Liki's to fill the gaps
                v.push(c.to_string());
                v.push("hicolor".to_string());
            }
        }
        v.extend(BASE.iter().map(|s| s.to_string()));
        v
    }

    /// The icon pack was changed in Settings: use it from now on.
    pub fn set_pack(&mut self, chosen: Option<&str>) {
        self.themes = Self::chain(chosen);
        self.clear();
    }

    /// The folders of the packs in use (the user's, then the system's): what `find` looks in, below the folders named in
    /// `ICON_CONTEXTS`.
    pub fn theme_dirs(&self) -> Vec<PathBuf> {
        Self::roots().iter().flat_map(|r| self.themes.iter().map(move |t| r.join(t))).collect()
    }

    fn roots() -> Vec<PathBuf> {
        let mut v = vec![];
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(h).join(".local/share/icons"));
        }
        v.push(PathBuf::from("/usr/share/icons"));
        v
    }

    /// A symbolic (single-colour) icon painted in `color`: these have no colour of their own and would be black on a dark bar.
    pub fn get_tinted(&mut self, name: &str, size: u32, color: Rgba) -> Option<&Pixmap> {
        let key = (format!("{name}#{:02x}{:02x}{:02x}", color.0, color.1, color.2), size);
        self.of_file(key, From::Pack(name.into(), Some(color)))
    }

    /// An SVG that ships inside the program, drawn in one colour (for a solid mark).
    pub fn get_svg(&mut self, name: &str, svg: &str, size: u32, color: Rgba) -> Option<&Pixmap> {
        let key = (format!("{name}#{:02x}{:02x}{:02x}", color.0, color.1, color.2), size);
        self.cached(key, |_| {
            let tinted = svg.replacen("<path", &format!("<path fill='#{:02x}{:02x}{:02x}'", color.0, color.1, color.2), 1);
            resvg::usvg::Tree::from_data(tinted.as_bytes(), &resvg::usvg::Options::default()).ok().and_then(|tree| {
                let sz = tree.size();
                let mut pm = Pixmap::new(size, size)?;
                let scale = (size as f32 / sz.width()).min(size as f32 / sz.height());
                resvg::render(&tree, Transform::from_scale(scale, scale), &mut pm.as_mut());
                Some(pm)
            })
        })
    }

    /// Forget every icon drawn so far (an icon file changed on disk, like Minos's when the accent colour changes).
    /// With the threads each stands as it was until it is drawn anew, so nothing on the screen goes for a moment.
    pub fn clear(&mut self) {
        self.id = crate::drawn::next();
        self.index = Default::default();
        self.late.clear();
        let dirs = self.theme_dirs();
        match &self.work {
            None => self.cache.clear(),
            Some(w) => {
                w.again(dirs);
                self.cache.retain(|_, d| !matches!(d.state, Stand::Own | Stand::Ahead | Stand::Late { new: true }));
                self.cache.values_mut().for_each(|d| d.state = Stand::Old);
            }
        }
        self.weight = self.cache.iter().map(|(k, d)| d.weight(k)).sum();
    }

    /// Takes up the icons that came since. Those with which something that is shown looks different.
    pub fn arrived(&mut self) -> Vec<(String, u32)> {
        let Some(work) = &self.work else { return vec![] };
        let round = work.round();
        self.late.extend(work.done.try_iter());
        let mut other = vec![];
        for d in std::mem::take(&mut self.late).into_iter().filter(|d| d.round == round) {
            let was = self.cache.get(&d.key);
            let looks_different = was.is_some_and(|was| match was.state {
                Stand::Late { new } => new || was.pix.as_ref().map(|p| p.data()) != d.pix.as_ref().map(|p| p.data()),
                _ => false,
            });
            let used = was.map_or(0, |was| was.used);
            if looks_different {
                other.push(d.key.clone());
            }
            self.keep(d.key, Drawn { pix: d.pix, used, state: Stand::Here });
        }
        other
    }

    /// Has an app's icon drawn before it is needed.
    pub fn ahead(&mut self, name: &str, size: u32) {
        let key = (name.to_string(), size);
        let Some(work) = self.work.as_ref().filter(|_| !self.cache.contains_key(&key)) else { return };
        work.ask(Job { key: key.clone(), from: From::Pack(name.into(), None) }, true);
        self.keep(key, Drawn { pix: None, used: self.uses, state: Stand::Ahead });
    }

    /// An icon that is drawn from a file. None: there is none, or it is still on its way (`waiting`).
    fn of_file(&mut self, key: (String, u32), from: From) -> Option<&Pixmap> {
        let job = Job { key, from };
        if self.work.is_none() {
            let draw = |i: &Self| icon_from_file(i.index.get_or_init(|| Index::read(&i.theme_dirs())), &job);
            return self.cached(job.key.clone(), draw);
        }
        self.uses += 1;
        let used = self.uses;
        let state = self.cache.get_mut(&job.key).map(|d| {
            d.used = used;
            d.state
        });
        self.waiting = false;
        match state {
            Some(Stand::Here | Stand::Own) => {}
            Some(Stand::Late { new }) => self.waiting = new,
            // the one from before stands in for it
            Some(Stand::Old) => {
                self.ask(&job);
                self.cache.get_mut(&job.key)?.state = Stand::Late { new: false };
            }
            None | Some(Stand::Ahead) => {
                let come = self.wait_for(&job);
                self.waiting = come.is_none();
                let state = if self.waiting { Stand::Late { new: true } } else { Stand::Here };
                self.keep(job.key.clone(), Drawn { pix: come.flatten(), used, state });
            }
        }
        let there = self.cache.get(&job.key)?;
        if matches!(there.state, Stand::Late { .. }) && !self.missed.contains(&job.key) {
            self.missed.push(job.key);
        }
        there.pix.as_ref()
    }

    fn ask(&self, job: &Job) {
        if let Some(w) = &self.work {
            w.ask(job.clone(), false);
        }
    }

    /// The icon, if it comes while there is patience left. (The others that come meanwhile wait for `arrived`: what is being drawn
    /// has been drawn without them.)
    fn wait_for(&mut self, job: &Job) -> Option<Option<Pixmap>> {
        let work = self.work.as_ref()?;
        let round = work.round();
        let mine = |d: &Done| d.key == job.key && d.round == round;
        self.late.extend(work.done.try_iter());
        if let Some(at) = self.late.iter().position(mine) {
            return Some(self.late.swap_remove(at).pix);
        }
        work.ask(job.clone(), false);
        let (from, left) = (std::time::Instant::now(), self.patience.left());
        let mut come = None;
        while let Some(d) = left.checked_sub(from.elapsed()).and_then(|t| work.done.recv_timeout(t).ok()) {
            if mine(&d) {
                come = Some(d.pix);
                break;
            }
            self.late.push(d);
        }
        self.patience.left = left.saturating_sub(from.elapsed());
        come
    }

    /// A picture from a file that is not of the pack, as it was at `time` (a tray icon from its app's own folder, `tray::Own`).
    pub fn get_own(&mut self, path: &Path, time: std::time::SystemTime, size: u32) -> Option<&Pixmap> {
        let path = path.display().to_string();
        self.of_file((format!("{path}{OWN}{time:?}"), size), From::File(path.into()))
    }

    /// The start button's mark: the person's own picture in its own colours, else the operating system's logo in `ink`.
    pub fn start_mark(&mut self, size: u32, ink: Rgba) -> Option<&Pixmap> {
        if self.start.is_some() {
            return self.cached(("start-button".into(), size), |i| fitted(i.start.as_ref()?, size));
        }
        if self.mark.is_some() {
            let key = (format!("the system's mark#{:02x}{:02x}{:02x}", ink.0, ink.1, ink.2), size);
            // (one that cannot be drawn is Yggdrasil's own, below)
            if self.cached(key.clone(), |i| in_one_colour(i.mark.as_ref()?, size, ink)).is_some() {
                return self.cached(key, |_| None);
            }
        }
        self.get_svg("logo-solid", include_str!("../assets/logo-solid.svg"), size, ink)
    }

    /// Reads the operating system's logo for the start button (`mark` in its branding).
    pub fn read_mark(&mut self, file: &Path) {
        self.mark = short_file(file);
        self.clear();
    }

    /// Reads the start button's own picture, now and when its file changes. Whether there is another one now.
    pub fn read_start_picture(&mut self, file: &Path) -> bool {
        let now = short_file(file).filter(|d| yggdrasil_conf::start_picture::is_ours(d)).and_then(|d| Pixmap::decode_png(&d).ok());
        let other = now.as_ref().map(|p| p.data()) != self.start.as_ref().map(|p| p.data());
        if other {
            self.start = now;
            self.clear();
        }
        other
    }

    /// The app they were read for is gone, or has others: these files' pictures go.
    pub fn forget_own(&mut self, paths: &[&Path]) {
        let of = |name: &str| name.rsplit_once(OWN).is_some_and(|(p, _)| paths.contains(&Path::new(p)));
        let gone: Vec<(String, u32)> = self.cache.keys().filter(|k| of(&k.0)).cloned().collect();
        for k in gone {
            if let Some(d) = self.cache.remove(&k) {
                self.weight -= d.weight(&k);
            }
        }
    }

    /// The icon under `key`, drawn by `draw` the first time it is asked for; past `ICONS_KEPT_BYTES` the least recently used go
    /// (down to three quarters of it, so a full cache does not sort on every new icon).
    fn cached(&mut self, key: (String, u32), draw: impl FnOnce(&Self) -> Option<Pixmap>) -> Option<&Pixmap> {
        self.uses += 1;
        let now = self.uses;
        if let Some(d) = self.cache.get_mut(&key) {
            d.used = now;
        } else {
            let d = Drawn { pix: draw(self), used: now, state: Stand::Own };
            self.keep(key.clone(), d);
        }
        self.cache.get(&key).and_then(|d| d.pix.as_ref())
    }

    fn keep(&mut self, key: (String, u32), d: Drawn) {
        let now = d.used;
        self.weight += d.weight(&key);
        if let Some(was) = self.cache.get(&key) {
            self.weight -= was.weight(&key);
        }
        self.cache.insert(key, d);
        if self.weight > ICONS_KEPT_BYTES {
            self.shed(ICONS_KEPT_BYTES / 4 * 3, now);
        }
    }

    /// Lets the least recently used icons go until the cache weighs at most `to`; never the one used at `now`, nor one that is on its
    /// way (`arrived` is to know that a picture waits for it).
    fn shed(&mut self, to: usize, now: u64) {
        let mut by_use: Vec<(u64, (String, u32))> = self
            .cache
            .iter()
            .filter(|(_, d)| d.used != now && !matches!(d.state, Stand::Late { .. }))
            .map(|(k, d)| (d.used, k.clone()))
            .collect();
        by_use.sort_unstable_by_key(|(used, _)| *used);
        for (_, k) in by_use {
            if self.weight <= to {
                break;
            }
            if let Some(d) = self.cache.remove(&k) {
                self.weight -= d.weight(&k);
            }
        }
    }

    /// An app's icon; an app that no pack has an icon for gets the default app icon.
    pub fn get_app(&mut self, name: &str, size: u32) -> Option<&Pixmap> {
        // (one on its way has a letter in its place, as in `waiting`, and not another icon)
        if self.get(name, size).is_some() || self.waiting {
            return self.get(name, size);
        }
        self.get("application-default-icon", size)
    }

    pub fn get(&mut self, name: &str, size: u32) -> Option<&Pixmap> {
        if name == password_icon::APP {
            // (no pack's: what the password box shows)
            self.waiting = false;
            let svg = password_icon::svg(accent_in_use(0));
            return self.cached((svg.clone(), size), |_| svg_fitted(svg.as_bytes(), size));
        }
        self.of_file((name.to_string(), size), From::Pack(name.into(), None))
    }
}

/// Runs `draw`, which draws within `r`, but keeps only what it draws between the lines `top` and `end` (all in pixels): something that
/// is cut off there.
pub fn between(pix: &mut Pixmap, r: (f32, f32, f32, f32), (top, end): (f32, f32), draw: impl FnOnce(&mut Pixmap)) {
    let (left, right) = (r.0.floor().max(0.0) as i32, (r.0 + r.2).ceil() as i32);
    let strip = |from: f32, to: f32| {
        let at = IntRect::from_ltrb(left, from.max(0.0) as i32, right, to as i32)?;
        Some((at, pix.clone_rect(at)?))
    };
    let kept = [strip(r.1.floor(), top.round()), strip(end.round(), (r.1 + r.3).ceil())];
    draw(pix);
    let back = tiny_skia::PixmapPaint { blend_mode: tiny_skia::BlendMode::Source, ..Default::default() };
    for (at, was) in kept.into_iter().flatten() {
        pix.draw_pixmap(at.x(), at.y(), was.as_ref(), &back, Transform::identity(), None);
    }
}

/// Runs `draw`, which draws within `r`, but keeps only what it draws from `left` to `right` (all in pixels).
pub fn beside(pix: &mut Pixmap, r: (f32, f32, f32, f32), (left, right): (f32, f32), draw: impl FnOnce(&mut Pixmap)) {
    let strip = |from: f32, to: f32| {
        let at = IntRect::from_ltrb(from as i32, r.1.floor().max(0.0) as i32, to as i32, (r.1 + r.3).ceil() as i32)?;
        Some((at, pix.clone_rect(at)?))
    };
    let kept = [strip(r.0.floor(), left.round()), strip(right.round(), (r.0 + r.2).ceil())];
    draw(pix);
    let back = tiny_skia::PixmapPaint { blend_mode: tiny_skia::BlendMode::Source, ..Default::default() };
    for (at, was) in kept.into_iter().flatten() {
        pix.draw_pixmap(at.x(), at.y(), was.as_ref(), &back, Transform::identity(), None);
    }
}

pub fn draw_pixmap(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32) {
    dst.draw_pixmap(x, y, src.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
}

/// An app's icon on a menu or a card. On a light one a white icon (Steam's) gets a thin edge, or nothing of it is seen.
pub fn draw_app(dst: &mut Pixmap, icon: &Pixmap, x: i32, y: i32) {
    let middle = |from: i32, wide: u32| u32::try_from(from + wide as i32 / 2).unwrap_or(0);
    // what it is drawn on
    let ground = dst.pixel(middle(x, icon.width()), middle(y, icon.height())).map(|p| p.demultiply());
    match ground.filter(|g| g.alpha() > 0).map(|g| [g.red(), g.green(), g.blue()]) {
        Some(ground) if yggdrasil_conf::contrast::luminance(ground) >= 0.5 => {
            let mut edged = icon.clone();
            yggdrasil_conf::pale::outline(edged.data_mut(), icon.width() as usize, ground);
            draw_pixmap(dst, &edged, x, y);
        }
        _ => draw_pixmap(dst, icon, x, y),
    }
}

/// A square picture made smaller, or larger, to `size` with its corner at `x`, `y`: neither has to be whole pixels, so something that
/// moves and grows does it evenly. Fast, for a picture for each frame, and good down to half the size.
pub fn draw_sized(dst: &mut Pixmap, src: &Pixmap, x: f32, y: f32, size: f32) {
    // along one axis, for each pixel: the two of the picture that it lies between, how near it is to the second, and how much of
    // it the picture covers (both of 256)
    let axis = |from: f32, wide: u32, have: u32| -> Vec<(usize, usize, usize, u32, u32)> {
        let last = have as f32 - 1.0;
        let pixels = from.floor().max(0.0) as usize..((from + size).ceil().max(0.0) as usize).min(wide as usize);
        let of = pixels.map(|p| {
            let at = ((p as f32 + 0.5 - from) * have as f32 / size - 0.5).clamp(0.0, last);
            let covers = (p as f32 + 1.0).min(from + size) - (p as f32).max(from);
            let near = ((at - at.floor()) * 256.0) as u32;
            (p, at as usize, (at as usize + 1).min(last as usize), near, (covers * 256.0) as u32)
        });
        of.collect()
    };
    if size < 1.0 || src.width() == 0 || src.height() == 0 {
        return;
    }
    let (across, down) = (axis(x, dst.width(), src.width()), axis(y, dst.height(), src.height()));
    let (wide, have) = (dst.width() as usize, src.width() as usize);
    let from = src.data().as_chunks::<4>().0;
    let to = dst.data_mut().as_chunks_mut::<4>().0;
    // a line of the picture between two of its rows
    let mut between = vec![0u64; have];
    for (py, row, below, v, covers_y) in down {
        let (row, below) = (&from[row * have..][..have], &from[below * have..][..have]);
        for ((mix, a), b) in between.iter_mut().zip(row).zip(below) {
            *mix = lanes::mix(lanes::of(*a), lanes::of(*b), v);
        }
        let line = &mut to[py * wide..][..wide];
        for &(px, a, b, h, covers_x) in &across {
            let mut ink = lanes::mix(between[a], between[b], h);
            let covers = (covers_x * covers_y) >> 8;
            if covers < 256 {
                ink = lanes::mix(0, ink, covers);
            }
            line[px] = match (ink >> 48) as u32 {
                255 => lanes::pixel(ink),
                // (a colour is never brighter than its alpha, so the sum stays within its lane)
                alpha => lanes::pixel(ink + lanes::mix(lanes::of(line[px]), 0, alpha + (alpha >> 7))),
            };
        }
    }
}

/// The four bytes of a pixel, worked on together: each in a lane of 16 bits.
mod lanes {
    const BYTES: u64 = 0x00ff_00ff_00ff_00ff;

    pub fn of(pixel: [u8; 4]) -> u64 {
        let p = u64::from(u32::from_le_bytes(pixel));
        let p = (p | p << 16) & 0x0000_ffff_0000_ffff;
        (p | p << 8) & BYTES
    }

    pub fn pixel(lanes: u64) -> [u8; 4] {
        let p = (lanes | lanes >> 8) & 0x0000_ffff_0000_ffff;
        ((p | p >> 16) as u32).to_le_bytes()
    }

    /// So many 255ths of each of two, added, rounded as tiny-skia does.
    pub fn shares(a: u64, of_a: u32, b: u64, of_b: u32) -> u64 {
        ((a * u64::from(of_a) + b * u64::from(of_b) + BYTES) >> 8) & BYTES
    }

    /// Between two, `near` of 256 toward the second.
    pub fn mix(a: u64, b: u64, near: u32) -> u64 {
        let near = u64::from(near);
        ((a * (256 - near) + b * near + 0x0080_0080_0080_0080) >> 8) & BYTES
    }
}

/// A picture whole in a square of `size`, in its middle.
/// What is in a file, at most a megabyte of it.
fn short_file(file: &Path) -> Option<Vec<u8>> {
    let f = file.is_file().then(|| std::fs::File::open(file).ok())??;
    let mut data = vec![];
    std::io::Read::read_to_end(&mut std::io::Read::take(f, 1 << 20), &mut data).ok()?;
    Some(data)
}

/// The shape of a drawing (SVG), in the middle of `size` pixels, all of it in `ink`.
fn in_one_colour(svg: &[u8], size: u32, ink: Rgba) -> Option<Pixmap> {
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pm = Pixmap::new(size, size)?;
    let (w, h, side) = (tree.size().width(), tree.size().height(), size as f32);
    let scale = (side / w).min(side / h);
    let place = Transform::from_row(scale, 0.0, 0.0, scale, (side - w * scale) / 2.0, (side - h * scale) / 2.0);
    resvg::render(&tree, place, &mut pm.as_mut());
    for p in pm.pixels_mut() {
        *p = tiny_skia::Color::from_rgba8(ink.0, ink.1, ink.2, p.alpha()).premultiply().to_color_u8();
    }
    Some(pm)
}

fn fitted(src: &Pixmap, size: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(size, size)?;
    let scale = (size as f32 / src.width() as f32).min(size as f32 / src.height() as f32);
    if scale < 1.0 {
        // Shrinking a big picture (the pack's app icons are 1024 px) straight to a few dozen pixels
        // samples it too sparsely and looks jagged: average it down instead, then place it as it is.
        let (tw, th) = (((src.width() as f32 * scale).round() as u32).max(1), ((src.height() as f32 * scale).round() as u32).max(1));
        let small = area_resize(src, tw, th)?;
        let (tx, ty) = ((size - tw) / 2, (size - th) / 2);
        pm.draw_pixmap(tx as i32, ty as i32, small.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
        return Some(pm);
    }
    let tx = (size as f32 - src.width() as f32 * scale) / 2.0;
    let ty = (size as f32 - src.height() as f32 * scale) / 2.0;
    let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
    pm.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_scale(scale, scale).post_translate(tx, ty), None);
    Some(pm)
}

/// `src` shrunk to `dw` x `dh` by averaging every source pixel under each new one (a box filter with
/// fractional edges, on premultiplied colour, so thin lines fade instead of vanishing and edges stay clean).
pub fn area_resize(src: &Pixmap, dw: u32, dh: u32) -> Option<Pixmap> {
    let s = src.data();
    let row = src.width() as usize * 4;
    area_resize_rows(src.width(), src.height(), dw, dh, |y, out| out.copy_from_slice(&s[y * row..(y + 1) * row]))
}

/// [`area_resize`] of a `sw` x `sh` picture handed over a row at a time: `row(y, out)` writes row `y` (premultiplied RGBA) into
/// `out`. It holds a row of the source and two of the result, never the whole picture: a window's picture for the dock was
/// copied whole and then held a second time, as numbers, for the first pass (2 MB and more a window, each time), and that
/// memory stayed with the allocator of the thread that took it (docs/COMPOSITOR.md, "Lightness").
pub fn area_resize_rows(sw: u32, sh: u32, dw: u32, dh: u32, mut row: impl FnMut(usize, &mut [u8])) -> Option<Pixmap> {
    let (sw, sh, dw_, dh_) = (sw as usize, sh as usize, dw as usize, dh as usize);
    if sw == 0 || sh == 0 {
        return None;
    }
    let mut out = Pixmap::new(dw, dh)?;
    let (kx, ky) = (sw as f32 / dw_ as f32, sh as f32 / dh_ as f32);
    let mut src = vec![0u8; sw * 4];
    // one source row shrunk along x (the first pass), which source row that is, and the result row being summed
    let mut mid = vec![0f32; dw_ * 4];
    let mut mid_of = None;
    let mut acc = vec![0f32; dw_ * 4];
    let d = out.data_mut();
    for y in 0..dh_ {
        let (a, b) = (y as f32 * ky, (y + 1) as f32 * ky);
        acc.fill(0.0);
        let mut sy = a.floor() as usize;
        while (sy as f32) < b && sy < sh {
            if mid_of != Some(sy) {
                row(sy, &mut src);
                for x in 0..dw_ {
                    let (a, b) = (x as f32 * kx, (x + 1) as f32 * kx);
                    let mut sum = [0f32; 4];
                    let mut sx = a.floor() as usize;
                    while (sx as f32) < b && sx < sw {
                        let w = (b.min(sx as f32 + 1.0) - a.max(sx as f32)).max(0.0);
                        for c in 0..4 {
                            sum[c] += src[sx * 4 + c] as f32 * w;
                        }
                        sx += 1;
                    }
                    for c in 0..4 {
                        mid[x * 4 + c] = sum[c] / kx;
                    }
                }
                mid_of = Some(sy);
            }
            let w = (b.min(sy as f32 + 1.0) - a.max(sy as f32)).max(0.0);
            for (acc, m) in acc.iter_mut().zip(&mid) {
                *acc += m * w;
            }
            sy += 1;
        }
        for (o, acc) in d[y * dw_ * 4..(y + 1) * dw_ * 4].iter_mut().zip(&acc) {
            *o = (acc / ky).round().clamp(0.0, 255.0) as u8;
        }
    }
    Some(out)
}

#[cfg(test)]
mod accent_tests {
    use super::*;

    /// Every shape is the same to the last bit as the one tiny-skia mixes point by point (YGG-623).
    #[test]
    fn a_shape_filled_in_rows_is_the_one_filled_by_points() {
        let ground = |w: u32, h: u32| {
            let mut p = Pixmap::new(w, h).unwrap();
            for (n, px) in p.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let a = (n * 7 % 256) as u8;
                *px = [a / 3, a / 2, a, a];
            }
            p
        };
        let inks = [(255, 255, 255, 255), (20, 16, 40, 255), (40, 30, 80, 140), (255, 255, 255, 18), (200, 90, 10, 1), (9, 9, 9, 0)];
        let mut n = 0;
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            for (x, y, w, h) in [
                (0.0, 0.0, 90.0, 70.0),
                (7.0, 5.0, 81.0, 36.0),
                (3.5, 9.25, 20.3, 58.7),
                (12.0, 12.0, 22.0, 22.0),
                (70.4, 1.0, 9.0, 3.0),
                (60.1, 10.6, 1.5, 50.0),
            ] {
                for r in [0.0, 1.0, 6.0, 12.5, 18.0, 400.0] {
                    for c in inks {
                        let (x, y, w, h, r) = (x * scale, y * scale, w * scale, h * scale, r * scale);
                        let (wide, high) = ((90.0 * scale).ceil() as u32, (70.0 * scale).ceil() as u32);
                        let (mut ours, mut theirs) = (ground(wide, high), ground(wide, high));
                        let path = rounded_path(x, y, w, h, r).unwrap();
                        assert!(
                            fill_in_rows(&mut ours, &path, r.min(w / 2.0).min(h / 2.0), color(c)),
                            "{x} {y} {w} {h} r {r} at {scale}: {:?}",
                            path.bounds()
                        );
                        fill_by_points(&mut theirs, &path, c);
                        let differ = ours.data().iter().zip(theirs.data()).filter(|(a, b)| a != b).count();
                        assert_eq!(differ, 0, "{x} {y} {w} {h} r {r} {c:?} at {scale}");
                        n += 1;
                    }
                }
            }
        }
        assert_eq!(n, 4 * 6 * 6 * 6);
    }

    /// A shape that reaches over the picture's edge is drawn too, and one beside it draws nothing.
    #[test]
    fn a_shape_over_the_edge_is_drawn() {
        let mut p = Pixmap::new(20, 20).unwrap();
        fill_rounded(&mut p, -5.0, -5.0, 15.0, 15.0, 4.0, (255, 255, 255, 255));
        assert_eq!((p.pixel(0, 0).unwrap().alpha(), p.pixel(12, 12).unwrap().alpha()), (255, 0));
        fill_rounded(&mut p, 40.0, 40.0, 15.0, 15.0, 4.0, (255, 255, 255, 255));
        fill_rounded(&mut p, f32::NAN, 0.0, 15.0, 15.0, 4.0, (255, 255, 255, 255));
        assert_eq!(p.pixel(19, 19).unwrap().alpha(), 0);
    }

    /// How long a card takes both ways: `cargo test --release how_long -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn how_long_a_card_takes() {
        for (w, h) in [(640_u32, 720_u32), (1280, 1440), (280, 36)] {
            let mut p = Pixmap::new(w, h).unwrap();
            let path = rounded_path(0.0, 0.0, w as f32, h as f32, 18.0).unwrap();
            let time = |draw: &mut dyn FnMut()| {
                (0..50)
                    .map(|_| {
                        let t = std::time::Instant::now();
                        draw();
                        t.elapsed().as_micros()
                    })
                    .min()
                    .unwrap()
            };
            let c = (30, 24, 50, 200);
            let theirs = time(&mut || fill_by_points(&mut p, &path, c));
            let ours = time(&mut || fill_rounded(&mut p, 0.0, 0.0, w as f32, h as f32, 18.0, c));
            println!("{w}x{h}: {theirs} us by points, {ours} us in rows");
        }
    }

    const PURPLE: Rgba = (124, 84, 214, 255);
    /// The accents of Settings that are lightest and darkest, some between, and what somebody may write by hand.
    const ACCENTS: [Rgba; 9] = [
        PURPLE,
        (255, 214, 10, 255),
        (255, 159, 10, 255),
        (101, 0, 11, 255),
        (0, 122, 255, 255),
        (255, 255, 255, 255),
        (0, 0, 0, 255),
        (128, 128, 128, 255),
        (255, 230, 0, 255),
    ];

    /// Whether two colours are the same to the eye: no channel is more than `by` levels away.
    fn near(a: Rgba, b: Rgba, by: u8) -> bool {
        a.0.abs_diff(b.0) <= by && a.1.abs_diff(b.1) <= by && a.2.abs_diff(b.2) <= by && a.3 == b.3
    }

    /// The start menu's chosen row and the tile with a letter follow the accent; with the standard purple they are what they were
    /// as fixed colours, and with every other one they can be read.
    #[test]
    fn a_chosen_row_and_a_letters_tile_follow_the_accent_and_stay_readable() {
        let (dark, light) = (tones::of(true), tones::of(false));
        assert!(near(select_for(PURPLE, dark.start, dark.start_text, 0.42), (58, 42, 107, 255), 6));
        assert!(near(select_for(PURPLE, light.start, light.start_text, 0.25), (218, 206, 246, 255), 4));
        assert!(near(letter_tile_for(PURPLE).0, (84, 58, 140, 255), 6));
        assert_eq!(letter_tile_for(PURPLE).1, dark.shelf_text);
        for a in ACCENTS {
            for (t, most) in [(dark, 0.42), (light, 0.25)] {
                let chosen = select_for(a, t.start, t.start_text, most);
                assert!(reads(t.start_text, chosen), "text on a row chosen in {a:?}: {chosen:?}");
            }
            let (tile, letter) = letter_tile_for(a);
            assert!(reads(letter, tile), "the letter {letter:?} on {tile:?} for {a:?}");
        }
        // with high contrast the letter has that one's level
        set_access(&yggdrasil_conf::PanelConf { high_contrast: true, ..Default::default() });
        for a in ACCENTS {
            let [r, g, b] = hc_accent([a.0, a.1, a.2]);
            let (tile, letter) = letter_tile_for((r, g, b, 255));
            assert!(ratio(letter, tile) >= yggdrasil_conf::contrast::TEXT, "the letter {letter:?} on {tile:?} for {a:?}");
        }
        set_access(&yggdrasil_conf::PanelConf::default());
        // the accent as it is: no less of it than the text needs
        let yellow = select_for(ACCENTS[1], dark.start, dark.start_text, 0.42);
        assert!(yellow.0 > 90 && yellow.2 < 30, "a yellow row stays yellow: {yellow:?}");
        let white = select_for(tones::WHITE, dark.start, dark.start_text, 0.42);
        assert!(white != mix(dark.start, tones::WHITE, 0.42) && white.0 > dark.start.0 + 60, "less of a white one, not none: {white:?}");
        let grey = (128, 128, 128, 255);
        assert_eq!(select_for(tones::WHITE, grey, grey, 0.42), grey, "a text that cannot be read there is no worse for it");
        // the tile too, with the letter that can be read on it as it is
        for (a, dark_letter) in [(ACCENTS[1], true), (ACCENTS[4], false)] {
            let (tile, letter) = letter_tile_for(a);
            assert_eq!((tile, letter != dark.shelf_text), (mix(tones::BLACK, a, 0.68), dark_letter), "{a:?}: {letter:?}");
        }
    }

    /// WCAG's level AA is 4.5:1: these two greys on white are the last above it and the first below it.
    #[test]
    fn a_text_reads_from_four_and_a_half_to_one_on() {
        assert!(reads((118, 118, 118, 255), tones::WHITE) && !reads((119, 119, 119, 255), tones::WHITE));
    }

    /// With high contrast the accent is another colour than the one that is chosen: all that is drawn from it goes by that one.
    #[test]
    fn what_is_made_of_the_accent_follows_high_contrast() {
        let (own, t) = (accent(255), tones::of(true));
        set_access(&yggdrasil_conf::PanelConf { high_contrast: true, ..Default::default() });
        let hc = accent(255);
        assert_ne!(hc, own);
        assert_eq!(
            (lighter(accent(255), 0), accent_pale(0.0), accent_over(t.start, 1.0), accent_over(t.start, 0.0)),
            (hc, hc, hc, t.start)
        );
        assert_eq!(select(t.start, t.start_text, 0.42), select_for(hc, t.start, t.start_text, 0.42));
        assert_eq!(letter_tile(), letter_tile_for(hc));
        assert_ne!(
            (select_for(hc, t.start, t.start_text, 0.42), letter_tile_for(hc)),
            (select_for(own, t.start, t.start_text, 0.42), letter_tile_for(own))
        );
    }

    /// Links and the like: the accent itself where it reads, else as much lighter or darker as it needs; with high contrast the text.
    #[test]
    fn words_in_the_accent_can_be_read() {
        let (text, dark, light) = (tones::of(true).text, tones::of(true).card, tones::of(false).card);
        for ground in [dark, light] {
            let ink = accent_words(text, &[ground]);
            assert!(reads(ink, ground) && ink != text, "{ink:?} on {ground:?}");
        }
        assert_eq!(accent_words(text, &[light]), accent(255), "the purple reads on a light card as it is");
        assert_eq!(seen((255, 255, 255, 51), (0, 0, 0, 255)), (51, 51, 51, 255));
        set_access(&yggdrasil_conf::PanelConf { high_contrast: true, ..Default::default() });
        assert_eq!(accent_words(text, &[dark]), text);
    }

    #[test]
    fn a_lighter_accent_never_turns_over() {
        assert_eq!(mix((10, 20, 30, 245), (110, 120, 130, 255), 0.5), (60, 70, 80, 255), "opaque, whatever lies under it");
        let (r, g, b, _) = accent(255);
        assert_eq!(lighter(accent(255), 0), (r, g, b, 255));
        assert_eq!(lighter(accent(255), 255), (255, 255, 255, 255));
        assert_eq!((accent_pale(0.0), accent_pale(1.0)), ((r, g, b, 255), tones::WHITE));
        // the sliders of the apps' volumes and the voice wave's palest curve, as they were as fixed colours
        assert!(near(mix(PURPLE, tones::WHITE, 0.40), (176, 150, 232, 255), 4));
        assert!(near(mix(PURPLE, tones::WHITE, 0.85), (236, 222, 255, 255), 8));
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;

    #[test]
    fn a_long_bar_is_a_rounded_one() {
        let (ground, edge) = ((30, 30, 40, 150), (255, 255, 255, 40));
        for (x, y, w, h) in [
            (0.5, 0.5, 599.0, 67.0),
            (12.3, 20.5, 480.6, 55.0),
            (0.5, 10.7, 67.0, 480.2),
            (1.0, 40.0, 598.0, 66.0),
            (30.0, 20.0, 80.0, 70.0),
        ] {
            for s in [1.0, 1.5] {
                let [mut a, mut b] = [(); 2].map(|()| Pixmap::new(600, 600).unwrap());
                long_bar(&mut a, (x, y, w, h), 17.6, ground, (s, edge));
                fill_rounded(&mut b, x, y, w, h, 17.6, ground);
                stroke_rounded(&mut b, x, y, w, h, 17.6, s, edge);
                let off = a.data().iter().zip(b.data()).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(off <= Some(2), "{x}, {y}, {w} x {h}: {off:?}");
            }
        }
    }

    #[test]
    fn a_picture_drawn_at_any_size_and_place_is_whole() {
        let mut src = Pixmap::new(64, 64).unwrap();
        src.fill(color((200, 100, 50, 255)));
        for (x, y, size) in [(10.0, 10.0, 64.0), (10.25, 3.5, 40.0), (0.0, 0.0, 33.3), (-8.0, 70.0, 60.0), (20.0, 20.0, 90.0)] {
            let mut pix = Pixmap::new(100, 100).unwrap();
            draw_sized(&mut pix, &src, x, y, size);
            for (px, py) in (0..100u32).flat_map(|y| (0..100u32).map(move |x| (x, y))) {
                let p = pix.pixel(px, py).unwrap();
                let inside = |p: u32, from: f32| p as f32 >= from && p as f32 + 1.0 <= from + size;
                let outside = |p: u32, from: f32| p as f32 + 1.0 <= from || p as f32 >= from + size;
                if inside(px, x) && inside(py, y) {
                    assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (200, 100, 50, 255), "{px}, {py} of {size} at {x}, {y}");
                } else if outside(px, x) || outside(py, y) {
                    assert_eq!(p.alpha(), 0, "{px}, {py} of {size} at {x}, {y}");
                }
            }
        }
        // at its own size and on whole pixels it is the picture itself, over what is there
        let mut half = Pixmap::new(8, 8).unwrap();
        half.fill(color((255, 0, 0, 128)));
        let [mut a, mut b] = [(); 2].map(|()| Pixmap::new(20, 20).unwrap());
        for p in [&mut a, &mut b] {
            p.fill(color((0, 0, 255, 255)));
        }
        draw_sized(&mut a, &half, 5.0, 6.0, 8.0);
        draw_pixmap(&mut b, &half, 5, 6);
        assert!(a.data().iter().zip(b.data()).all(|(a, b)| a.abs_diff(*b) <= 1));
    }

    #[test]
    fn a_thin_line_fades_instead_of_vanishing_and_flat_colour_stays() {
        // 64x64 transparent with one opaque white 1px vertical line, shrunk 8x
        let mut src = Pixmap::new(64, 64).unwrap();
        for y in 0..64 {
            let i = (y * 64 + 20) * 4;
            src.data_mut()[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
        let small = area_resize(&src, 8, 8).unwrap();
        let a = small.data()[(4 * 8 + 2) * 4 + 3];
        assert!((25..=35).contains(&a), "one pixel in eight should leave about 1/8 alpha, got {a}");
        let mut flat = Pixmap::new(40, 40).unwrap();
        flat.fill(tiny_skia::Color::from_rgba8(200, 100, 50, 255));
        let f = area_resize(&flat, 7, 7).unwrap();
        assert_eq!(&f.data()[..4], &[200, 100, 50, 255]);
    }

    /// The whole picture held twice, as area_resize was until YGG-88: what the row-at-a-time version must still give.
    fn area_resize_whole(src: &Pixmap, dw: u32, dh: u32) -> Option<Pixmap> {
        let (sw, sh, dw_, dh_) = (src.width() as usize, src.height() as usize, dw as usize, dh as usize);
        let (kx, ky) = (sw as f32 / dw_ as f32, sh as f32 / dh_ as f32);
        let s = src.data();
        let mut mid = vec![0f32; sh * dw_ * 4];
        for y in 0..sh {
            for x in 0..dw_ {
                let (a, b) = (x as f32 * kx, (x + 1) as f32 * kx);
                let mut acc = [0f32; 4];
                let mut sx = a.floor() as usize;
                while (sx as f32) < b && sx < sw {
                    let w = (b.min(sx as f32 + 1.0) - a.max(sx as f32)).max(0.0);
                    for c in 0..4 {
                        acc[c] += s[(y * sw + sx) * 4 + c] as f32 * w;
                    }
                    sx += 1;
                }
                for c in 0..4 {
                    mid[(y * dw_ + x) * 4 + c] = acc[c] / kx;
                }
            }
        }
        let mut out = Pixmap::new(dw, dh)?;
        let d = out.data_mut();
        for y in 0..dh_ {
            let (a, b) = (y as f32 * ky, (y + 1) as f32 * ky);
            for x in 0..dw_ {
                let mut acc = [0f32; 4];
                let mut sy = a.floor() as usize;
                while (sy as f32) < b && sy < sh {
                    let w = (b.min(sy as f32 + 1.0) - a.max(sy as f32)).max(0.0);
                    for c in 0..4 {
                        acc[c] += mid[(sy * dw_ + x) * 4 + c] * w;
                    }
                    sy += 1;
                }
                for c in 0..4 {
                    d[(y * dw_ + x) * 4 + c] = (acc[c] / ky).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        Some(out)
    }

    /// Of what is drawn there, only what lies between the two lines is kept: above and below it all is as it was.
    #[test]
    fn what_is_cut_off_leaves_what_was_there() {
        let red = |p: &mut Pixmap| fill_rounded(p, 0.0, 0.0, 40.0, 40.0, 0.0, (200, 0, 0, 255));
        for (r, (top, end)) in [
            ((5.0, 2.0, 30.0, 36.0), (10.0, 30.0)),
            ((5.0, 12.0, 30.0, 10.0), (10.0, 30.0)),
            ((-9.0, -9.0, 90.0, 90.0), (10.0, 30.0)),
            ((0.0, 0.0, 40.0, 40.0), (-3.0, 90.0)),
        ] {
            let mut pix = Pixmap::new(40, 40).unwrap();
            fill_rounded(&mut pix, 0.0, 0.0, 40.0, 25.0, 0.0, (10, 200, 30, 128));
            let was = pix.clone();
            between(&mut pix, r, (top, end), red);
            for (x, y) in (0..1600).map(|i| (i % 40, i / 40)) {
                let (now, was) = (pix.pixel(x, y).unwrap(), was.pixel(x, y).unwrap());
                let (px, py) = (x as f32, y as f32);
                let within = px >= r.0 && px < r.0 + r.2 && py >= r.1 && py < r.1 + r.3;
                if within {
                    assert_eq!(now.red() == 200, py >= top && py < end, "{x} {y} of {r:?}");
                    assert!(now.red() == 200 || now == was, "{x} {y} of {r:?}");
                }
            }
        }
    }

    #[test]
    fn a_picture_shrunk_a_row_at_a_time_is_the_same_as_shrunk_whole() {
        // premultiplied noise (a small xorshift), sizes that do and do not divide, and one that grows
        let mut src = Pixmap::new(97, 61).unwrap();
        let mut x: u32 = 88;
        for px in src.data_mut().chunks_mut(4) {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let a = (x >> 24) as u8;
            px.copy_from_slice(&[(x as u8).min(a), ((x >> 8) as u8).min(a), ((x >> 16) as u8).min(a), a]);
        }
        for (dw, dh) in [(13, 9), (32, 20), (97, 61), (5, 60), (120, 70)] {
            let a = area_resize(&src, dw, dh).unwrap();
            let b = area_resize_whole(&src, dw, dh).unwrap();
            assert!(a.data() == b.data(), "{dw}x{dh}");
        }
        assert!(area_resize_rows(0, 4, 2, 2, |_, _| {}).is_none(), "nothing to shrink");
    }
}

/// A one-colour icon in `hex`: line icons draw in currentColor, others name their colours (Adwaita's symbolic ones fill in #222,
/// which vanished on a dark bar); every fill and stroke colour becomes `hex`, and a file that names none gets it as its fill.
fn recolor(svg: &str, hex: &str) -> String {
    let mut out = svg.replace("currentColor", hex);
    for (pre, end) in [("fill=\"", '"'), ("stroke=\"", '"'), ("fill='", '\''), ("stroke='", '\''), ("fill:", ';'), ("stroke:", ';')] {
        let mut res = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(i) = rest.find(pre) {
            let (head, tail) = rest.split_at(i + pre.len());
            res.push_str(head);
            let stop = tail.find([end, '"', '\'', '}']).unwrap_or(tail.len());
            let value = &tail[..stop];
            res.push_str(if value.trim_start().starts_with('#') || value.trim_start().starts_with("rgb") { hex } else { value });
            rest = &tail[stop..];
        }
        res.push_str(rest);
        out = res;
    }
    if !out.contains(hex) {
        out = out.replacen("<svg ", &format!("<svg fill='{hex}' "), 1);
    }
    out
}

#[cfg(test)]
mod recolor_tests {
    use super::recolor;

    #[test]
    fn every_colour_becomes_the_tint() {
        assert_eq!(
            recolor(r##"<svg x="1"><g fill="#222"><path/></g></svg>"##, "#ffffff"),
            r##"<svg x="1"><g fill="#ffffff"><path/></g></svg>"##
        );
        assert_eq!(
            recolor(r#"<svg><path stroke="currentColor" fill="none"/></svg>"#, "#fff"),
            r##"<svg><path stroke="#fff" fill="none"/></svg>"##
        );
        assert_eq!(
            recolor(r##"<svg><path style="fill:#2e3436;opacity:.5"/></svg>"##, "#fff"),
            r##"<svg><path style="fill:#fff;opacity:.5"/></svg>"##
        );
        assert_eq!(recolor("<svg ><path/></svg>", "#fff"), "<svg fill='#fff' ><path/></svg>");
    }
}

#[cfg(test)]
mod icon_cache_tests {
    use super::*;

    #[test]
    fn the_icons_drawn_stay_under_their_weight_and_the_ones_in_use_stay() {
        let mut icons = Icons::none();
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><path d='M0 0h10v10H0z'/></svg>";
        // 256 px icons (256 kB each) in 200 colours: 50 MB drawn, one of them used all along
        for c in 0..200u32 {
            assert!(icons.get_svg("mark", svg, 256, (0, 0, 0, 255)).is_some());
            assert!(icons.get_svg("mark", svg, 256, ((c % 256) as u8, (c / 256) as u8, 1, 255)).is_some());
            assert!(icons.weight <= ICONS_KEPT_BYTES, "{} after {c}", icons.weight);
        }
        assert!(icons.weight > ICONS_KEPT_BYTES / 2, "kept up to its weight, not emptied: {}", icons.weight);
        let kept = icons.cache.len();
        assert!(icons.cache.contains_key(&("mark#000000".to_string(), 256)), "the one in use stays");
        assert!(!icons.cache.contains_key(&("mark#000001".to_string(), 256)), "the oldest went");
        // drawn again on its next use
        assert!(icons.get_svg("mark", svg, 256, (0, 1, 1, 255)).is_some());
        assert!(icons.cache.len() <= kept + 1);
        icons.clear();
        assert_eq!((icons.weight, icons.cache.len()), (0, 0));
    }
}

#[cfg(test)]
mod late_icon_tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// "slow..." takes a while, "never..." five seconds; a name with "none" is missing; the rest are there at once, in the colour of
    /// the size.
    fn stand_in(_: &Index, job: &Job) -> Option<Pixmap> {
        let name = &job.key.0;
        std::thread::sleep(Duration::from_millis(if name.starts_with("never") { 5000 } else { 150 * name.starts_with("slow") as u64 }));
        let mut p = Pixmap::new(job.key.1, job.key.1)?;
        p.fill(color((job.key.1 as u8, 0, 0, 255)));
        (!name.contains("none")).then_some(p)
    }

    fn until_arrived(i: &mut Icons) -> bool {
        let from = Instant::now();
        while from.elapsed() < Duration::from_secs(4) {
            if !i.arrived().is_empty() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn a_late_icon_has_a_letter_until_it_comes() {
        let mut i = Icons::drawn_by(stand_in);
        i.patience.left = Duration::from_secs(2);
        assert!(i.get("a", 8).is_some() && !i.waiting, "one that comes at once is there at once");
        i.patience = Patience { since: Instant::now(), left: Duration::ZERO };
        assert!(i.missed.is_empty());
        assert!(i.get_app("slow", 8).is_none() && i.waiting, "a letter, not the icon for apps without one");
        assert!(i.get_app("slow-none", 8).is_none() && i.waiting);
        assert_eq!(i.missed, ["slow", "slow-none"].map(|n| (n.to_string(), 8)), "what the picture was drawn without");
        assert!(until_arrived(&mut i), "it is drawn again");
        // (each on a thread of its own: either can be the first)
        for name in ["slow", "slow-none"] {
            while i.get(name, 8).is_none() && i.waiting {
                assert!(until_arrived(&mut i), "{name} comes");
            }
        }
        assert!(i.get_app("slow", 8).is_some() && !i.waiting);
        i.patience = Patience { since: Instant::now(), left: Duration::from_secs(2) };
        assert!(i.get_app("slow-none", 8).is_some(), "known to be missing: the icon for apps without one");
    }

    #[test]
    fn a_white_icon_is_seen_on_a_light_menu() {
        let mut white = Pixmap::new(24, 24).unwrap();
        fill_rounded(&mut white, 2.0, 2.0, 20.0, 20.0, 4.0, (255, 255, 255, 255));
        let on = |ground: Rgba| {
            let mut pix = Pixmap::new(40, 40).unwrap();
            fill_rounded(&mut pix, 0.0, 0.0, 40.0, 40.0, 0.0, ground);
            draw_app(&mut pix, &white, 8, 8);
            [pix.pixel(10, 20).unwrap().red(), pix.pixel(20, 20).unwrap().red()]
        };
        let [edge, middle] = on((250, 250, 253, 255));
        assert!(edge < 160 && middle == 255, "{edge} {middle}");
        assert_eq!(on((24, 24, 30, 255)), [255, 255], "nothing is drawn on a dark one");
    }

    /// YGG-803: the dock shows the password box's window with the icon that is in the box, also where no pack has one.
    #[test]
    fn the_password_box_has_its_own_icon_in_the_accent() {
        let mut i = Icons::none();
        let ic = i.get_app(password_icon::APP, 56).expect("drawn without a pack").clone();
        let at = |x: u32, y: u32| ic.pixel(x, y).map(|p| (p.red(), p.green(), p.blue(), p.alpha())).unwrap();
        assert_eq!(at(28, 8), accent(255), "the square");
        assert_eq!(at(20, 32), on_accent(), "the shield");
        assert_eq!(at(1, 28).3, 0, "room around it, as other icons have");
    }

    #[test]
    fn icons_stand_while_their_folders_are_read_again() {
        let mut i = Icons::drawn_by(stand_in);
        i.patience.left = Duration::from_secs(2);
        assert!(i.get("a", 8).is_some());
        i.clear();
        i.patience = Patience { since: Instant::now(), left: Duration::ZERO };
        let id = i.id;
        assert!(i.get("a", 8).is_some() && !i.waiting, "the one from before");
        std::thread::sleep(Duration::from_millis(100));
        assert!(i.arrived().is_empty() && i.id == id, "the same picture: nothing is drawn again");
        assert_eq!(i.cache[&("a".to_string(), 8)].state, Stand::Here);
        assert_eq!(i.weight, i.cache.iter().map(|(k, d)| d.weight(k)).sum::<usize>());
    }

    #[test]
    fn icons_asked_for_ahead_are_there_and_draw_nothing_again() {
        let mut i = Icons::drawn_by(stand_in);
        (1..60).for_each(|n| i.ahead(&format!("app{n}"), 8));
        std::thread::sleep(Duration::from_millis(300));
        assert!(i.arrived().is_empty());
        i.patience = Patience { since: Instant::now(), left: Duration::ZERO };
        assert!((1..60).all(|n| i.get(&format!("app{n}"), 8).is_some()));
    }

    /// Files that do not come hold up nothing: a menu's worth of them, and the panel's thread waits for its few milliseconds.
    #[test]
    fn files_that_never_come_hold_up_nothing() {
        let mut i = Icons::drawn_by(stand_in);
        let from = Instant::now();
        assert!((0..90).all(|n| i.get_app(&format!("never{n}"), 8).is_none()));
        assert!(from.elapsed() < Duration::from_millis(500), "{:?}", from.elapsed());
    }
}
