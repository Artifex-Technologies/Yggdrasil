//! Drag and drop between two programs: what is dropped arrives. One program drags out of its window; the other, under the
//! pointer when the button is let go, is offered it, accepts it, and reads it through the pipe the compositor hands over; the
//! dragging program is told the drop finished. The compositor's part is routing: the offer to the window under the pointer,
//! the drop on release, the transfer between the two.
//!
//! Wayland programs speak wl_data_device, X11 programs XDND, and Smithay's X11 window manager speaks XDND for the Wayland side,
//! both ways. A Wayland program's drag over an X11 window is told to that window (XdndEnter, XdndPosition, XdndDrop), which
//! asks for the data through XdndSelection. While an X11 program drags, the window manager stands in for the Wayland windows
//! with a window of its own over the whole screen that takes XDND. XWayland can go away in the middle of a drag (it crashed):
//! its windows go, and the compositor and a Wayland program's drag go on. It can also go away in the middle of a transfer, a
//! drop's or the clipboard's (a paste goes through a pipe the window manager hands over, as a drop does): the transfer ends
//! with it, and the compositor goes on. The X11 tests are skipped where XWayland is not installed.

mod common;

use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use common::dnd::*;
use common::*;
use wayland_client::protocol::wl_data_device::WlDataDevice;
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_data_source::WlDataSource;
use wayland_client::protocol::wl_touch::{self, WlTouch};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
use wayland_protocols::xdg::shell::client::xdg_toplevel::{self, XdgToplevel};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, Property, Window as XWindow,
    WindowClass,
};
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

/// A window of a program's own that is never drawn (so never shown): its first configure's serial tells where the serial
/// counter stands, as any program can see it (`look`).
struct Look;

impl Dispatch<XdgSurface, Look> for State {
    fn event(_: &mut Self, xs: &XdgSurface, event: xdg_surface::Event, _: &Look, _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = event {
            xs.ack_configure(serial);
            log(|l| l.looks.push(serial));
        }
    }
}

impl Dispatch<XdgToplevel, Look> for State {
    fn event(_: &mut Self, _: &XdgToplevel, _: xdg_toplevel::Event, _: &Look, _: &Connection, _: &QueueHandle<Self>) {}
}

/// A program's touch: the serial of a finger down, which a drag made with that finger names, and the finger's lift (a finger
/// that became a drag lifts without the program being told).
struct Finger;

impl Dispatch<WlTouch, Finger> for State {
    fn event(_: &mut Self, _: &WlTouch, event: wl_touch::Event, _: &Finger, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_touch::Event::Down { serial, .. } => log(|l| l.touched = Some(serial)),
            wl_touch::Event::Up { .. } => log(|l| l.lifted = true),
            _ => {}
        }
    }
}

/// The button held on the program's window `w` (placed at `at`), and a drag of `mime` started there, offered as a copy.
fn drag_from(comp: &Compositor, s: &mut Client, w: &Window, at: (i32, i32), mime: &str) {
    comp.must(&format!("pointer {} {}", at.0 + 100, at.1 + 100));
    s.until("the pointer on the source", |st| st.pointer_on == Some(w.surface.id()));
    comp.must("press");
    s.until("the press", |st| st.button_serial != 0);
    start_drag(s, w, mime, s.state.button_serial, None);
}

/// Where the serial counter stands, as the program `c` can see it at any time: a window of its own (`Look`) and the serial of
/// its first configure.
fn look(c: &mut Client) -> u32 {
    let n = log(|l| l.looks.len());
    let surface = c.compositor.create_surface(&c.qh, ());
    let xdg = c.wm_base.get_xdg_surface(&surface, &c.qh, Look);
    xdg.get_toplevel(&c.qh, Look);
    surface.commit();
    until(&mut [c], "the first configure of a window of its own", |l| l.looks.len() > n);
    log(|l| l.looks[n])
}

#[test]
fn what_is_dropped_on_another_program_arrives_there() {
    let _l = limit(60, "drag and drop");
    let comp = Compositor::start(&["--size", "1000x600"]);
    // the program dragging, on the left; the one receiving, on the right
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.target")));
    s.roundtrip();
    t.roundtrip();
    let (si, ti) = (comp.window("test.source").unwrap(), comp.window("test.target").unwrap());
    assert!(si.at.0 + 300 <= ti.at.0, "side by side: {si:?} {ti:?}");
    let _tdev = data_device(&mut t);
    drag_from(&comp, &mut s, &sw, si.at, MIME);

    // over the receiver's window: it is offered the text, and accepts it
    comp.must(&format!("pointer {} {}", ti.at.0 + 150, ti.at.1 + 100));
    until(&mut [&mut s, &mut t], "the receiver offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == MIME));
    let (serial, offer) = log(|l| l.entered.clone()).unwrap();
    offer.accept(serial, Some(MIME.into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    t.roundtrip();
    s.roundtrip();

    // let go over it: the drop comes, the receiver reads what was dragged
    comp.must("release");
    until(&mut [&mut s, &mut t], "the drop", |l| l.dropped);
    let (mut read, write) = std::io::pipe().unwrap();
    offer.receive(MIME.into(), write.as_fd());
    drop(write);
    until(&mut [&mut s, &mut t], "the dragging program asked for the text", |l| l.sent > 0);
    let mut got = vec![];
    read.read_to_end(&mut got).unwrap();
    assert_eq!(got, WORDS, "what was dropped arrived");
    offer.finish();
    until(&mut [&mut s, &mut t], "the dragging program told the drop finished", |l| l.finished);
    assert!(!log(|l| l.cancelled), "not cancelled");
}

/// A program can make a drag only of a press on its own window. Smithay checks only a drag's serial, and serials are one counter
/// every program sees (`look`): a program with no pointer and nothing shown asks to drag its text with the serial of a press on
/// another program's window, then with every serial around the compositor's own move (Super and the left button), whose serial
/// no program is told. Neither becomes its drag: it is told its drag is cancelled, the pointer is not the drag's closed hand,
/// the window the pointer goes over is offered nothing, and the press and the move go on as they were.
#[test]
fn a_program_cannot_drag_with_another_programs_press() {
    let _l = limit(60, "a drag with another program's press");
    let comp = Compositor::start(&["--size", "1000x600"]);
    // the program pressed on, on the left; the one the pointer goes over, on the right, which takes text
    let mut a = comp.connect();
    let (_ak, _ap) = a.input();
    let aw = a.window("test.pressed", "Pressed");
    a.draw(&aw, (300, 200), 0xff0000ff);
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.pressed")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.target")));
    a.roundtrip();
    t.roundtrip();
    let (ai, ti) = (comp.window("test.pressed").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    // the other program: a data device and its text, no pointer, no keyboard, nothing shown
    let mut b = comp.connect();
    let m: WlDataDeviceManager = b.globals.bind(&b.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&b.seat, &b.qh, ());
    let origin = b.compositor.create_surface(&b.qh, ());
    b.roundtrip();

    // the button held on the first program's window, and the other program told that press's serial
    let (px, py) = (ai.at.0 + 100, ai.at.1 + 100);
    comp.must(&format!("pointer {px} {py}"));
    a.until("the pointer on the pressed window", |st| st.pointer_on == Some(aw.surface.id()));
    comp.must("press");
    a.until("the press", |st| st.button_serial != 0);
    let pointer = comp.must("pointer-look");
    device.start_drag(Some(&text(&b, &m)), &origin, None, a.state.button_serial);
    until(&mut [&mut b], "the other program told its drag is cancelled", |l| l.cancelled);
    assert_eq!(comp.must("pointer-look"), pointer, "the pointer as it was, not a drag's closed hand");
    // over the window on the right: it is offered nothing, and the press is still the first program's
    comp.must(&format!("pointer {} {}", ti.at.0 + 150, ti.at.1 + 100));
    for p in [&mut a, &mut b, &mut t] {
        p.roundtrip();
    }
    assert!(log(|l| l.entered.is_none()), "nothing offered to the window under the pointer");
    assert_eq!(a.state.pointer_on, Some(aw.surface.id()), "the press still the first program's");
    comp.must("release");

    // the compositor's own move, with every serial handed out between two looks at the counter (the move's among them)
    log(|l| *l = Log::default());
    let first = look(&mut b);
    comp.must(&format!("pointer {px} {py}"));
    comp.must("key-down super");
    comp.must("press");
    comp.must(&format!("pointer {} {py}", px + 20));
    assert_eq!(comp.window("test.pressed").unwrap().at, (ai.at.0 + 20, ai.at.1), "Super and the left button move the window");
    let pointer = comp.must("pointer-look");
    let last = look(&mut b);
    let source = text(&b, &m);
    for serial in first..=last {
        device.start_drag(Some(&source), &origin, None, serial);
    }
    until(&mut [&mut b], "the other program told its drag is cancelled", |l| l.cancelled);
    assert_eq!(comp.must("pointer-look"), pointer, "the pointer as it was, not a drag's closed hand");
    comp.must(&format!("pointer {} {py}", px + 40));
    assert_eq!(comp.window("test.pressed").unwrap().at, (ai.at.0 + 40, ai.at.1), "the move goes on");
    comp.must("release");
    comp.must("key-up super");
}

/// The same with a finger: a program told the serial of a finger put down on another program's window cannot make a drag of
/// it. It is told its drag is cancelled, the pointer is not a drag's closed hand, the window the finger goes over is offered
/// nothing, and the finger stays the first program's: it is told the finger lifted.
#[test]
fn a_program_cannot_drag_with_another_programs_finger() {
    let _l = limit(60, "a drag with another program's finger");
    let comp = Compositor::start(&["--size", "1000x600"]);
    // the program touched, on the left; the one the finger goes over, on the right, which takes text
    let mut a = comp.connect();
    let (_ak, _ap) = a.input();
    let aw = a.window("test.pressed", "Pressed");
    a.draw(&aw, (300, 200), 0xff0000ff);
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.pressed")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.target")));
    a.roundtrip();
    t.roundtrip();
    let (ai, ti) = (comp.window("test.pressed").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    // the other program: a data device and its text, no touch, nothing shown
    let mut b = comp.connect();
    let m: WlDataDeviceManager = b.globals.bind(&b.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&b.seat, &b.qh, ());
    let origin = b.compositor.create_surface(&b.qh, ());
    b.roundtrip();
    // the first touch gives the seat its touch; the first program then takes it
    let (x, y) = (ai.at.0 + 100, ai.at.1 + 100);
    comp.must(&format!("touch-down 0 {x} {y}"));
    comp.must("touch-up 0");
    a.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = a.seat.get_touch(&a.qh, Finger);
    a.roundtrip();

    // a finger down on the first program's window, and the other program told its serial
    comp.must(&format!("touch-down 1 {x} {y}"));
    until(&mut [&mut a], "the finger down", |l| l.touched.is_some());
    let pointer = comp.must("pointer-look");
    device.start_drag(Some(&text(&b, &m)), &origin, None, log(|l| l.touched.unwrap()));
    until(&mut [&mut b], "the other program told its drag is cancelled", |l| l.cancelled);
    assert_eq!(comp.must("pointer-look"), pointer, "the pointer as it was, not a drag's closed hand");
    // over the window on the right: it is offered nothing; the finger lifts, and the first program is told
    comp.must(&format!("touch-move 1 {} {}", ti.at.0 + 150, ti.at.1 + 100));
    for p in [&mut a, &mut b, &mut t] {
        p.roundtrip();
    }
    assert!(log(|l| l.entered.is_none()), "nothing offered to the window under the finger");
    comp.must("touch-up 1");
    until(&mut [&mut a], "the first program told the finger lifted", |l| l.lifted);
}

/// A program can make a drag only of a finger still down. Smithay keeps the first finger's serial (with its slot) until every
/// finger is up, so a program can ask with a finger that has already lifted while another is still down (a palm beside it, or
/// a program late with its request): it is told its drag is cancelled and no icon is drawn, and the next finger reaches the
/// window under it, which is offered nothing.
#[test]
fn a_program_cannot_drag_with_a_finger_that_has_lifted() {
    let _l = limit(60, "a drag with a finger that has lifted");
    let comp = Compositor::start(&["--size", "1000x600"]);
    // the program touched, on the left; the one the next finger goes down on, on the right, which takes text
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.target")));
    s.roundtrip();
    t.roundtrip();
    let (si, ti) = (comp.window("test.source").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    // the first touch gives the seat its touch; both programs then take it
    let (x, y) = (si.at.0 + 100, si.at.1 + 100);
    comp.must(&format!("touch-down 0 {x} {y}"));
    comp.must("touch-up 0");
    s.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    t.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = s.seat.get_touch(&s.qh, Finger);
    let _ttouch = t.touch();
    s.roundtrip();

    // finger 0 down on the window, finger 1 down below it (a palm), finger 0 lifts; then the program drags with finger 0
    comp.must(&format!("touch-down 0 {x} {y}"));
    until(&mut [&mut s], "finger 0 down", |l| l.touched.is_some());
    let serial = log(|l| l.touched.unwrap());
    comp.must(&format!("touch-down 1 {x} 560"));
    comp.must("touch-up 0");
    let m: WlDataDeviceManager = s.globals.bind(&s.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&s.seat, &s.qh, ());
    device.start_drag(Some(&text(&s, &m)), &sw.surface, Some(&icon(&s, RED)), serial);
    until(&mut [&mut s], "the program told its drag is cancelled", |l| l.cancelled);
    assert_eq!(icon_at(&comp, RGB_RED), None, "no drag's icon");

    // finger 1 lifts; the next finger, on the window on the right, reaches it, and it is offered nothing
    comp.must("touch-up 1");
    t.roundtrip();
    let heard = t.state.touches.len();
    let (tx, ty) = (ti.at.0 + 150, ti.at.1 + 100);
    comp.must(&format!("touch-down 0 {tx} {ty}"));
    comp.must(&format!("touch-move 0 {} {}", tx + 20, ty + 10));
    comp.must("touch-up 0");
    t.until("the window on the right told of the finger", |st| {
        st.touches[heard..].iter().map(|e| e.0).filter(|e| *e != "frame").eq(["down", "motion", "up"])
    });
    s.roundtrip();
    assert!(log(|l| l.entered.is_none() && !l.dropped), "nothing offered to the window under the finger");
}

/// A program that starts its drag again with the same press (the button still held) replaces its first drag: that one is told it
/// is cancelled, and the closed hand stays for the new one until the button is let go.
#[test]
fn a_drag_started_again_with_the_same_press_keeps_the_closed_hand() {
    let _l = limit(60, "a drag started again");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    let si = comp.window("test.source").unwrap();
    drag_from(&comp, &mut s, &sw, si.at, MIME);
    let pointer = comp.must("pointer-look");
    assert!(pointer[0].ends_with("\tgrabbing"), "the drag's closed hand: {pointer:?}");
    let m: WlDataDeviceManager = s.globals.bind(&s.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&s.seat, &s.qh, ());
    device.start_drag(Some(&text(&s, &m)), &sw.surface, None, s.state.button_serial);
    until(&mut [&mut s], "the first drag told it is cancelled", |l| l.cancelled);
    assert_eq!(comp.must("pointer-look"), pointer, "the closed hand stays for the new drag");
    comp.must("release");
    s.roundtrip();
    let pointer = comp.must("pointer-look");
    assert!(!pointer[0].ends_with("\tgrabbing"), "the closed hand gone with the drag: {pointer:?}");
}

/// A drag whose program goes away (it crashed halfway through) ends with it, though the button is still held: once the pointer
/// moves on, it is no longer the drag's closed hand.
#[test]
fn a_drag_whose_program_goes_away_ends_with_its_closed_hand() {
    let _l = limit(60, "a drag whose program goes away");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let si = {
        let mut s = comp.connect();
        let (_sk, _sp) = s.input();
        let sw = s.window("test.source", "Source");
        s.draw(&sw, (300, 200), 0xff0000ff);
        let si = comp.window("test.source").unwrap();
        drag_from(&comp, &mut s, &sw, si.at, MIME);
        let pointer = comp.must("pointer-look");
        assert!(pointer[0].ends_with("\tgrabbing"), "the drag's closed hand: {pointer:?}");
        si
        // the connection ends here, the button still held (a crash)
    };
    comp.wait(10, "the program's window gone", |comp| comp.window("test.source").is_none());
    comp.must(&format!("pointer {} {}", si.at.0 + 150, si.at.1 + 100));
    let pointer = comp.must("pointer-look");
    assert!(!pointer[0].ends_with("\tgrabbing"), "the closed hand gone with the drag: {pointer:?}");
    comp.must("release");
}

/// The window under a drag closes with the mouse or the finger at rest, after it said that it takes the drop, and the button or the
/// finger is let go there: nothing takes the drop, so the dragging program is told that its drag is cancelled. It heard that the drop
/// was made and waited for good (YGG-654).
#[test]
fn a_drag_let_go_where_a_window_was_is_cancelled() {
    let _l = limit(60, "a drop where a window was");
    for finger in [false, true] {
        log(|l| *l = Default::default());
        let comp = Compositor::start(&["--size", "1000x600"]);
        let mut s = comp.connect();
        let (_sk, _sp) = s.input();
        let sw = s.window("test.source", "Source");
        s.draw(&sw, (300, 200), 0xff0000ff);
        let mut t = comp.connect();
        let tw = t.window("test.target", "Target");
        t.draw(&tw, (300, 200), 0xff00ff00);
        comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
        comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.target")));
        s.roundtrip();
        t.roundtrip();
        let (si, ti) = (comp.window("test.source").unwrap(), comp.window("test.target").unwrap());
        let _tdev = data_device(&mut t);
        let mut _touch = None;
        let (x, y) = (ti.at.0 + 150, ti.at.1 + 100);
        if finger {
            let (fx, fy) = (si.at.0 + 100, si.at.1 + 100);
            // the first touch gives the seat its touch; the program then takes it
            comp.must(&format!("touch-down 0 {fx} {fy}"));
            comp.must("touch-up 0");
            s.until("the seat has touch", |st| st.seat_caps & 4 != 0);
            _touch = Some(s.seat.get_touch(&s.qh, Finger));
            s.roundtrip();
            comp.must(&format!("touch-down 1 {fx} {fy}"));
            until(&mut [&mut s], "the finger down", |l| l.touched.is_some());
            start_drag(&mut s, &sw, MIME, log(|l| l.touched.unwrap()), None);
            comp.must(&format!("touch-move 1 {x} {y}"));
        } else {
            drag_from(&comp, &mut s, &sw, si.at, MIME);
            comp.must(&format!("pointer {x} {y}"));
        }
        // the receiver takes it
        until(&mut [&mut s, &mut t], "the receiver offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == MIME));
        let (serial, offer) = log(|l| l.entered.clone()).unwrap();
        offer.accept(serial, Some(MIME.into()));
        offer.set_actions(DndAction::Copy, DndAction::Copy);
        t.roundtrip();
        until(&mut [&mut s], "the dragging program told the choice", |l| l.action == Some(DndAction::Copy));

        // its window closes, the program goes on
        tw.toplevel.destroy();
        tw.xdg.destroy();
        tw.surface.destroy();
        t.roundtrip();
        comp.wait(5, "the window gone", |c| c.window("test.target").is_none());
        comp.must(if finger { "touch-up 1" } else { "release" });
        until(&mut [&mut s, &mut t], "the dragging program told the drag is cancelled", |l| l.cancelled);
        t.roundtrip();
        assert!(!log(|l| l.finished || l.dropped), "nothing took the drop (finger: {finger})");
    }
}

/// The same with the window of an X11 program that goes on: it said that it takes the drop, and closes that window.
#[test]
fn a_drag_let_go_where_an_x11_programs_window_was_is_cancelled() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drop where an X11 program's window was");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the X11 window managed", |c| c.window("X11target").is_some());
    place_x11(&comp, "X11target", (600, 100));
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));

    x.conn.destroy_window(win).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the X11 window gone", |c| c.window("X11target").is_none());
    comp.must("release");
    until(&mut [&mut s], "the dragging program told the drag is cancelled", |l| l.cancelled);
    assert!(!log(|l| l.finished), "not finished: nothing took the drop");
}

