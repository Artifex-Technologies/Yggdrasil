//! Moving and resizing a window with the pointer or a finger (src/grabs.rs): a program asks while the button is held on its own
//! window (xdg_toplevel's move and resize for a Wayland program, _NET_WM_MOVERESIZE for an X11 one), or while a finger is down
//! on it (a Wayland program), and the window follows the pointer until the button is let go, or the finger until it lifts.
//! Only the program the button or finger went down on may ask: Smithay checks a Wayland request's serial alone, serials are one
//! counter every program sees, and any X11 program may ask for any window at any time. A finger counts only while it is still
//! down (Smithay keeps the first finger's serial until every finger is up). The X11 test is skipped where XWayland is not
//! installed.

mod common;

use std::time::{Duration, Instant};

use common::*;
use wayland_client::Proxy;
use wayland_protocols::xdg::shell::client::xdg_toplevel::ResizeEdge;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass};
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

const BLUE: u32 = 0xff0000ff;
const GREEN: u32 = 0xff00ff00;

/// The control socket's number for a window, by its app id (an X11 window's: its WM_CLASS class).
fn id_of(comp: &Compositor, app: &str) -> String {
    let lines = comp.must("clients");
    let line = lines.iter().find(|l| l.split('\t').nth(1) == Some(app)).unwrap_or_else(|| panic!("{app} in {lines:?}"));
    line.split('\t').next().unwrap().to_string()
}

/// The button held on a Wayland program's window (at `at`): the press's serial, as the program is told it.
fn press_on(comp: &Compositor, c: &mut Client, w: &Window, at: (i32, i32)) -> u32 {
    comp.must(&format!("pointer {} {}", at.0, at.1));
    c.until("the pointer on the window", |st| st.pointer_on == Some(w.surface.id()));
    c.state.button_serial = 0;
    comp.must("press");
    c.until("the press", |st| st.button_serial != 0);
    c.state.button_serial
}

/// A Wayland program moves and resizes its window with a press on it. Another program asking with that press, which it was told,
/// moves and resizes nothing of its own, and the press stays the pressed program's.
#[test]
fn a_window_moves_and_resizes_only_with_a_press_on_its_own_program() {
    let _l = limit(60, "moving and resizing with a press");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut a = comp.connect();
    let (_ak, _ap) = a.input();
    let aw = a.window("test.a", "A");
    a.draw(&aw, (300, 200), BLUE);
    let mut b = comp.connect();
    let bw = b.window("test.b", "B");
    b.draw(&bw, (300, 200), GREEN);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.a")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.b")));
    a.roundtrip();
    b.roundtrip();
    let (ai, bi) = (comp.window("test.a").unwrap(), comp.window("test.b").unwrap());
    let b_size = b.state.wins[bw.index].size;

    // the button held on A's window: B asks to move its window with that press, then to resize it, and the pointer moves away
    let (px, py) = (ai.at.0 + 100, ai.at.1 + 100);
    let serial = press_on(&comp, &mut a, &aw, (px, py));
    bw.toplevel._move(&b.seat, serial);
    b.roundtrip();
    comp.must(&format!("pointer {} {}", px + 300, py + 150));
    bw.toplevel.resize(&b.seat, serial, ResizeEdge::BottomRight);
    b.roundtrip();
    comp.must(&format!("pointer {} {}", px + 320, py + 170));
    a.roundtrip();
    b.roundtrip();
    let now = comp.window("test.b").unwrap();
    assert_eq!((now.at, now.size), (bi.at, bi.size), "B's window neither moved nor resized");
    assert_eq!(b.state.wins[bw.index].size, b_size, "B not asked to take another size");
    assert_eq!(a.state.pointer_on, Some(aw.surface.id()), "the press still A's");
    comp.must("release");

    // A's own press: its window follows the pointer until the button is let go
    let serial = press_on(&comp, &mut a, &aw, (px, py));
    aw.toplevel._move(&a.seat, serial);
    a.roundtrip();
    comp.must(&format!("pointer {} {}", px + 40, py + 30));
    let moved = (ai.at.0 + 40, ai.at.1 + 30);
    assert_eq!(comp.window("test.a").unwrap().at, moved, "A's window follows the pointer");
    comp.must("release");
    comp.must(&format!("pointer {} {}", px + 60, py + 30));
    assert_eq!(comp.window("test.a").unwrap().at, moved, "and stays when the button is let go");

    // and its own press resizes it, from its bottom right corner
    let (px, py) = (moved.0 + 100, moved.1 + 100);
    let serial = press_on(&comp, &mut a, &aw, (px, py));
    aw.toplevel.resize(&a.seat, serial, ResizeEdge::BottomRight);
    a.roundtrip();
    comp.must(&format!("pointer {} {}", px + 60, py + 40));
    a.until("A asked to take the size the pointer gives it", |st| st.wins[aw.index].size == (360, 240));
    comp.must("release");
}

