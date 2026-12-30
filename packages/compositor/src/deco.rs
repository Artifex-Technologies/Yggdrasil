//! Window controls drawn by the compositor for windows that ask for server-side decoration (Qt programs, for example): no title bar of its
//! own, only a grip and three buttons (minimize, maximize, close) in a top corner of the window with no background of their own,
//! level with the program's own menu or tool bar, so the program keeps the whole height of its window and they match whatever it looks like. Programs that draw their own controls
//! (Minos, Settings, the Marketplace) never get one. Move a window by the grip, or with Super and the left mouse button anywhere on it
//! (Super and the right button resizes).
//!
//! The buttons follow Settings > Appearance > Layout (YGG-346): round ones in macOS's colours in the macOS-style layout, Windows 11's
//! plain ones in the Windows-style layout (a line, a square or two overlapping ones while maximized, an X; 46 pixels wide each, in the
//! window's corner itself, a faint grey behind the one under the pointer and red behind close), their glyphs dark on a light top strip
//! and light on a dark one. They are on the side chosen there too (YGG-749): at the left close is first, then minimize and
//! maximize, and the grip last; at the right it is the grip, minimize, maximize and close.

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::Transform;
use tiny_skia::{Color, LineCap, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform as SkTransform};
use yggdrasil_conf::{ButtonSide, DesktopLayout};

use crate::draw::{fill_circle, Rgba};

pub const PILL_H: i32 = 28;
/// Distance from the window's top edge: the controls sit in the corner, level with the program's own menu row.
pub const MARGIN_Y: i32 = 0;
/// How far outside a window its resize grips reach.
pub const GRIP: i32 = 6;

/// The macOS-style pill's width, and its distance from the window's right (or left) edge.
const MAC_W: i32 = 96;
const MAC_MARGIN_X: i32 = 4;
/// The Windows-style controls: the grip's room, then three buttons this wide, right in the window's corner.
const WIN_GRIP_W: i32 = 24;
const WIN_BUTTON: i32 = 46;
/// The size of a Windows-style glyph (a square this many pixels across).
const GLYPH: i32 = 10;
/// Close under the pointer: Windows 11's red.
const CLOSE_RED: Rgba = (0xc4, 0x2b, 0x1c, 255);

/// The controls' width for a layout.
pub fn width(layout: DesktopLayout) -> i32 {
    match layout {
        DesktopLayout::MacOs => MAC_W,
        DesktopLayout::Windows => WIN_GRIP_W + 3 * WIN_BUTTON,
    }
}

