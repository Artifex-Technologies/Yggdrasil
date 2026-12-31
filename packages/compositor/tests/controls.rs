//! Where the compositor's window controls go (src/corners.rs, src/state/bar.rs; YGG-225): over a decorated window's top right
//! corner when that is calm, its top left when the right one holds the program's own buttons, and a bar above the program's
//! picture when both do; the other way round when the window buttons are on the left (YGG-749). Each test draws a made-up program: a dark window with light boxes where its own buttons would be.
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
    start_with("window_buttons = right\n")
}

/// The compositor with these lines in panel.conf.
fn start_with(lines: &str) -> (Compositor, Client) {
    let comp = Compositor::start_env(&["--size", "1600x900"], &[("YGGDRASIL_COMPOSITOR_DECORATE", "all")], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), format!("reduce_motion = yes\n{lines}")).unwrap();
    });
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

/// YGG-346: in the Windows-style layout (Settings > Appearance > Layout, panel.conf) the controls are Windows 11's: plain glyphs
/// in the window's very corner with nothing behind them, light on the program's dark strip; a faint grey behind the button under
/// the pointer and red behind close; a click on maximize maximizes, and restore shows then (two squares); close asks the program
/// to close.
#[test]
fn the_windows_style_layout_gives_windows_11_buttons() {
    let _l = limit(60, "Windows-style controls");
    let comp = Compositor::start_env(&["--size", "1600x900"], &[("YGGDRASIL_COMPOSITOR_DECORATE", "all")], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), "reduce_motion = yes\nlayout = windows\n").unwrap();
    });
    let mut c = comp.connect();
    let w = c.window("test.app", "Windows-style");
    c.draw(&w, SIZE, DARK);
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    let (x, y, ww, _) = rect(&comp);
    // deco.rs: 46 pixels a button, the glyphs 10 across in the middle of each, the window's 28-pixel top row
    let at = |pic: &Picture, dx: i32, dy: i32| pic.at((x + ww - dx) as usize, (y + dy) as usize);
    let light = |p: (u8, u8, u8)| p.0 > 150 && p.1 > 150 && p.2 > 150;
    // close's X through its middle, 23 in from the right edge; maximize's square from 74 to 65 in, 9 to 18 down
    comp.wait(8, "the close glyph light on the dark strip", |c| light(at(&c.screenshot("HEADLESS-1"), 23, 14)));
    let shot = comp.screenshot("HEADLESS-1");
    assert!(light(at(&shot, 74, 9)) && light(at(&shot, 65, 18)), "maximize's square");
    assert!(near(at(&shot, 69, 13), RGB_DARK), "hollow");
    assert!(near(at(&shot, 23, 4), RGB_DARK) && near(at(&shot, 69, 4), RGB_DARK), "nothing behind the buttons");
    assert!(!near(at(&shot, 14, 14), CLOSE), "no traffic lights");
    // under the pointer: a faint grey behind maximize (white at 8 % over the program's colour), red behind close
    comp.must(&format!("pointer {} {}", x + ww - 69, y + 22));
    comp.wait(5, "maximize's grey", |c| near(at(&c.screenshot("HEADLESS-1"), 80, 4), (38, 38, 42)));
    assert!(near(at(&comp.screenshot("HEADLESS-1"), 30, 4), RGB_DARK), "only behind the button under the pointer");
    comp.must(&format!("pointer {} {}", x + ww - 23, y + 22));
    comp.wait(5, "close's red", |c| near(at(&c.screenshot("HEADLESS-1"), 38, 4), (0xc4, 0x2b, 0x1c)));
    // maximize, then the window maximized shows restore: the front square lower, its top left corner empty
    comp.must(&format!("pointer {} {}", x + ww - 69, y + 14));
    comp.must("click");
    c.until("the maximized size", |s| s.wins[w.index].size.0 > SIZE.0);
    c.draw(&w, SIZE, DARK);
    comp.wait(5, "maximized", |c| c.window("test.app").is_some_and(|w| w.has("maximized")));
    // the buttons went from under the pointer, which rests where maximize was: nothing is lit (YGG-347)
    let (x, y, ww, _) = rect(&comp);
    let at = |pic: &Picture, dx: i32, dy: i32| pic.at((x + ww - dx) as usize, (y + dy) as usize);
    comp.wait(5, "maximize no longer lit", |c| near(at(&c.screenshot("HEADLESS-1"), 80, 4), RGB_DARK));
    comp.wait(5, "restore's two squares", |c| {
        let p = c.screenshot("HEADLESS-1");
        light(at(&p, 74, 11)) && light(at(&p, 65, 9)) && near(at(&p, 74, 9), RGB_DARK)
    });
    // close: the program is asked to close
    comp.must(&format!("pointer {} {}", x + ww - 23, y + 14));
    comp.must("click");
    c.until("the program asked to close", |s| s.wins[w.index].close_asked);
}

