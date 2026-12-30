//! Where a decorated window's controls go (YGG-225). The buttons sit in the window's top corner on the chosen side (Settings >
//! Appearance > Layout > Window buttons), over the program's
//! own picture, which suits a program whose menu or tool bar is empty there. A program with its
//! own buttons there (Spotify's bell, friends and profile; pdfcraft's tools) had them covered. So the compositor looks at the
//! window's top strip: the chosen corner when it is calm (one colour, nothing drawn on it), else the other one when that is,
//! else a bar of its own above the program's picture, in the colour of the program's top strip, with the buttons at its chosen
//! end (the owner's choice, 2026-12-01: never a "free spot" somewhere along the edge).
//!
//! The strip is looked at a moment after the window first shows, twice more while its program fills it in, and again after its
//! size changes or the layout changes the controls' size (Settings > Appearance > Layout: the Windows-style ones are wider). A window only ever moves on (the chosen corner, the other one, then the bar) until another side is chosen, so its controls never jump back and
//! forth while its program redraws. The bar is part of the window from then on: placing, maximizing and snapping work on the
//! bar and the picture together, and the program is given the height less the bar (state.rs: `window_geometry`, `sent_size`).

use std::time::{Duration, Instant};

use yggdrasil_conf::{ButtonSide, DesktopLayout};

use crate::deco::{self, MARGIN_Y, PILL_H};

/// The bar's height: the pill and a pixel of room above and below it.
pub const BAR_H: i32 = PILL_H + 2;

/// How much of a corner may differ from its main colour and still count as calm (anti-aliasing, a faint gradient).
const CALM_SHARE: f64 = 0.985;
/// How far (per channel, 0-255) a pixel may be from the main colour and still count as it.
const NEAR: i32 = 14;
/// Room kept around the pill when its corner is looked at, so a button just beside it counts too.
const AROUND: i32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// The top corner on the chosen side.
    Chosen,
    /// The other top corner.
    Other,
    /// The chosen end of a bar above the picture.
    Bar,
}

/// One window's controls: where they are, the colour of its top strip (the bar's), and when it is looked at next.
#[derive(Clone, Debug)]
pub struct Corner {
    pub place: Place,
    pub color: [u8; 3],
    /// the window's size when it was last looked at
    checked: Option<(i32, i32)>,
    due: Option<Instant>,
    looks: u8,
}

/// After the first look, the ones that follow while the program fills its window in.
const AGAIN: [Duration; 2] = [Duration::from_millis(1500), Duration::from_secs(5)];
/// The first look, after the window shows or its size changes.
const FIRST: Duration = Duration::from_millis(400);

impl Corner {
    pub fn new(now: Instant) -> Corner {
        Corner { place: Place::Chosen, color: [0, 0, 0], checked: None, due: Some(now + FIRST), looks: 0 }
    }

    /// Whether the window (now `size`) should be looked at now: when it is due, or its size changed since the last look (a
    /// look is then due a moment later, once the program has drawn at the new size).
    pub fn due(&mut self, size: (i32, i32), now: Instant) -> bool {
        if self.checked.is_some_and(|c| c != size) && self.due.is_none() {
            self.due = Some(now + FIRST);
            self.looks = 0;
        }
        self.due.is_some_and(|d| now >= d)
    }

    /// When the next look is due (None: not until the window's size changes).
    pub fn next(&self) -> Option<Instant> {
        self.due
    }

    /// Look again a moment from `now`, as after a size change: the controls changed their size (another layout), so a corner
    /// that was calm around the old ones may not be around the new.
    pub fn look_again(&mut self, now: Instant) {
        self.due = Some(now + FIRST);
        self.looks = 0;
    }

    /// The colour under the controls (the calm corner's, or the bar's) once the strip has been looked at.
    pub fn seen_color(&self) -> Option<[u8; 3]> {
        self.checked.map(|_| self.color)
    }

    /// What one look found (`found`: where the controls can go, and the top strip's colour) for the window at `size`; true
    /// when the place changed. The place only moves on, never back.
    pub fn seen(&mut self, found: (Place, [u8; 3]), size: (i32, i32), now: Instant) -> bool {
        self.checked = Some(size);
        self.due = AGAIN.get(self.looks as usize).map(|d| now + *d);
        self.looks = self.looks.saturating_add(1);
        let before = self.place;
        if found.0 > self.place {
            self.place = found.0;
            self.color = found.1;
        } else if self.place != Place::Bar {
            self.color = found.1;
        }
        self.place != before
    }
}

