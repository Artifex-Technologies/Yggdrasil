//! White icons on a light ground. Some apps' icons are white (Steam's), drawn for a dark dock: in a light list nothing of them was
//! seen. Their edge gets a thin gray line there; an icon with colours of its own stays as it is.

use crate::contrast::{luminance, ratio};

/// The line: seen on white and on every light ground of ours.
const LINE: [u8; 3] = [120, 120, 132];

/// Below this contrast with the ground a colour is not seen on it (white on a nearly white page is 1.05, a pale yellow 1.1).
const PALE: f32 = 1.5;

/// Draws the line into an icon's pixels (`side` by `side`, red, green, blue, alpha, premultiplied) where it ends in a colour that
/// is not seen on `ground`. Nothing changes on a dark ground.
pub fn outline(pixels: &mut [u8], side: usize, ground: [u8; 3]) {
    if luminance(ground) < 0.5 || pixels.len() != side * side * 4 {
        return;
    }
    let alpha: Vec<u8> = pixels.chunks(4).map(|p| p[3]).collect();
    let wide = (side / 32).max(1) as isize;
    let at = |x: isize, y: isize| {
        let inside = (0..side as isize).contains(&x) && (0..side as isize).contains(&y);
        if inside {
            alpha[y as usize * side + x as usize]
        } else {
            0
        }
    };
    for y in 0..side as isize {
        for x in 0..side as isize {
            let i = y as usize * side + x as usize;
            let a = alpha[i];
            if a == 0 {
                continue;
            }
            // how close the icon's edge is: 0 in its middle, 1 beside nothing
            let least = (-wide..=wide).flat_map(|dy| (-wide..=wide).map(move |dx| (dx, dy))).map(|(dx, dy)| at(x + dx, y + dy)).min();
            let near = 1.0 - f32::from(least.unwrap_or(a)) / 255.0;
            if near <= 0.0 {
                continue;
            }
            let p = &mut pixels[i * 4..i * 4 + 4];
            let own = [0, 1, 2].map(|c| (u32::from(p[c]) * 255 / u32::from(a)).min(255) as u8);
            if ratio(own, ground) >= PALE {
                continue;
            }
            for c in 0..3 {
                let mixed = f32::from(own[c]) + (f32::from(LINE[c]) - f32::from(own[c])) * near;
                p[c] = (mixed * f32::from(a) / 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: [u8; 3] = [250, 250, 253];

    /// An icon of 24 by 24: a filled square of 16 in its middle.
    fn square(rgb: [u8; 3]) -> Vec<u8> {
        let inside = |v: usize| (4..20).contains(&v);
        (0..24 * 24).flat_map(|i| if inside(i % 24) && inside(i / 24) { [rgb[0], rgb[1], rgb[2], 255] } else { [0; 4] }).collect()
    }

    fn at(pixels: &[u8], x: usize, y: usize) -> [u8; 3] {
        let i = (y * 24 + x) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2]]
    }

    #[test]
    fn a_white_icon_gets_an_edge_on_a_light_page_alone() {
        let white = square([255; 3]);
        let mut light = white.clone();
        outline(&mut light, 24, PAGE);
        for (x, y) in [(4, 4), (19, 10), (10, 19)] {
            assert!(ratio(at(&light, x, y), PAGE) >= crate::contrast::LINES, "{x},{y}: {:?}", at(&light, x, y));
        }
        assert_eq!(at(&light, 12, 12), [255; 3], "its middle stays white");
        assert_eq!(at(&light, 1, 1), [0; 3], "and nothing is drawn beside it");
        let mut dark = white.clone();
        outline(&mut dark, 24, [24, 24, 30]);
        assert_eq!(dark, white);
    }

    #[test]
    fn an_icon_that_is_seen_stays_as_it_is() {
        for rgb in [[240, 60, 50], [30, 215, 96], [90, 90, 100]] {
            let own = square(rgb);
            let mut new = own.clone();
            outline(&mut new, 24, PAGE);
            assert_eq!(new, own, "{rgb:?}");
        }
        // (a list of another length is left alone)
        let mut odd = vec![255; 7];
        outline(&mut odd, 24, PAGE);
        assert_eq!(odd, vec![255; 7]);
    }
}