/// A drag made with a finger, which the touchscreen then cancels (libinput's touch cancel: the touch was a palm, or the system
/// took it for a gesture): the drag ends there. Its icon, drawn under the finger, goes with it, the dragging program is told it
/// is cancelled, and the pointer is never the drag's closed hand (the mouse is not the drag's).
#[test]
fn a_finger_drag_the_touchscreen_cancels_ends_with_its_icon() {
    let _l = limit(60, "a finger's drag cancelled");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let si = comp.window("test.source").unwrap();
    let (x, y) = (si.at.0 + 100, si.at.1 + 100);
    // the first touch gives the seat its touch; the program then takes it
    comp.must(&format!("touch-down 0 {x} {y}"));
    comp.must("touch-up 0");
    s.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = s.seat.get_touch(&s.qh, Finger);
    s.roundtrip();

    // a finger down on the window, and the program drags its text with it: its icon under the finger, the pointer as it was
    let pointer = comp.must("pointer-look");
    comp.must(&format!("touch-down 1 {x} {y}"));
    until(&mut [&mut s], "the finger down", |l| l.touched.is_some());
    let m: WlDataDeviceManager = s.globals.bind(&s.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&s.seat, &s.qh, ());
    device.start_drag(Some(&text(&s, &m)), &sw.surface, Some(&icon(&s, RED)), log(|l| l.touched.unwrap()));
    s.roundtrip();
    assert_eq!(icon_at(&comp, RGB_RED), Some((x, y)), "the drag's icon under the finger");
    assert_eq!(comp.must("pointer-look"), pointer, "the pointer as it was, not a drag's closed hand");
    assert_eq!(comp.must("shown HEADLESS-1"), ["0"], "the icon lies over every panel: none counts as seen meanwhile");

    // the touchscreen cancels the finger: the drag ends, and its icon with it
    comp.must("touch-cancel");
    until(&mut [&mut s], "the dragging program told its drag is cancelled", |l| l.cancelled);
    assert_eq!(icon_at(&comp, RGB_RED), None, "the icon gone with the drag");
    assert_eq!(comp.must("pointer-look"), pointer, "the pointer still as it was");
    assert_ne!(comp.must("shown HEADLESS-1"), ["0"], "the panels in sight again");
}

/// The session locks in the middle of a drag, made with the mouse or with a finger: the drag ends there. The dragging program is
/// told it is cancelled, the window it was over that it left, and its icon and closed hand are gone, for good: letting go,
/// behind the lock or after the unlock, drops nothing.
#[test]
fn a_drag_ends_as_the_session_locks() {
    let _l = limit(120, "a drag as the session locks");
    for (finger, let_go_while_locked) in [(false, true), (false, false), (true, true), (true, false)] {
        log(|l| *l = Log::default());
        let comp = Compositor::start(&["--size", "1000x600"]);
        // the seat has a touchscreen once one was used
        comp.must("touch-down 0 900 500");
        comp.must("touch-up 0");
        let mut s = comp.connect();
        let (_sk, _sp) = s.input();
        let _touch = s.seat.get_touch(&s.qh, Finger);
        let sw = s.window("test.source", "Source");
        s.draw(&sw, (300, 200), 0xff0000ff);
        let mut t = comp.connect();
        let (_tk, _tp) = t.input();
        let tw = t.window("test.target", "Target");
        t.draw(&tw, (300, 200), 0xff00ff00);
        comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
        comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.target")));
        let _tdev = data_device(&mut t);
        let moved = |x: i32, y: i32| match finger {
            true => comp.must(&format!("touch-move 1 {x} {y}")),
            false => comp.must(&format!("pointer {x} {y}")),
        };
        let let_go = || comp.must(if finger { "touch-up 1" } else { "release" });
        comp.must("pointer 150 200");
        s.until("the pointer on the source", |st| st.pointer_on == Some(sw.surface.id()));
        let pressed = if finger {
            comp.must("touch-down 1 150 200");
            until(&mut [&mut s], "the finger down", |l| l.touched.is_some());
            log(|l| l.touched.unwrap())
        } else {
            comp.must("press");
            s.until("the press", |st| st.button_serial != 0);
            s.state.button_serial
        };
        let m: WlDataDeviceManager = s.globals.bind(&s.qh, 3..=3, ()).expect("wl_data_device_manager 3");
        let device: WlDataDevice = m.get_data_device(&s.seat, &s.qh, ());
        device.start_drag(Some(&text(&s, &m)), &sw.surface, Some(&icon(&s, RED)), pressed);
        s.roundtrip();
        moved(750, 200);
        until(&mut [&mut s, &mut t], "the receiver offered the drag", |l| l.entered.is_some());
        assert_eq!(icon_at(&comp, RGB_RED), Some((750, 200)), "its icon where it is");

        let mut l = Locker::ask(&comp);
        l.until_told();
        until(&mut [&mut s, &mut t], "the drag cancelled, and out of the window it was over", |l| l.cancelled && l.left);
        let pointer = comp.must("pointer-look");
        assert!(pointer[0].ends_with("\tdefault"), "no closed hand: {pointer:?}");
        log(|l| l.entered = None);
        moved(700, 180);
        if let_go_while_locked {
            let_go();
        }
        l.unlock(&comp);
        moved(720, 190);
        if !let_go_while_locked {
            let_go();
        }
        assert_eq!(icon_at(&comp, RGB_RED), None, "no icon after the unlock");
        s.roundtrip();
        t.roundtrip();
        assert!(log(|l| l.entered.is_none() && !l.dropped && l.sent == 0), "nothing offered or dropped");
    }
}

/// A drag made with a finger draws its icon under the finger and keeps it there while the mouse moves (a palm on a 2-in-1's
/// touchpad halfway through): the mouse is not the drag's, and the pointer keeps its own look. The drag goes on: its icon
/// follows the finger, the window the finger goes over is offered it, and the drop, when the finger lifts, ends the icon.
#[test]
fn a_finger_drag_draws_its_icon_under_the_finger_while_the_mouse_moves() {
    let _l = limit(60, "a finger's drag while the mouse moves");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.target")));
    s.roundtrip();
    t.roundtrip();
    let (si, ti) = (comp.window("test.source").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    let (x, y) = (si.at.0 + 100, si.at.1 + 100);
    comp.must(&format!("touch-down 0 {x} {y}"));
    comp.must("touch-up 0");
    s.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = s.seat.get_touch(&s.qh, Finger);
    s.roundtrip();

    // a finger down on the window, and the program drags its text with it: its icon under the finger, which the mouse moving
    // leaves there
    comp.must(&format!("touch-down 1 {x} {y}"));
    until(&mut [&mut s], "the finger down", |l| l.touched.is_some());
    let m: WlDataDeviceManager = s.globals.bind(&s.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&s.seat, &s.qh, ());
    device.start_drag(Some(&text(&s, &m)), &sw.surface, Some(&icon(&s, RED)), log(|l| l.touched.unwrap()));
    s.roundtrip();
    assert_eq!(icon_at(&comp, RGB_RED), Some((x, y)), "the drag's icon under the finger");
    comp.must("pointer 500 500");
    assert_eq!(icon_at(&comp, RGB_RED), Some((x, y)), "the icon still under the finger while the mouse moves");
    let pointer = comp.must("pointer-look");
    assert!(!pointer[0].ends_with("\tgrabbing"), "the pointer keeps its own look, not the drag's closed hand: {pointer:?}");

    // the finger over the window on the right: the icon follows it, and the window is offered the text, and accepts it
    let (tx, ty) = (ti.at.0 + 150, ti.at.1 + 100);
    comp.must(&format!("touch-move 1 {tx} {ty}"));
    until(&mut [&mut s, &mut t], "the receiver offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == MIME));
    assert_eq!(icon_at(&comp, RGB_RED), Some((tx, ty)), "the icon follows the finger");
    let (serial, offer) = log(|l| l.entered.clone()).unwrap();
    offer.accept(serial, Some(MIME.into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    t.roundtrip();
    s.roundtrip();
    // the finger lifts: the drop, and the icon goes with the drag
    comp.must("touch-up 1");
    until(&mut [&mut s, &mut t], "the drop", |l| l.dropped);
    assert_eq!(icon_at(&comp, RGB_RED), None, "the icon gone with the drop");
    assert_eq!(comp.must("pointer-look"), pointer, "the pointer as it was");
}

/// A drag made with the mouse and one made with a finger at the same time (two programs, each dragging out of its own window):
/// each has its own look, the mouse's icon under the pointer with the closed hand, the finger's icon under the finger, and each
/// ends on its own. The finger's lift leaves the mouse's drag with its icon and closed hand; the button let go leaves a finger's
/// drag with its icon under the finger.
#[test]
fn a_mouse_drag_and_a_finger_drag_at_once_each_keep_their_own_look() {
    let _l = limit(60, "a mouse's drag and a finger's at once");
    let comp = Compositor::start(&["--size", "1000x600"]);
    // the program dragged with the mouse, on the left; the one dragged with a finger, on the right
    let mut b = comp.connect();
    let (_bk, _bp) = b.input();
    let bw = b.window("test.mouse", "Mouse");
    b.draw(&bw, (300, 200), 0xff0000ff);
    let mut f = comp.connect();
    let (_fk, _fp) = f.input();
    let fw = f.window("test.finger", "Finger");
    f.draw(&fw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.mouse")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.finger")));
    b.roundtrip();
    f.roundtrip();
    let (bi, fi) = (comp.window("test.mouse").unwrap(), comp.window("test.finger").unwrap());
    let (x, y) = (fi.at.0 + 100, fi.at.1 + 100);
    comp.must(&format!("touch-down 0 {x} {y}"));
    comp.must("touch-up 0");
    f.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = f.seat.get_touch(&f.qh, Finger);
    let bm: WlDataDeviceManager = b.globals.bind(&b.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let bdev: WlDataDevice = bm.get_data_device(&b.seat, &b.qh, ());
    let fm: WlDataDeviceManager = f.globals.bind(&f.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let fdev: WlDataDevice = fm.get_data_device(&f.seat, &f.qh, ());
    b.roundtrip();
    f.roundtrip();
    // a finger down on the right window, and its program drags its text with it, with a magenta icon
    let finger_drag = |f: &mut Client| {
        log(|l| l.touched = None);
        comp.must(&format!("touch-down 1 {x} {y}"));
        until(&mut [f], "the finger down", |l| l.touched.is_some());
        fdev.start_drag(Some(&text(f, &fm)), &fw.surface, Some(&icon(f, MAGENTA)), log(|l| l.touched.unwrap()));
        f.roundtrip();
    };

    // the button held on the left window, and its program drags its text with a red icon; then the finger's drag
    let (px, py) = (bi.at.0 + 100, bi.at.1 + 100);
    comp.must(&format!("pointer {px} {py}"));
    b.until("the pointer on the window", |st| st.pointer_on == Some(bw.surface.id()));
    comp.must("press");
    b.until("the press", |st| st.button_serial != 0);
    bdev.start_drag(Some(&text(&b, &bm)), &bw.surface, Some(&icon(&b, RED)), b.state.button_serial);
    b.roundtrip();
    finger_drag(&mut f);
    assert_eq!(icon_at(&comp, RGB_RED), Some((px, py)), "the mouse's icon under the pointer");
    assert_eq!(icon_at(&comp, RGB_MAGENTA), Some((x, y)), "the finger's icon under the finger");
    let pointer = comp.must("pointer-look");
    assert!(pointer[0].ends_with("\tgrabbing"), "the mouse's drag's closed hand: {pointer:?}");

    // the finger lifts where nothing takes its drag: that drag ends, its icon with it; the mouse's goes on as it was
    comp.must("touch-up 1");
    until(&mut [&mut f], "the finger's drag told it is cancelled", |l| l.cancelled);
    assert_eq!(icon_at(&comp, RGB_MAGENTA), None, "the finger's icon gone with its drag");
    assert_eq!(comp.must("pointer-look"), pointer, "the mouse's closed hand stays");
    comp.must(&format!("pointer {} {}", px + 30, py + 20));
    assert_eq!(icon_at(&comp, RGB_RED), Some((px + 30, py + 20)), "the mouse's icon goes on under the pointer");

    // a finger's drag again, then the button is let go: the mouse's drag ends with its icon and closed hand, the finger's goes on
    log(|l| l.cancelled = false);
    finger_drag(&mut f);
    comp.must("release");
    until(&mut [&mut b], "the mouse's drag told it is cancelled", |l| l.cancelled);
    assert_eq!(icon_at(&comp, RGB_RED), None, "the mouse's icon gone with its drag");
    let after = comp.must("pointer-look");
    assert!(!after[0].ends_with("\tgrabbing"), "the closed hand gone with the mouse's drag: {after:?}");
    assert_eq!(icon_at(&comp, RGB_MAGENTA), Some((x, y)), "the finger's icon still under the finger");
    log(|l| l.cancelled = false);
    comp.must("touch-up 1");
    until(&mut [&mut f], "the finger's drag told it is cancelled", |l| l.cancelled);
    assert_eq!(icon_at(&comp, RGB_MAGENTA), None, "the finger's icon gone with its drag");
}

// ------------------------------------------------------------------ X11 programs (XDND)

/// The button held on the X11 program's window `win` (placed at `at`), and the program starts a drag with it
/// (`x11_takes_the_drag`). The stand-in.
fn x11_drag_from(comp: &Compositor, x: &X11, win: XWindow, at: (i32, i32), over: (i32, i32)) -> XWindow {
    x11_drawn(comp, at);
    comp.must(&format!("pointer {} {}", at.0 + 100, at.1 + 100));
    x.until(&mut [], "the pointer on the X11 window", |e| matches!(e, Event::EnterNotify(_) | Event::MotionNotify(_)).then_some(()));
    comp.must("press");
    let pressed = x.until(&mut [], "the press", |e| match e {
        Event::ButtonPress(b) => Some(b.time),
        _ => None,
    });
    x11_takes_the_drag(x, win, pressed, over)
}

/// A finger (slot 1) put down on the X11 program's window `win` (placed at `at`), and the program starts a drag with it
/// (`x11_takes_the_drag`). XWayland passes a finger to a program that does not take touch (XInput 2) as the pointer and its
/// left button, so the program drags as with a mouse. XWayland takes touch once the seat says it has it (from the first finger
/// on): a finger put down before that is lost to it, so a test gives the seat touch before XWayland starts. The stand-in.
fn x11_finger_drag_from(comp: &Compositor, x: &X11, win: XWindow, at: (i32, i32), over: (i32, i32)) -> XWindow {
    x11_drawn(comp, at);
    comp.must(&format!("touch-down 1 {} {}", at.0 + 100, at.1 + 100));
    let pressed = x.until(&mut [], "the finger heard as a press", |e| match e {
        Event::ButtonPress(b) => Some(b.time),
        _ => None,
    });
    x11_takes_the_drag(x, win, pressed, over)
}

/// A Wayland program drags a file onto an X11 program, an XDND target: the X11 program is told the drag came and where the
/// pointer is, takes it, and on the drop reads the file's URI through XdndSelection; the Wayland program is asked for it and
/// told the drop finished.
#[test]
fn a_file_dragged_from_a_wayland_program_onto_an_x11_program_arrives_there() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "drag and drop onto an X11 program");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes the drop, on the right: its window says it takes XDND (XdndAware)
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the X11 window managed", |c| c.window("X11target").is_some());
    place_x11(&comp, "X11target", (600, 100));
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    assert!(si.at.0 + 300 <= xi.at.0, "side by side: {si:?} {xi:?}");
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);

    // over the X11 window: it is told a drag came, offering a URI (XdndEnter), and where the pointer is (XdndPosition)
    x11_drawn(&comp, xi.at);
    let (px, py) = (xi.at.0 + 150, xi.at.1 + 100);
    comp.must(&format!("pointer {px} {py}"));
    let enter = x.message(&mut [&mut s], x.enter, "XdndEnter");
    let source = enter[0];
    assert!(enter[1] >> 24 >= 2, "an XDND version the X11 program takes: {enter:?}");
    assert!(enter[2..].contains(&x.uri), "a URI offered: {enter:?}");
    let position = x.message(&mut [&mut s], x.position, "XdndPosition");
    assert_eq!(position[0], source, "from the source that entered");
    assert_eq!(position[2], xy(px, py), "the pointer where it is on the X screen: {:?}", (position[2] >> 16, position[2] & 0xffff));
    // it takes it, as a copy (XdndStatus): the dragging program is told the action
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));

    // let go over it: the X11 program is told (XdndDrop) and asks for the URI, which the dragging program is asked for
    comp.must("release");
    let dropped = x.message(&mut [&mut s], x.drop, "XdndDrop");
    assert_eq!(dropped[0], source, "from the source that entered");
    let into = x.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.selection, x.uri, into, dropped[2]).unwrap();
    x.conn.flush().unwrap();
    let property = x.until(&mut [&mut s], "the URI given to the X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == win => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given, not refused");
    let got = x.conn.get_property(true, win, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap().value;
    assert_eq!(got, URI, "what was dropped arrived");
    // it is done, the drop taken as a copy (XdndFinished): the dragging program is told the drop finished
    x.send(source, x.finished, [win, 1, x.copy, 0, 0]);
    until(&mut [&mut s], "the dragging program told the drop finished", |l| l.finished);
    assert!(!log(|l| l.cancelled), "not cancelled");
}