/// The main colour of a rectangle of a picture (B G R X bytes, `stride` bytes a row), when the rectangle is calm: nearly all of
/// it within `NEAR` of that colour. None when anything is drawn on it, or the rectangle is not in the picture.
pub fn calm(px: &[u8], stride: usize, (x, y, w, h): (usize, usize, usize, usize)) -> Option<[u8; 3]> {
    if w == 0 || h == 0 || (x + w) * 4 > stride || px.len() < (y + h - 1) * stride + (x + w) * 4 {
        return None;
    }
    let at = |cx: usize, cy: usize| {
        let i = cy * stride + cx * 4;
        [px[i + 2], px[i + 1], px[i]]
    };
    // the main colour: the most common one, counted in coarse steps so anti-aliasing does not split it
    let mut counts: std::collections::HashMap<[u8; 3], (u32, [u8; 3])> = std::collections::HashMap::new();
    for cy in y..y + h {
        for cx in x..x + w {
            let c = at(cx, cy);
            let e = counts.entry([c[0] >> 3, c[1] >> 3, c[2] >> 3]).or_insert((0, c));
            e.0 += 1;
        }
    }
    let main = counts.values().max_by_key(|(n, _)| *n)?.1;
    let near = |c: [u8; 3]| (0..3).all(|k| (c[k] as i32 - main[k] as i32).abs() <= NEAR);
    let mut ok = 0usize;
    for cy in y..y + h {
        for cx in x..x + w {
            ok += near(at(cx, cy)) as usize;
        }
    }
    (ok as f64 >= CALM_SHARE * (w * h) as f64).then_some(main)
}

