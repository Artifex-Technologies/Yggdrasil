//! The icon of the password box (packages/polkit): a shield lock on a square in the accent. The box shows it beside its question, and
//! the dock, the taskbar and the window switcher show it for the box's window (YGG-803). It is drawn here for all of them, so what blinks
//! in the dock is what the box shows, with every icon pack and right after another accent was chosen.

use crate::contrast::{text_on, with_text};

/// The box's window (its app id), and the name its icon is asked for by.
pub const APP: &str = "yggdrasil-polkit";

/// How much of the drawing's side is empty on each side of the square: app icons leave about as much.
pub const MARGIN: f32 = 4.0 / 56.0;

/// The icon in this accent (`appearance::Appearance::accent`), as an SVG.
pub fn svg(accent: [u8; 3]) -> String {
    let ground = with_text(accent);
    let hex = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
    let (ground, ink) = (hex(ground), hex(text_on(ground)));
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="56" height="56" viewBox="-4 -4 56 56"><rect width="48" height="48" rx="12.5" fill="{ground}"/><path d="M17.5 21.1a6.5 6.5 0 0 1 13 0" fill="none" stroke="{ink}" stroke-width="3.4"/><path d="M15.2 20.2h17.6a2.7 2.7 0 0 1 2.7 2.7v7.3Q35.5 37.1 24 40.3 12.5 37.1 12.5 30.2v-7.3a2.7 2.7 0 0 1 2.7-2.7z" fill="{ink}"/><circle cx="24" cy="27.4" r="2.65" fill="{ground}"/><rect x="22.95" y="27.4" width="2.1" height="5.8" rx="1" fill="{ground}"/></svg>"##
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_follows_the_accent() {
        let purple = svg([124, 84, 214]);
        assert!(purple.contains("#7c54d6") && purple.contains("#ffffff"), "{purple}");
        // on a light accent the lock is dark
        let yellow = svg([240, 200, 60]);
        assert!(yellow.contains("#f0c83c") && !yellow.contains("#ffffff"), "{yellow}");
    }
}