/// A Wayland program's file dropped on an X11 program that says XDND `version` (XdndAware), takes the drag as a copy, reads the
/// URI on the drop and then finishes with `finished` (XdndFinished's words after the window): what the dragging program is told,
/// (finished, cancelled).
fn drop_on_x11_finished_with(version: u32, finished: [u32; 4]) -> (bool, bool) {
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[version]).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the X11 window managed", |c| c.window("X11target").is_some());
    place_x11(&comp, "X11target", (600, 100));
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    let enter = x.message(&mut [&mut s], x.enter, "XdndEnter");
    assert_eq!(enter[1] >> 24, version.min(XDND), "the version the X11 program said: {enter:?}");
    let source = enter[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));
    comp.must("release");
    let dropped = x.message(&mut [&mut s], x.drop, "XdndDrop");
    let into = x.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.selection, x.uri, into, dropped[2]).unwrap();
    x.conn.flush().unwrap();
    let property = x.until(&mut [&mut s], "the URI given to the X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == win => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given on the drop");
    x.send(source, x.finished, [win, finished[0], finished[1], finished[2], finished[3]]);
    until(&mut [&mut s], "the dragging program told how the drop ended", |l| l.finished || l.cancelled);
    // a moment for a second, contrary word
    let end = Instant::now() + Duration::from_millis(300);
    while Instant::now() < end {
        s.roundtrip();
        std::thread::sleep(Duration::from_millis(20));
    }
    log(|l| (l.finished, l.cancelled))
}

/// An X11 program that read a Wayland program's drop and then says it did not take it (XDND 5's XdndFinished with its accept
/// bit clear: it failed to use what it read) has the drop cancelled for the dragging program, not finished: told finished, a
/// program moving its data would delete it (dragged text, a file in a file manager), though it arrived nowhere. An X11 program
/// on XDND 4 or older, whose XdndFinished has no such bit, still finishes it (YGG-148).
#[test]
fn a_drop_an_x11_program_says_it_did_not_take_is_cancelled_for_the_dragging_program() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "a drop an X11 program did not take");
    assert_eq!(drop_on_x11_finished_with(XDND, [0, 0, 0, 0]), (false, true), "XDND 5, not taken: cancelled, not finished");
    log(|l| *l = Log::default());
    assert_eq!(drop_on_x11_finished_with(4, [0, 0, 0, 0]), (true, false), "XDND 4 (no accept bit): finished");
}

