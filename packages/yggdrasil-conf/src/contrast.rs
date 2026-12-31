//! High contrast's levels (Settings > Accessibility > High contrast) and the WCAG contrast ratio they are measured with: one
//! check for the egui apps' palettes (yggdrasil-ui), the panel's and the lock screen's, so every part is held to the same
//! numbers.

/// Text and dim text on every background it sits on, and the accent as text: WCAG's AAA level for text.
pub const TEXT: f32 = 7.0;
/// Lines, outlines and icons that are not text: WCAG's level for non-text.
pub const LINES: f32 = 3.0;
/// The status colours (green, amber, red, the highlight): WCAG's AA level for text.
pub const STATUS: f32 = 4.5;

/// The relative luminance of an sRGB colour (WCAG 2).
pub fn luminance([r, g, b]: [u8; 3]) -> f32 {
    let l = |x: u8| {
        let v = f32::from(x) / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * l(r) + 0.7152 * l(g) + 0.0722 * l(b)
}

/// The WCAG contrast ratio of two opaque colours (1 to 21).
pub fn ratio(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// White, or this near-black: text and signs on a colour that somebody chose (`text_on`).
pub const INK: [u8; 3] = [24, 20, 36];

/// What text and signs on the colour `c` are drawn in: white or `INK`, whichever stands out more. On every colour there is that is
/// 4.2:1 at least.
pub fn text_on(c: [u8; 3]) -> [u8; 3] {
    if ratio(INK, c) > ratio([255; 3], c) {
        INK
    } else {
        [255; 3]
    }
}

/// The accent as the panel draws it, and the password box's icon: a colour on which neither white nor near-black reads at 4.5:1 (Red with white: 4.28) is a touch
/// darker, until white does.
pub fn with_text(accent: [u8; 3]) -> [u8; 3] {
    (0..=20)
        .map(|i| accent.map(|v| (f32::from(v) * (1.0 - i as f32 / 100.0)).round() as u8))
        .find(|c| ratio(text_on(*c), *c) >= STATUS)
        .unwrap_or(accent)
}

/// `c` mixed toward white (on a dark `back`) or black (on a light one) in twentieths until it has `min` contrast with each of
/// `backs`; the hue is kept as far as it can be.
pub fn toward(c: [u8; 3], backs: &[[u8; 3]], min: f32) -> [u8; 3] {
    let Some(&bg) = backs.first() else { return c };
    let to = if ratio(bg, [0, 0, 0]) < ratio(bg, [255, 255, 255]) { [255, 255, 255] } else { [0, 0, 0] };
    mixed_to(c, to, backs, min).unwrap_or(to)
}

/// `toward`, with the way it goes (`to`: white or black) said; None when it does not get there.
pub fn mixed_to(c: [u8; 3], to: [u8; 3], backs: &[[u8; 3]], min: f32) -> Option<[u8; 3]> {
    (0..=20)
        .map(|i| {
            let k = i as f32 / 20.0;
            let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * k).round().clamp(0.0, 255.0) as u8;
            [m(c[0], to[0]), m(c[1], to[1]), m(c[2], to[2])]
        })
        .find(|x| backs.iter().all(|b| ratio(*x, *b) >= min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ratio_is_wcags() {
        assert!((ratio([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 0.01);
        assert!((ratio([255, 255, 255], [255, 255, 255]) - 1.0).abs() < 0.001);
        // #767676 on white is the well-known 4.54:1
        assert!((ratio([0x76, 0x76, 0x76], [255, 255, 255]) - 4.54).abs() < 0.01);
    }

    #[test]
    fn text_on_any_colour_takes_the_better_of_the_two() {
        for (c, text) in [([124, 84, 214], [255; 3]), ([0xb7, 0x28, 0x2e], [255; 3]), ([0xeb, 0x61, 0x01], INK), ([255; 3], INK)] {
            assert_eq!(text_on(c), text, "{c:?}");
        }
        let worst = (0..=255).map(|v| ratio(text_on([v; 3]), [v; 3])).fold(f32::MAX, f32::min);
        assert!(worst >= 4.2, "{worst}");
    }

    #[test]
    fn a_dark_accent_is_brightened_until_it_reads() {
        let deep_red = [0x65, 0x00, 0x0b];
        let c = toward(deep_red, &[[0, 0, 0]], TEXT);
        assert!(ratio(c, [0, 0, 0]) >= TEXT);
        assert!(c[0] > c[1], "still red: {c:?}");
        // on white it goes darker instead
        let y = toward([255, 230, 0], &[[255, 255, 255]], TEXT);
        assert!(ratio(y, [255, 255, 255]) >= TEXT);
        // one already readable stays
        assert_eq!(toward([255, 255, 255], &[[0, 0, 0]], TEXT), [255, 255, 255]);
    }
}
