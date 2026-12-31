//! Screen Ruler (`yggdrasil-colorpicker --ruler`): how far it is, in pixels, on the frozen picture. From the pointer two lines run to
//! where the colour changes; a drag measures from corner to corner. Only the arithmetic is here.

use crate::Rgb;

/// How much a colour may differ (in its most different part, of 255) and still be the same surface: the wheel's steps.
/// In a dark window a button may be only 8 lighter than its ground; a picture or a film needs much more.
pub const TOLERANCES: [u8; 6] = [1, 3, 6, 12, 30, 80];
/// The step it starts with.
pub const USUAL: usize = 2;

/// A rectangle of whole pixels, the last row and column counted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Span {
    pub fn between(a: (u32, u32), b: (u32, u32)) -> Span {
        Span { x0: a.0.min(b.0), y0: a.1.min(b.1), x1: a.0.max(b.0), y1: a.1.max(b.1) }
    }
    pub fn size(&self) -> (u32, u32) {
        (self.x1 - self.x0 + 1, self.y1 - self.y0 + 1)
    }
}

fn alike(a: Rgb, b: Rgb, tolerance: u8) -> bool {
    a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)).max(a.2.abs_diff(b.2)) <= tolerance
}

/// From the pixel (x, y) of a picture of `w` x `h` left, right, up and down as far as its colour goes.
pub fn reach(at: impl Fn(u32, u32) -> Rgb, (w, h): (u32, u32), (x, y): (u32, u32), tolerance: u8) -> Span {
    let here = at(x, y);
    let same = |x: u32, y: u32| alike(here, at(x, y), tolerance);
    Span {
        x0: (0..x).rev().take_while(|x| same(*x, y)).last().unwrap_or(x),
        x1: (x + 1..w).take_while(|x| same(*x, y)).last().unwrap_or(x),
        y0: (0..y).rev().take_while(|y| same(x, *y)).last().unwrap_or(y),
        y1: (y + 1..h).take_while(|y| same(x, *y)).last().unwrap_or(y),
    }
}

/// A size as it is copied.
pub fn text((w, h): (u32, u32)) -> String {
    format!("{w} × {h}")
}

/// A size as the label shows it: on a screen that is not at 100 %, also in the units programs count in.
pub fn label((w, h): (u32, u32), scale: f32) -> String {
    let units = |n: u32| {
        let v = format!("{:.1}", n as f32 / scale);
        v.strip_suffix(".0").map(str::to_string).unwrap_or(v)
    };
    if (scale - 1.0).abs() < 0.01 {
        text((w, h))
    } else {
        format!("{}  ({} × {} at {:.0} %)", text((w, h)), units(w), units(h), scale * 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 20 x 10, dark, with a lighter box from (5, 2) to (14, 7) whose right half is a little lighter still.
    fn picture(x: u32, y: u32) -> Rgb {
        match (x, y) {
            (5..=9, 2..=7) => (100, 100, 100),
            (10..=14, 2..=7) => (110, 104, 100),
            _ => (10, 10, 10),
        }
    }

    #[test]
    fn the_lines_run_to_where_the_colour_changes() {
        let at = |p, t| reach(picture, (20, 10), p, t);
        assert_eq!(at((7, 4), 30), Span { x0: 5, y0: 2, x1: 14, y1: 7 });
        assert_eq!(at((7, 4), 30).size(), (10, 6));
        assert_eq!(at((7, 4), 8), Span { x0: 5, y0: 2, x1: 9, y1: 7 }, "a finer look finds the half");
        assert_eq!(at((0, 0), 30), Span { x0: 0, y0: 0, x1: 19, y1: 9 }, "to the edges of the screen");
        assert_eq!(at((19, 9), 30), Span { x0: 0, y0: 0, x1: 19, y1: 9 });
        assert_eq!(at((2, 4), 30).size(), (5, 10), "up to the box");
        assert_eq!(reach(|_, _| (0, 0, 0), (1, 1), (0, 0), 2).size(), (1, 1));
    }

    #[test]
    fn a_drag_counts_both_corners_in_any_direction() {
        assert_eq!(Span::between((10, 20), (4, 29)), Span { x0: 4, y0: 20, x1: 10, y1: 29 });
        assert_eq!(Span::between((10, 20), (4, 29)).size(), (7, 10));
    }

    #[test]
    fn the_label_has_the_programs_units_on_a_scaled_screen() {
        assert_eq!(label((480, 36), 1.0), "480 × 36");
        assert_eq!(label((480, 36), 1.5), "480 × 36  (320 × 24 at 150 %)");
        assert_eq!(label((101, 36), 2.0), "101 × 36  (50.5 × 18 at 200 %)");
    }
}