/// Two drags at once over X11 windows: a finger drags one Wayland program's file over one X11 window while the mouse drops
/// another Wayland program's file on a second X11 window, which never finishes. The finger's drag then leaves its X11 window:
/// the mouse's drop still ends 10 s after it, its program told cancelled. Before, the leaving drag cleared the window manager's
/// only offer, whichever drag's it was, so the waiting drop was forgotten and its program never heard back (YGG-141).
#[test]
fn a_drop_waiting_on_an_x11_program_still_ends_when_another_drag_leaves_an_x11_window() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "a waiting drop and a second drag at once");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // two X11 programs taking drops: the mouse's target (it hangs on the drop) at the top, the finger's below it
    let x1 = X11::connect(&display);
    let w1 = x1.window(b"x11mouse\0X11mouse\0", EventMask::NO_EVENT);
    x1.conn.change_property32(PropMode::REPLACE, w1, x1.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x1.conn.flush().unwrap();
    place_x11(&comp, "X11mouse", (600, 40));
    let x2 = X11::connect(&display);
    let w2 = x2.window(b"x11finger\0X11finger\0", EventMask::NO_EVENT);
    x2.conn.change_property32(PropMode::REPLACE, w2, x2.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x2.conn.flush().unwrap();
    place_x11(&comp, "X11finger", (600, 340));
    // two Wayland programs dragging, on the left: the mouse's at the top, the finger's below
    let mut a = comp.connect();
    let (_ak, _ap) = a.input();
    let aw = a.window("test.mouse", "Mouse");
    a.draw(&aw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 40 300 200", id_of(&comp, "test.mouse")));
    a.roundtrip();
    let mut b = comp.connect();
    let (_bk, _bp) = b.input();
    let bw = b.window("test.finger", "Finger");
    b.draw(&bw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 50 340 300 200", id_of(&comp, "test.finger")));
    b.roundtrip();
    let (ai, bi) = (comp.window("test.mouse").unwrap(), comp.window("test.finger").unwrap());
    let (xi1, xi2) = (comp.window("X11mouse").unwrap(), comp.window("X11finger").unwrap());
    x11_drawn(&comp, xi1.at);
    x11_drawn(&comp, xi2.at);

    // the finger's drag over the lower X11 window
    let (fx, fy) = (bi.at.0 + 100, bi.at.1 + 100);
    comp.must(&format!("touch-down 0 {fx} {fy}"));
    comp.must("touch-up 0");
    b.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = b.seat.get_touch(&b.qh, Finger);
    b.roundtrip();
    comp.must(&format!("touch-down 1 {fx} {fy}"));
    until(&mut [&mut b], "the finger down", |l| l.touched.is_some());
    let m: WlDataDeviceManager = b.globals.bind(&b.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&b.seat, &b.qh, ());
    let file: WlDataSource = m.create_data_source(&b.qh, Dragged);
    file.offer(URI_MIME.into());
    file.set_actions(DndAction::Copy);
    device.start_drag(Some(&file), &bw.surface, None, log(|l| l.touched.unwrap()));
    b.roundtrip();
    comp.must(&format!("touch-move 1 {} {}", xi2.at.0 + 150, xi2.at.1 + 100));
    x2.message(&mut [&mut b], x2.enter, "XdndEnter for the finger's drag");

    // the mouse's drag over the upper X11 window, taken and dropped there: it reads the URI and hangs (no XdndFinished)
    drag_from(&comp, &mut a, &aw, ai.at, URI_MIME);
    comp.must(&format!("pointer {} {}", xi1.at.0 + 150, xi1.at.1 + 100));
    let enter = x1.message(&mut [&mut a, &mut b], x1.enter, "XdndEnter for the mouse's drag");
    x1.message(&mut [&mut a, &mut b], x1.position, "XdndPosition for the mouse's drag");
    x1.send(enter[0], x1.status, [w1, 1, 0, 0, x1.copy]);
    until(&mut [&mut a, &mut b], "the mouse's program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));
    comp.must("release");
    let dropped = x1.message(&mut [&mut a, &mut b], x1.drop, "XdndDrop");
    let let_go = Instant::now();
    let into = x1.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    x1.conn.convert_selection(w1, x1.selection, x1.uri, into, dropped[2]).unwrap();
    x1.conn.flush().unwrap();
    let property = x1.until(&mut [&mut a, &mut b], "the URI given to the X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == w1 => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given on the drop");

    // the finger's drag leaves its X11 window, for the empty middle: its X11 program is told it left
    comp.must("touch-move 1 480 300");
    x2.message(&mut [&mut a, &mut b], x2.leave, "XdndLeave for the finger's drag");
    a.roundtrip();
    assert!(!log(|l| l.cancelled || l.finished), "the mouse's drop still waits for its X11 program");

    // 10 s after the mouse's drop, its program is told the drop is cancelled
    until_in(20, &mut [&mut a, &mut b], "the mouse's program told its drop is cancelled", |l| l.cancelled);
    assert!(let_go.elapsed() >= Duration::from_secs(9), "after the X11 program had its time: {:?}", let_go.elapsed());
    assert!(!log(|l| l.finished), "not finished");
    comp.must("touch-up 1");
}

/// The same with a finger, as on a 2-in-1's screen: a Wayland program drags a file with a finger onto an X11 program, which is
/// told the drag came and where the finger is, takes it, and once the finger lifts over it is told of the drop and reads the
/// file's URI; the Wayland program is told the drop finished.
#[test]
fn a_file_dragged_with_a_finger_from_a_wayland_program_onto_an_x11_program_arrives_there() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a finger's drag onto an X11 program");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes the drop, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 100));
    // the Wayland program dragging, on the left; the first touch gives the seat its touch, and the program then takes it
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    let (fx, fy) = (si.at.0 + 100, si.at.1 + 100);
    comp.must(&format!("touch-down 0 {fx} {fy}"));
    comp.must("touch-up 0");
    s.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = s.seat.get_touch(&s.qh, Finger);
    s.roundtrip();

    // a finger down on its window, and the program drags its file with it
    comp.must(&format!("touch-down 1 {fx} {fy}"));
    until(&mut [&mut s], "the finger down", |l| l.touched.is_some());
    let m: WlDataDeviceManager = s.globals.bind(&s.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&s.seat, &s.qh, ());
    let file: WlDataSource = m.create_data_source(&s.qh, Dragged);
    file.offer(URI_MIME.into());
    file.set_actions(DndAction::Copy);
    device.start_drag(Some(&file), &sw.surface, None, log(|l| l.touched.unwrap()));
    s.roundtrip();

    // the finger over the X11 window: it is told a drag came, offering a URI (XdndEnter), and where the finger is (XdndPosition)
    x11_drawn(&comp, xi.at);
    let (px, py) = (xi.at.0 + 150, xi.at.1 + 100);
    comp.must(&format!("touch-move 1 {px} {py}"));
    let enter = x.message(&mut [&mut s], x.enter, "XdndEnter");
    let source = enter[0];
    assert!(enter[2..].contains(&x.uri), "a URI offered: {enter:?}");
    let position = x.message(&mut [&mut s], x.position, "XdndPosition");
    assert_eq!(position[2], xy(px, py), "the finger where it is on the X screen: {:?}", (position[2] >> 16, position[2] & 0xffff));
    // it takes it, as a copy (XdndStatus): the dragging program is told the action
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));

    // the finger lifts over it: the X11 program is told (XdndDrop) and asks for the URI, which the dragging program is asked for
    comp.must("touch-up 1");
    let dropped = x.message(&mut [&mut s], x.drop, "XdndDrop");
    assert_eq!(dropped[0], source, "from the source that entered");
    let into = x.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.selection, x.uri, into, dropped[2]).unwrap();
    x.conn.flush().unwrap();
    let property = x.until(&mut [&mut s], "the URI given to the X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == win => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given, not refused");
    let got = x.conn.get_property(true, win, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap().value;
    assert_eq!(got, URI, "what was dropped arrived");
    x.send(source, x.finished, [win, 1, x.copy, 0, 0]);
    until(&mut [&mut s], "the dragging program told the drop finished", |l| l.finished);
    assert!(!log(|l| l.cancelled), "not cancelled");
}

/// An X11 program, an XDND source, drags a file onto a Wayland program: it sends its XDND messages to the window under the
/// pointer, the window manager's stand-in, and its drag icon under the pointer is passed over; the Wayland program is offered
/// the URI, takes it, and reads it through the pipe; the X11 program is told the drop finished.
#[test]
fn a_file_dragged_from_an_x11_program_onto_a_wayland_program_arrives_there() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "drag and drop from an X11 program");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program dragging, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    comp.wait(10, "the X11 window managed", |c| c.window("X11source").is_some());
    place_x11(&comp, "X11source", (600, 100));
    // the Wayland program that takes the drop, in the top left corner
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 0 0 300 200", id_of(&comp, "test.target")));
    t.roundtrip();
    let (xi, ti) = (comp.window("X11source").unwrap(), comp.window("test.target").unwrap());
    assert!(ti.at.0 + 300 <= xi.at.0, "side by side: {ti:?} {xi:?}");
    let _tdev = data_device(&mut t);
    let (px, py) = (ti.at.0 + 32, ti.at.1 + 32);
    let stand_in = x11_drag_from(&comp, &x, win, xi.at, (px, py));

    // the pointer over the Wayland window: the X11 program follows it and finds the window under it, the stand-in
    comp.must(&format!("pointer {px} {py}"));
    let moved = x.motion(&mut [&mut t], (px, py));
    assert_eq!(x.target_under_pointer(), Some(stand_in), "the window under the pointer");
    let version = x.aware_of(stand_in).unwrap().min(XDND);
    // its drag icon, as GTK and Qt show one: a window of its own over the others, around the pointer; passed over, so the drag
    // goes to the Wayland window beneath
    let icon = x.conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff0000).override_redirect(1);
    let (ix, iy) = ((px - 32) as i16, (py - 32) as i16);
    x.conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, icon, x.root, ix, iy, 64, 64, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    x.conn.map_window(icon).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the drag icon drawn under the pointer", |c| {
        c.screenshot("HEADLESS-1").count((px - 2, py - 2, 24, 4), (255, 0, 0)) == 96
    });
    // it tells the stand-in the drag came, offering a URI (XdndEnter), and where (XdndPosition): not taken, nobody was offered it
    x.send(stand_in, x.enter, [win, version << 24, x.uri, 0, 0]);
    x.send(stand_in, x.position, [win, 0, xy(px, py), moved, x.copy]);
    let status = x.message(&mut [&mut t], x.status, "XdndStatus");
    assert_eq!((status[0], status[1] & 1), (stand_in, 0), "not taken before the Wayland program says so: {status:?}");

    // the pointer moves on: the Wayland program is offered the URI, and takes it as a copy
    comp.must(&format!("pointer {} {py}", px + 10));
    until(&mut [&mut t], "the Wayland program offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == URI_MIME));
    let (serial, offer) = log(|l| l.entered.clone()).unwrap();
    offer.accept(serial, Some(URI_MIME.into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    t.roundtrip();
    // the X11 program's next position is answered: taken, as a copy
    comp.must(&format!("pointer {} {py}", px + 20));
    let moved = x.motion(&mut [&mut t], (px + 20, py));
    x.send(stand_in, x.position, [win, 0, xy(px + 20, py), moved, x.copy]);
    let status = x.message(&mut [&mut t], x.status, "XdndStatus once the Wayland program took it");
    assert_eq!((status[1] & 1, status[4]), (1, x.copy), "taken as a copy: {status:?}");

    // let go: the X11 program drops (XdndDrop), and the Wayland program is told
    comp.must("release");
    let released = x.until(&mut [&mut t], "the release", |e| match e {
        Event::ButtonRelease(b) => Some(b.time),
        _ => None,
    });
    x.send(stand_in, x.drop, [win, 0, released, 0, 0]);
    until(&mut [&mut t], "the drop", |l| l.dropped);
    // it reads the URI through the pipe: the X11 program is asked for it through XdndSelection, and gives it
    let (read, write) = std::io::pipe().unwrap();
    offer.receive(URI_MIME.into(), write.as_fd());
    drop(write);
    let asked = x.asked(&mut [&mut t], x.selection);
    assert_eq!(asked.target, x.uri, "asked for the URI's type");
    x.give(&asked, URI);
    assert_eq!(read_all(read), URI, "what was dropped arrived");
    // it is done: the X11 program is told the drop finished, taken as a copy (XdndFinished)
    offer.finish();
    t.roundtrip();
    let finished = x.message(&mut [&mut t], x.finished, "XdndFinished");
    assert_eq!((finished[0], finished[1] & 1, finished[2]), (stand_in, 1, x.copy), "the drop finished: {finished:?}");
}

/// The same with a finger: an X11 program drags a file with a finger onto a Wayland program. It hears the finger as the pointer
/// and its left button (`x11_finger_drag_from`), so it finds the stand-in under the finger and speaks XDND to it as with a
/// mouse; the Wayland program is offered the URI where the finger is and takes it; the finger's lift reaches the X11 program as
/// the release it drops on (XWayland keeps the finger down until it is told); the URI arrives through the pipe and the X11
/// program is told the drop finished.
#[test]
fn a_file_dragged_with_a_finger_from_an_x11_program_onto_a_wayland_program_arrives_there() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a finger's drag from an X11 program");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the seat gets touch from a first finger before XWayland starts (with the first X11 program), which takes it as it starts
    comp.must("touch-down 0 500 500");
    comp.must("touch-up 0");
    // the X11 program dragging, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    place_x11(&comp, "X11source", (600, 100));
    // the Wayland program that takes the drop, in the top left corner
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 0 0 300 200", id_of(&comp, "test.target")));
    t.roundtrip();
    let (xi, ti) = (comp.window("X11source").unwrap(), comp.window("test.target").unwrap());
    assert!(ti.at.0 + 300 <= xi.at.0, "side by side: {ti:?} {xi:?}");
    let _tdev = data_device(&mut t);
    let (px, py) = (ti.at.0 + 32, ti.at.1 + 32);
    let stand_in = x11_finger_drag_from(&comp, &x, win, xi.at, (px, py));

    // the finger over the Wayland window: the X11 program follows it and finds the window under it, the stand-in
    comp.must(&format!("touch-move 1 {px} {py}"));
    let moved = x.finger_motion(&mut [&mut t], (px, py));
    assert_eq!(x.target_under_pointer(), Some(stand_in), "the window under the finger");
    let version = x.aware_of(stand_in).unwrap().min(XDND);
    // it tells the stand-in the drag came, offering a URI (XdndEnter), and where (XdndPosition): not taken, nobody was offered it
    x.send(stand_in, x.enter, [win, version << 24, x.uri, 0, 0]);
    x.send(stand_in, x.position, [win, 0, xy(px, py), moved, x.copy]);
    let status = x.message(&mut [&mut t], x.status, "XdndStatus");
    assert_eq!((status[0], status[1] & 1), (stand_in, 0), "not taken before the Wayland program says so: {status:?}");

    // the finger moves on: the Wayland program is offered the URI, and takes it as a copy
    comp.must(&format!("touch-move 1 {} {py}", px + 10));
    until(&mut [&mut t], "the Wayland program offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == URI_MIME));
    let (serial, offer) = log(|l| l.entered.clone()).unwrap();
    offer.accept(serial, Some(URI_MIME.into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    t.roundtrip();
    // the X11 program's next position is answered: taken, as a copy
    comp.must(&format!("touch-move 1 {} {py}", px + 20));
    let moved = x.finger_motion(&mut [&mut t], (px + 20, py));
    x.send(stand_in, x.position, [win, 0, xy(px + 20, py), moved, x.copy]);
    let status = x.message(&mut [&mut t], x.status, "XdndStatus once the Wayland program took it");
    assert_eq!((status[1] & 1, status[4]), (1, x.copy), "taken as a copy: {status:?}");

    // the finger lifts: the X11 program hears it as the release and drops (XdndDrop), and the Wayland program is told
    comp.must("touch-up 1");
    let released = x.until(&mut [&mut t], "the lift heard as the release", |e| match e {
        Event::ButtonRelease(b) => Some(b.time),
        _ => None,
    });
    x.send(stand_in, x.drop, [win, 0, released, 0, 0]);
    until(&mut [&mut t], "the drop", |l| l.dropped);
    // it reads the URI through the pipe: the X11 program is asked for it through XdndSelection, and gives it
    let (read, write) = std::io::pipe().unwrap();
    offer.receive(URI_MIME.into(), write.as_fd());
    drop(write);
    let asked = x.asked(&mut [&mut t], x.selection);
    assert_eq!(asked.target, x.uri, "asked for the URI's type");
    x.give(&asked, URI);
    assert_eq!(read_all(read), URI, "what was dropped arrived");
    // it is done: the X11 program is told the drop finished, taken as a copy (XdndFinished)
    offer.finish();
    t.roundtrip();
    let finished = x.message(&mut [&mut t], x.finished, "XdndFinished");
    assert_eq!((finished[0], finished[1] & 1, finished[2]), (stand_in, 1, x.copy), "the drop finished: {finished:?}");
}

/// The touchscreen cancels its fingers (`touch-cancel`) while an X11 program drags with a finger over a Wayland program: XWayland
/// is told (wl_touch.cancel, passed on by the drag's grab), so it ends the finger, which the X11 program hears as the release
/// (XWayland keeps the finger down otherwise); the drag ends and the window manager's stand-in goes; a finger put down on the X11
/// window afterwards is heard as a press again. A finger cancelled with no drag going on ends the same way.
#[test]
fn a_touch_cancel_ends_an_x11_programs_finger_and_its_drag() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a touch cancel during an X11 program's finger drag");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the seat gets touch from a first finger before XWayland starts (with the first X11 program), which takes it as it starts
    comp.must("touch-down 0 500 500");
    comp.must("touch-up 0");
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    place_x11(&comp, "X11source", (600, 100));
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 0 0 300 200", id_of(&comp, "test.target")));
    t.roundtrip();
    let (xi, ti) = (comp.window("X11source").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    let released = |x: &X11, t: &mut Client, what: &str| {
        x.until(&mut [t], what, |e| match e {
            Event::ButtonRelease(b) => Some(b.time),
            _ => None,
        })
    };
    let on_win = (xi.at.0 + 100, xi.at.1 + 100);

    // a finger on the X11 window, no drag: cancelled, the program hears the release
    x11_drawn(&comp, xi.at);
    comp.must(&format!("touch-down 1 {} {}", on_win.0, on_win.1));
    x.until(&mut [&mut t], "the finger heard as a press", |e| matches!(e, Event::ButtonPress(_)).then_some(()));
    comp.must("touch-cancel");
    released(&x, &mut t, "the cancelled finger heard as the release");

    // its drag with a finger over the Wayland window, offered there; then the touchscreen cancels the finger
    let (px, py) = (ti.at.0 + 32, ti.at.1 + 32);
    let stand_in = x11_finger_drag_from(&comp, &x, win, xi.at, (px, py));
    comp.must(&format!("touch-move 1 {px} {py}"));
    let moved = x.finger_motion(&mut [&mut t], (px, py));
    x.send(stand_in, x.enter, [win, XDND << 24, x.uri, 0, 0]);
    x.send(stand_in, x.position, [win, 0, xy(px, py), moved, x.copy]);
    x.message(&mut [&mut t], x.status, "XdndStatus");
    comp.must(&format!("touch-move 1 {} {py}", px + 10));
    until(&mut [&mut t], "the Wayland program offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == URI_MIME));
    comp.must("touch-cancel");
    released(&x, &mut t, "the cancelled drag's finger heard as the release");
    // the stand-in goes with the drag: the X11 window is under that point again
    let start = Instant::now();
    loop {
        let child = x.conn.translate_coordinates(x.root, x.root, on_win.0 as i16, on_win.1 as i16).unwrap().reply().unwrap().child;
        if child != x11rb::NONE && x.aware_of(child).is_none() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "the stand-in still over the X11 window after the cancel");
        std::thread::sleep(Duration::from_millis(20));
    }
    // XWayland has no finger left down: the next one on the X11 window is a press again
    comp.must(&format!("touch-down 2 {} {}", on_win.0, on_win.1));
    x.until(&mut [&mut t], "the next finger heard as a press", |e| matches!(e, Event::ButtonPress(_)).then_some(()));
    comp.must("touch-up 2");
    released(&x, &mut t, "its lift");
}

/// Two X11 programs drag a file between them as on any X server: over an X11 window the window manager's stand-in steps
/// aside, so the programs speak XDND to each other, and the URI arrives.
#[test]
fn a_file_dragged_between_two_x11_programs_arrives_there() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "drag and drop between X11 programs");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program dragging, on the left, and the one taking the drop, on the right (it takes XDND)
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    let y = X11::connect(&display);
    let target = y.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    y.conn.change_property32(PropMode::REPLACE, target, y.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    y.conn.flush().unwrap();
    comp.wait(10, "the X11 windows managed", |c| c.window("X11source").is_some() && c.window("X11target").is_some());
    place_x11(&comp, "X11source", (50, 100));
    place_x11(&comp, "X11target", (600, 100));
    let (xi, yi) = (comp.window("X11source").unwrap(), comp.window("X11target").unwrap());
    assert!(xi.at.0 + 300 <= yi.at.0, "side by side: {xi:?} {yi:?}");
    x11_drawn(&comp, yi.at);
    let (px, py) = (yi.at.0 + 150, yi.at.1 + 100);
    let stand_in = x11_drag_from(&comp, &x, win, xi.at, (px, py));

    // over the X11 window the source finds the stand-in under the pointer at first, and tells it the drag came
    comp.must(&format!("pointer {px} {py}"));
    let moved = x.motion(&mut [], (px, py));
    assert_eq!(x.target_under_pointer(), Some(stand_in), "the window under the pointer");
    x.send(stand_in, x.enter, [win, XDND << 24, x.uri, 0, 0]);
    x.send(stand_in, x.position, [win, 0, xy(px, py), moved, x.copy]);
    x.message(&mut [], x.status, "XdndStatus from the stand-in");
    // the pointer moves on: the stand-in steps aside over an X11 window, and the source finds the target's own window
    comp.must(&format!("pointer {} {py}", px + 10));
    let moved = x.motion(&mut [], (px + 10, py));
    let start = Instant::now();
    while x.target_under_pointer() != Some(target) {
        assert!(start.elapsed() < Duration::from_secs(5), "under the pointer: {:?}, not the target", x.target_under_pointer());
        std::thread::sleep(Duration::from_millis(20));
    }
    // so the programs speak XDND to each other: the source leaves the stand-in and enters the target, which takes it
    x.send(stand_in, x.leave, [win, 0, 0, 0, 0]);
    x.send(target, x.enter, [win, XDND << 24, x.uri, 0, 0]);
    x.send(target, x.position, [win, 0, xy(px + 10, py), moved, x.copy]);
    let enter = y.message(&mut [], y.enter, "XdndEnter at the target");
    assert_eq!(enter[0], win, "from the source itself");
    y.message(&mut [], y.position, "XdndPosition at the target");
    y.send(win, y.status, [target, 1, 0, 0, y.copy]);
    let status = x.message(&mut [], x.status, "the target's XdndStatus");
    assert_eq!((status[0], status[1] & 1), (target, 1), "taken by the target: {status:?}");

    // let go: the target is told (XdndDrop) and asks the source itself for the URI
    comp.must("release");
    let released = x.until(&mut [], "the release", |e| match e {
        Event::ButtonRelease(b) => Some(b.time),
        _ => None,
    });
    x.send(target, x.drop, [win, 0, released, 0, 0]);
    let dropped = y.message(&mut [], y.drop, "XdndDrop at the target");
    let into = y.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    y.conn.convert_selection(target, y.selection, y.uri, into, dropped[2]).unwrap();
    y.conn.flush().unwrap();
    let asked = x.asked(&mut [], x.selection);
    assert_eq!(asked.requestor, target, "asked by the target itself");
    x.give(&asked, URI);
    let property = y.until(&mut [], "the URI given to the target", |e| match e {
        Event::SelectionNotify(n) if n.requestor == target => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given, not refused");
    let got = y.conn.get_property(true, target, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap().value;
    assert_eq!(got, URI, "what was dropped arrived");
    y.send(win, y.finished, [target, 1, y.copy, 0, 0]);
    let finished = x.message(&mut [], x.finished, "XdndFinished");
    assert_eq!((finished[0], finished[1] & 1), (target, 1), "the drop finished: {finished:?}");
}

/// XWayland goes away (it crashed, or was killed) while a Wayland program drags over an X11 window: the window goes with it,
/// and the drag goes on to the Wayland window the pointer moves to, where the drop arrives.
#[test]
fn a_drag_over_an_x11_window_goes_on_when_xwayland_goes_away() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drag over an X11 window when XWayland goes away");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes XDND, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the X11 window managed", |c| c.window("X11target").is_some());
    place_x11(&comp, "X11target", (600, 100));
    // the Wayland program dragging, on the left, and the one receiving, below it
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    comp.must(&format!("place {} 50 350 300 200", id_of(&comp, "test.target")));
    s.roundtrip();
    t.roundtrip();
    let (si, ti, xi) = (comp.window("test.source").unwrap(), comp.window("test.target").unwrap(), comp.window("X11target").unwrap());
    let _tdev = data_device(&mut t);
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    // over the X11 window: it is told the drag came
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    x.message(&mut [&mut s], x.enter, "XdndEnter");

    // XWayland goes away, and the X11 window with it
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    unsafe { libc::kill(xwayland as i32, libc::SIGKILL) };
    comp.wait(10, "the X11 window gone", |c| c.window("X11target").is_none());
    // the drag goes on over the Wayland window: it is offered the URI, takes it, and reads it on the drop
    comp.must(&format!("pointer {} {}", ti.at.0 + 150, ti.at.1 + 100));
    until(&mut [&mut s, &mut t], "the receiver offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == URI_MIME));
    let (serial, offer) = log(|l| l.entered.clone()).unwrap();
    offer.accept(serial, Some(URI_MIME.into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    t.roundtrip();
    s.roundtrip();
    comp.must("release");
    until(&mut [&mut s, &mut t], "the drop", |l| l.dropped);
    let (read, write) = std::io::pipe().unwrap();
    offer.receive(URI_MIME.into(), write.as_fd());
    drop(write);
    until(&mut [&mut s, &mut t], "the dragging program asked for the URI", |l| l.sent > 0);
    assert_eq!(read_all(read), URI, "what was dropped arrived");
    offer.finish();
    until(&mut [&mut s, &mut t], "the dragging program told the drop finished", |l| l.finished);
}

/// XWayland goes away while an X11 program drags over another X11 window: the drag ends with it, and the pointer goes on to a
/// Wayland window as ever.
#[test]
fn an_x11_drag_ends_when_xwayland_goes_away() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 drag when XWayland goes away");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program dragging, on the left, the one it drags to, on the right, and a Wayland window below that
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    let y = X11::connect(&display);
    let target = y.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    y.conn.change_property32(PropMode::REPLACE, target, y.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    y.conn.flush().unwrap();
    comp.wait(10, "the X11 windows managed", |c| c.window("X11source").is_some() && c.window("X11target").is_some());
    place_x11(&comp, "X11source", (50, 100));
    place_x11(&comp, "X11target", (600, 100));
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 600 350 300 200", id_of(&comp, "test.target")));
    t.roundtrip();
    let (xi, yi, ti) = (comp.window("X11source").unwrap(), comp.window("X11target").unwrap(), comp.window("test.target").unwrap());
    x11_drawn(&comp, yi.at);
    let (px, py) = (yi.at.0 + 150, yi.at.1 + 100);
    let stand_in = x11_drag_from(&comp, &x, win, xi.at, (px, py));
    // over the other X11 window the stand-in steps aside: the drag's target is that window itself
    comp.must(&format!("pointer {px} {py}"));
    let moved = x.motion(&mut [], (px, py));
    x.send(stand_in, x.enter, [win, XDND << 24, x.uri, 0, 0]);
    x.send(stand_in, x.position, [win, 0, xy(px, py), moved, x.copy]);
    x.message(&mut [], x.status, "XdndStatus from the stand-in");
    comp.must(&format!("pointer {} {py}", px + 10));
    x.motion(&mut [], (px + 10, py));
    let start = Instant::now();
    while x.target_under_pointer() != Some(target) {
        assert!(start.elapsed() < Duration::from_secs(5), "under the pointer: {:?}, not the target", x.target_under_pointer());
        std::thread::sleep(Duration::from_millis(20));
    }

    // XWayland goes away, and the X11 windows with it
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    unsafe { libc::kill(xwayland as i32, libc::SIGKILL) };
    comp.wait(10, "the X11 windows gone", |c| c.window("X11source").is_none() && c.window("X11target").is_none());
    // the pointer moves on to the Wayland window and the button is let go: the drag is over, and the window has the pointer
    comp.must(&format!("pointer {} {}", ti.at.0 + 150, ti.at.1 + 100));
    comp.must("release");
    comp.must(&format!("pointer {} {}", ti.at.0 + 160, ti.at.1 + 100));
    t.until("the pointer on the Wayland window", |st| st.pointer_on == Some(tw.surface.id()));
}

/// XWayland goes away while a Wayland program's drag is over an X11 window that said it takes it, and the button is let go
/// there without the pointer moving: nothing is there any more to take the drop, so the dragging program is told the drag is
/// cancelled (it does not wait for a finish that cannot come).
#[test]
fn a_drag_let_go_where_an_x11_window_was_is_cancelled() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drop where an X11 window was");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes XDND, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the X11 window managed", |c| c.window("X11target").is_some());
    place_x11(&comp, "X11target", (600, 100));
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    // over the X11 window, which takes it
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));

    // XWayland goes away, and the X11 window with it; the button is let go where it was
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    unsafe { libc::kill(xwayland as i32, libc::SIGKILL) };
    comp.wait(10, "the X11 window gone", |c| c.window("X11target").is_none());
    comp.must("release");
    until(&mut [&mut s], "the dragging program told the drag is cancelled", |l| l.cancelled);
    assert!(!log(|l| l.finished), "not finished: nothing took the drop");
}

/// An X11 program (`win`, its window at `from`) drags over the Wayland program `t`'s window (at `over`), which is offered the
/// drag and takes it; then the X11 program gives the drag up while the button is still held (on Escape it leaves the window it
/// spoke to: XdndLeave), and the button is let go over the Wayland window.
fn give_an_x11_drag_up(comp: &Compositor, x: &X11, win: XWindow, from: (i32, i32), t: &mut Client, over: (i32, i32)) {
    let (px, py) = (over.0 + 150, over.1 + 100);
    let stand_in = x11_drag_from(comp, x, win, from, (px, py));
    comp.must(&format!("pointer {px} {py}"));
    let moved = x.motion(&mut [&mut *t], (px, py));
    x.send(stand_in, x.enter, [win, XDND << 24, x.uri, 0, 0]);
    x.send(stand_in, x.position, [win, 0, xy(px, py), moved, x.copy]);
    x.message(&mut [&mut *t], x.status, "XdndStatus");
    comp.must(&format!("pointer {} {py}", px + 10));
    until(&mut [&mut *t], "the Wayland program offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == URI_MIME));
    let (serial, offer) = log(|l| l.entered.clone()).unwrap();
    offer.accept(serial, Some(URI_MIME.into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    t.roundtrip();
    // Escape: the X11 program leaves the stand-in. The window manager reads its X events in order, so once it manages a window
    // the program shows after that, it has read the leave too; then the button is let go.
    x.send(stand_in, x.leave, [win, 0, 0, 0, 0]);
    x.window(b"after\0After\0", EventMask::NO_EVENT);
    comp.wait(10, "the window shown after the leave managed", |c| c.window("After").is_some());
    place_x11(comp, "After", (600, 350));
    comp.must("release");
}

/// An X11 program gives its drag up while the button is still held, and the button is let go over a Wayland window
/// (`give_an_x11_drag_up`). An X11 menu shown under the pointer afterwards gets the pointer: with no button held no drag goes
/// on, so nothing is passed over as a drag's icon.
#[test]
fn an_x11_menu_gets_the_pointer_after_an_x11_drag_was_given_up() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 menu after a drag given up");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program dragging, on the right; the Wayland program it drags over, in the top left corner
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    comp.wait(10, "the X11 window managed", |c| c.window("X11source").is_some());
    place_x11(&comp, "X11source", (600, 100));
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 0 0 300 200", id_of(&comp, "test.target")));
    t.roundtrip();
    let (xi, ti) = (comp.window("X11source").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    give_an_x11_drag_up(&comp, &x, win, xi.at, &mut t, ti.at);

    // another program's X11 menu over the Wayland window, and the pointer onto it: the menu has it
    let m = X11::connect(&display);
    let menu = m.conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff0000).override_redirect(1).event_mask(pointer_events());
    m.conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, menu, m.root, 0, 0, 120, 120, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    m.conn.map_window(menu).unwrap();
    m.conn.flush().unwrap();
    comp.wait(10, "the menu drawn", |c| c.screenshot("HEADLESS-1").count((10, 10, 20, 20), (255, 0, 0)) == 400);
    comp.must("pointer 40 40");
    m.until(&mut [&mut t], "the menu hears the pointer", |e| matches!(e, Event::EnterNotify(_) | Event::MotionNotify(_)).then_some(()));
}

/// Waits until the window manager's stand-in is no longer over the X11 window placed at `at`.
fn stand_in_gone(x: &X11, at: (i32, i32)) {
    let start = Instant::now();
    loop {
        let on_win = x.conn.translate_coordinates(x.root, x.root, at.0 as i16 + 100, at.1 as i16 + 100);
        let child = on_win.unwrap().reply().unwrap().child;
        if child != x11rb::NONE && x.aware_of(child).is_none() {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "the stand-in still over the X11 window after the drag ended");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The session locks in the middle of an X11 program's drag: it ends as a Wayland program's does (`a_drag_ends_as_the_session_
/// locks`). The Wayland window it was over hears it leave and no drop, the window manager's stand-in goes, and after the unlock
/// both windows have the mouse as ever.
#[test]
fn an_x11_programs_drag_ends_as_the_session_locks() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 drag as the session locks");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    comp.wait(10, "the X11 window managed", |c| c.window("X11source").is_some());
    place_x11(&comp, "X11source", (600, 100));
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 0 0 300 200", id_of(&comp, "test.target")));
    t.roundtrip();
    let (xi, ti) = (comp.window("X11source").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    let (px, py) = (ti.at.0 + 150, ti.at.1 + 100);
    let stand_in = x11_drag_from(&comp, &x, win, xi.at, (px, py));
    comp.must(&format!("pointer {px} {py}"));
    let moved = x.motion(&mut [&mut t], (px, py));
    x.send(stand_in, x.enter, [win, XDND << 24, x.uri, 0, 0]);
    x.send(stand_in, x.position, [win, 0, xy(px, py), moved, x.copy]);
    x.message(&mut [&mut t], x.status, "XdndStatus");
    comp.must(&format!("pointer {} {py}", px + 10));
    until(&mut [&mut t], "the Wayland program offered the drag", |l| l.entered.is_some());

    let mut l = Locker::ask(&comp);
    l.until_told();
    until(&mut [&mut t], "the Wayland program told the drag left", |l| l.left);
    stand_in_gone(&x, xi.at);
    log(|l| l.entered = None);
    comp.must(&format!("pointer {} {py}", px - 10));
    comp.must("release");
    l.unlock(&comp);
    comp.must(&format!("pointer {px} {py}"));
    comp.must("click");
    t.until("a click on the Wayland window", |s| s.pointer_on == Some(tw.surface.id()) && s.released.len() == 1);
    assert!(log(|l| !l.dropped && l.entered.is_none()), "nothing dropped, and no drag after the unlock");
    let on_win = (xi.at.0 + 120, xi.at.1 + 110);
    comp.must(&format!("pointer {} {}", on_win.0, on_win.1));
    x.motion(&mut [&mut t], on_win);
}

/// After an X11 program gave a drag up (`give_an_x11_drag_up`), its next drag is one again: the window manager's stand-in comes
/// over the Wayland window, which is offered the URI.
#[test]
fn an_x11_program_drags_again_after_it_gave_a_drag_up() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 drag after one given up");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    comp.wait(10, "the X11 window managed", |c| c.window("X11source").is_some());
    place_x11(&comp, "X11source", (600, 100));
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 0 0 300 200", id_of(&comp, "test.target")));
    t.roundtrip();
    let (xi, ti) = (comp.window("X11source").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    give_an_x11_drag_up(&comp, &x, win, xi.at, &mut t, ti.at);
    // the window manager's stand-in, which covers the whole screen above every X11 window while a drag lasts, goes with the
    // grab: else it takes the next press on the X11 window, which then reaches the window only if the compositor's raise of
    // it gets to XWayland before the press does (CI, YGG-146)
    stand_in_gone(&x, xi.at);

    // its next drag, from its window again: the stand-in comes, and the Wayland window is offered the URI
    log(|l| *l = Log::default());
    let (px, py) = (ti.at.0 + 150, ti.at.1 + 100);
    let stand_in = x11_drag_from(&comp, &x, win, xi.at, (px, py));
    comp.must(&format!("pointer {px} {py}"));
    let moved = x.motion(&mut [&mut t], (px, py));
    x.send(stand_in, x.enter, [win, XDND << 24, x.uri, 0, 0]);
    x.send(stand_in, x.position, [win, 0, xy(px, py), moved, x.copy]);
    x.message(&mut [&mut t], x.status, "XdndStatus");
    comp.must(&format!("pointer {} {py}", px + 10));
    until(&mut [&mut t], "the Wayland program offered the next drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == URI_MIME));
    comp.must("release");
}

/// An X11 program gives its drag up over a Wayland window that took it, and the button is let go there (`give_an_x11_drag_up`):
/// nothing is dropped. The Wayland program is told the drag left, never that it was dropped, and its offer is called off: asking
/// it for the data brings nothing (the pipe closed at once), and the X11 program is not asked for it (before, the Wayland program
/// was told "drop" for a drag its source had given up, YGG-177).
#[test]
fn an_x11_drag_given_up_over_a_wayland_window_is_not_dropped_there() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 drag given up over a Wayland window");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    comp.wait(10, "the X11 window managed", |c| c.window("X11source").is_some());
    place_x11(&comp, "X11source", (600, 100));
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 0 0 300 200", id_of(&comp, "test.target")));
    t.roundtrip();
    let (xi, ti) = (comp.window("X11source").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    give_an_x11_drag_up(&comp, &x, win, xi.at, &mut t, ti.at);

    // told the drag left (a drop would have come before the leave), and no drop
    until(&mut [&mut t], "the Wayland program told the drag left", |l| l.left);
    assert!(!log(|l| l.dropped), "the Wayland program told of a drop its source gave up");
    // the offer is called off: what it is asked for never comes, and the X11 program is not asked
    let (_, offer) = log(|l| l.entered.clone()).unwrap();
    let (read, write) = std::io::pipe().unwrap();
    offer.receive(URI_MIME.into(), write.as_fd());
    drop(write);
    t.roundtrip();
    assert!(read_all(read).is_empty(), "data from a drag given up");
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(300) {
        while let Some(e) = x.conn.poll_for_event().expect("the X11 connection") {
            assert!(!matches!(e, Event::SelectionRequest(r) if r.selection == x.selection), "the X11 program asked for a drag it gave up");
        }
        t.roundtrip();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A Wayland program drags a file onto an X11 program, which says it takes it; the X11 program then ends (it crashed, or hung
/// and was killed) without saying it finished (XdndFinished): after the drop (`dropped`), or while the drag is still over it,
/// the button then let go there. Either way the dragging program is told the drag is over (cancelled), and the next X11
/// program's drag works: it keeps XdndSelection, and the stand-in comes.
fn an_x11_target_ends_unfinished(dropped: bool) {
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes the drop, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the X11 window managed", |c| c.window("X11target").is_some());
    place_x11(&comp, "X11target", (600, 100));
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));
    // the next X11 program, which drags afterwards
    let a = X11::connect(&display);
    if dropped {
        comp.must("release");
        x.message(&mut [&mut s], x.drop, "XdndDrop");
        drop(x);
    } else {
        drop(x);
        // once the X server has destroyed its window, a window shown after that is managed only after the window manager read
        // of the destruction (it reads its X events in order); the button is let go only then
        let start = Instant::now();
        while a.conn.get_geometry(win).unwrap().reply().is_ok() {
            assert!(start.elapsed() < Duration::from_secs(5), "the X11 program's window not destroyed");
            std::thread::sleep(Duration::from_millis(20));
        }
        a.window(b"after\0After\0", EventMask::NO_EVENT);
        comp.wait(10, "the window shown after it managed", |c| c.window("After").is_some());
        place_x11(&comp, "After", (50, 350));
        comp.must("release");
    }
    until(&mut [&mut s], "the dragging program told the drag is over", |l| l.cancelled);

    // the next X11 program's drag: it keeps XdndSelection, and the stand-in comes over the Wayland window
    let awin = a.window(b"x11source\0X11source\0", pointer_events());
    comp.wait(10, "the next X11 program's window managed", |c| c.window("X11source").is_some());
    place_x11(&comp, "X11source", (600, 350));
    let ai = comp.window("X11source").unwrap();
    x11_drag_from(&comp, &a, awin, ai.at, (si.at.0 + 150, si.at.1 + 100));
    assert_eq!(a.conn.get_selection_owner(a.selection).unwrap().reply().unwrap().owner, awin, "XdndSelection kept");
    comp.must("release");
}

#[test]
fn a_drop_on_an_x11_program_that_ends_unfinished_does_not_stop_later_drags() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drop left unfinished by an X11 program");
    an_x11_target_ends_unfinished(true);
}

#[test]
fn a_drag_over_an_x11_program_that_ends_is_cancelled_on_the_drop() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drag over an X11 program that ends");
    an_x11_target_ends_unfinished(false);
}

/// The Wayland program `s` (its window `sw` at `from`) drags a file onto the X11 program `x`'s window `win` (at `to`), which
/// takes it as a copy, and lets go there: the X11 program is told (XdndDrop). The source window the X11 program speaks XDND to
/// (the window manager's), and XdndDrop's data.
fn drop_on_x11(
    comp: &Compositor,
    s: &mut Client,
    sw: &Window,
    from: (i32, i32),
    x: &X11,
    win: XWindow,
    to: (i32, i32),
) -> (XWindow, [u32; 5]) {
    drag_from(comp, s, sw, from, URI_MIME);
    x11_drawn(comp, to);
    comp.must(&format!("pointer {} {}", to.0 + 150, to.1 + 100));
    let source = x.message(&mut [&mut *s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut *s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut *s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));
    comp.must("release");
    (source, x.message(&mut [&mut *s], x.drop, "XdndDrop"))
}

/// A Wayland program drops a file on an X11 program, which takes it, reads it, and then hangs without ending: it never says it
/// finished (XdndFinished). The window manager waits 10 s from the drop for that, then takes the X11 program for hung: the
/// dragging program is told the drop is cancelled (not finished: had it offered a move, it would keep its file), the X11
/// program is told nothing more (after XdndDrop only it speaks: no XdndLeave), a finish sent after that is not passed on, and
/// the next X11 program's drag works (while a drop waits for its finish, the window manager takes XdndSelection back from any
/// X11 program that takes it).
#[test]
fn a_drop_an_x11_program_never_finishes_is_cancelled_after_10_seconds() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drop an X11 program never finishes");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes the drop, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 100));
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());

    // the file dropped on the X11 program, which asks for the URI and reads it, and hangs: no XdndFinished. The drop was made
    // before its XdndDrop came
    let (source, dropped) = drop_on_x11(&comp, &mut s, &sw, si.at, &x, win, xi.at);
    let let_go = Instant::now();
    let into = x.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.selection, x.uri, into, dropped[2]).unwrap();
    x.conn.flush().unwrap();
    let property = x.until(&mut [&mut s], "the URI given to the X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == win => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given, not refused");
    let got = x.conn.get_property(true, win, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap().value;
    assert_eq!(got, URI, "what was dropped arrived");
    s.roundtrip();
    assert!(!log(|l| l.cancelled || l.finished), "the drop waits for the X11 program's finish");

    // 10 s after the drop, the dragging program is told the drop is cancelled
    until_in(20, &mut [&mut s], "the dragging program told the drop is cancelled", |l| l.cancelled);
    let waited = let_go.elapsed();
    assert!(waited >= Duration::from_secs(9), "cancelled only once the X11 program had its time: after {waited:?}");
    assert!(!log(|l| l.finished), "not finished");
    // the X11 program's finish, late: not passed on. Once the window manager manages a window the program shows after it, it
    // has read the finish too (it reads the X events in order)
    x.send(source, x.finished, [win, 1, x.copy, 0, 0]);
    x.window(b"after\0After\0", EventMask::NO_EVENT);
    place_x11(&comp, "After", (50, 350));
    s.roundtrip();
    assert!(!log(|l| l.finished), "a finish after the drop was cancelled is not passed on");
    // the X11 program was told nothing since the drop (a reply comes after every event sent to the program before it)
    x.conn.get_input_focus().unwrap().reply().unwrap();
    while let Some(e) = x.conn.poll_for_event().unwrap() {
        assert!(!matches!(&e, Event::ClientMessage(m) if m.type_ == x.leave), "the drag told left after its drop: {e:?}");
    }
    // asked for the URI again now that the drop is over: refused (no property), not an empty answer reported as the data
    // (YGG-142); the dragging program is not asked
    let sent = log(|l| l.sent);
    let late = x.conn.intern_atom(false, b"LATE").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.selection, x.uri, late, x11rb::CURRENT_TIME).unwrap();
    x.conn.flush().unwrap();
    let property = x.until(&mut [&mut s], "an answer to the late request", |e| match e {
        Event::SelectionNotify(n) if n.requestor == win => Some(n.property),
        _ => None,
    });
    assert_eq!(property, u32::from(AtomEnum::NONE), "a request after the drop ended is refused");
    assert_eq!(log(|l| l.sent), sent, "the dragging program not asked after its drop ended");

    // the next X11 program's drag: it keeps XdndSelection, and the stand-in comes over the Wayland window
    let a = X11::connect(&display);
    let awin = a.window(b"x11source\0X11source\0", pointer_events());
    place_x11(&comp, "X11source", (600, 350));
    let ai = comp.window("X11source").unwrap();
    x11_drag_from(&comp, &a, awin, ai.at, (si.at.0 + 150, si.at.1 + 100));
    assert_eq!(a.conn.get_selection_owner(a.selection).unwrap().reply().unwrap().owner, awin, "XdndSelection kept");
    comp.must("release");
}

/// A Wayland program drops a file on an X11 program that took the drag, but hangs before it answers where the drag went last
/// (no XdndStatus for the last XdndPosition). The window manager holds the drop back until that answer, and waits 10 s from
/// the drop for it: then the dragging program is told the drop is cancelled, and the X11 program, never told of the drop, is
/// told the drag left (XdndLeave), so it does not keep a drag it believes is still over it.
#[test]
fn a_drop_an_x11_program_never_answers_is_called_off_after_10_seconds() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drop an X11 program never answers");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes the drag, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 100));
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());

    // the file dragged over the X11 program, which takes it; the pointer moves on over it, and the X11 program hangs before it
    // answers that position; the button is let go
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    x11_drawn(&comp, xi.at);
    let (px, py) = (xi.at.0 + 150, xi.at.1 + 100);
    comp.must(&format!("pointer {px} {py}"));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));
    comp.must(&format!("pointer {} {py}", px + 10));
    x.message(&mut [&mut s], x.position, "the next XdndPosition, never answered");
    comp.must("release");
    let let_go = Instant::now();
    s.roundtrip();
    assert!(!log(|l| l.cancelled || l.finished), "the drop waits for the X11 program's answer");

    // 10 s after the drop, the dragging program is told the drop is cancelled, and the X11 program that the drag left
    until_in(20, &mut [&mut s], "the dragging program told the drop is cancelled", |l| l.cancelled);
    let waited = let_go.elapsed();
    assert!(waited >= Duration::from_secs(9), "cancelled only once the X11 program had its time: after {waited:?}");
    assert!(!log(|l| l.finished), "not finished");
    let (told, data) = x.until(&mut [&mut s], "the X11 program told the drag left", |e| match e {
        Event::ClientMessage(m) if m.type_ == x.leave || m.type_ == x.drop => Some((m.type_, m.data.as_data32())),
        _ => None,
    });
    assert_eq!(told, x.leave, "told the drag left, never of a drop: {data:?}");
    assert_eq!(data[0], source, "by the source that entered");
}