/// YGG-347: a window button does what it is for when the mouse button is let go on it. Held, it is drawn pressed; let go beside it,
/// nothing happens, and no other button answers meanwhile. The other mouse buttons do nothing there.
#[test]
fn a_window_button_acts_when_it_is_let_go() {
    let _l = limit(60, "window buttons held down");
    let comp = Compositor::start_env(&["--size", "1600x900"], &[("YGGDRASIL_COMPOSITOR_DECORATE", "all")], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), "reduce_motion = yes\nlayout = windows\n").unwrap();
    });
    let mut c = comp.connect();
    let w = c.window("test.app", "Held");
    c.draw(&w, SIZE, DARK);
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    let (x, y, ww, _) = rect(&comp);
    let to = |dx: i32| comp.must(&format!("pointer {} {}", x + ww - dx, y + 22));
    // what is behind close, and behind maximize
    let behind = |c: &Compositor| {
        let p = c.screenshot("HEADLESS-1");
        [38, 80].map(|dx| p.at((x + ww - dx) as usize, (y + 4) as usize))
    };
    let (red, held) = ((0xc4, 0x2b, 0x1c), (0xb0, 0x27, 0x19));
    to(23);
    comp.wait(5, "close's red", |c| near(behind(c)[0], red));
    comp.must("press");
    comp.wait(5, "darker while it is held", |c| near(behind(c)[0], held));
    to(69);
    comp.wait(5, "nothing lit beside it", |c| near(behind(c)[0], RGB_DARK) && near(behind(c)[1], RGB_DARK));
    to(23);
    comp.wait(5, "back on it", |c| near(behind(c)[0], held));
    to(69);
    comp.must("release");
    comp.wait(5, "maximize under the pointer", |c| near(behind(c)[1], (38, 38, 42)));
    to(23);
    for other in ["right", "middle"] {
        comp.must(&format!("click {other}"));
    }
    comp.wait(5, "close's red again", |c| near(behind(c)[0], red));
    c.roundtrip();
    assert!(!c.state.wins[w.index].close_asked, "let go beside it, or another mouse button");
    assert!(comp.window("test.app").is_some_and(|w| !w.has("maximized")), "nor was the one it was let go on pressed");
    comp.must("press");
    comp.must("release");
    c.until("the program asked to close", |s| s.wins[w.index].close_asked);
}

/// YGG-347: on a screen at scale 2 the buttons are drawn at that scale: maximize's square is two sharp pixels thick.
#[test]
fn the_window_buttons_are_sharp_on_a_scaled_screen() {
    let _l = limit(60, "window buttons at scale 2");
    let comp = Compositor::start_env(&["--output", "1600x1200@2"], &[("YGGDRASIL_COMPOSITOR_DECORATE", "all")], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), "reduce_motion = yes\nlayout = windows\n").unwrap();
    });
    let mut c = comp.connect();
    let w = c.window("test.app", "Sharp");
    c.draw(&w, (500, 300), DARK);
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    let (x, y, ww, _) = rect(&comp);
    // maximize's cell is 92 to 46 from the right: its square from 74 to 64, and 9 to 19 down
    let row = |c: &Compositor| {
        let p = c.screenshot("HEADLESS-1");
        (0..24).map(|i| p.at(((x + ww - 75) * 2 + i) as usize, ((y + 14) * 2) as usize)).collect::<Vec<_>>()
    };
    let light = |p: &(u8, u8, u8)| p.0 > 200 && p.1 > 200 && p.2 > 200;
    comp.wait(8, "the square", |c| row(c).iter().any(light));
    let row = row(&comp);
    let want: Vec<bool> = (0..24).map(|i| [2, 3, 20, 21].contains(&i)).collect();
    assert_eq!(row.iter().map(light).collect::<Vec<_>>(), want, "{row:?}");
    assert!(row.iter().all(|p| light(p) || near(*p, RGB_DARK)), "nothing half drawn: {row:?}");
}