/// A program that draws its own frame without a shadow to resize by (Chromium and Electron programs: their own edge is a few
/// pixels inside the window) gets the compositor's grips just outside its floating window, as a decorated window has: the
/// pointer there shows the arrows for that edge and is not on the program, and dragging the grip resizes the window, the arrows
/// staying meanwhile. Back on the window the pointer is the arrow until the program sets its own.
#[test]
fn a_window_drawing_its_own_frame_has_resize_grips_outside_it() {
    let _l = limit(60, "grips around a window with its own frame");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut a = comp.connect();
    let (_ak, _ap) = a.input();
    let aw = a.window("test.a", "A");
    a.draw(&aw, (300, 200), BLUE);
    comp.must(&format!("place {} 100 100 300 200", id_of(&comp, "test.a")));
    a.roundtrip();
    assert_eq!(comp.window("test.a").unwrap().rect(), (100, 100, 300, 200));
    let look = |comp: &Compositor| comp.must("pointer-look")[0].rsplit('\t').next().unwrap().to_string();
    comp.must("pointer 250 200");
    a.until("the pointer on the window", |st| st.pointer_on == Some(aw.surface.id()));
    assert_eq!(look(&comp), "default", "the program set no look of its own");
    // 3 pixels right of it, past its top left corner and below it: its grips
    for (p, shape) in [((403, 200), "e-resize"), ((97, 97), "nw-resize"), ((250, 303), "s-resize")] {
        comp.must(&format!("pointer {} {}", p.0, p.1));
        assert_eq!(look(&comp), shape, "the arrows at {p:?}: {:?}", comp.must("windows"));
    }
    a.until("the pointer off the window", |st| st.pointer_on.is_none());
    // 7 pixels out: past the grips (6 pixels wide), the background's arrow
    comp.must("pointer 407 200");
    assert_eq!(look(&comp), "default", "no grip 7 pixels out");
    // the right grip dragged 30 pixels further right: the window is asked to be 30 pixels wider
    comp.must("pointer 403 200");
    comp.must("press");
    comp.must("pointer 433 200");
    assert_eq!(look(&comp), "e-resize", "the arrows while the window is resized");
    a.until("A asked to be 330 pixels wide", |st| st.wins[aw.index].size == (330, 200));
    comp.must("release");
    assert_eq!(a.state.pointer_on, None, "the program never had the pointer");
    comp.must("pointer 250 200");
    a.until("the pointer on the window again", |st| st.pointer_on == Some(aw.surface.id()));
    assert_eq!(look(&comp), "default", "back on the program: the arrow");
}

/// A finger (slot 1) put down on a program's window at `at`: the serial of that finger down, as the program is told it.
fn touch_on(comp: &Compositor, c: &mut Client, at: (i32, i32)) -> u32 {
    c.state.touch_serial = 0;
    comp.must(&format!("touch-down 1 {} {}", at.0, at.1));
    c.until("the finger down", |st| st.touch_serial != 0);
    c.state.touch_serial
}