/// A Wayland program drops a file on an X11 program that never finishes the drop, and drags another file onto another X11
/// program before the 10 s are up. XdndSelection serves the new drag from then on (the first X11 program could no longer read
/// its own drop), so the first drop is over at once and its program is told it is cancelled. The first drop's 10 s do not end
/// the new drag: held over the other X11 program past them, it is still taken there, and its drop arrives and finishes.
#[test]
fn a_drop_still_waiting_on_an_x11_program_ends_when_the_next_drag_comes() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drop still waiting when the next drag comes");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes the first drop, top right, and the one that takes the second, below it
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 50));
    let y = X11::connect(&display);
    let other = y.window(b"x11other\0X11other\0", EventMask::NO_EVENT);
    y.conn.change_property32(PropMode::REPLACE, other, y.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    y.conn.flush().unwrap();
    place_x11(&comp, "X11other", (600, 350));
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi, yi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap(), comp.window("X11other").unwrap());

    // the first file dropped on the first X11 program, which never finishes it
    let first = Instant::now();
    drop_on_x11(&comp, &mut s, &sw, si.at, &x, win, xi.at);

    // the second file over the other X11 program: it is told the drag came, and the first drop is over at once
    log(|l| *l = Log::default());
    s.state.button_serial = 0;
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    x11_drawn(&comp, yi.at);
    let (px, py) = (yi.at.0 + 150, yi.at.1 + 100);
    comp.must(&format!("pointer {px} {py}"));
    let source = y.message(&mut [&mut s], y.enter, "XdndEnter at the other X11 program")[0];
    until(&mut [&mut s], "the first drop's program told it is cancelled", |l| l.cancelled);
    assert!(first.elapsed() < Duration::from_secs(5), "cancelled when the next drag came, not after 10 s: {:?}", first.elapsed());
    log(|l| l.cancelled = false);
    y.message(&mut [&mut s], y.position, "XdndPosition at the other X11 program");
    y.send(source, y.status, [other, 1, 0, 0, y.copy]);
    until(&mut [&mut s], "the dragging program told the other X11 program's choice", |l| l.action == Some(DndAction::Copy));

    // held there until the first drop's 10 s are over: the drag is still taken, and its drop arrives and finishes
    std::thread::sleep(Duration::from_secs(11).saturating_sub(first.elapsed()));
    comp.must(&format!("pointer {} {py}", px + 10));
    y.message(&mut [&mut s], y.position, "XdndPosition after the first drop's 10 s");
    y.send(source, y.status, [other, 1, 0, 0, y.copy]);
    comp.must("release");
    let dropped = y.message(&mut [&mut s], y.drop, "XdndDrop at the other X11 program");
    let into = y.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    y.conn.convert_selection(other, y.selection, y.uri, into, dropped[2]).unwrap();
    y.conn.flush().unwrap();
    let property = y.until(&mut [&mut s], "the URI given to the other X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == other => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given, not refused");
    let got = y.conn.get_property(true, other, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap().value;
    assert_eq!(got, URI, "what was dropped arrived");
    y.send(source, y.finished, [other, 1, y.copy, 0, 0]);
    until(&mut [&mut s], "the dragging program told the second drop finished", |l| l.finished);
    assert!(!log(|l| l.cancelled), "neither drop cancelled since the second drag came");
}

