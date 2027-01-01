//! The name of the dock's icon under the pointer (YGG-685): a small card beside the icon as soon as the pointer is on it, as macOS has
//! it. It goes along from icon to icon, and goes when a menu or the window list opens (which has the name itself) and with the pointer.
//! None for a finger, which would hide it. The icon that the keyboard has reached has it too.
//!
//! Proton VPN's place on the bar or the taskbar has the same card, with its state in words.
//!
//! It is a surface of its own, so the dock stays as large as it is and its pictures as cheap: the name is drawn once and only moved
//! while the icons grow.

use resvg::tiny_skia::Pixmap;
use yggdrasil_conf::TaskbarEdge;

use crate::paint::{self, Fonts};
use crate::{fylgja, trayui};

/// The size of the surface, in units of the text size. The card on it is as wide as the name; a longer name ends in "…".
pub const WIDTH: u32 = 280;
pub const HEIGHT: u32 = 28;
const SIZE: f32 = 13.0;
const PAD: f32 = 12.0;
/// From the icon, as large as it gets, to the card, and the least from the card to the screen's edges, in logical pixels.
const GAP: f32 = 8.0;
const END: f32 = 8.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    pub text: String,
    /// How wide its card is, in logical pixels.
    pub wide: f32,
    pub output: u32,
    pub edge: TaskbarEdge,
    /// The surface's size in logical pixels, and its corner on the screen.
    pub size: (u32, u32),
    pub at: (i32, i32),
}

/// How wide the card with this name is, in units of the text size.
pub fn width(fonts: &Fonts, text: &str) -> f32 {
    (paint::text_width(&fonts.regular, SIZE, text) + 2.0 * PAD).ceil().min(WIDTH as f32)
}

/// Where the surface's corner is: its card, `wide`, stands beside `icon` (the middle of the icon's side toward the middle of the
/// screen, counted from the screen's corner) and stays on the screen (`w`, `h`). All in logical pixels.
pub fn corner(edge: TaskbarEdge, icon: (f32, f32), wide: f32, (sw, sh): (u32, u32), (w, h): (u32, u32)) -> (i32, i32) {
    let (sw, sh, w, h) = (sw as f32, sh as f32, w as f32, h as f32);
    let kept = |at: f32, long: f32, room: f32| at.min(room - END - long).max(END);
    let (x, y) = match edge {
        TaskbarEdge::Bottom => (kept(icon.0 - wide / 2.0, wide, w) - (sw - wide) / 2.0, icon.1 - GAP - sh),
        TaskbarEdge::Top => (kept(icon.0 - wide / 2.0, wide, w) - (sw - wide) / 2.0, icon.1 + GAP),
        TaskbarEdge::Left => (icon.0 + GAP, kept(icon.1 - sh / 2.0, sh, h)),
        TaskbarEdge::Right => (icon.0 - GAP - sw, kept(icon.1 - sh / 2.0, sh, h)),
    };
    (x.round() as i32, y.round() as i32)
}

pub fn paint(pix: &mut Pixmap, s: f32, name: &Name, dark: bool, fonts: &Fonts) {
    pix.fill(paint::color((0, 0, 0, 0)));
    let (ground, line, ink, _) = trayui::colours(dark);
    let wide = width(fonts, &name.text);
    let room = WIDTH as f32 - wide;
    // at the side of the surface that is at the icon
    let x = match name.edge {
        TaskbarEdge::Bottom | TaskbarEdge::Top => room / 2.0,
        TaskbarEdge::Left => 0.0,
        TaskbarEdge::Right => room,
    };
    let (high, round) = (HEIGHT as f32, 8.0 * s);
    paint::fill_rounded(pix, x * s, 0.0, wide * s, high * s, round, ground);
    paint::stroke_rounded(pix, (x + 0.5) * s, 0.5 * s, (wide - 1.0) * s, (high - 1.0) * s, round, s, line);
    let text = fylgja::fit(&fonts.regular, SIZE * s, &name.text, (wide - 2.0 * PAD + 1.0) * s);
    let long = paint::text_width(&fonts.regular, SIZE * s, &text);
    paint::draw_text(pix, &fonts.regular, SIZE * s, (x + wide / 2.0) * s - long / 2.0, high / 2.0 * s, ink, &text);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (u32, u32) = (1280, 720);
    const SURFACE: (u32, u32) = (WIDTH, HEIGHT);

    /// The card's left, top, right and bottom on the screen.
    fn card(edge: TaskbarEdge, icon: (f32, f32), wide: f32) -> (f32, f32, f32, f32) {
        let (x, y) = corner(edge, icon, wide, SURFACE, SCREEN);
        let from = match edge {
            TaskbarEdge::Bottom | TaskbarEdge::Top => (SURFACE.0 as f32 - wide) / 2.0,
            TaskbarEdge::Left => 0.0,
            TaskbarEdge::Right => SURFACE.0 as f32 - wide,
        };
        (x as f32 + from, y as f32, x as f32 + from + wide, (y + SURFACE.1 as i32) as f32)
    }

    #[test]
    fn the_card_stands_at_its_icon_on_every_edge() {
        assert_eq!(card(TaskbarEdge::Bottom, (640.0, 620.0), 80.0), (600.0, 584.0, 680.0, 612.0));
        assert_eq!(card(TaskbarEdge::Top, (640.0, 30.0), 80.0), (600.0, 38.0, 680.0, 66.0));
        assert_eq!(card(TaskbarEdge::Left, (90.0, 300.0), 80.0), (98.0, 286.0, 178.0, 314.0));
        assert_eq!(card(TaskbarEdge::Right, (1190.0, 300.0), 80.0), (1102.0, 286.0, 1182.0, 314.0));
    }

    #[test]
    fn the_card_stays_on_the_screen() {
        for wide in [40.0, 141.0, WIDTH as f32] {
            for along in 0..=1280 {
                let along = along as f32;
                for (edge, icon) in [
                    (TaskbarEdge::Bottom, (along, 620.0)),
                    (TaskbarEdge::Top, (along, 30.0)),
                    (TaskbarEdge::Left, (90.0, along * 720.0 / 1280.0)),
                    (TaskbarEdge::Right, (1190.0, along * 720.0 / 1280.0)),
                ] {
                    let (x, y, to_x, to_y) = card(edge, icon, wide);
                    let on = x >= END - 1.0 && y >= END - 1.0 && to_x <= 1280.0 - END + 1.0 && to_y <= 720.0 - END + 1.0;
                    assert!(on, "{edge:?} {icon:?} {wide}: {:?}", (x, y, to_x, to_y));
                }
            }
        }
    }

    #[test]
    fn a_long_name_is_cut_and_every_card_holds_its_text() {
        let Some(fonts) = Fonts::load() else { return };
        for text in ["Minos", "Visual Studio Code", "An application whose name is so long that no card has the room for it"] {
            let wide = width(&fonts, text);
            assert!(wide <= WIDTH as f32);
            for s in [1.0, 1.25, 2.0, 3.0] {
                let cut = fylgja::fit(&fonts.regular, SIZE * s, text, (wide - 2.0 * PAD + 1.0) * s);
                assert_eq!(cut == text, wide < WIDTH as f32, "{text:?} at {s}: {cut:?}");
            }
        }
    }
}