/// YGG-499: another layout chosen in Settings (panel.conf written) while a window is open: its controls change over, there and
/// back, with nothing done to the window.
#[test]
fn an_open_windows_controls_follow_a_new_layout_both_ways() {
    let _l = limit(60, "the layout switched with a window open");
    let (comp, mut c) = start();
    let w = c.window("test.app", "Open");
    c.draw(&w, SIZE, DARK);
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    let (x, y, ww, wh) = rect(&comp);
    let shot = |c: &Compositor, dx: i32, dy: i32| c.screenshot("HEADLESS-1").at((x + ww - dx) as usize, (y + dy) as usize);
    let light = |p: (u8, u8, u8)| p.0 > 150 && p.1 > 150 && p.2 > 150;
    // the traffic light's middle is left of the Windows-style X, and only its own rows reach there
    let lights = |c: &Compositor| near(shot(c, MARGIN_X + 14, PILL_H / 2), CLOSE);
    comp.wait(8, "the traffic lights", lights);
    let choose = |layout: &str| {
        // as Settings saves it: a new file renamed over the old one
        let conf = comp.dir.join("home/.config/yggdrasil/panel.conf");
        std::fs::write(conf.with_extension("new"), format!("reduce_motion = yes\nwindow_buttons = right\nlayout = {layout}\n")).unwrap();
        std::fs::rename(conf.with_extension("new"), &conf).unwrap();
    };
    for _ in 0..2 {
        choose("windows");
        comp.wait(8, "the Windows-style buttons", |c| light(shot(c, 23, 14)) && light(shot(c, 74, 9)) && !lights(c));
        choose("macos");
        comp.wait(8, "the traffic lights again", |c| lights(c) && !light(shot(c, 74, 9)));
    }
    assert_eq!(rect(&comp), (x, y, ww, wh), "the window itself stayed as it was");
}

/// YGG-749: with nothing chosen the macOS-style layout has them at the left, close in the corner; a program with buttons of its
/// own there gets them at the right. Another side chosen in Settings moves them in an open window, there and back, and a click
/// goes to the button that is drawn there.
#[test]
fn the_controls_are_at_the_left_and_change_sides_with_the_choice() {
    let _l = limit(90, "controls at the left");
    let (comp, mut c) = start_with("");
    let w = c.window("test.app", "Left");
    c.draw(&w, SIZE, DARK);
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    let (x, y, ww, wh) = rect(&comp);
    let row = y + PILL_H / 2;
    let (left, right) = ((x + MARGIN_X + 14, row), (x + ww - MARGIN_X - 14, row));
    close_shows(&comp, left, "close in the left corner");
    let shot = comp.screenshot("HEADLESS-1");
    assert!(near(shot.at((left.0 + 22) as usize, row as usize), (255, 189, 46)), "then minimize");
    assert!(near(shot.at((left.0 + 44) as usize, row as usize), (39, 201, 63)), "then maximize");
    assert!(near(shot.at(right.0 as usize, row as usize), RGB_DARK), "nothing at the right");
    let choose = |lines: &str| {
        let conf = comp.dir.join("home/.config/yggdrasil/panel.conf");
        std::fs::write(conf.with_extension("new"), format!("reduce_motion = yes\n{lines}")).unwrap();
        std::fs::rename(conf.with_extension("new"), &conf).unwrap();
    };
    choose("window_buttons = right\n");
    close_shows(&comp, right, "close in the right corner");
    assert!(near(comp.screenshot("HEADLESS-1").at(left.0 as usize, row as usize), RGB_DARK), "nothing at the left");
    choose("");
    close_shows(&comp, left, "back at the left");
    assert_eq!(rect(&comp), (x, y, ww, wh), "the window itself stayed as it was");
    comp.must(&format!("pointer {} {}", left.0, left.1));
    comp.must("click");
    c.until("the program asked to close", |s| s.wins[w.index].close_asked);

    // a program with buttons of its own at the left
    let busy = c.window("busy.app", "Busy left");
    c.draw_marked(&busy, SIZE, DARK, &[(12, 6, 18, 18, LIGHT), (40, 6, 18, 18, LIGHT)]);
    comp.wait(5, "the second window is listed", |c| c.window("busy.app").is_some());
    let (x, y, ww, _) = comp.window("busy.app").unwrap().rect();
    close_shows(&comp, (x + ww - MARGIN_X - PILL_W + 14, y + PILL_H / 2), "at the right, close first there too");
}