/// The same with a finger: a Wayland program moves and resizes its window with a finger put down on it, and the window follows
/// that finger until it lifts (or the touchscreen cancels it); the program hears nothing of that finger meanwhile but its lift.
/// Another program asking with that finger, though told its serial, moves and resizes nothing of its own, and the finger stays
/// the touched program's.
#[test]
fn a_window_moves_and_resizes_with_a_finger_only_on_its_own_program() {
    let _l = limit(60, "moving and resizing with a finger");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut a = comp.connect();
    let aw = a.window("test.a", "A");
    a.draw(&aw, (300, 200), BLUE);
    let mut b = comp.connect();
    let bw = b.window("test.b", "B");
    b.draw(&bw, (300, 200), GREEN);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.a")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.b")));
    a.roundtrip();
    b.roundtrip();
    let (ai, bi) = (comp.window("test.a").unwrap(), comp.window("test.b").unwrap());
    let b_size = b.state.wins[bw.index].size;
    // the first touch gives the seat its touch; A then takes it
    let (fx, fy) = (ai.at.0 + 100, ai.at.1 + 100);
    comp.must(&format!("touch-down 0 {fx} {fy}"));
    comp.must("touch-up 0");
    a.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = a.touch();
    // a finger that goes down, moves and lifts on the background, where no window is (nor would be if a move went on)
    let elsewhere = |comp: &Compositor| {
        comp.must("touch-down 1 960 560");
        comp.must("touch-move 1 980 580");
        comp.must("touch-up 1");
    };

    // a finger down on A's window: B asks to move its window with that finger, then to resize it, and the finger moves on
    let serial = touch_on(&comp, &mut a, (fx, fy));
    bw.toplevel._move(&b.seat, serial);
    b.roundtrip();
    comp.must(&format!("touch-move 1 {} {}", fx + 300, fy + 150));
    bw.toplevel.resize(&b.seat, serial, ResizeEdge::BottomRight);
    b.roundtrip();
    comp.must(&format!("touch-move 1 {} {}", fx + 320, fy + 170));
    b.roundtrip();
    let now = comp.window("test.b").unwrap();
    assert_eq!((now.at, now.size), (bi.at, bi.size), "B's window neither moved nor resized");
    assert_eq!(b.state.wins[bw.index].size, b_size, "B not asked to take another size");
    assert_eq!(comp.window("test.a").unwrap().at, ai.at, "nor did A's window move");
    a.until("A told of the finger's moves", |st| st.touches.iter().filter(|t| t.0 == "motion" && t.1 == 1).count() == 2);
    comp.must("touch-up 1");
    a.until("A told the finger lifted", |st| st.touches.iter().any(|t| t.0 == "up" && t.1 == 1));

    // A's own finger: its window follows the finger until it lifts, and A hears nothing of the finger but the lift
    let serial = touch_on(&comp, &mut a, (fx, fy));
    aw.toplevel._move(&a.seat, serial);
    a.roundtrip();
    let heard = a.state.touches.len();
    comp.must(&format!("touch-move 1 {} {}", fx + 40, fy + 30));
    let moved = (ai.at.0 + 40, ai.at.1 + 30);
    assert_eq!(comp.window("test.a").unwrap().at, moved, "A's window follows the finger");
    comp.must("touch-up 1");
    a.until("A told the finger lifted", |st| st.touches[heard..].iter().any(|t| t.0 == "up" && t.1 == 1));
    let told: Vec<&str> = a.state.touches[heard..].iter().map(|t| t.0).collect();
    assert_eq!(told, ["up", "frame"], "A hears nothing of the finger during the move but its lift");
    elsewhere(&comp);
    assert_eq!(comp.window("test.a").unwrap().at, moved, "and the window stays when the finger lifts");

    // its own finger resizes it, from its bottom right corner
    let (fx, fy) = (moved.0 + 100, moved.1 + 100);
    let serial = touch_on(&comp, &mut a, (fx, fy));
    aw.toplevel.resize(&a.seat, serial, ResizeEdge::BottomRight);
    a.roundtrip();
    comp.must(&format!("touch-move 1 {} {}", fx + 60, fy + 40));
    a.until("A asked to take the size the finger gives it", |st| st.wins[aw.index].size == (360, 240));
    comp.must("touch-up 1");

    // and the touchscreen's cancel ends a move as a lift does
    let serial = touch_on(&comp, &mut a, (fx, fy));
    aw.toplevel._move(&a.seat, serial);
    a.roundtrip();
    comp.must(&format!("touch-move 1 {} {}", fx - 20, fy + 10));
    let moved = (moved.0 - 20, moved.1 + 10);
    assert_eq!(comp.window("test.a").unwrap().at, moved, "A's window follows the finger again");
    comp.must("touch-cancel");
    elsewhere(&comp);
    assert_eq!(comp.window("test.a").unwrap().at, moved, "the move ended with the cancel");
}

/// A program moves or resizes its window only with a finger still down. Smithay keeps the first finger's serial (with its slot)
/// until every finger is up, so a program can ask with a finger that has already lifted while another is still down (a palm
/// beside it, or a program late with its request): nothing moves or changes size, and the next finger reaches the program under
/// it. The same when a new finger has taken the lifted one's slot.
#[test]
fn a_window_moves_and_resizes_only_with_a_finger_still_down() {
    let _l = limit(60, "a finger that has lifted");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut a = comp.connect();
    let aw = a.window("test.a", "A");
    a.draw(&aw, (300, 200), BLUE);
    let mut b = comp.connect();
    let bw = b.window("test.b", "B");
    b.draw(&bw, (300, 200), GREEN);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.a")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.b")));
    a.roundtrip();
    b.roundtrip();
    let (ai, bi) = (comp.window("test.a").unwrap(), comp.window("test.b").unwrap());
    let a_size = a.state.wins[aw.index].size;
    // the first touch gives the seat its touch; both programs then take it
    comp.must("touch-down 0 960 560");
    comp.must("touch-up 0");
    a.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    b.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let (_ta, _tb) = (a.touch(), b.touch());
    let (fx, fy) = (ai.at.0 + 100, ai.at.1 + 100);
    // finger 0 down on A's window, finger 1 down below it (a palm), and finger 0 lifts: the serial A was told for finger 0
    let lifted = |a: &mut Client| {
        a.state.touch_serial = 0;
        comp.must(&format!("touch-down 0 {fx} {fy}"));
        a.until("finger 0 down", |st| st.touch_serial != 0);
        let serial = a.state.touch_serial;
        comp.must(&format!("touch-down 1 {fx} 560"));
        comp.must("touch-up 0");
        serial
    };

    // A asks to move its window with finger 0 after it lifted: nothing moves, and once finger 1 lifts too, a finger on B's
    // window reaches B
    let serial = lifted(&mut a);
    aw.toplevel._move(&a.seat, serial);
    a.roundtrip();
    comp.must(&format!("touch-move 1 {} 570", fx + 20));
    comp.must("touch-up 1");
    a.until("A told finger 1 lifted", |st| st.touches.iter().any(|t| t.0 == "up" && t.1 == 1));
    b.roundtrip();
    let heard = b.state.touches.len();
    let (gx, gy) = (bi.at.0 + 100, bi.at.1 + 100);
    comp.must(&format!("touch-down 0 {gx} {gy}"));
    comp.must(&format!("touch-move 0 {} {}", gx + 50, gy + 20));
    assert_eq!(comp.window("test.a").unwrap().at, ai.at, "A's window not moved");
    comp.must("touch-up 0");
    b.until("B told of the finger on its window", |st| {
        st.touches[heard..].iter().map(|t| t.0).filter(|e| *e != "frame").eq(["down", "motion", "up"])
    });

    // a new finger takes finger 0's slot on A's window, and A asks to resize with the lifted finger: the new finger moving
    // resizes nothing
    let serial = lifted(&mut a);
    comp.must(&format!("touch-down 0 {fx} {fy}"));
    aw.toplevel.resize(&a.seat, serial, ResizeEdge::BottomRight);
    a.roundtrip();
    comp.must(&format!("touch-move 0 {} {}", fx + 60, fy + 40));
    a.roundtrip();
    assert_eq!(a.state.wins[aw.index].size, a_size, "A not asked to take another size");
    comp.must("touch-up 0");
    comp.must("touch-up 1");
    assert_eq!(comp.window("test.a").unwrap().rect(), ai.rect(), "A's window where it was, as it was");
}

