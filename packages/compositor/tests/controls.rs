//! Where the compositor's window controls go (src/corners.rs, src/state/bar.rs; YGG-225): over a decorated window's top right
//! corner when that is calm, its top left when the right one holds the program's own buttons, and a bar above the program's
//! picture when both do. Each test draws a made-up program: a dark window with light boxes where its own buttons would be.
mod common;

use std::time::Duration;

use common::*;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{Anchor, Gravity, XdgPositioner};

impl Dispatch<XdgPopup, usize> for State {
    fn event(st: &mut Self, _: &XdgPopup, event: xdg_popup::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_popup::Event::Configure { width, height, .. } = event {
            st.wins[*i].size = (width, height);
        }
    }
}

/// The program's background and its own buttons.
const DARK: u32 = 0xff141418;
const LIGHT: u32 = 0xffe6e6e6;
const RGB_DARK: (u8, u8, u8) = (0x14, 0x14, 0x18);
/// The close button while its window is active.
const CLOSE: (u8, u8, u8) = (255, 95, 87);
/// The window's size before any bar (the compositor centres it in the free room).
const SIZE: (i32, i32) = (800, 500);
/// deco.rs: the pill's width and height, its margin from the window's right and left edges; corners.rs: the bar's height.
const PILL_W: i32 = 96;
const PILL_H: i32 = 28;
const MARGIN_X: i32 = 4;
const BAR_H: i32 = PILL_H + 2;

fn start() -> (Compositor, Client) {
    let comp = Compositor::start_env(&["--size", "1600x900"], &[("YGGDRASIL_COMPOSITOR_DECORATE", "all")], |_| {});
    let c = comp.connect();
    (comp, c)
}

fn near(have: (u8, u8, u8), want: (u8, u8, u8)) -> bool {
    let d = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 8;
    d(have.0, want.0) && d(have.1, want.1) && d(have.2, want.2)
}

/// The window's rectangle as the compositor lists it.
fn rect(comp: &Compositor) -> (i32, i32, i32, i32) {
    comp.window("test.app").expect("the window is listed").rect()
}

/// Wait until the close button's red shows at `at` (the corner is looked at a moment after the window shows).
fn close_shows(comp: &Compositor, at: (i32, i32), what: &str) {
    comp.wait(8, what, |c| near(c.screenshot("HEADLESS-1").at(at.0 as usize, at.1 as usize), CLOSE));
}

#[test]
fn a_calm_top_right_corner_keeps_the_controls_there() {
    let _l = limit(60, "controls top right");
    let (comp, mut c) = start();
    let w = c.window("test.app", "Calm");
    c.draw_marked(&w, SIZE, DARK, &[(12, 8, 18, 18, LIGHT), (40, 8, 18, 18, LIGHT)]);
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    let (x, y, ww, _) = rect(&comp);
    close_shows(&comp, (x + ww - MARGIN_X - 14, y + PILL_H / 2), "the close button top right");
    // and it stays there after the later looks
    std::thread::sleep(Duration::from_millis(2200));
    let shot = comp.screenshot("HEADLESS-1");
    assert!(near(shot.at((x + ww - MARGIN_X - 14) as usize, (y + PILL_H / 2) as usize), CLOSE));
    assert_eq!(rect(&comp), (x, y, ww, SIZE.1), "no bar: the window kept its size");
}

#[test]
fn the_programs_own_buttons_top_right_send_the_controls_top_left() {
    let _l = limit(60, "controls top left");
    let (comp, mut c) = start();
    let w = c.window("test.app", "Busy right");
    // a bell, a friends button and an avatar at the right end, as Spotify has
    let marks = [(SIZE.0 - 100, 6, 18, 18, LIGHT), (SIZE.0 - 70, 6, 18, 18, LIGHT), (SIZE.0 - 36, 4, 24, 24, LIGHT)];
    c.draw_marked(&w, SIZE, DARK, &marks);
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    let (x, y, ww, wh) = rect(&comp);
    close_shows(&comp, (x + MARGIN_X + PILL_W - 14, y + PILL_H / 2), "the close button top left");
    let shot = comp.screenshot("HEADLESS-1");
    assert!(near(shot.at((x + ww - 24) as usize, (y + 16) as usize), (0xe6, 0xe6, 0xe6)), "the program's avatar is not covered");
    assert_eq!(rect(&comp), (x, y, ww, wh), "no bar");
}