/// YGG-498: the compositor's own title area. A maximized window dragged by it goes back to its earlier size under the pointer;
/// a click leaves it maximized, and two clicks (the second shaking a little) still toggle maximize.
#[test]
fn a_maximized_window_dragged_by_the_compositors_grip_goes_back_to_its_size() {
    let _l = limit(60, "dragging a maximized window by the controls' grip");
    let (comp, mut c) = start();
    let w = c.window("test.app", "Dragged");
    c.draw(&w, SIZE, DARK);
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    let small = rect(&comp);
    let settle = |c: &mut Client| {
        c.roundtrip();
        let size = c.state.wins[w.index].size;
        c.draw(&w, size, DARK);
        c.roundtrip();
        rect(&comp)
    };
    let max = (0, 0, 1600, 900);
    // the grip: the left end of the controls, past the three buttons
    let grip = |r: (i32, i32, i32, i32)| (r.0 + r.2 - MARGIN_X - PILL_W + 12, r.1 + PILL_H / 2);
    let click = |at: (i32, i32)| {
        comp.must(&format!("pointer {} {}", at.0, at.1));
        comp.must("click");
    };
    close_shows(&comp, (small.0 + small.2 - MARGIN_X - 14, small.1 + PILL_H / 2), "the controls");
    // two clicks maximize; the clock stands still between them, however busy the computer is
    comp.must("clock stop");
    click(grip(small));
    click(grip(small));
    assert_eq!(settle(&mut c), max, "a double click maximizes");
    close_shows(&comp, (max.0 + max.2 - MARGIN_X - 14, max.1 + PILL_H / 2), "the controls again");
    comp.must("clock +450");
    // a click, long after the last: nothing; the second, moving 2 pixels while down, restores as a double click
    let g = grip(max);
    click(g);
    assert_eq!(settle(&mut c), max, "a click leaves it maximized");
    comp.must("press");
    comp.must(&format!("pointer {} {}", g.0 + 2, g.1));
    comp.must("release");
    assert_eq!(settle(&mut c), small, "a double click restores it where it was");
    // maximized once more and dragged
    comp.must("clock +450");
    w.toplevel.set_maximized();
    assert_eq!(settle(&mut c), max);
    comp.must(&format!("pointer {} {}", g.0, g.1));
    comp.must("press");
    comp.must(&format!("pointer {} {}", g.0 - 3, g.1 + 3));
    assert_eq!(rect(&comp), max, "not moved by a few pixels");
    let to = (900, 400);
    comp.must(&format!("pointer {} {}", to.0, to.1));
    let r = settle(&mut c);
    assert_eq!((r.2, r.3), SIZE, "its earlier size");
    let share = f64::from(g.0 - max.0) / f64::from(max.2);
    assert_eq!((r.0, r.1), ((f64::from(to.0) - share * f64::from(SIZE.0)).round() as i32, to.1 - PILL_H / 2), "under the pointer");
    comp.must("release");
}