/// A Wayland program drops a file on an X11 program that took the drag but hangs before it answers where the drag went last,
/// and drags another file over the same X11 program before the 10 s are up. The first drop, held back, is over at once: its
/// program is told it is cancelled, and the X11 program is told that drag left (XdndLeave) before it is told the next one
/// came (XdndEnter; the other way around, it would take the next drag for gone). The next drag is taken there, and its drop
/// arrives and finishes.
#[test]
fn a_drop_an_x11_program_never_answered_ends_when_the_next_drag_comes_over_it() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drop never answered when the next drag comes");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes both drags, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 100));
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());

    // the first file over the X11 program, which takes it; the pointer moves on over it, and the button is let go before the
    // X11 program answers that position
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    x11_drawn(&comp, xi.at);
    let (px, py) = (xi.at.0 + 150, xi.at.1 + 100);
    comp.must(&format!("pointer {px} {py}"));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));
    comp.must(&format!("pointer {} {py}", px + 10));
    x.message(&mut [&mut s], x.position, "the next XdndPosition, not answered");
    comp.must("release");
    let first = Instant::now();

    // the second file over the same X11 program: it is told the first drag left, then that the second came, and the first
    // drop's program is told it is cancelled
    log(|l| *l = Log::default());
    s.state.button_serial = 0;
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    comp.must(&format!("pointer {px} {py}"));
    let told: Vec<Atom> = (0..2)
        .map(|_| {
            x.until(&mut [&mut s], "the X11 program told the first drag left and the second came", |e| match e {
                Event::ClientMessage(m) if [x.leave, x.enter, x.drop].contains(&m.type_) => Some(m.type_),
                _ => None,
            })
        })
        .collect();
    assert_eq!(told, [x.leave, x.enter], "the first drag left before the second came (leave {}, enter {})", x.leave, x.enter);
    until(&mut [&mut s], "the first drop's program told it is cancelled", |l| l.cancelled);
    assert!(first.elapsed() < Duration::from_secs(5), "cancelled when the next drag came, not after 10 s: {:?}", first.elapsed());
    log(|l| l.cancelled = false);

    // the second drag taken there: its drop arrives and finishes
    x.message(&mut [&mut s], x.position, "XdndPosition of the second drag");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice again", |l| l.action == Some(DndAction::Copy));
    comp.must("release");
    let dropped = x.message(&mut [&mut s], x.drop, "XdndDrop of the second drag");
    let into = x.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.selection, x.uri, into, dropped[2]).unwrap();
    x.conn.flush().unwrap();
    let property = x.until(&mut [&mut s], "the URI given to the X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == win => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given, not refused");
    let got = x.conn.get_property(true, win, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap().value;
    assert_eq!(got, URI, "what was dropped arrived");
    x.send(source, x.finished, [win, 1, x.copy, 0, 0]);
    until(&mut [&mut s], "the dragging program told the second drop finished", |l| l.finished);
    assert!(!log(|l| l.cancelled), "the second drop not cancelled");
}

/// A Wayland program's drag over an X11 program that takes it, which then ends (it crashed, or hung and was killed) with the
/// drag still over it; the button is let go there, where its window was: the drag is cancelled at once, and that drop waits
/// for nothing. Nor does it end the next drag: held over another X11 program for more than 10 s after it (the time the fork's
/// fix gives an X11 program to finish a drop: a_drop_an_x11_program_never_finishes_is_cancelled_after_10_seconds), that drag
/// is still taken there, and its drop arrives and finishes.
#[test]
fn the_next_drag_is_not_cancelled_10_seconds_after_a_drop_where_an_x11_program_ended() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drag after a drop where an X11 program ended");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes the first drag and ends, top right, and the one that takes the second, below it
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 50));
    let y = X11::connect(&display);
    let other = y.window(b"x11other\0X11other\0", EventMask::NO_EVENT);
    y.conn.change_property32(PropMode::REPLACE, other, y.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    y.conn.flush().unwrap();
    place_x11(&comp, "X11other", (600, 350));
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi, yi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap(), comp.window("X11other").unwrap());

    // the first drag over the first X11 program, which takes it and ends; the button let go there, where its window was
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the first X11 program's choice", |l| l.action == Some(DndAction::Copy));
    drop(x);
    // once the X server has destroyed its window, a window shown after that is managed only after the window manager read
    // of the destruction (it reads its X events in order); the button is let go only then
    let start = Instant::now();
    while y.conn.get_geometry(win).unwrap().reply().is_ok() {
        assert!(start.elapsed() < Duration::from_secs(5), "the X11 program's window not destroyed");
        std::thread::sleep(Duration::from_millis(20));
    }
    y.window(b"after\0After\0", EventMask::NO_EVENT);
    comp.wait(10, "the window shown after it managed", |c| c.window("After").is_some());
    place_x11(&comp, "After", (50, 350));
    comp.must("release");
    let first = Instant::now();
    until(&mut [&mut s], "the dragging program told the first drag is over", |l| l.cancelled);

    // the second drag over the other X11 program, which takes it
    log(|l| *l = Log::default());
    s.state.button_serial = 0;
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    x11_drawn(&comp, yi.at);
    let (px, py) = (yi.at.0 + 150, yi.at.1 + 100);
    comp.must(&format!("pointer {px} {py}"));
    let source = y.message(&mut [&mut s], y.enter, "XdndEnter at the other X11 program")[0];
    y.message(&mut [&mut s], y.position, "XdndPosition at the other X11 program");
    y.send(source, y.status, [other, 1, 0, 0, y.copy]);
    until(&mut [&mut s], "the dragging program told the other X11 program's choice", |l| l.action == Some(DndAction::Copy));

    // held there until the first drop is 11 s old: the drag is still taken, and its drop arrives and finishes
    std::thread::sleep(Duration::from_secs(11).saturating_sub(first.elapsed()));
    comp.must(&format!("pointer {} {py}", px + 10));
    y.message(&mut [&mut s], y.position, "XdndPosition 11 s after the first drop");
    y.send(source, y.status, [other, 1, 0, 0, y.copy]);
    comp.must("release");
    let dropped = y.message(&mut [&mut s], y.drop, "XdndDrop at the other X11 program");
    let into = y.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    y.conn.convert_selection(other, y.selection, y.uri, into, dropped[2]).unwrap();
    y.conn.flush().unwrap();
    let property = y.until(&mut [&mut s], "the URI given to the other X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == other => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given, not refused");
    let got = y.conn.get_property(true, other, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap().value;
    assert_eq!(got, URI, "what was dropped arrived");
    y.send(source, y.finished, [other, 1, y.copy, 0, 0]);
    until(&mut [&mut s], "the dragging program told the second drop finished", |l| l.finished);
    assert!(!log(|l| l.cancelled), "the second drag not cancelled");
}

/// Two drags at once from two Wayland programs, a finger's and the mouse's (as on a 2-in-1's screen): the finger's over one
/// X11 program, which takes it, and the mouse's dropped on another, which takes it and never finishes the drop. The window
/// manager keeps one offer for the X11 programs, that of the drag that came over one last, and a drag that leaves an X11
/// program clears it, whichever drag's it is: the finger's drag leaving its X11 program takes the offer from the waiting drop.
/// Back over that X11 program, the finger's drag is offered there again and, held there for more than 10 s after the mouse's
/// drop (the time the fork's fix gives an X11 program to finish a drop), is still taken there: its drop arrives and finishes.
#[test]
fn a_finger_drag_outlasts_a_mouse_drop_another_x11_program_never_finishes() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a finger's drag and a mouse's drop at once");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program the finger's drag goes to, top right, and the one that takes the mouse's drop, below it
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 50));
    let y = X11::connect(&display);
    let other = y.window(b"x11other\0X11other\0", EventMask::NO_EVENT);
    y.conn.change_property32(PropMode::REPLACE, other, y.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    y.conn.flush().unwrap();
    place_x11(&comp, "X11other", (600, 350));
    // the Wayland program the finger drags from, top left, and the one the mouse drags from, below it. Each test's log is the
    // test thread's: the mouse's program is not dispatched once its drop is made, so what is logged after it is the finger's
    let mut f = comp.connect();
    let (_fk, _fp) = f.input();
    let fw = f.window("test.finger", "Finger");
    f.draw(&fw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 50 300 200", id_of(&comp, "test.finger")));
    f.roundtrip();
    let mut m = comp.connect();
    let (_mk, _mp) = m.input();
    let mw = m.window("test.mouse", "Mouse");
    m.draw(&mw, (300, 200), 0x0000ffff);
    comp.must(&format!("place {} 50 350 300 200", id_of(&comp, "test.mouse")));
    m.roundtrip();
    let (fi, mi) = (comp.window("test.finger").unwrap(), comp.window("test.mouse").unwrap());
    let (xi, yi) = (comp.window("X11target").unwrap(), comp.window("X11other").unwrap());
    // the first touch gives the seat its touch, and the finger's program then takes it
    let (fx, fy) = (fi.at.0 + 100, fi.at.1 + 100);
    comp.must(&format!("touch-down 0 {fx} {fy}"));
    comp.must("touch-up 0");
    f.until("the seat has touch", |st| st.seat_caps & 4 != 0);
    let _touch = f.seat.get_touch(&f.qh, Finger);
    f.roundtrip();

    // the finger's drag over the first X11 program, which takes it
    comp.must(&format!("touch-down 1 {fx} {fy}"));
    until(&mut [&mut f], "the finger down", |l| l.touched.is_some());
    let manager: WlDataDeviceManager = f.globals.bind(&f.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = manager.get_data_device(&f.seat, &f.qh, ());
    let file: WlDataSource = manager.create_data_source(&f.qh, Dragged);
    file.offer(URI_MIME.into());
    file.set_actions(DndAction::Copy);
    device.start_drag(Some(&file), &fw.surface, None, log(|l| l.touched.unwrap()));
    f.roundtrip();
    x11_drawn(&comp, xi.at);
    let (px, py) = (xi.at.0 + 150, xi.at.1 + 100);
    comp.must(&format!("touch-move 1 {px} {py}"));
    let source = x.message(&mut [&mut f], x.enter, "XdndEnter at the first X11 program")[0];
    x.message(&mut [&mut f], x.position, "XdndPosition at the first X11 program");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut f], "the finger's program told the first X11 program's choice", |l| l.action == Some(DndAction::Copy));

    // the mouse's drag over the other X11 program, which takes it; let go there, and never finished
    log(|l| l.action = None);
    drag_from(&comp, &mut m, &mw, mi.at, URI_MIME);
    x11_drawn(&comp, yi.at);
    comp.must(&format!("pointer {} {}", yi.at.0 + 150, yi.at.1 + 100));
    let msource = y.message(&mut [&mut m], y.enter, "XdndEnter at the other X11 program")[0];
    y.message(&mut [&mut m], y.position, "XdndPosition at the other X11 program");
    y.send(msource, y.status, [other, 1, 0, 0, y.copy]);
    until(&mut [&mut m], "the mouse's program told the other X11 program's choice", |l| l.action == Some(DndAction::Copy));
    comp.must("release");
    let mouse_drop = Instant::now();
    y.message(&mut [&mut m], y.drop, "XdndDrop at the other X11 program");

    // the finger's drag leaves its X11 program for its own program's window, and comes back: offered there again, and taken
    log(|l| l.action = None);
    comp.must(&format!("touch-move 1 {fx} {fy}"));
    x.message(&mut [&mut f], x.leave, "XdndLeave at the first X11 program");
    comp.must(&format!("touch-move 1 {px} {py}"));
    x.message(&mut [&mut f], x.enter, "XdndEnter at the first X11 program again");
    x.message(&mut [&mut f], x.position, "XdndPosition at the first X11 program again");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut f], "the finger's program told the first X11 program's choice again", |l| l.action == Some(DndAction::Copy));

    // held there until the mouse's drop is 11 s old: the finger's drag is still taken, and its drop arrives and finishes
    std::thread::sleep(Duration::from_secs(11).saturating_sub(mouse_drop.elapsed()));
    comp.must(&format!("touch-move 1 {} {py}", px + 10));
    x.message(&mut [&mut f], x.position, "XdndPosition 11 s after the mouse's drop");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    comp.must("touch-up 1");
    let dropped = x.message(&mut [&mut f], x.drop, "XdndDrop at the first X11 program");
    let into = x.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.selection, x.uri, into, dropped[2]).unwrap();
    x.conn.flush().unwrap();
    let property = x.until(&mut [&mut f], "the URI given to the first X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == win => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "the URI given, not refused");
    let got = x.conn.get_property(true, win, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap().value;
    assert_eq!(got, URI, "what was dropped arrived");
    x.send(source, x.finished, [win, 1, x.copy, 0, 0]);
    until(&mut [&mut f], "the finger's program told its drop finished", |l| l.finished);
    assert!(!log(|l| l.cancelled), "the finger's drag not cancelled");
}

/// An X11 program takes XdndSelection while a Wayland program drags between two Wayland windows (any X11 program can, at any
/// time): the drag stays the Wayland program's, and its text is what is dropped.
#[test]
fn an_x11_program_cannot_take_a_wayland_drag_over() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 program and a Wayland drag");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the program dragging, on the left; the one receiving, on the right
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.target", "Target");
    t.draw(&tw, (300, 200), 0xff00ff00);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    comp.must(&format!("place {} 600 100 300 200", id_of(&comp, "test.target")));
    s.roundtrip();
    t.roundtrip();
    let (si, ti) = (comp.window("test.source").unwrap(), comp.window("test.target").unwrap());
    let _tdev = data_device(&mut t);
    drag_from(&comp, &mut s, &sw, si.at, MIME);
    comp.must(&format!("pointer {} {}", ti.at.0 + 150, ti.at.1 + 100));
    until(&mut [&mut s, &mut t], "the receiver offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == MIME));

    // an X11 program with no window shown takes XdndSelection; once the window manager has read that (it manages the window
    // the program shows after it), nothing has changed: no stand-in, and the Wayland program's drag goes on
    let h = X11::connect(&display);
    let hidden = h.conn.generate_id().unwrap();
    let aux = CreateWindowAux::new();
    h.conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, hidden, h.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    h.conn.set_selection_owner(hidden, h.selection, x11rb::CURRENT_TIME).unwrap();
    h.window(b"later\0Later\0", EventMask::NO_EVENT);
    comp.wait(10, "the window shown after it managed", |c| c.window("Later").is_some());
    place_x11(&comp, "Later", (600, 350));
    let (px, py) = (ti.at.0 + 150, ti.at.1 + 100);
    let over = h.conn.translate_coordinates(h.root, h.root, px as i16, py as i16).unwrap().reply().unwrap().child;
    assert!(over == x11rb::NONE || h.aware_of(over).is_none(), "no stand-in for the X11 program's drag");
    s.roundtrip();
    t.roundtrip();
    assert!(!log(|l| l.cancelled), "the Wayland program's drag not cancelled");

    // taken and dropped: the Wayland program's text arrives
    let (serial, offer) = log(|l| l.entered.clone()).unwrap();
    offer.accept(serial, Some(MIME.into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    t.roundtrip();
    s.roundtrip();
    comp.must(&format!("pointer {} {py}", px + 10));
    comp.must("release");
    until(&mut [&mut s, &mut t], "the drop", |l| l.dropped);
    let (read, write) = std::io::pipe().unwrap();
    offer.receive(MIME.into(), write.as_fd());
    drop(write);
    until(&mut [&mut s, &mut t], "the dragging program asked for the text", |l| l.sent > 0);
    assert_eq!(read_all(read), WORDS, "what the Wayland program dragged arrived");
    offer.finish();
    until(&mut [&mut s, &mut t], "the dragging program told the drop finished", |l| l.finished);
}

/// The X11 program `x` asks for XdndSelection as `target` into its window `requestor`, at `time`: the property it is given,
/// or None when it is refused.
fn ask(
    x: &X11,
    programs: &mut [&mut Client],
    requestor: XWindow,
    target: Atom,
    time: u32,
) -> Option<x11rb::protocol::xproto::GetPropertyReply> {
    let into = x.conn.intern_atom(false, b"ASKED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(requestor, x.selection, target, into, time).unwrap();
    x.conn.flush().unwrap();
    let property = x.until(programs, "the answer to the X11 program's request", |e| match e {
        Event::SelectionNotify(n) if n.requestor == requestor && n.target == target => Some(n.property),
        _ => None,
    });
    (property != x11rb::NONE).then(|| x.conn.get_property(true, requestor, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap())
}

/// A Wayland program drags a file over an X11 program that takes it. Until the drop no X11 program reads the file's URI
/// through XdndSelection: not a program in the background that never showed a window (one that watches what is dragged),
/// and not the target either, since X11 cannot tell which program asks (any program can name another's window). They are
/// told only its types (TARGETS). Let go before the target answered where the pointer moved, the drop waits for that answer,
/// and so does the URI. Dropped there, the target reads it; once the target finished, nobody does.
#[test]
fn an_x11_program_cannot_read_a_wayland_drag_before_the_drop() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a Wayland drag read from X11");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes the drop, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 100));
    // an X11 program in the background: no window shown, only one of its own for the answers
    let b = X11::connect(&display);
    let hidden = b.conn.generate_id().unwrap();
    let aux = CreateWindowAux::new();
    b.conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, hidden, b.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    b.conn.flush().unwrap();
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    // over the X11 window, which takes it
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));

    // before the drop the program in the background is told the types (the window manager answers for the drag), and
    // refused the URI; so is the target
    let types = ask(&b, &mut [&mut s], hidden, b.targets, x11rb::CURRENT_TIME).expect("the types told");
    assert!(types.value32().is_some_and(|mut t| t.any(|a| a == b.uri)), "the URI's type among them");
    assert!(ask(&b, &mut [&mut s], hidden, b.uri, x11rb::CURRENT_TIME).is_none(), "the URI refused to the program in the background");
    assert!(ask(&x, &mut [&mut s], win, x.uri, x11rb::CURRENT_TIME).is_none(), "the URI refused to the target before the drop");
    assert_eq!(log(|l| l.sent), 0, "the dragging program not asked for the URI");

    // let go before the target answered where the pointer moved (XdndStatus): the drop waits for the answer, and the URI too
    comp.must(&format!("pointer {} {}", xi.at.0 + 160, xi.at.1 + 100));
    x.message(&mut [&mut s], x.position, "the next XdndPosition");
    comp.must("release");
    assert!(ask(&b, &mut [&mut s], hidden, b.uri, x11rb::CURRENT_TIME).is_none(), "the URI refused while the drop waits");
    // answered: told of the drop (XdndDrop), the target asks for the URI and is given it
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    let dropped = x.message(&mut [&mut s], x.drop, "XdndDrop");
    let got = ask(&x, &mut [&mut s], win, x.uri, dropped[2]).expect("the URI given to the target, not refused");
    assert_eq!(got.value, URI, "what was dropped arrived");
    x.send(source, x.finished, [win, 1, x.copy, 0, 0]);
    until(&mut [&mut s], "the dragging program told the drop finished", |l| l.finished);
    // the target finished: nobody reads it any more
    assert!(ask(&b, &mut [&mut s], hidden, b.uri, x11rb::CURRENT_TIME).is_none(), "the URI refused once the drop finished");
}

/// A Wayland program drags a file over an X11 program that does not take it (its XdndStatus refuses), and the button is let
/// go there: the dragging program is told the drag is cancelled. Smithay tells the X11 program of a drop all the same
/// (XdndDrop, where XDND has XdndLeave), yet no X11 program reads the file's URI: not one in the background, not the target.
#[test]
fn an_x11_program_cannot_read_a_wayland_drag_its_target_refused() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a refused Wayland drag read from X11");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program the drag is let go over, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 100));
    // an X11 program in the background: no window shown, only one of its own for the answers
    let b = X11::connect(&display);
    let hidden = b.conn.generate_id().unwrap();
    let aux = CreateWindowAux::new();
    b.conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, hidden, b.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    b.conn.flush().unwrap();
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    // over the X11 window, which refuses it
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 0, 0, 0, 0]);
    // the window manager reads its X events in order: once it answered the target's request sent after the refusal, it has
    // read the refusal
    ask(&x, &mut [&mut s], win, x.targets, x11rb::CURRENT_TIME).expect("the types told");

    // let go there: the drag is cancelled, and the X11 program is told of a drop
    comp.must("release");
    until(&mut [&mut s], "the dragging program told the drag is cancelled", |l| l.cancelled);
    let dropped = x.message(&mut [&mut s], x.drop, "XdndDrop");
    assert!(ask(&b, &mut [&mut s], hidden, b.uri, x11rb::CURRENT_TIME).is_none(), "the URI refused to the program in the background");
    assert!(ask(&x, &mut [&mut s], win, x.uri, dropped[2]).is_none(), "the URI refused to the target that refused it");
    assert_eq!(log(|l| l.sent), 0, "the dragging program not asked for the URI");
    // the target finishes, not having taken it: still nobody reads it
    x.send(source, x.finished, [win, 0, 0, 0, 0]);
    assert!(ask(&x, &mut [&mut s], win, x.uri, dropped[2]).is_none(), "the URI refused once the target finished");
}