/// An X11 program asks to move its window, then to resize it (_NET_WM_MOVERESIZE, as on a press on its own title bar or edge),
/// while the button is held on a Wayland window: nothing moves or changes size, and the press stays the Wayland program's. With
/// the button held on its own window, the window follows the pointer.
#[test]
fn an_x11_window_moves_only_with_a_press_on_itself() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "moving an X11 window");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the Wayland window pressed on, on the right
    let mut a = comp.connect();
    let (_ak, _ap) = a.input();
    let aw = a.window("test.a", "A");
    a.draw(&aw, (300, 200), BLUE);
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.a")));
    a.roundtrip();
    // the X11 program's window, green, on the left; it hears its presses
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let moveresize = conn.intern_atom(false, b"_NET_WM_MOVERESIZE").unwrap().reply().unwrap().atom;
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x00ff00).event_mask(EventMask::BUTTON_PRESS);
    conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"x11moved\0X11moved\0").unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the X11 window managed", |c| c.window("X11moved").is_some());
    // XWayland names the window's surface after its map request, so the first tries may find none
    comp.wait(10, "the X11 window placed", |c| c.ctl(&format!("place {} 50 100 300 200", id_of(c, "X11moved"))).is_ok());
    // drawn: only then has XWayland made its surface, so the pointer can be in it
    comp.wait(10, "the X11 window drawn where it was placed", |c| {
        c.screenshot("HEADLESS-1").count((70, 120, 50, 50), (0, 255, 0)) == 50 * 50
    });
    let (ai, xi) = (comp.window("test.a").unwrap(), comp.window("X11moved").unwrap());
    // _NET_WM_MOVERESIZE for the window, sent to the root as programs send it (8: move, 4: resize from the bottom right corner)
    let ask = |direction: u32, at: (i32, i32)| {
        let event = ClientMessageEvent::new(32, win, moveresize, [at.0 as u32, at.1 as u32, direction, 1, 1]);
        conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, event).unwrap();
        conn.flush().unwrap();
    };

    // the button held on the Wayland window; the X11 program asks to move its window, then to resize it
    let (px, py) = (ai.at.0 + 100, ai.at.1 + 100);
    comp.must(&format!("pointer {px} {py}"));
    a.until("the pointer on the Wayland window", |st| st.pointer_on == Some(aw.surface.id()));
    comp.must("press");
    a.until("the press", |st| st.button_serial != 0);
    ask(8, (px, py));
    ask(4, (px, py));
    // the window manager reads its X events in order: once it manages a window the program shows after them, it has read them
    let after = conn.generate_id().unwrap();
    conn.create_window(0, after, root, 0, 0, 50, 50, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
    conn.change_property8(PropMode::REPLACE, after, AtomEnum::WM_CLASS, AtomEnum::STRING, b"after\0After\0").unwrap();
    conn.map_window(after).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window shown after the requests managed", |c| c.window("After").is_some());
    comp.wait(10, "the window shown after them placed", |c| c.ctl(&format!("place {} 900 500 50 50", id_of(c, "After"))).is_ok());
    comp.must(&format!("pointer {} {}", px - 200, py + 150));
    a.roundtrip();
    let now = comp.window("X11moved").unwrap();
    assert_eq!((now.at, now.size), (xi.at, xi.size), "the X11 window neither moved nor resized");
    assert_eq!(a.state.pointer_on, Some(aw.surface.id()), "the press still the Wayland program's");
    comp.must("release");

    // the button held on the X11 window itself: once the window manager has read the request, the window follows the pointer
    let (qx, qy) = (xi.at.0 + 100, xi.at.1 + 100);
    comp.must(&format!("pointer {qx} {qy}"));
    comp.must("press");
    let start = Instant::now();
    while !matches!(conn.poll_for_event().expect("the X11 connection"), Some(Event::ButtonPress(_))) {
        assert!(start.elapsed() < Duration::from_secs(5), "the X11 program hears its press");
        std::thread::sleep(Duration::from_millis(10));
    }
    ask(8, (qx, qy));
    let moved = (xi.at.0 + 40, xi.at.1 + 30);
    let start = Instant::now();
    loop {
        comp.must(&format!("pointer {} {}", qx + 40, qy + 30));
        let at = comp.window("X11moved").unwrap().at;
        if at == moved {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "the X11 window follows the pointer: at {at:?}, not {moved:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    comp.must("release");
}

/// xdg_toplevel's states, as a program is told them.
const MAXIMIZED: u32 = 1;
const TILED_LEFT: u32 = 5;

/// A window of a program that draws its own title bar, 400x300 at 100,100 of a 1000x600 screen, with the pointer to press with.
fn own_title_bar(setup: impl FnOnce(&std::path::Path)) -> (Compositor, Client, Window) {
    let comp = Compositor::start_with(&["--size", "1000x600"], setup);
    let mut a = comp.connect();
    let _ = a.input();
    let aw = a.window("test.a", "A");
    a.draw(&aw, (400, 300), BLUE);
    comp.must(&format!("place {} 100 100 400 300", id_of(&comp, "test.a")));
    a.roundtrip();
    (comp, a, aw)
}

/// The program draws at the size it was last asked for; its window is then where the compositor lists it.
fn drawn(comp: &Compositor, c: &mut Client, w: &Window) -> (i32, i32, i32, i32) {
    c.roundtrip();
    let size = c.state.wins[w.index].size;
    c.draw(w, size, BLUE);
    c.roundtrip();
    comp.window("test.a").unwrap().rect()
}

/// The button pressed at `at` on the program's title bar, and the program's request to move its window with that press.
fn drag_from(comp: &Compositor, c: &mut Client, w: &Window, at: (i32, i32)) {
    let serial = press_on(comp, c, w, at);
    w.toplevel._move(&c.seat, serial);
    c.roundtrip();
}

/// YGG-498: a maximized window dragged by its program's own title bar goes back to its earlier size under the pointer. Not by
/// the press, nor by a few pixels of a shaky hand; then in the same drag, held at the same share of its width, and its edge
/// can be dragged afterwards.
#[test]
fn a_maximized_window_dragged_by_its_title_bar_goes_back_to_its_size_under_the_pointer() {
    let _l = limit(60, "dragging a maximized window");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    aw.toplevel.set_maximized();
    let max = maximized_in((0, 0, 1000, 600));
    assert_eq!(drawn(&comp, &mut a, &aw), max);
    // a click, and a press that moves 3 pixels: still maximized, where it was
    drag_from(&comp, &mut a, &aw, (696, 21));
    comp.must("release");
    drag_from(&comp, &mut a, &aw, (696, 21));
    comp.must("pointer 698 23");
    a.roundtrip();
    assert_eq!(comp.window("test.a").unwrap().rect(), max, "not moved by a few pixels");
    assert!(a.state.wins[aw.index].states.contains(&MAXIMIZED), "nor told to leave maximize");
    // on in the same drag: 400x300 again, the pointer still 70 % along it and 12 pixels down
    comp.must("pointer 750 200");
    a.until("told it is not maximized", |st| !st.wins[aw.index].states.contains(&MAXIMIZED));
    assert_eq!(a.state.wins[aw.index].size, (400, 300), "asked for its earlier size");
    assert_eq!(drawn(&comp, &mut a, &aw), (470, 188, 400, 300), "under the pointer");
    assert!(!comp.window("test.a").unwrap().has("maximized"));
    comp.must("pointer 650 230");
    comp.must("release");
    assert_eq!(comp.window("test.a").unwrap().rect(), (370, 218, 400, 300), "and follows it until the button is let go");
    // its right edge can be dragged
    comp.must("pointer 773 350");
    comp.must("press");
    comp.must("pointer 803 350");
    a.until("asked to be 30 pixels wider", |st| st.wins[aw.index].size == (430, 300));
    comp.must("release");
}

/// The same with a finger, which shakes as much.
#[test]
fn a_maximized_window_dragged_with_a_finger_goes_back_to_its_size() {
    let _l = limit(60, "dragging a maximized window with a finger");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    comp.must("touch-down 0 960 560");
    comp.must("touch-up 0");
    a.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = a.touch();
    aw.toplevel.set_maximized();
    let max = maximized_in((0, 0, 1000, 600));
    assert_eq!(drawn(&comp, &mut a, &aw), max);
    let serial = touch_on(&comp, &mut a, (696, 21));
    aw.toplevel._move(&a.seat, serial);
    a.roundtrip();
    comp.must("touch-move 1 698 23");
    assert_eq!(comp.window("test.a").unwrap().rect(), max, "not moved by a few pixels");
    comp.must("touch-move 1 750 200");
    assert_eq!(drawn(&comp, &mut a, &aw), (470, 188, 400, 300), "under the finger");
    comp.must("touch-up 1");
}

/// A window maximized since it opened has no earlier size: its program picks one, and the window is held at the same share of
/// that.
#[test]
fn a_window_maximized_since_it_opened_is_dragged_at_the_size_its_program_picks() {
    let _l = limit(60, "dragging a window opened maximized");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut a = comp.connect();
    let _ = a.input();
    let aw = a.window("test.a", "A");
    aw.toplevel.set_maximized();
    let max = maximized_in((0, 0, 1000, 600));
    assert_eq!(drawn(&comp, &mut a, &aw), max);
    drag_from(&comp, &mut a, &aw, (696, 21));
    comp.must("pointer 750 200");
    a.until("told it is not maximized", |st| !st.wins[aw.index].states.contains(&MAXIMIZED));
    assert_eq!(a.state.wins[aw.index].size, (0, 0), "the size is the program's to pick");
    let (w, h) = (500, 300);
    a.state.wins[aw.index].size = (w, h);
    drawn(&comp, &mut a, &aw);
    comp.must("pointer 751 200");
    let r = comp.window("test.a").unwrap().rect();
    assert_eq!((r.2, r.3, r.1), (w, h, 188));
    assert!((f64::from(751 - r.0) / f64::from(w) - 0.7).abs() < 0.01, "the pointer 70 % along it: {r:?}");
    comp.must("release");
}

/// A window snapped to a half goes back to its earlier size the same way.
#[test]
fn a_snapped_window_dragged_goes_back_to_its_size() {
    let _l = limit(60, "dragging a snapped window");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    comp.must("key super+Left");
    assert_eq!(drawn(&comp, &mut a, &aw), (0, 0, 500, 600));
    drag_from(&comp, &mut a, &aw, (100, 12));
    comp.must("pointer 102 14");
    assert_eq!(comp.window("test.a").unwrap().rect(), (0, 0, 500, 600), "not moved by a few pixels");
    comp.must("pointer 400 200");
    a.until("told it is not snapped", |st| !st.wins[aw.index].states.contains(&TILED_LEFT));
    assert_eq!(drawn(&comp, &mut a, &aw), (320, 188, 400, 300), "a fifth along it");
    comp.must("release");
}

/// On a tiling workspace a tile dragged away floats at the size it has (as with Super+T), and so does a maximized window; the
/// other tiles take the room. A tile pressed and not dragged stays one.
#[test]
fn a_tile_dragged_floats_and_the_others_take_its_room() {
    let _l = limit(60, "dragging a tile");
    let (comp, mut a, aw) = own_title_bar(|dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/workspaces.conf"), "1 = tiling\n").unwrap();
    });
    // placed by hand it floats: a tile again
    comp.must("key super+t");
    let mut b = comp.connect();
    let bw = b.window("test.b", "B");
    b.draw(&bw, (300, 200), GREEN);
    b.roundtrip();
    let tile = drawn(&comp, &mut a, &aw);
    let alone = maximized_in((0, 0, 1000, 600));
    assert!(tile.2 < alone.2 / 2 + 1, "one of two tiles: {tile:?}");
    let at = (tile.0 + 100, tile.1 + 12);
    drag_from(&comp, &mut a, &aw, at);
    comp.must(&format!("pointer {} {}", at.0 + 2, at.1 + 2));
    assert_eq!(comp.window("test.a").unwrap().rect(), tile, "not moved by a few pixels");
    comp.must(&format!("pointer {} {}", at.0 + 60, at.1 + 40));
    let floating = (tile.0 + 60, tile.1 + 40, tile.2, tile.3);
    assert_eq!(drawn(&comp, &mut a, &aw), floating);
    comp.must("release");
    b.until("B asked to take the room", |st| st.wins[bw.index].size == (alone.2, alone.3));
    assert_eq!(comp.window("test.a").unwrap().rect(), floating, "A stays where it was put");

    // maximized, then dragged: it floats too, rather than going back among the tiles
    comp.must("key super+t");
    let tile = drawn(&comp, &mut a, &aw);
    aw.toplevel.set_maximized();
    assert_eq!(drawn(&comp, &mut a, &aw), alone);
    drag_from(&comp, &mut a, &aw, (500, 21));
    comp.must("pointer 500 200");
    let r = drawn(&comp, &mut a, &aw);
    assert_eq!((r.1, r.2, r.3), (188, tile.2, tile.3), "its earlier size, under the pointer");
    comp.must("release");
    assert_eq!(drawn(&comp, &mut a, &aw), r, "and it stays there");
}

/// A full screen window has no title bar: its program's request to move is refused (the press stays the program's), and
/// Super+drag leaves it as it is.
#[test]
fn a_full_screen_window_is_not_moved() {
    let _l = limit(60, "dragging a full screen window");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    aw.toplevel.set_fullscreen(None);
    assert_eq!(drawn(&comp, &mut a, &aw), (0, 0, 1000, 600));
    drag_from(&comp, &mut a, &aw, (500, 12));
    comp.must("pointer 600 200");
    a.until("the program hears the pointer", |st| st.pointer_at == (600.0, 200.0));
    comp.must("release");
    assert_eq!(comp.window("test.a").unwrap().rect(), (0, 0, 1000, 600));
    comp.must("key-down super");
    comp.must("press");
    comp.must("pointer 700 300");
    comp.must("release");
    comp.must("key-up super");
    let now = comp.window("test.a").unwrap();
    assert_eq!(now.rect(), (0, 0, 1000, 600), "nor by Super+drag");
    assert!(now.has("fullscreen"), "{now:?}");
}

/// Super+drag on a maximized window, from anywhere on it: its earlier size, held at the same share of both its sides.
#[test]
fn super_drag_takes_a_maximized_window_back_to_its_size() {
    let _l = limit(60, "Super+drag on a maximized window");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    aw.toplevel.set_maximized();
    let max = maximized_in((0, 0, 1000, 600));
    assert_eq!(drawn(&comp, &mut a, &aw), max);
    comp.must("pointer 500 300");
    comp.must("key-down super");
    comp.must("press");
    comp.must("pointer 502 302");
    assert_eq!(comp.window("test.a").unwrap().rect(), max, "not moved by a few pixels");
    comp.must("pointer 600 350");
    comp.must("release");
    comp.must("key-up super");
    assert_eq!(drawn(&comp, &mut a, &aw), (400, 200, 400, 300), "the pointer in its middle, as it was");
}

/// Super and the right button pressed at `from`, moved 3 pixels (nothing happens to a window that is laid out) and then to `to`.
fn super_resize(comp: &Compositor, c: &mut Client, from: (i32, i32), to: (i32, i32)) {
    let before = comp.window("test.a").unwrap().rect();
    comp.must(&format!("pointer {} {}", from.0, from.1));
    comp.must("key-down super");
    comp.must("press right");
    comp.must(&format!("pointer {} {}", from.0 + 2, from.1 + 2));
    c.roundtrip();
    assert_eq!(comp.window("test.a").unwrap().rect(), before, "not taken out of its place by a few pixels");
    comp.must(&format!("pointer {} {}", to.0, to.1));
    comp.must("release right");
    comp.must("key-up super");
}

/// YGG-501: Super+right-drag on a maximized window restores it first (its earlier place and size, no longer maximized) and
/// resizes it from there, by the corner nearest to the press; the far corner stays where it was.
#[test]
fn super_right_drag_restores_a_maximized_window_and_then_resizes_it() {
    let _l = limit(60, "Super+right-drag on a maximized window");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    let max = maximized_in((0, 0, 1000, 600));
    aw.toplevel.set_maximized();
    assert_eq!(drawn(&comp, &mut a, &aw), max);
    // the bottom right corner, 60 and 40 out
    super_resize(&comp, &mut a, (700, 400), (760, 440));
    a.until("told it is not maximized", |st| !st.wins[aw.index].states.contains(&MAXIMIZED));
    assert_eq!(drawn(&comp, &mut a, &aw), (100, 100, 460, 340), "400x300 at 100,100 again, and larger");
    assert!(!comp.window("test.a").unwrap().has("maximized"));
    // maximized again: the top left corner, 30 and 20 in
    aw.toplevel.set_maximized();
    assert_eq!(drawn(&comp, &mut a, &aw), max);
    super_resize(&comp, &mut a, (300, 200), (330, 220));
    a.until("told it is not maximized again", |st| !st.wins[aw.index].states.contains(&MAXIMIZED));
    assert_eq!(drawn(&comp, &mut a, &aw), (130, 120, 430, 320), "its bottom right corner where it was");
}

/// A window snapped to a half is restored and resized the same way.
#[test]
fn super_right_drag_restores_a_snapped_window_and_then_resizes_it() {
    let _l = limit(60, "Super+right-drag on a snapped window");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    comp.must("key super+Left");
    assert_eq!(drawn(&comp, &mut a, &aw), (0, 0, 500, 600));
    super_resize(&comp, &mut a, (400, 500), (450, 530));
    a.until("told it is not snapped", |st| !st.wins[aw.index].states.contains(&TILED_LEFT));
    assert_eq!(drawn(&comp, &mut a, &aw), (100, 100, 450, 330));
}

/// Dragged by its edge, a snapped window stays where it is and the edge goes with the pointer.
#[test]
fn a_snapped_window_dragged_by_its_edge_is_resized_where_it_is() {
    let _l = limit(60, "the edge of a snapped window");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    comp.must("key super+Left");
    assert_eq!(drawn(&comp, &mut a, &aw), (0, 0, 500, 600));
    let serial = press_on(&comp, &mut a, &aw, (498, 300));
    aw.toplevel.resize(&a.seat, serial, ResizeEdge::Right);
    a.roundtrip();
    comp.must("pointer 548 300");
    comp.must("release");
    assert_eq!(drawn(&comp, &mut a, &aw), (0, 0, 550, 600));
}

/// A window maximized in the middle of a Super+right-drag leaves maximize with the next movement, without the distance dragged
/// before it counted a second time.
#[test]
fn a_window_maximized_in_the_middle_of_a_resize_does_not_jump() {
    let _l = limit(60, "maximized in the middle of a resize");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    comp.must("pointer 400 300");
    comp.must("key-down super");
    comp.must("press right");
    comp.must("pointer 500 350");
    assert_eq!(drawn(&comp, &mut a, &aw), (100, 100, 500, 350));
    aw.toplevel.set_maximized();
    assert_eq!(drawn(&comp, &mut a, &aw), maximized_in((0, 0, 1000, 600)));
    comp.must("pointer 501 350");
    comp.must("pointer 511 360");
    comp.must("release right");
    comp.must("key-up super");
    a.until("told it is not maximized", |st| !st.wins[aw.index].states.contains(&MAXIMIZED));
    assert_eq!(drawn(&comp, &mut a, &aw), (100, 100, 510, 360));
}

/// A window maximized since it opened has no earlier size: it is resized from the one it has.
#[test]
fn super_right_drag_resizes_a_window_maximized_since_it_opened_from_the_size_it_has() {
    let _l = limit(60, "Super+right-drag on a window opened maximized");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut a = comp.connect();
    let _ = a.input();
    let aw = a.window("test.a", "A");
    aw.toplevel.set_maximized();
    let max = maximized_in((0, 0, 1000, 600));
    assert_eq!(drawn(&comp, &mut a, &aw), max);
    super_resize(&comp, &mut a, (700, 400), (600, 350));
    a.until("told it is not maximized", |st| !st.wins[aw.index].states.contains(&MAXIMIZED));
    let r = drawn(&comp, &mut a, &aw);
    assert_eq!((r.2, r.3), (max.2 - 100, max.3 - 50), "{r:?}");
}

/// A full screen window is not resized: Super+right-drag leaves it as it is and its press goes to the program, and the
/// program's own request is refused.
#[test]
fn a_full_screen_window_is_not_resized() {
    let _l = limit(60, "resizing a full screen window");
    let (comp, mut a, aw) = own_title_bar(|_| {});
    aw.toplevel.set_fullscreen(None);
    let full = (0, 0, 1000, 600);
    assert_eq!(drawn(&comp, &mut a, &aw), full);
    a.state.button_serial = 0;
    super_resize(&comp, &mut a, (700, 400), (600, 300));
    a.until("the program hears the press", |st| st.button_serial != 0);
    assert_eq!(a.state.wins[aw.index].size, (1000, 600), "asked for no other size");
    assert_eq!(drawn(&comp, &mut a, &aw), full, "by Super+right-drag");
    let serial = press_on(&comp, &mut a, &aw, (995, 595));
    aw.toplevel.resize(&a.seat, serial, ResizeEdge::BottomRight);
    a.roundtrip();
    comp.must("pointer 800 400");
    comp.must("release");
    assert_eq!(drawn(&comp, &mut a, &aw), full, "nor by its own request");
    assert!(comp.window("test.a").unwrap().has("fullscreen"));
}

/// An X11 window (a Windows program's, Steam's) dragged by its own title bar while maximized: its _NET_WM_STATE loses
/// maximized, and it has its earlier size under the pointer.
#[test]
fn a_maximized_x11_window_dragged_goes_back_to_its_size() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "dragging a maximized X11 window");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |name: &[u8]| conn.intern_atom(false, name).unwrap().reply().unwrap().atom;
    let (moveresize, state) = (atom(b"_NET_WM_MOVERESIZE"), atom(b"_NET_WM_STATE"));
    let (wide, high) = (atom(b"_NET_WM_STATE_MAXIMIZED_HORZ"), atom(b"_NET_WM_STATE_MAXIMIZED_VERT"));
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x00ff00).event_mask(EventMask::BUTTON_PRESS);
    conn.create_window(0, win, root, 0, 0, 400, 300, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"x11max\0X11max\0").unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the X11 window managed", |c| c.window("X11max").is_some());
    // its surface may still be missing, as above
    comp.wait(10, "the X11 window placed", |c| c.ctl(&format!("place {} 100 100 400 300", id_of(c, "X11max"))).is_ok());
    let tell = |kind: u32, data: [u32; 5]| {
        let event = ClientMessageEvent::new(32, win, kind, data);
        conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, event).unwrap();
        conn.flush().unwrap();
    };
    let states = || {
        let got = conn.get_property(false, win, state, AtomEnum::ATOM, 0, 32).unwrap().reply().unwrap();
        got.value32().map(|v| v.collect::<Vec<u32>>()).unwrap_or_default()
    };
    tell(state, [1, wide, high, 1, 0]);
    let max = maximized_in((0, 0, 1000, 600));
    comp.wait(10, "maximized", |c| c.window("X11max").is_some_and(|w| w.has("maximized") && w.rect() == max));
    comp.wait(10, "drawn maximized", |c| c.screenshot("HEADLESS-1").count((700, 400, 50, 50), (0, 255, 0)) == 50 * 50);
    assert!(states().contains(&wide) && states().contains(&high));
    comp.must("pointer 696 21");
    comp.must("press");
    let start = Instant::now();
    while !matches!(conn.poll_for_event().expect("the X11 connection"), Some(Event::ButtonPress(_))) {
        assert!(start.elapsed() < Duration::from_secs(5), "the X11 program hears its press");
        std::thread::sleep(Duration::from_millis(10));
    }
    tell(moveresize, [696, 21, 8, 1, 1]);
    // once the window manager has read the request, the window follows (moved about: the request may come after a movement)
    let start = Instant::now();
    loop {
        comp.must("pointer 749 200");
        comp.must("pointer 750 200");
        let r = comp.window("X11max").unwrap().rect();
        if r == (470, 188, 400, 300) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "under the pointer at its earlier size: {r:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    comp.must("release");
    assert!(!states().contains(&wide) && !states().contains(&high), "the program is told");
}