/// Distance from the window's right edge (or its left, where the controls went there: corners.rs).
pub fn margin_x(layout: DesktopLayout) -> i32 {
    match layout {
        DesktopLayout::MacOs => MAC_MARGIN_X,
        DesktopLayout::Windows => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Minimize,
    Maximize,
    Close,
    /// The grip (and the gaps): drag the window, double click to maximize.
    Drag,
}

/// The buttons from left to right: close is the one in the corner.
fn order(side: ButtonSide) -> [Hit; 3] {
    match side {
        ButtonSide::Left => [Hit::Close, Hit::Minimize, Hit::Maximize],
        ButtonSide::Right => [Hit::Minimize, Hit::Maximize, Hit::Close],
    }
}

/// The round buttons and the x of their centres.
fn round(side: ButtonSide) -> [(Hit, f64); 3] {
    let first = if side == ButtonSide::Left { 14.0 } else { MAC_W as f64 - 58.0 };
    let [a, b, c] = order(side);
    [(a, first), (b, first + 22.0), (c, first + 44.0)]
}

/// Where the Windows-style buttons begin: after the grip, or right in the corner.
fn cells(side: ButtonSide) -> i32 {
    if side == ButtonSide::Left {
        0
    } else {
        WIN_GRIP_W
    }
}

/// What a point `x` along the controls (`width(layout)` wide) is on.
pub fn hit(layout: DesktopLayout, side: ButtonSide, x: f64) -> Hit {
    match layout {
        DesktopLayout::MacOs => round(side).into_iter().find(|(_, at)| (x - at).abs() <= 9.0).map_or(Hit::Drag, |(h, _)| h),
        DesktopLayout::Windows => {
            let i = (x - cells(side) as f64) / WIN_BUTTON as f64;
            if !(0.0..3.0).contains(&i) {
                return Hit::Drag;
            }
            order(side)[i as usize]
        }
    }
}

/// What the pill was last drawn from; it is drawn again only when one of these changes.
#[derive(Clone, PartialEq)]
pub struct Key {
    pub layout: DesktopLayout,
    pub side: ButtonSide,
    pub active: bool,
    pub hover: Option<Hit>,
    /// The window is maximized: the Windows-style maximize button shows restore.
    pub maximized: bool,
    /// The program's top strip under the controls is dark: the Windows-style glyphs are light.
    pub dark: bool,
    /// How round the window's top corner is where the Windows-style close button sits in it (0: not in that corner).
    pub corner: i32,
}

pub struct Bar {
    pub key: Key,
    pub buffer: MemoryRenderBuffer,
}

pub fn make(key: Key) -> Bar {
    let (w, h) = (width(key.layout) as u32, PILL_H as u32);
    let mut pix = Pixmap::new(w, h).expect("pill size");
    match key.layout {
        DesktopLayout::MacOs => mac(&mut pix, &key),
        DesktopLayout::Windows => windows(&mut pix, &key),
    }
    // tiny-skia is premultiplied RGBA; the buffer wants Argb8888 (BGRA bytes)
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for p in pix.data().as_chunks::<4>().0 {
        data.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    let buffer = MemoryRenderBuffer::from_slice(&data, Fourcc::Argb8888, (w as i32, h as i32), 1, Transform::Normal, None);
    Bar { key, buffer }
}

/// The macOS-style pill: a grip of two columns of three dots, and the round buttons, coloured while the window is in front.
fn mac(pix: &mut Pixmap, key: &Key) {
    let (w, h) = (pix.width(), pix.height());
    // No background: the buttons and the grip are drawn straight onto the program's own picture, so they take on its look.
    // the grip: two columns of three dots
    let grip = if key.side == ButtonSide::Left { w as f32 - 15.0 } else { 9.0 };
    for col in 0..2 {
        for row in 0..3 {
            fill_circle(
                pix,
                grip + col as f32 * 6.0,
                h as f32 / 2.0 - 6.0 + row as f32 * 6.0,
                1.4,
                (150, 150, 165, if key.hover == Some(Hit::Drag) { 255 } else { 170 }),
            );
        }
    }
    for (b, x) in round(key.side) {
        let c = match b {
            Hit::Minimize => (255, 189, 46, 255),
            Hit::Maximize => (39, 201, 63, 255),
            Hit::Close | Hit::Drag => (255, 95, 87, 255),
        };
        let shown = if key.active || key.hover == Some(b) { c } else { (90, 90, 104, 255) };
        let r = if key.hover == Some(b) { 7.5 } else { 6.0 };
        fill_circle(pix, x as f32, h as f32 / 2.0, r, shown);
    }
}

/// The Windows-style controls: the grip's dots, then minimize, maximize (restore) and close as thin glyphs with nothing behind
/// them but under the pointer, in the colour that reads on the program's top strip, dimmed while the window is not in front.
fn windows(pix: &mut Pixmap, key: &Key) {
    let h = pix.height() as i32;
    let base = if key.dark { (255, 255, 255) } else { (0, 0, 0) };
    let ink = |strong: bool| (base.0, base.1, base.2, if strong { 230 } else { 110 });
    // the grip: two columns of three dots, as Windows 11's gripper
    let grip = if key.side == ButtonSide::Left { 3 * WIN_BUTTON } else { 0 };
    for col in 0..2 {
        for row in 0..3 {
            let (x, y) = (grip as f32 + WIN_GRIP_W as f32 / 2.0 - 3.0 + col as f32 * 6.0, h as f32 / 2.0 - 6.0 + row as f32 * 6.0);
            fill_circle(pix, x, y, 1.2, ink(key.hover == Some(Hit::Drag)));
        }
    }
    for (i, b) in order(key.side).into_iter().enumerate() {
        let x = cells(key.side) + i as i32 * WIN_BUTTON;
        let hovered = key.hover == Some(b);
        let mut glyph_ink = ink(key.active || hovered);
        if hovered && b == Hit::Close {
            // red to the window's own corner, rounded as the window is there
            red_cell(pix, x, h, key.corner, key.side);
            glyph_ink = (255, 255, 255, 255);
        } else if hovered {
            let grey = if key.dark { (255, 255, 255, 20) } else { (0, 0, 0, 15) };
            fill(pix, x, 0, WIN_BUTTON, h, grey);
        }
        glyph(pix, b, key.maximized, x + (WIN_BUTTON - GLYPH) / 2, (h - GLYPH) / 2, glyph_ink);
    }
}

/// Close's red cell at `x`, its top corner on the outer `side` rounded by `r` (the window's own corner).
fn red_cell(pix: &mut Pixmap, x: i32, h: i32, r: i32, side: ButtonSide) {
    let (l, right, r) = (x as f32, (x + WIN_BUTTON) as f32, r.clamp(0, h) as f32);
    let (at_left, at_right) = if side == ButtonSide::Left { (r, 0.0) } else { (0.0, r) };
    let mut pb = PathBuilder::new();
    pb.move_to(l, at_left);
    pb.quad_to(l, 0.0, l + at_left, 0.0);
    pb.line_to(right - at_right, 0.0);
    pb.quad_to(right, 0.0, right, at_right);
    pb.line_to(right, h as f32);
    pb.line_to(l, h as f32);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(CLOSE_RED.0, CLOSE_RED.1, CLOSE_RED.2, CLOSE_RED.3));
        paint.anti_alias = true;
        pix.fill_path(&path, &paint, tiny_skia::FillRule::Winding, SkTransform::identity(), None);
    }
}