#[test]
fn buttons_in_both_top_corners_give_the_window_a_bar_above_its_picture() {
    let _l = limit(60, "a bar");
    let (comp, mut c) = start();
    let w = c.window("test.app", "Busy both");
    let marks = |width: i32| [(12, 6, 18, 18, LIGHT), (40, 6, 18, 18, LIGHT), (width - 36, 4, 24, 24, LIGHT)];
    c.draw_marked(&w, SIZE, DARK, &marks(SIZE.0));
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    let (x, y, ww, wh) = rect(&comp);
    // the program is told its picture is the bar's height smaller, and draws at that size
    c.until("a configure with the bar taken off", |s| s.wins[w.index].size == (SIZE.0, SIZE.1 - BAR_H));
    c.draw_marked(&w, SIZE, DARK, &marks(SIZE.0));
    comp.wait(5, "the bar drawn", |c| {
        near(c.screenshot("HEADLESS-1").at((x + ww - MARGIN_X - 14) as usize, (y + BAR_H / 2) as usize), CLOSE)
    });
    assert_eq!(rect(&comp), (x, y, ww, wh), "the window's outer rectangle is the same: the bar came out of the picture");
    let shot = comp.screenshot("HEADLESS-1");
    assert!(near(shot.at((x + ww / 2) as usize, (y + 5) as usize), RGB_DARK), "the bar is in the program's own colour");
    // the program's buttons are drawn below the bar, uncovered
    assert!(near(shot.at((x + 20) as usize, (y + BAR_H + 14) as usize), (0xe6, 0xe6, 0xe6)), "its first button");
    assert!(near(shot.at((x + ww - 24) as usize, (y + BAR_H + 16) as usize), (0xe6, 0xe6, 0xe6)), "its avatar");
    // its menu (an xdg_popup at its own point 100,100) is drawn there, below the bar too
    let index = c.state.wins.len();
    c.state.wins.push(Win::default());
    let surface = c.compositor.create_surface(&c.qh, ());
    let xdg = c.wm_base.get_xdg_surface(&surface, &c.qh, index);
    let pos: XdgPositioner = c.wm_base.create_positioner(&c.qh, ());
    pos.set_size(120, 80);
    pos.set_anchor_rect(100, 100, 1, 1);
    pos.set_anchor(Anchor::TopLeft);
    pos.set_gravity(Gravity::BottomRight);
    let _popup = xdg.get_popup(Some(&w.xdg), &pos, &c.qh, index);
    surface.commit();
    c.until("the menu's configure", |st| st.wins[index].configured);
    let buf = c.buffer(120, 80, 0xffff00ff);
    surface.attach(Some(&buf), 0, 0);
    surface.damage_buffer(0, 0, 120, 80);
    surface.commit();
    c.roundtrip();
    comp.wait(5, "the menu drawn below the bar", |c| {
        let p = c.screenshot("HEADLESS-1");
        near(p.at((x + 100 + 4) as usize, (y + BAR_H + 100 + 4) as usize), (255, 0, 255))
            && near(p.at((x + 100 + 4) as usize, (y + 100 - 4) as usize), RGB_DARK)
    });

    // a click on its own first button reaches the program at the right spot (its picture starts below the bar)
    let (_kb, _ptr) = c.input();
    comp.must(&format!("pointer {} {}", x + 20, y + BAR_H + 14));
    comp.must("click");
    c.until("the click reached the program", |s| !s.buttons.is_empty());
    let at = c.state.pointer_at;
    assert!((at.0 - 20.0).abs() < 1.5 && (at.1 - 14.0).abs() < 1.5, "the pointer in the program's own pixels: {at:?}");
}
