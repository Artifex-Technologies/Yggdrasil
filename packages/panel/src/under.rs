//! What lies under the bar, the dock and the taskbar: how dark and how bright the wallpaper is there. They let some of it through, so
//! their text has to be read on both (`shell::look`). It is measured once for each finished picture, by the thread that made it.

use crate::paint::Rgba;
use std::cell::Cell;
use yggdrasil_conf::TaskbarEdge;

/// The darkest and the brightest there is in a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Under {
    pub dark: [u8; 3],
    pub bright: [u8; 3],
}

impl Under {
    /// Where there is no picture.
    pub const NOTHING: Under = {
        let (r, g, b, _) = crate::tones::NO_WALLPAPER;
        Under { dark: [r, g, b], bright: [r, g, b] }
    };
    /// It may be anything: what slides in over the windows.
    pub const ANYTHING: Under = Under { dark: [0; 3], bright: [255; 3] };

    fn and(self, other: Under) -> Under {
        let dark = if light(other.dark) < light(self.dark) { other.dark } else { self.dark };
        let bright = if light(other.bright) > light(self.bright) { other.bright } else { self.bright };
        Under { dark, bright }
    }

    /// The same behind `ground`, as far as that lets it through.
    pub fn behind(self, ground: Rgba) -> [[u8; 3]; 2] {
        [self.dark, self.bright].map(|c| {
            let seen = crate::paint::seen(ground, (c[0], c[1], c[2], 255));
            [seen.0, seen.1, seen.2]
        })
    }
}

/// How light a colour is, only to compare: WCAG's weights over squares, which is near enough to its curve.
fn light([r, g, b]: [u8; 3]) -> u32 {
    let square = |v: u8| u32::from(v) * u32::from(v);
    2126 * square(r) + 7152 * square(g) + 722 * square(b)
}

/// How many strips along each edge are measured, one behind the other, and how many of them a picture's shorter side would hold.
const STRIPS: usize = 8;
const IN_A_SIDE: u32 = 72;
/// The side of the squares whose mean counts: a point alone, as in a photo's grain, is no ground for a letter.
const SQUARE: usize = 4;

/// A picture's edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edges {
    /// Top, bottom, left, right; the outermost strip first.
    strips: [[Under; STRIPS]; 4],
    deep: u32,
}

impl Edges {
    /// Of a picture of `w` x `h` points, each blue, green, red and alpha.
    pub fn of(points: &[u8], w: u32, h: u32) -> Edges {
        let deep = (w.min(h) / IN_A_SIDE).max(SQUARE as u32);
        let strips = [TaskbarEdge::Top, TaskbarEdge::Bottom, TaskbarEdge::Left, TaskbarEdge::Right].map(|edge| {
            std::array::from_fn(|i| {
                let from = i as u32 * deep;
                let (x, y) = match edge {
                    TaskbarEdge::Top => (0..w, from..from + deep),
                    TaskbarEdge::Bottom => (0..w, h.saturating_sub(from + deep)..h.saturating_sub(from)),
                    TaskbarEdge::Left => (from..from + deep, 0..h),
                    TaskbarEdge::Right => (w.saturating_sub(from + deep)..w.saturating_sub(from), 0..h),
                };
                measured(points, w as usize, x.start.min(w) as usize..x.end.min(w) as usize, y.start.min(h) as usize..y.end.min(h) as usize)
            })
        });
        Edges { strips, deep }
    }

    /// What lies under something along `edge` that is `thick` points of the picture deep.
    pub fn under(&self, edge: TaskbarEdge, thick: u32) -> Under {
        let at = match edge {
            TaskbarEdge::Top => 0,
            TaskbarEdge::Bottom => 1,
            TaskbarEdge::Left => 2,
            TaskbarEdge::Right => 3,
        };
        let strips = (thick.div_ceil(self.deep) as usize).clamp(1, STRIPS);
        self.strips[at][..strips].iter().copied().reduce(Under::and).unwrap_or(Under::NOTHING)
    }
}

fn measured(points: &[u8], w: usize, x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> Under {
    let mut found: Option<Under> = None;
    for top in y.clone().step_by(SQUARE) {
        for left in x.clone().step_by(SQUARE) {
            let (mut sum, mut n) = ([0u32; 3], 0);
            for row in top..(top + SQUARE).min(y.end) {
                let from = row * w + left;
                let to = row * w + (left + SQUARE).min(x.end);
                for p in points.get(from * 4..to * 4).unwrap_or_default().as_chunks::<4>().0 {
                    sum = [sum[0] + u32::from(p[2]), sum[1] + u32::from(p[1]), sum[2] + u32::from(p[0])];
                    n += 1;
                }
            }
            if n > 0 {
                let mean = sum.map(|v| (v / n) as u8);
                let one = Under { dark: mean, bright: mean };
                found = Some(found.map_or(one, |f| f.and(one)));
            }
        }
    }
    found.unwrap_or(Under::NOTHING)
}

thread_local! {
    /// What lies under the surface that is drawn now; per thread, as `paint::ACCESS`.
    static NOW: Cell<Under> = const { Cell::new(Under::NOTHING) };
}

/// What is drawn from now on lies over this.
pub fn set(under: Under) {
    NOW.set(under);
}

pub fn get() -> Under {
    NOW.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of `w` x `h` points in the colours `of(x, y)`.
    fn picture(w: u32, h: u32, of: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| of(x, y)).flat_map(|[r, g, b]| [b, g, r, 255]).collect()
    }

    #[test]
    fn each_edge_is_measured_as_deep_as_what_lies_on_it() {
        // 288 points high: strips of 4. A white line across, 8 points from the top; the right half red; the rest is dark
        let (w, h) = (400, 288);
        let edges = Edges::of(
            &picture(w, h, |x, y| match (x, y) {
                (_, 8..12) => [255; 3],
                (200.., _) => [200, 0, 0],
                _ => [10, 20, 30],
            }),
            w,
            h,
        );
        let (dark, red, white) = ([10, 20, 30], [200, 0, 0], [255; 3]);
        assert_eq!(edges.under(TaskbarEdge::Top, 8), Under { dark, bright: red });
        assert_eq!(edges.under(TaskbarEdge::Top, 9), Under { dark, bright: white });
        assert_eq!(edges.under(TaskbarEdge::Bottom, 30), Under { dark, bright: red });
        assert_eq!(edges.under(TaskbarEdge::Left, 4), Under { dark, bright: white });
        assert_eq!(edges.under(TaskbarEdge::Right, 4), Under { dark: red, bright: white });
        // (deeper than is measured: as deep as it is)
        assert_eq!(edges.under(TaskbarEdge::Right, 4000), Under { dark: red, bright: white });
    }

    #[test]
    fn a_picture_smaller_than_its_strips_is_no_trouble() {
        for (w, h) in [(1, 1), (3, 2), (2, 90), (4, 3)] {
            let edges = Edges::of(&picture(w, h, |_, _| [40, 50, 60]), w, h);
            for edge in [TaskbarEdge::Top, TaskbarEdge::Bottom, TaskbarEdge::Left, TaskbarEdge::Right] {
                assert_eq!(edges.under(edge, 1), Under { dark: [40, 50, 60], bright: [40, 50, 60] }, "{w} x {h}");
            }
        }
    }

    #[test]
    fn grain_is_not_taken_for_a_bright_place() {
        let edges = Edges::of(&picture(400, 288, |x, y| if (x + 5 * y) % 16 == 0 { [255; 3] } else { [0; 3] }), 400, 288);
        let u = edges.under(TaskbarEdge::Top, 28);
        assert!(u.bright[0] < 40, "{u:?}");
    }
}