/// A rectangle of whole pixels.
fn fill(pix: &mut Pixmap, x: i32, y: i32, w: i32, h: i32, c: Rgba) {
    if let Some(r) = Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(c.0, c.1, c.2, c.3));
        pix.fill_rect(r, &paint, SkTransform::identity(), None);
    }
}

/// A Windows-style glyph, `GLYPH` pixels across from its top left (`l`, `t`), in lines a pixel wide: a line, a square (two
/// overlapping ones while maximized), an X.
fn glyph(pix: &mut Pixmap, b: Hit, maximized: bool, l: i32, t: i32, c: Rgba) {
    let g = GLYPH;
    let square = |pix: &mut Pixmap, x: i32, y: i32, s: i32| {
        fill(pix, x, y, s, 1, c);
        fill(pix, x, y + s - 1, s, 1, c);
        fill(pix, x, y + 1, 1, s - 2, c);
        fill(pix, x + s - 1, y + 1, 1, s - 2, c);
    };
    match b {
        Hit::Minimize => fill(pix, l, t + g / 2, g, 1, c),
        Hit::Maximize if !maximized => square(pix, l, t, g),
        Hit::Maximize => {
            // the front square at the bottom left, and what shows of the one behind it, up and to the right
            square(pix, l, t + 2, g - 2);
            fill(pix, l + 2, t, g - 2, 1, c);
            fill(pix, l + g - 1, t + 1, 1, g - 3, c);
            fill(pix, l + 2, t + 1, 1, 1, c);
            fill(pix, l + g - 2, t + g - 3, 1, 1, c);
        }
        Hit::Close | Hit::Drag => {
            let mut pb = PathBuilder::new();
            pb.move_to(l as f32, t as f32);
            pb.line_to((l + g) as f32, (t + g) as f32);
            pb.move_to(l as f32, (t + g) as f32);
            pb.line_to((l + g) as f32, t as f32);
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(Color::from_rgba8(c.0, c.1, c.2, c.3));
                paint.anti_alias = true;
                let stroke = Stroke { width: 1.0, line_cap: LineCap::Butt, ..Stroke::default() };
                pix.stroke_path(&path, &paint, &stroke, SkTransform::identity(), None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At the right, as they were before the side could be chosen.
    fn hit(layout: DesktopLayout, x: f64) -> Hit {
        super::hit(layout, ButtonSide::Right, x)
    }

    #[test]
    fn the_buttons_are_where_they_are_drawn() {
        let mac = DesktopLayout::MacOs;
        assert_eq!(width(mac), 96);
        assert_eq!(margin_x(mac), 4);
        assert_eq!(hit(mac, 96.0 - 14.0), Hit::Close);
        assert_eq!(hit(mac, 96.0 - 36.0), Hit::Maximize);
        assert_eq!(hit(mac, 96.0 - 58.0), Hit::Minimize);
        assert_eq!(hit(mac, 9.0), Hit::Drag);
    }

    /// YGG-749: at the left close is in the corner, then minimize and maximize, and the grip is last, in both layouts.
    #[test]
    fn at_the_left_close_comes_first_and_the_grip_last() {
        let (mac, win, left) = (DesktopLayout::MacOs, DesktopLayout::Windows, ButtonSide::Left);
        assert_eq!([14.0, 36.0, 58.0, 84.0].map(|x| super::hit(mac, left, x)), [Hit::Close, Hit::Minimize, Hit::Maximize, Hit::Drag]);
        assert_eq!([0.0, 46.0, 92.0, 138.0].map(|x| super::hit(win, left, x)), [Hit::Close, Hit::Minimize, Hit::Maximize, Hit::Drag]);
        let at_left = |hover, dark| Key { side: left, ..key(hover, false, dark) };
        // drawn where they are pressed: close's red in the corner, which is round, and full at its other end
        let red = |x, y| px(at_left(Some(Hit::Close), true), x, y);
        assert_eq!(red(45, 0), [0xc4, 0x2b, 0x1c, 255]);
        assert_eq!(red(0, 0)[3], 0, "the window's round corner");
        assert_eq!(px(at_left(None, true), 46 + 22, 14), [230, 230, 230, 230], "minimize's line in the second cell");
        let round = |x| px(Key { layout: mac, ..at_left(None, true) }, x, 14);
        assert_eq!([round(14), round(36), round(58)], [[255, 95, 87, 255], [255, 189, 46, 255], [39, 201, 63, 255]]);
        assert_ne!(round(81)[3], round(72)[3], "one of the grip's dots, and nothing before them");
    }

    /// YGG-346: in the Windows-style layout the grip's 24 pixels, then three buttons of 46 side by side with no gaps, in the
    /// window's corner.
    #[test]
    fn the_windows_buttons_are_46_pixels_wide_after_the_grip() {
        let win = DesktopLayout::Windows;
        assert_eq!((width(win), margin_x(win)), (162, 0));
        assert_eq!(hit(win, 0.0), Hit::Drag);
        assert_eq!(hit(win, 23.9), Hit::Drag);
        assert_eq!(hit(win, 24.0), Hit::Minimize);
        assert_eq!(hit(win, 69.9), Hit::Minimize);
        assert_eq!(hit(win, 70.0), Hit::Maximize);
        assert_eq!(hit(win, 115.9), Hit::Maximize);
        assert_eq!(hit(win, 116.0), Hit::Close);
        assert_eq!(hit(win, 161.9), Hit::Close);
        assert_eq!(hit(win, 162.0), Hit::Drag);
        assert_eq!(hit(win, -1.0), Hit::Drag);
    }

    /// The pill's pixels, premultiplied RGBA, at (x, y).
    fn px(key: Key, x: u32, y: u32) -> [u8; 4] {
        let (w, h) = (width(key.layout) as u32, PILL_H as u32);
        let mut pix = Pixmap::new(w, h).unwrap();
        match key.layout {
            DesktopLayout::MacOs => mac(&mut pix, &key),
            DesktopLayout::Windows => windows(&mut pix, &key),
        }
        let p = pix.pixel(x, y).unwrap();
        [p.red(), p.green(), p.blue(), p.alpha()]
    }

    fn key(hover: Option<Hit>, maximized: bool, dark: bool) -> Key {
        Key { layout: DesktopLayout::Windows, side: ButtonSide::Right, active: true, hover, maximized, dark, corner: 10 }
    }

    /// The Windows-style look: nothing behind a button at rest; the glyphs light on a dark strip, dark on a light one; a faint
    /// grey behind the hovered button, red behind close with a white X, its corner rounded as the window's.
    #[test]
    fn the_windows_buttons_are_glyphs_with_a_background_only_under_the_pointer() {
        // minimize's line runs through the middle of its cell (24..70): row 14, from x 42 to 51
        let line = |dark| px(key(None, false, dark), 46, 14);
        assert_eq!(line(true), [230, 230, 230, 230], "light on a dark strip");
        assert_eq!(line(false), [0, 0, 0, 230], "dark on a light strip");
        assert_eq!(px(key(None, false, true), 30, 3), [0, 0, 0, 0], "nothing behind a button at rest");
        // inactive: dimmed
        let mut k = key(None, false, true);
        k.active = false;
        assert_eq!(px(k, 46, 14), [110, 110, 110, 110]);
        // hovered: a faint grey over the cell, and only that one
        assert_eq!(px(key(Some(Hit::Minimize), false, true), 30, 3), [20, 20, 20, 20]);
        assert_eq!(px(key(Some(Hit::Minimize), false, false), 30, 3), [0, 0, 0, 15]);
        assert_eq!(px(key(Some(Hit::Minimize), false, true), 80, 3), [0, 0, 0, 0]);
        // close: red with a white X; the window's corner stays clear
        let close = key(Some(Hit::Close), false, false);
        assert_eq!(px(close.clone(), 120, 20), [0xc4, 0x2b, 0x1c, 255]);
        assert_eq!(px(close.clone(), 161, 0)[3], 0, "the window's rounded corner");
        let x_mid = px(close, 116 + 23, 14);
        assert!(x_mid[0] > 230 && x_mid[1] > 200, "a white X: {x_mid:?}");
    }

    /// Maximize is a 10-pixel square outline; restore (while maximized) an 8-pixel one with the corner of another behind it.
    #[test]
    fn maximize_is_a_square_and_restore_two() {
        // the maximize cell is 70..116: its glyph from x 88 to 97, y 9 to 18
        let on = |maximized, x, y| px(key(None, maximized, true), x, y)[3] > 0;
        assert!(on(false, 88, 9) && on(false, 97, 9) && on(false, 88, 18) && on(false, 97, 18), "the square's corners");
        assert!(!on(false, 92, 13), "hollow");
        assert!(on(false, 92, 9), "its top");
        // restore: the front square 88..95 x 11..18, the one behind along the top (y 9) and the right (x 97)
        assert!(on(true, 88, 11) && on(true, 95, 18) && on(true, 88, 18));
        assert!(on(true, 93, 9) && on(true, 97, 12), "the square behind");
        assert!(!on(true, 88, 9), "no top left corner: the front square is lower");
        assert!(!on(true, 92, 14), "hollow");
    }
}