/// A Wayland program drags a file over an X11 program that takes it, and the button is let go before the X11 program answered
/// where the pointer last moved; its answer then refuses the drag. Smithay took the drop on the answer before and tells the X11
/// program of it all the same (XdndDrop), yet no X11 program reads the file's URI: not one in the background, not the target.
#[test]
fn an_x11_program_cannot_read_a_wayland_drag_its_target_refused_at_the_drop() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a Wayland drag refused at the drop read from X11");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program the drag is let go over, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 100));
    // an X11 program in the background: no window shown, only one of its own for the answers
    let b = X11::connect(&display);
    let hidden = b.conn.generate_id().unwrap();
    let aux = CreateWindowAux::new();
    b.conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, hidden, b.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    b.conn.flush().unwrap();
    // the Wayland program dragging, on the left
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    // over the X11 window, which takes it
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));

    // let go before the target answered where the pointer moved: the drop waits for the answer, which refuses
    comp.must(&format!("pointer {} {}", xi.at.0 + 160, xi.at.1 + 100));
    x.message(&mut [&mut s], x.position, "the next XdndPosition");
    comp.must("release");
    x.send(source, x.status, [win, 0, 0, 0, 0]);
    let dropped = x.message(&mut [&mut s], x.drop, "XdndDrop");
    assert!(ask(&b, &mut [&mut s], hidden, b.uri, x11rb::CURRENT_TIME).is_none(), "the URI refused to the program in the background");
    assert!(ask(&x, &mut [&mut s], win, x.uri, dropped[2]).is_none(), "the URI refused to the target that refused it");
    assert_eq!(log(|l| l.sent), 0, "the dragging program not asked for the URI");
    // the target finishes, not having taken it: still nobody reads it
    x.send(source, x.finished, [win, 0, 0, 0, 0]);
    assert!(ask(&x, &mut [&mut s], win, x.uri, dropped[2]).is_none(), "the URI refused once the target finished");
}

// ------------------------------------------------------------------ XWayland going away in the middle of a transfer

/// Kills this test's XWayland (as when it crashes) and waits until it has ended, its connections closed. Its process number.
fn end_xwayland(comp: &Compositor) -> u32 {
    let xwayland = xwayland_of(comp).expect("an Xwayland");
    unsafe { libc::kill(xwayland as i32, libc::SIGKILL) };
    let start = Instant::now();
    // xwayland_of passes over one that has ended and is not reaped yet
    while xwayland_of(comp) == Some(xwayland) {
        assert!(start.elapsed() < Duration::from_secs(5), "XWayland did not end");
        std::thread::sleep(Duration::from_millis(10));
    }
    xwayland
}

/// Waits until the compositor has seen XWayland go.
fn seen_gone(comp: &Compositor) {
    comp.wait(10, "XWayland gone", |c| c.log.lock().unwrap().iter().any(|l| l.contains("XWayland went away")));
}

/// Kills this test's XWayland (as when it crashes) and waits until the compositor has seen it go. Its process number.
fn kill_xwayland(comp: &Compositor) -> u32 {
    let xwayland = end_xwayland(comp);
    seen_gone(comp);
    xwayland
}

/// The compositor goes on after XWayland went away in the middle of a transfer (it once ended as soon as the transfer's pipe
/// was ready: the pipe's handler asked for the window manager that was gone), and the next X11 program starts a new XWayland,
/// which manages its window.
fn goes_on(comp: &mut Compositor, gone: u32) {
    let answer = comp.ctl("outputs");
    assert!(answer.is_ok() && matches!(comp.child.try_wait(), Ok(None)), "the compositor ended: {answer:?}\n{}", comp.log_tail(20));
    // the display is bound again before the next program connects (as tests/x11.rs's restart test waits): the same one, or,
    // when another test's compositor took it in between (tests run side by side), the one the compositor says
    let display = {
        let found = || {
            comp.log.lock().unwrap().iter().find_map(|l| {
                l.strip_suffix(")").and_then(|l| {
                    l.split_once("it starts again with the next X11 program (DISPLAY=")
                        .or_else(|| l.split_once("X11 programs now use DISPLAY="))
                        .map(|(_, d)| d.split_once(' ').map_or(d, |(d, _)| d).to_string())
                })
            })
        };
        comp.wait(10, "the display bound again", |_| found().is_some());
        found().unwrap()
    };
    let next = X11::connect(&display);
    next.window(b"next\0Next\0", EventMask::NO_EVENT);
    comp.wait(10, "the next X11 program's window managed", |c| c.window("Next").is_some());
    assert!(xwayland_of(comp).is_some_and(|x| x != gone), "a new XWayland");
}

/// XWayland (`gone`) went away while the Wayland program an X11 program asked for data held the pipe (`held`); now the program
/// writes `what` and closes the pipe. The transfer ended with XWayland, its pipe closed: the write fails, as nobody reads it
/// any more. The compositor goes on (`goes_on`).
fn written_after_xwayland_went_away(comp: &mut Compositor, gone: u32, what: &[u8]) {
    let held = log(|l| l.held.take()).expect("the pipe held");
    let wrote = std::fs::File::from(held).write_all(what);
    goes_on(comp, gone);
    assert!(matches!(&wrote, Err(e) if e.kind() == ErrorKind::BrokenPipe), "the transfer ended with XWayland: {wrote:?}");
}

/// XWayland goes away (it crashed, or was killed) while an X11 program pastes a file a Wayland program copied, before the
/// Wayland program has written it (a slow one): the paste ends, and the compositor and the next X11 program go on.
#[test]
fn a_paste_into_an_x11_program_ends_when_xwayland_goes_away() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a paste into an X11 program when XWayland goes away");
    let (mut comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that pastes, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11paste\0X11paste\0", EventMask::NO_EVENT);
    place_x11(&comp, "X11paste", (600, 100));
    // the Wayland program that copies a file: it has the keyboard, so it may set the clipboard (Smithay looks at the focus,
    // not at the serial); its source answers as a dragging program's does, and asked for the file it keeps the pipe
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.copy", "Copy");
    s.draw(&sw, (300, 200), 0xff0000ff);
    s.until("the keyboard on the copying program", |st| st.kb_focus == Some(sw.surface.id()));
    log(|l| l.hold = true);
    let m: WlDataDeviceManager = s.globals.bind(&s.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&s.seat, &s.qh, ());
    let source: WlDataSource = m.create_data_source(&s.qh, Dragged);
    source.offer(URI_MIME.into());
    device.set_selection(Some(&source), 0);
    s.roundtrip();

    // the X11 program gets the keyboard (only then may it paste) and pastes: the copying program is asked for the file
    comp.must(&format!("activate {}", id_of(&comp, "X11paste")));
    comp.wait(10, "the keyboard on the X11 program", |c| c.focus().contains("X11paste"));
    let start = Instant::now();
    while x.conn.get_selection_owner(x.clipboard).unwrap().reply().unwrap().owner == x11rb::NONE {
        assert!(start.elapsed() < Duration::from_secs(5), "the copy not offered to X11 programs");
        std::thread::sleep(Duration::from_millis(20));
    }
    let into = x.conn.intern_atom(false, b"PASTED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.clipboard, x.uri, into, x11rb::CURRENT_TIME).unwrap();
    x.conn.flush().unwrap();
    until(&mut [&mut s], "the copying program asked for the file", |l| l.held.is_some());

    // XWayland goes away; then the copying program writes the file
    let gone = kill_xwayland(&comp);
    written_after_xwayland_went_away(&mut comp, gone, URI);
}

/// An X11 program pastes text a Wayland program copied and, before the Wayland program has written it (a slow one), asks again
/// from the same window. The window manager drops the first paste for the second (a program reads only the answer to its last
/// request), but the compositor is busy and gets to the second only after XWayland went away. The first paste ends all the
/// same, and the compositor and the next X11 program go on. (The window manager once told the program the first paste failed
/// before it dropped it: with XWayland gone that failed, the paste's pipe stayed watched, and the Wayland program's write into
/// it ended the compositor.)
#[test]
fn a_paste_asked_for_twice_ends_when_xwayland_goes_away() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a paste asked for twice when XWayland goes away");
    let (mut comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that pastes, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11paste\0X11paste\0", EventMask::NO_EVENT);
    place_x11(&comp, "X11paste", (600, 100));
    // the Wayland program that copies text, with the keyboard; asked for the text, it keeps the pipe
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.copy", "Copy");
    s.draw(&sw, (300, 200), 0xff0000ff);
    s.until("the keyboard on the copying program", |st| st.kb_focus == Some(sw.surface.id()));
    log(|l| l.hold = true);
    let m: WlDataDeviceManager = s.globals.bind(&s.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&s.seat, &s.qh, ());
    let source: WlDataSource = m.create_data_source(&s.qh, Dragged);
    source.offer(MIME.into());
    device.set_selection(Some(&source), 0);
    s.roundtrip();

    // the X11 program gets the keyboard and pastes the text, as UTF8_STRING (a type the window manager knows without asking
    // XWayland, so it still gets to the second paste once XWayland is gone): the copying program is asked for it
    comp.must(&format!("activate {}", id_of(&comp, "X11paste")));
    comp.wait(10, "the keyboard on the X11 program", |c| c.focus().contains("X11paste"));
    let start = Instant::now();
    while x.conn.get_selection_owner(x.clipboard).unwrap().reply().unwrap().owner == x11rb::NONE {
        assert!(start.elapsed() < Duration::from_secs(5), "the copy not offered to X11 programs");
        std::thread::sleep(Duration::from_millis(20));
    }
    let text = x.conn.intern_atom(false, b"UTF8_STRING").unwrap().reply().unwrap().atom;
    let into = x.conn.intern_atom(false, b"PASTED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.clipboard, text, into, x11rb::CURRENT_TIME).unwrap();
    x.conn.flush().unwrap();
    until(&mut [&mut s], "the copying program asked for the text", |l| l.held.is_some());

    // The compositor is kept busy: it is sent half a control command and waits for the rest (2 s at most) on its main thread,
    // the one that handles X11 events too. It waits once it has read the half: nothing of it is left unread (SIOCOUTQ, which
    // libc calls TIOCOUTQ). Nothing on the Wayland side meanwhile, as it answers nobody.
    let mut busy = UnixStream::connect(&comp.ctl).expect("the control socket");
    busy.write_all(b"outputs").unwrap();
    let start = Instant::now();
    loop {
        let mut unread: libc::c_int = 0;
        unsafe { libc::ioctl(busy.as_raw_fd(), libc::TIOCOUTQ, &mut unread) };
        if unread == 0 {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(1), "the compositor did not read the command");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The X11 program asks for the text again. XWayland hands the request to the window manager (it has once the round trip
    // returns), whose thread for X11 events reads it at once (a moment is plenty), but the window manager gets to it only when
    // the compositor is no longer busy.
    x.conn.convert_selection(win, x.clipboard, text, into, x11rb::CURRENT_TIME).unwrap();
    x.conn.get_input_focus().unwrap().reply().unwrap();
    std::thread::sleep(Duration::from_millis(100));

    // XWayland goes away; then the compositor reads the rest of its command and gets to the second paste, after XWayland
    let gone = end_xwayland(&comp);
    busy.write_all(b"\n").unwrap();
    seen_gone(&comp);
    // the copying program writes the text; it was asked for it once, as the second paste came too late
    written_after_xwayland_went_away(&mut comp, gone, WORDS);
    s.roundtrip();
    assert_eq!(log(|l| l.sent), 1, "the window manager got to the second paste while XWayland was there");
}

/// XWayland goes away while a Wayland program pastes the files an X11 program copied, before it has read them all (more than
/// its pipe holds): the paste ends with what was in the pipe, and the compositor and the next X11 program go on.
#[test]
fn a_paste_from_an_x11_program_ends_when_xwayland_goes_away() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a paste from an X11 program when XWayland goes away");
    let (mut comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that copies the files, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11copy\0X11copy\0", EventMask::NO_EVENT);
    place_x11(&comp, "X11copy", (600, 100));
    // the Wayland program that pastes: it has the keyboard, so it is offered the clipboard
    let mut t = comp.connect();
    let (_tk, _tp) = t.input();
    let tw = t.window("test.paste", "Paste");
    t.draw(&tw, (300, 200), 0xff00ff00);
    t.until("the keyboard on the pasting program", |st| st.kb_focus == Some(tw.surface.id()));
    let _tdev = data_device(&mut t);
    // the X11 program copies: it takes the clipboard, and tells the window manager the types it comes in (TARGETS)
    x.conn.set_selection_owner(win, x.clipboard, x11rb::CURRENT_TIME).unwrap();
    x.conn.flush().unwrap();
    let asked = x.asked(&mut [&mut t], x.clipboard);
    assert_eq!(asked.target, x.targets, "asked for the types");
    x.give_types(&asked, &[x.targets, x.uri]);
    until(&mut [&mut t], "the Wayland program offered the copy", |l| l.clipboard.is_some() && l.mimes.iter().any(|m| m == URI_MIME));

    // it pastes: the X11 program is asked for the files and gives more than the pipe holds; the compositor fills the pipe
    let (read, write) = std::io::pipe().unwrap();
    log(|l| l.clipboard.clone()).unwrap().receive(URI_MIME.into(), write.as_fd());
    drop(write);
    let asked = x.asked(&mut [&mut t], x.clipboard);
    assert_eq!(asked.target, x.uri, "asked for the files");
    let room = usize::try_from(unsafe { libc::fcntl(read.as_raw_fd(), libc::F_GETPIPE_SZ) }).expect("the pipe's size");
    let files = URI.repeat(2 * room / URI.len());
    x.give(&asked, &files);
    let start = Instant::now();
    loop {
        let mut holds: libc::c_int = 0;
        unsafe { libc::ioctl(read.as_raw_fd(), libc::FIONREAD, &mut holds) };
        if holds as usize == room {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "the pipe not filled: {holds} of {room} bytes");
        std::thread::sleep(Duration::from_millis(20));
    }

    // XWayland goes away; then the Wayland program reads: what was in the pipe, then the pipe closes
    let gone = kill_xwayland(&comp);
    let got = read_all(read);
    goes_on(&mut comp, gone);
    assert!(got == files[..room], "the paste ended with XWayland: {} bytes of {}", got.len(), files.len());
}

/// An X11 program that copied something, and the Wayland program that pastes it, which was offered it.
fn an_x11_copy(comp: &Compositor, display: &str) -> (X11, Client) {
    let x = X11::connect(display);
    let win = x.window(b"x11copy\0X11copy\0", EventMask::NO_EVENT);
    place_x11(comp, "X11copy", (600, 100));
    let mut t = comp.connect();
    t.input();
    let tw = t.window("test.paste", "Paste");
    t.draw(&tw, (300, 200), 0xff00ff00);
    t.until("the keyboard on the pasting program", |st| st.kb_focus == Some(tw.surface.id()));
    data_device(&mut t);
    x.conn.set_selection_owner(win, x.clipboard, x11rb::CURRENT_TIME).unwrap();
    x.conn.flush().unwrap();
    let asked = x.asked(&mut [&mut t], x.clipboard);
    x.give_types(&asked, &[x.targets, x.uri]);
    until(&mut [&mut t], "the Wayland program offered the copy", |l| l.clipboard.is_some() && l.mimes.iter().any(|m| m == URI_MIME));
    (x, t)
}

/// The offered copy asked for: where it will come.
fn paste(t: &mut Client) -> std::io::PipeReader {
    let (read, write) = std::io::pipe().unwrap();
    log(|l| l.clipboard.clone()).unwrap().receive(URI_MIME.into(), write.as_fd());
    t.roundtrip();
    read
}

/// A copy that an X11 program gives in parts (INCR, as they do with pictures and long texts), some larger than a pipe holds and some
/// tiny, arrives whole in a Wayland program.
#[test]
fn a_paste_an_x11_program_gives_in_parts_arrives_whole() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a paste in parts");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let (x, mut t) = an_x11_copy(&comp, &display);
    let incr = x.conn.intern_atom(false, b"INCR").unwrap().reply().unwrap().atom;
    for sizes in [&[200_000, 10, 70_000, 1][..], &[100; 50], &[200_000; 20]] {
        let mut data = vec![];
        let parts: Vec<Vec<u8>> = (sizes.iter().enumerate())
            .map(|(n, size)| (0..*size).map(|i| (i * 7 + n * 31) as u8).collect::<Vec<u8>>())
            .inspect(|part| data.extend_from_slice(part))
            .collect();
        let read = paste(&mut t);
        let reads = std::thread::spawn(|| read_all(read));
        let asked = x.asked(&mut [&mut t], x.clipboard);
        // it hears when a part was taken, and gives the next; an empty one is the end
        let heard = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        x.conn.change_window_attributes(asked.requestor, &heard).unwrap();
        x.conn.change_property32(PropMode::REPLACE, asked.requestor, asked.property, incr, &[data.len() as u32]).unwrap();
        x.answered(&asked);
        for part in parts.iter().map(Vec::as_slice).chain([&[][..]]) {
            x.until(&mut [], "the part before taken", |e| match e {
                Event::PropertyNotify(p) if p.window == asked.requestor && p.state == Property::DELETE => Some(()),
                _ => None,
            });
            x.conn.change_property8(PropMode::REPLACE, asked.requestor, asked.property, asked.target, part).unwrap();
            x.conn.flush().unwrap();
        }
        let got = reads.join().unwrap();
        assert!(got == data, "{} bytes of {} arrived", got.len(), data.len());
    }
}

/// XWayland hangs while a Wayland program pastes from an X11 program and drags something in and out of an X11 window: the desktop goes
/// on, with one wait at most, and what was pasted arrives when XWayland goes on.
#[test]
fn a_paste_and_a_drag_while_xwayland_hangs_do_not_hold_up_the_desktop() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a paste and a drag while XWayland hangs");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let (x, mut t) = an_x11_copy(&comp, &display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 350));
    x11_drawn(&comp, (600, 350));
    let mut s = comp.connect();
    s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 350 300 200", id_of(&comp, "test.source")));
    // the pasting program has the keyboard, so it is still offered the copy
    comp.must(&format!("activate {}", id_of(&comp, "test.paste")));
    t.roundtrip();
    drag_from(&comp, &mut s, &sw, comp.window("test.source").unwrap().at, URI_MIME);

    let mut pasted = vec![];
    while_stopped(xwayland_of(&comp).expect("an Xwayland"), || {
        let start = Instant::now();
        for _ in 0..3 {
            pasted.push(paste(&mut t));
        }
        for _ in 0..30 {
            for over in [(700, 450), (450, 50)] {
                comp.must(&format!("pointer {} {}", over.0, over.1));
            }
        }
        s.roundtrip();
        // (a tenth of a second for every time over the window would be 3 s)
        assert!(start.elapsed() < Duration::from_secs(2), "the desktop held up for {:?}", start.elapsed());
    });
    for read in pasted {
        let asked = x.asked(&mut [&mut t, &mut s], x.clipboard);
        x.give(&asked, URI);
        assert_eq!(read_all(read), URI, "what was pasted arrived");
    }
    // and the drag comes to the X11 window again
    comp.must("pointer 700 450");
    x.message(&mut [&mut s], x.enter, "XdndEnter");
    comp.must("release");
}

/// XWayland goes away while an X11 program asks for the file a Wayland program dropped on it, before the Wayland program has
/// written it (a slow one): the drop ends, its transfer too, and the Wayland program is told the drop was cancelled (the X11
/// program will never say it finished it). The compositor and the next X11 program go on.
#[test]
fn a_drop_on_an_x11_program_ends_when_xwayland_goes_away() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drop on an X11 program when XWayland goes away");
    let (mut comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // the X11 program that takes the drop, on the right
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 100));
    // the Wayland program dragging a file, on the left: asked for the file, it keeps the pipe
    let mut s = comp.connect();
    let (_sk, _sp) = s.input();
    let sw = s.window("test.source", "Source");
    s.draw(&sw, (300, 200), 0xff0000ff);
    comp.must(&format!("place {} 50 100 300 200", id_of(&comp, "test.source")));
    s.roundtrip();
    let (si, xi) = (comp.window("test.source").unwrap(), comp.window("X11target").unwrap());
    log(|l| l.hold = true);
    drag_from(&comp, &mut s, &sw, si.at, URI_MIME);
    // over the X11 window, which takes it; let go there, and the X11 program asks for the file
    x11_drawn(&comp, xi.at);
    comp.must(&format!("pointer {} {}", xi.at.0 + 150, xi.at.1 + 100));
    let source = x.message(&mut [&mut s], x.enter, "XdndEnter")[0];
    x.message(&mut [&mut s], x.position, "XdndPosition");
    x.send(source, x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the X11 program's choice", |l| l.action == Some(DndAction::Copy));
    comp.must("release");
    let dropped = x.message(&mut [&mut s], x.drop, "XdndDrop");
    let into = x.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.selection, x.uri, into, dropped[2]).unwrap();
    x.conn.flush().unwrap();
    until(&mut [&mut s], "the dragging program asked for the file", |l| l.held.is_some());

    // XWayland goes away; then the dragging program writes the file, and hears the drop was cancelled
    let gone = kill_xwayland(&comp);
    written_after_xwayland_went_away(&mut comp, gone, URI);
    until(&mut [&mut s], "the dragging program told the drop was cancelled", |l| l.cancelled);
    assert!(!log(|l| l.finished), "the drop finished");
}