/// Where the controls of a window can go, from its top strip (`px`, `width` x `height` pixels at `scale`, B G R X): the top
/// corner on their `side` when it is calm, else the other, else a bar; with the calm corner's main colour, or for a bar the colour of
/// the strip's first pixel (its top left, the program's own background there). The controls are as the `layout` draws them.
pub fn decide(
    px: &[u8],
    stride: usize,
    width: usize,
    height: usize,
    scale: f64,
    layout: DesktopLayout,
    side: ButtonSide,
) -> (Place, [u8; 3]) {
    let p = |v: i32| ((v as f64) * scale).round() as usize;
    let (pill_w, margin) = (deco::width(layout), deco::margin_x(layout));
    // the pill's own rectangle with AROUND pixels of room on its sides and below it
    let (w, around) = (p(pill_w + 2 * AROUND), p(AROUND));
    let (top, h) = (p(MARGIN_Y), p(MARGIN_Y + PILL_H + AROUND).min(height).saturating_sub(p(MARGIN_Y)));
    let first = if px.len() >= 4 { [px[2], px[1], px[0]] } else { [0, 0, 0] };
    if width < p(margin + pill_w) || h == 0 {
        return (Place::Bar, first);
    }
    let rx = (width + around).saturating_sub(p(margin) + p(pill_w) + around);
    let right = (rx, top, w.min(width - rx), h);
    let left = (p(margin).saturating_sub(around), top, w.min(width), h);
    let (chosen, other) = if side == ButtonSide::Left { (left, right) } else { (right, left) };
    if let Some(c) = calm(px, stride, chosen) {
        return (Place::Chosen, c);
    }
    if let Some(c) = calm(px, stride, other) {
        return (Place::Other, c);
    }
    (Place::Bar, first)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A strip `w` x `h` (scale 1) of one colour, with boxes of another drawn on it.
    fn strip(w: usize, h: usize, bg: [u8; 3], boxes: &[(usize, usize, usize, usize)]) -> Vec<u8> {
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let inside = boxes.iter().any(|&(bx, by, bw, bh)| x >= bx && x < bx + bw && y >= by && y < by + bh);
                let c = if inside { [230, 230, 230] } else { bg };
                let i = (y * w + x) * 4;
                px[i..i + 4].copy_from_slice(&[c[2], c[1], c[0], 255]);
            }
        }
        px
    }

    #[test]
    fn a_calm_corner_keeps_the_controls_top_right() {
        let px = strip(800, 40, [18, 18, 18], &[(20, 10, 16, 16)]);
        assert_eq!(decide(&px, 800 * 4, 800, 40, 1.0, DesktopLayout::MacOs, ButtonSide::Right), (Place::Chosen, [18, 18, 18]));
    }

    #[test]
    fn buttons_in_the_top_right_send_them_top_left_when_that_is_calm() {
        // Spotify-like: a bell, a friends button and an avatar at the right end
        let px = strip(800, 40, [0, 0, 0], &[(700, 8, 18, 18), (730, 8, 18, 18), (764, 6, 24, 24)]);
        assert_eq!(decide(&px, 800 * 4, 800, 40, 1.0, DesktopLayout::MacOs, ButtonSide::Right).0, Place::Other);
    }

    #[test]
    fn buttons_in_both_corners_give_a_bar_in_the_strips_colour() {
        let px = strip(800, 40, [12, 12, 12], &[(12, 8, 18, 18), (40, 8, 18, 18), (740, 8, 20, 20)]);
        assert_eq!(decide(&px, 800 * 4, 800, 40, 1.0, DesktopLayout::MacOs, ButtonSide::Right), (Place::Bar, [12, 12, 12]));
    }

    /// YGG-346: the Windows-style controls are wider (162 pixels, in the very corner): a program's button 140 pixels in from
    /// the right is clear of the round ones but under the Windows-style ones, which go top left instead.
    #[test]
    fn the_wider_windows_style_controls_need_a_wider_calm_corner() {
        let px = strip(800, 40, [18, 18, 18], &[(660, 8, 18, 18)]);
        assert_eq!(decide(&px, 800 * 4, 800, 40, 1.0, DesktopLayout::MacOs, ButtonSide::Right).0, Place::Chosen);
        assert_eq!(decide(&px, 800 * 4, 800, 40, 1.0, DesktopLayout::Windows, ButtonSide::Right).0, Place::Other);
        let calm = strip(800, 40, [240, 240, 240], &[(400, 8, 18, 18)]);
        assert_eq!(decide(&calm, 800 * 4, 800, 40, 1.0, DesktopLayout::Windows, ButtonSide::Right), (Place::Chosen, [240, 240, 240]));
        assert_eq!(
            decide(&calm, 150 * 4, 150, 40, 1.0, DesktopLayout::Windows, ButtonSide::Right).0,
            Place::Bar,
            "narrower than the controls"
        );
    }

    /// YGG-749: with the buttons at the left it is the left corner first, then the right one, then a bar.
    #[test]
    fn at_the_left_the_left_corner_comes_first() {
        let at = |boxes: &[(usize, usize, usize, usize)]| {
            decide(&strip(800, 40, [18, 18, 18], boxes), 800 * 4, 800, 40, 1.0, DesktopLayout::MacOs, ButtonSide::Left).0
        };
        assert_eq!(at(&[(764, 6, 24, 24)]), Place::Chosen);
        assert_eq!(at(&[(12, 8, 18, 18)]), Place::Other);
        assert_eq!(at(&[(12, 8, 18, 18), (764, 6, 24, 24)]), Place::Bar);
    }

    #[test]
    fn at_a_larger_scale_the_corners_are_scaled_too() {
        // a button 1.5 times as far in, at 1.5 times the size: still in the corner looked at
        let px = strip(1200, 60, [250, 250, 250], &[(1110, 12, 27, 27)]);
        assert_eq!(decide(&px, 1200 * 4, 1200, 60, 1.5, DesktopLayout::MacOs, ButtonSide::Right).0, Place::Other);
        let calm_px = strip(1200, 60, [250, 250, 250], &[(500, 12, 27, 27)]);
        assert_eq!(decide(&calm_px, 1200 * 4, 1200, 60, 1.5, DesktopLayout::MacOs, ButtonSide::Right).0, Place::Chosen);
    }

    #[test]
    fn a_strip_too_small_is_never_calm_and_a_rectangle_outside_it_is_refused() {
        let px = strip(60, 10, [0, 0, 0], &[]);
        assert_eq!(decide(&px, 60 * 4, 60, 10, 1.0, DesktopLayout::MacOs, ButtonSide::Right).0, Place::Bar, "narrower than the pill");
        assert_eq!(calm(&px, 60 * 4, (50, 0, 20, 5)), None);
        assert_eq!(calm(&px, 60 * 4, (0, 0, 0, 5)), None);
    }

    #[test]
    fn a_window_only_moves_on_and_is_looked_at_again_after_a_size_change() {
        let t0 = Instant::now();
        let mut c = Corner::new(t0);
        assert!(!c.due((800, 600), t0), "not at once: the program has not drawn yet");
        assert!(c.due((800, 600), t0 + FIRST));
        // the first look: still empty, so top right; then the program draws its buttons
        assert!(!c.seen((Place::Chosen, [0, 0, 0]), (800, 600), t0 + FIRST));
        assert!(c.due((800, 600), t0 + FIRST + AGAIN[0]));
        assert!(c.seen((Place::Bar, [9, 9, 9]), (800, 600), t0 + FIRST + AGAIN[0]));
        assert_eq!((c.place, c.color), (Place::Bar, [9, 9, 9]));
        // a later look that finds a calm corner does not move it back, nor change the bar's colour
        assert!(!c.seen((Place::Chosen, [200, 200, 200]), (800, 600), t0 + FIRST + AGAIN[1]));
        assert_eq!((c.place, c.color), (Place::Bar, [9, 9, 9]));
        // three looks, then none until the size changes
        assert!(!c.due((800, 600), t0 + Duration::from_secs(60)));
        let later = t0 + Duration::from_secs(60);
        assert!(!c.due((800, 570), later), "a size change: a look a moment later");
        assert!(c.due((800, 570), later + FIRST));
    }
}