/// Minos and Settings, files dragged in and out of them (yggdrasil-ui's dnd.rs: it speaks the protocol for them, on a thread of
/// its own). YGGDRASIL_TEST_MINOS and YGGDRASIL_TEST_SETTINGS name the programs; without them these tests are skipped, unless
/// YGGDRASIL_TEST_APPS_REQUIRED is set (CI's compositor-headless job).
mod programs {
    use super::*;
    use std::path::PathBuf;

    const LONG: u64 = 60;

    /// The program under test on the left, showing a folder of files if it is Minos, and another program beside it.
    struct Stage {
        app: App,
        name: &'static str,
        bin: PathBuf,
        arg: String,
        other: Client,
        window: Window,
        bus: Bus,
        comp: Compositor,
    }

    impl Stage {
        fn new(bin: PathBuf, name: &'static str) -> Stage {
            let comp = Compositor::start(&["--size", "1920x1080"]);
            let bus = Bus::start(&comp.dir);
            let files = comp.dir.join("files");
            std::fs::create_dir(&files).unwrap();
            // (enough of them that one is under the pointer in the middle of the window)
            for n in 0..60 {
                std::fs::write(files.join(format!("file {n}.txt")), "a file").unwrap();
            }
            let arg = if name == "minos" { files.display().to_string() } else { "appearance:fonts".into() };
            let mut other = comp.connect();
            let _ = other.input();
            let window = other.window("test.other", "Other");
            other.draw(&window, (300, 200), 0xff00ff00);
            comp.must(&format!("place {} 1500 100 300 200", id_of(&comp, "test.other")));
            let app = Stage::open(&comp, &bus, &bin, name, &arg);
            Stage { app, name, bin, arg, other, window, bus, comp }
        }

        fn open(comp: &Compositor, bus: &Bus, bin: &std::path::Path, name: &str, arg: &str) -> App {
            let env = [&SOFT[..], &[("MINOS_DEBUG", "1")]].concat();
            let mut app = App::start_with(comp, bin, Some(bus), &env, &[arg]);
            wait_for(comp, &mut app, 120, name, |c| c.window(name).is_some_and(|w| w.size.0 > 0));
            comp.must(&format!("place {} 50 100 1200 760", id_of(comp, name)));
            app
        }

        fn again(&mut self) {
            self.app = Stage::open(&self.comp, &self.bus, &self.bin, self.name, &self.arg);
        }

        /// Its close button. It ends as it should, also in the middle of a drag.
        fn close(&mut self) {
            self.comp.must(&format!("close {}", id_of(&self.comp, self.name)));
            assert_eq!(self.app.wait_exit(LONG), Some(0), "{}: {}", self.name, self.app.log());
        }

        /// How often its drag and drop thread woke so far.
        fn wakes(&self) -> u64 {
            let tasks = std::fs::read_dir(format!("/proc/{}/task", self.app.child.id())).unwrap().flatten().map(|t| t.path());
            let read = |t: &PathBuf, what: &str| std::fs::read_to_string(t.join(what)).unwrap_or_default();
            let thread = tasks.into_iter().find(|t| read(t, "comm").trim() == "yggdrasil-dnd").expect("its drag and drop thread");
            let status = read(&thread, "status");
            status.lines().find_map(|l| l.strip_prefix("voluntary_ctxt_switches:")).unwrap().trim().parse().unwrap()
        }

        /// With nothing going on, the thread is not woken at all.
        fn rests(&self) {
            self.comp.must("pointer 1700 900");
            self.comp.wait(LONG, "its drag and drop thread at rest", |_| {
                let before = self.wakes();
                std::thread::sleep(Duration::from_secs(1));
                println!("{}: woke {} times in a second", self.name, self.wakes() - before);
                self.wakes() == before
            });
        }

        /// The other program drags a file over the window, which takes it.
        fn drag_in(&mut self) {
            self.other.state.button_serial = 0;
            drag_from(&self.comp, &mut self.other, &self.window, (1500, 100), URI_MIME);
            self.comp.must("pointer 650 480");
            until_in(LONG, &mut [&mut self.other], "the window takes the file", |l| l.action == Some(DndAction::Copy));
        }

        /// A file of Minos's list, dragged by hand to the other program, which is offered it.
        fn drag_out(&mut self) -> (u32, WlDataOffer) {
            self.drag_out_after(LONG)
        }

        /// The same; a press that starts no drag is tried again for this many seconds (0: the first one counts).
        fn drag_out_after(&mut self, secs: u64) -> (u32, WlDataOffer) {
            let gone = |a: &App| a.log().matches("dragging 1 item(s) out of the window").count();
            let before = gone(&self.app);
            let start = Instant::now();
            // to the window's edge, and there to and fro until Minos hands it to the compositor; once more from the start when it
            // does not (pressed before it had drawn its files, there was none under the pointer)
            'dragged: loop {
                self.comp.must("pointer 650 480");
                self.comp.must("press");
                for x in (55..650).rev().step_by(20).chain([55, 56].into_iter().cycle().take(100)) {
                    if gone(&self.app) > before {
                        break 'dragged;
                    }
                    assert!(start.elapsed() < Duration::from_secs(LONG), "no file left the window: {}", self.app.log());
                    self.comp.must(&format!("pointer {x} 480"));
                    std::thread::sleep(Duration::from_millis(20));
                }
                self.comp.must("release");
                assert!(secs > 0, "the first press started no drag: {}", self.app.log());
            }
            // (it says so just before it asks, and the compositor offers the file to who is under the pointer when that moves)
            let start = Instant::now();
            for x in [1650, 1651].into_iter().cycle() {
                self.comp.must(&format!("pointer {x} 200"));
                self.other.roundtrip();
                if log(|l| l.entered.is_some() && l.mimes.iter().any(|m| m == URI_MIME)) {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(LONG), "offered the file");
                std::thread::sleep(Duration::from_millis(20));
            }
            log(|l| l.entered.take()).unwrap()
        }
    }

    /// Files dropped on the window arrive, its thread sleeps before and after, and it closes as it should while a drop is still
    /// being read and while files are dragged over it.
    fn files_dragged_in(bin: PathBuf, name: &'static str) {
        let mut on = Stage::new(bin, name);
        on.rests();
        let file = on.comp.dir.join("dropped.txt");
        std::fs::write(&file, "dropped").unwrap();
        log(|l| l.file = Some(file.display().to_string()));
        on.drag_in();
        on.comp.must("release");
        until_in(LONG, &mut [&mut on.other], "told that it arrived", |l| l.finished);
        if name == "minos" {
            // (Settings takes fonts, and none before Heimdall's file guard has looked at it, which is not here)
            let copy = std::path::Path::new(&on.arg).join("dropped.txt");
            on.comp.wait(LONG, "the file in the folder", |_| std::fs::read(&copy).is_ok_and(|read| read == b"dropped"));
        }
        on.rests();

        // the other program is slow to write its list, and the window closes
        log(|l| *l = Log { hold: true, ..Default::default() });
        on.drag_in();
        on.comp.must("release");
        until_in(LONG, &mut [&mut on.other], "asked for its file", |l| l.held.is_some());
        on.close();
        until_in(LONG, &mut [&mut on.other], "told that its file was not taken", |l| l.cancelled);
        assert!(!log(|l| l.finished));

        // files over the window, and it closes; the drag goes on without it (the compositor looks for the window under the pointer
        // when that moves)
        log(|l| *l = Log::default());
        on.again();
        on.drag_in();
        on.close();
        assert!(!log(|l| l.cancelled), "still dragged");
        on.comp.must("pointer 650 900");
        on.comp.must("release");
        until_in(LONG, &mut [&mut on.other], "told that nobody took it", |l| l.cancelled);
    }

    #[test]
    fn files_dragged_into_minos_arrive() {
        let Some(minos) = program("YGGDRASIL_TEST_MINOS") else { return };
        let _l = limit(600, "files into Minos");
        files_dragged_in(minos, "minos");
    }

    #[test]
    fn files_dragged_into_settings_arrive() {
        let Some(settings) = program("YGGDRASIL_TEST_SETTINGS") else { return };
        let _l = limit(600, "files into Settings");
        files_dragged_in(settings, "yggdrasil-settings");
    }

    #[test]
    fn a_file_dragged_out_of_minos_arrives() {
        let Some(minos) = program("YGGDRASIL_TEST_MINOS") else { return };
        let _l = limit(600, "a file out of Minos");
        let mut on = Stage::new(minos, "minos");
        let _device = data_device(&mut on.other);
        let (serial, offer) = on.drag_out();
        offer.accept(serial, Some(URI_MIME.into()));
        offer.set_actions(DndAction::Copy, DndAction::Copy);
        on.other.roundtrip();
        on.comp.must("release");
        until_in(LONG, &mut [&mut on.other], "the drop", |l| l.dropped);
        let (mut read, write) = std::io::pipe().unwrap();
        offer.receive(URI_MIME.into(), write.as_fd());
        drop(write);
        on.other.roundtrip();
        let mut got = String::new();
        read.read_to_string(&mut got).unwrap();
        assert!(got.starts_with(&format!("file://{}/file%20", on.arg)) && got.ends_with(".txt\r\n"), "{got:?}");
        offer.finish();
        offer.destroy();
        on.other.roundtrip();

        // the next one starts at once, with no click in between (YGG-653), and so does the one after a drag given up over nothing
        for _ in 0..2 {
            log(|l| *l = Log::default());
            let (_, offer) = on.drag_out_after(0);
            on.comp.must("pointer 1700 900");
            on.comp.must("release");
            until_in(LONG, &mut [&mut on.other], "the drag gone", |l| l.left);
            offer.destroy();
            on.other.roundtrip();
        }
        on.rests();
        on.close();

        // Minos closes with its file over the other window: the drag ends as the pointer moves on, and the mouse is free again
        log(|l| *l = Log::default());
        on.again();
        on.drag_out();
        on.close();
        on.comp.must("pointer 1660 210");
        until_in(LONG, &mut [&mut on.other], "the drag gone", |l| l.left);
        on.comp.must("release");
        on.other.state.button_serial = 0;
        on.comp.must("click");
        on.other.until("a click on the other window", |st| st.button_serial != 0);
    }
}
