//! The pen through tablet-v2 (src/pen.rs), with the headless backend's pen (`pen-in`, `pen-move`, `pen-down`, `pen-up`,
//! `pen-button`, `pen-out`, `pen-unplug`): a program that took tablet-v2 hears the pen as a pen (its type, the eraser end,
//! proximity, motion, pressure and tilt, the tip, its buttons, frames) and nothing of it as the pointer, and can set the pen's
//! look while it is over it; a program that did not hears it as the pointer (the tip the left button, the side buttons the
//! right and middle ones), and so do the compositor's own parts; the pen goes from one to the other as it moves, and as what is
//! under it changes.
//!
//! What a program does with a button held it does with the tip on the glass: it moves and resizes its window, opens a menu, gets
//! and gives the clipboard, and drags: inside itself, to another program, to and from an X11 one (as tests/dnd.rs does with the
//! mouse and a finger). A drag ends without a drop when the pen is taken away or its program is gone, and a window that goes as it
//! is pressed is let go. X11 programs hear the pen from XWayland, which takes tablet-v2. The lock screen, a dark screen, the
//! mouse and a finger beside the pen are here too. The X11 tests are skipped where XWayland is not installed.

mod common;

use std::io::Read;
use std::os::fd::AsFd;
use std::time::Duration;

use common::dnd::*;
use common::*;
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;
use wayland_protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::ZwpTabletManagerV2,
    zwp_tablet_seat_v2::{self, ZwpTabletSeatV2},
    zwp_tablet_tool_v2::{self, ZwpTabletToolV2},
    zwp_tablet_v2::ZwpTabletV2,
};
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{Anchor as PopupAnchor, Gravity, XdgPositioner};
use wayland_protocols::xdg::shell::client::xdg_toplevel::ResizeEdge;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass};
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

const BLUE: u32 = 0xff0000ff;
const GREEN: u32 = 0xff00ff00;
const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const BTN_STYLUS: u32 = 0x14b;

wayland_client::delegate_noop!(State: ignore ZwpTabletManagerV2);
wayland_client::delegate_noop!(State: ignore ZwpTabletV2);

impl Dispatch<ZwpTabletSeatV2, ()> for State {
    fn event(_: &mut Self, _: &ZwpTabletSeatV2, _: zwp_tablet_seat_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}

    event_created_child!(State, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
    ]);
}

impl Dispatch<ZwpTabletToolV2, ()> for State {
    fn event(st: &mut Self, tool: &ZwpTabletToolV2, event: zwp_tablet_tool_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use zwp_tablet_tool_v2::Event as E;
        let what = match event {
            E::Type { tool_type } => {
                let t = match tool_type {
                    WEnum::Value(zwp_tablet_tool_v2::Type::Pen) => "pen",
                    WEnum::Value(zwp_tablet_tool_v2::Type::Eraser) => "eraser",
                    _ => "other",
                };
                st.pen_types.insert(tool.id(), t.to_string());
                return;
            }
            E::Removed => {
                st.pen_types.remove(&tool.id());
                return;
            }
            E::ProximityIn { serial, surface, .. } => {
                st.pen_serial = serial;
                st.pen_on = Some(surface.id());
                "proximity_in".to_string()
            }
            E::ProximityOut => {
                st.pen_on = None;
                "proximity_out".into()
            }
            E::Down { serial } => {
                st.pen_down_serial = serial;
                "down".to_string()
            }
            E::Up => "up".into(),
            E::Motion { x, y } => format!("motion {x:.0} {y:.0}"),
            E::Pressure { pressure } => format!("pressure {pressure}"),
            E::Distance { distance } => format!("distance {distance}"),
            E::Tilt { tilt_x, tilt_y } => format!("tilt {tilt_x:.0} {tilt_y:.0}"),
            E::Button { button, state, .. } => {
                let pressed = matches!(state, WEnum::Value(zwp_tablet_tool_v2::ButtonState::Pressed));
                format!("button {button:#x} {}", if pressed { "pressed" } else { "released" })
            }
            E::Frame { .. } => "frame".into(),
            _ => return,
        };
        let kind = st.pen_types.get(&tool.id()).cloned().unwrap_or_else(|| "?".into());
        st.pen.push(format!("{kind} {what}"));
    }
}

impl Dispatch<XdgPopup, usize> for State {
    fn event(_: &mut Self, _: &XdgPopup, _: xdg_popup::Event, _: &usize, _: &Connection, _: &QueueHandle<Self>) {}
}

/// A program that takes tablet-v2 (binds the manager and asks for the seat's tablet seat, as GTK and Qt do).
fn take_tablet(c: &mut Client) -> ZwpTabletSeatV2 {
    let mgr: ZwpTabletManagerV2 = c.globals.bind(&c.qh, 1..=1, ()).expect("zwp_tablet_manager_v2");
    let seat = mgr.get_tablet_seat(&c.seat, &c.qh, ());
    c.roundtrip();
    seat
}

/// What the program heard of the pen since the last call (and the log emptied).
fn heard(c: &mut Client) -> Vec<String> {
    c.roundtrip();
    std::mem::take(&mut c.state.pen)
}

/// A program with a window of one colour at `at` (300x200), its keyboard and pointer taken, and what it dragged or was offered.
fn program(comp: &Compositor, app_id: &str, argb: u32, at: (i32, i32)) -> (Client, Window) {
    let mut c = comp.connect();
    let _ = c.input();
    let w = c.window(app_id, app_id);
    c.draw(&w, (300, 200), argb);
    comp.must(&format!("place {} {} {} 300 200", id_of(comp, app_id), at.0, at.1));
    c.roundtrip();
    assert_eq!(comp.window(app_id).unwrap().at, at, "{app_id} where it was placed");
    (c, w)
}

/// The same, taking tablet-v2 as well.
fn pen_program(comp: &Compositor, app_id: &str, argb: u32, at: (i32, i32)) -> (Client, Window) {
    let (mut c, w) = program(comp, app_id, argb, at);
    take_tablet(&mut c);
    (c, w)
}

/// The pen comes near at `at`, over a program that takes it, and its tip goes down there: that press's serial.
fn tip_down(comp: &Compositor, c: &mut Client, at: (i32, i32)) -> u32 {
    comp.must(&format!("pen-in {} {}", at.0, at.1));
    c.state.pen_down_serial = 0;
    comp.must("pen-down");
    c.until("the tip down", |st| st.pen_down_serial != 0);
    c.state.pen_down_serial
}

/// The program hides the pen, as a drawing program does over its canvas.
fn hide_pen(c: &mut Client) {
    let tool = c.state.pen_types.keys().next().cloned().expect("a pen");
    ZwpTabletToolV2::from_id(&c.conn, tool).unwrap().set_cursor(c.state.pen_serial, None, 0, 0);
    c.roundtrip();
}

/// How the pointer looks: the shape's name.
fn look(comp: &Compositor) -> String {
    comp.must("pointer-look")[0].rsplit('\t').next().unwrap().to_string()
}

fn no_pointer(c: &Client) {
    assert!(c.state.buttons.is_empty(), "no pointer button: {:?}", c.state.buttons);
    assert_eq!(c.state.pointer_on, None, "nor the pointer itself");
}

#[test]
fn a_tablet_v2_program_hears_the_pen_as_a_pen() {
    let _l = limit(60, "the pen through tablet-v2");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut d, dw) = pen_program(&comp, "test.other", GREEN, (600, 100));
    let (mut c, _w) = pen_program(&comp, "test.draw", BLUE, (100, 100));

    // the pen comes near over the window: the program is told of the tool (a pen), then it came in, where, and a frame
    comp.must("pen-in 150 140");
    let ev = heard(&mut c);
    assert_eq!(ev, ["pen proximity_in", "pen motion 50 40", "pen distance 6553", "pen frame"], "{ev:?}");
    assert_eq!(c.state.pen_types.values().collect::<Vec<_>>(), ["pen"], "one tool, a pen");

    // it moves pressing a little, tilted: motion, pressure (0 to 65535) and tilt (degrees) in one frame
    comp.must("pen-move 160 145 0.5 10 -20");
    let ev = heard(&mut c);
    assert_eq!(ev, ["pen motion 60 45", "pen pressure 32767", "pen tilt 10 -20", "pen frame"], "{ev:?}");

    // the tip touches the glass (how hard is in the same frame), a side button goes down and up, the tip lifts
    comp.must("pen-down 0.25");
    let ev = heard(&mut c);
    assert_eq!(ev, ["pen pressure 16383", "pen down", "pen frame"], "{ev:?}");
    for (does, done) in [("press", "pressed"), ("release", "released")] {
        comp.must(&format!("pen-button 1 {does}"));
        let ev = heard(&mut c);
        assert_eq!(ev, [&format!("pen button {BTN_STYLUS:#x} {done}"), "pen frame"], "{ev:?}");
    }
    comp.must("pen-up");
    let ev = heard(&mut c);
    // (Smithay tells the program again where the tool is as the tip's grab ends)
    assert_eq!(ev, ["pen pressure 0", "pen up", "pen motion 60 45", "pen frame"], "{ev:?}");
    // the tip gave the window the keyboard, as a click does
    assert_eq!(comp.focus(), "window\ttest.draw\ttest.draw");

    // the program sets the pen's look (hidden, as a drawing program does over its canvas): the pointer shows it
    hide_pen(&mut c);
    assert_eq!(comp.must("pointer-look"), ["hidden\tprogram"]);
    no_pointer(&c);
    // over another program that takes the pen it is the arrow until that one sets it
    comp.must("pen-move 700 200");
    d.until("the pen in the other program", |st| st.pen_on == Some(dw.surface.id()));
    assert_eq!(look(&comp), "default");
    comp.must("pen-move 160 145");
    heard(&mut c);

    // the pen goes away: out, and the pointer has its arrow again, and is where the pen was
    comp.must("pen-out");
    let ev = heard(&mut c);
    assert_eq!(ev, ["pen proximity_out", "pen frame"], "{ev:?}");
    assert_eq!(look(&comp), "default");
    c.until("the pointer in the window", |st| st.pointer_at == (60.0, 45.0));

    // the eraser end is a tool of its own, of type eraser
    comp.must("pen-in 180 180 eraser");
    comp.must("pen-move 181 180 0.75");
    comp.must("pen-down");
    let ev = heard(&mut c);
    assert_eq!(ev[..4], ["eraser proximity_in", "eraser motion 80 80", "eraser distance 6553", "eraser frame"], "{ev:?}");
    assert_eq!(ev[4..7], ["eraser motion 81 80", "eraser pressure 49151", "eraser frame"], "{ev:?}");
    assert!(ev[7..].contains(&"eraser down".to_string()), "{ev:?}");
    let mut types: Vec<_> = c.state.pen_types.values().cloned().collect();
    types.sort();
    assert_eq!(types, ["eraser", "pen"]);
    no_pointer(&c);
    // the tablet is unplugged: its tools go with it
    comp.must("pen-unplug");
    c.until("no tools", |st| st.pen_types.is_empty());
}

/// The look a program gave the pen (hidden, over a canvas) is only for its own window: the arrow is back once the pen is over a
/// program that takes no pen or over the background, goes away, or the mouse goes there.
#[test]
fn the_look_a_program_gave_the_pen_stays_with_it() {
    let _l = limit(60, "the pen's look elsewhere");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, w) = pen_program(&comp, "test.draw", BLUE, (50, 100));
    let (_d, _dw) = program(&comp, "test.plain", GREEN, (600, 100));
    for goes in ["pen-move 700 200", "pen-move 500 500", "pointer 700 200", "pointer 500 500", "pen-out", "pen-unplug"] {
        comp.must("pen-in 100 150");
        c.until("the pen", |st| st.pen_on == Some(w.surface.id()));
        hide_pen(&mut c);
        assert_eq!(comp.must("pointer-look"), ["hidden\tprogram"]);
        comp.must(goes);
        assert_eq!(look(&comp), "default", "{goes}");
        // (the pen goes, if it has not)
        let _ = comp.ctl("pen-out");
        c.until("the pen gone", |st| st.pen_on.is_none());
    }
    // also while a finger is down, when the pointer is told nothing of what is under it
    comp.must("touch-down 0 500 500");
    comp.must("pen-in 100 150");
    c.until("the pen", |st| st.pen_on == Some(w.surface.id()));
    hide_pen(&mut c);
    assert_eq!(comp.must("pointer-look"), ["hidden\tprogram"]);
    comp.must("pen-out");
    assert_eq!(look(&comp), "default", "pen-out beside a finger");
}

#[test]
fn a_program_without_tablet_v2_gets_the_pen_as_the_pointer() {
    let _l = limit(60, "the pen as the pointer");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut a, aw) = program(&comp, "test.plain", GREEN, (50, 100));
    let (mut b, _bw) = pen_program(&comp, "test.draw", BLUE, (550, 100));

    // over A, which did not take tablet-v2: the pen moves the pointer, the tip is the left button, the first side button the
    // right one
    comp.must("pen-in 80 120");
    a.until("the pointer in A", |st| st.pointer_on == Some(aw.surface.id()));
    comp.must("pen-move 90 125 0.5");
    a.until("the pointer moved", |st| st.pointer_at == (40.0, 25.0));
    comp.must("pen-down");
    comp.must("pen-up");
    comp.must("pen-button 1 press");
    comp.must("pen-button 1 release");
    a.until("two presses", |st| st.released.len() == 2);
    assert_eq!(a.state.buttons, [LEFT, RIGHT]);
    assert_eq!(comp.must("cursor"), ["90 125"]);
    assert!(heard(&mut b).is_empty(), "B heard nothing of the pen over A");

    // across to B, which took it: A sees the pointer leave, B hears the pen come in (and not the pointer)
    comp.must("pen-move 560 110");
    a.until("the pointer left A", |st| st.pointer_on.is_none());
    let ev = heard(&mut b);
    assert_eq!(ev, ["pen proximity_in", "pen motion 10 10", "pen frame"], "{ev:?}");
    no_pointer(&b);
    // and back: B told the pen left, A has the pointer again
    comp.must("pen-move 110 160");
    let ev = heard(&mut b);
    assert_eq!(ev, ["pen proximity_out", "pen frame"], "{ev:?}");
    a.until("the pointer back in A", |st| st.pointer_on == Some(aw.surface.id()) && st.pointer_at == (60.0, 60.0));

    // a stroke begun on A stays A's (the pointer's) even across B, until the tip lifts; the pen is then B's
    comp.must("pen-down");
    comp.must("pen-move 570 120");
    a.until("the third press, and where the pen went", |st| st.buttons.len() == 3 && st.pointer_at == (520.0, 20.0));
    assert!(heard(&mut b).is_empty(), "B heard nothing of a stroke begun on A");
    comp.must("pen-up");
    a.until("the lift, and the pointer gone", |st| st.released.len() == 3 && st.pointer_on.is_none());
    b.until("the pen in B", |st| st.pen.iter().any(|e| e == "pen frame"));
    let ev = heard(&mut b);
    assert_eq!(ev, ["pen proximity_in", "pen motion 20 20", "pen frame"], "{ev:?}");

    // one begun on B stays B's across A, which hears nothing of it before the lift
    comp.must("pen-down");
    comp.must("pen-move 110 160 0.5");
    let ev = heard(&mut b);
    assert!(ev.iter().any(|e| e == "pen motion -440 60") && !ev.iter().any(|e| e.contains("proximity")), "{ev:?}");
    a.roundtrip();
    assert_eq!(a.state.pointer_on, None, "A has nothing of a stroke begun on B");
    comp.must("pen-up");
    a.until("the pointer in A", |st| st.pointer_on == Some(aw.surface.id()) && st.pointer_at == (60.0, 60.0));
    assert_eq!(a.state.buttons.len(), 3, "and no press");
    // the tip goes down on B, then a side button too, and lifts first, over A: the button is still B's until it is let go as well
    comp.must("pen-move 560 110");
    comp.must("pen-down");
    comp.must("pen-button 1 press");
    heard(&mut b);
    comp.must("pen-move 110 160");
    comp.must("pen-up");
    let ev = heard(&mut b);
    assert!(ev.contains(&"pen up".into()) && !ev.contains(&"pen proximity_out".into()), "{ev:?}");
    comp.must("pen-button 1 release");
    a.until("the pointer in A", |st| st.pointer_on == Some(aw.surface.id()));
    let ev = heard(&mut b);
    assert_eq!(ev[..2], [&format!("pen button {BTN_STYLUS:#x} released"), "pen frame"], "{ev:?}");
    assert_eq!(a.state.buttons.len(), 3, "and no press for A");
    // taken away with the tip down on A, the button does not stay down behind it
    comp.must("pen-down");
    a.until("the fourth press", |st| st.buttons.len() == 4);
    comp.must("pen-unplug");
    a.until("let go", |st| st.released.len() == 4);
    // nor does a side button's
    comp.must("pen-in 110 160");
    comp.must("pen-button 1 press");
    a.until("the fifth press", |st| st.buttons.len() == 5);
    comp.must("pen-out");
    a.until("let go", |st| st.released.len() == 5);
    assert_eq!((a.state.buttons[4], a.state.released[4]), (RIGHT, RIGHT));
}

/// A side button of the pen gives the keyboard to the window it is on, as the tip does. Its press and its end are input, as is the
/// pen's leaving: the idle time starts over.
#[test]
fn a_side_button_gives_the_keyboard_and_is_input() {
    let _l = limit(60, "a side button and the keyboard");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, w) = pen_program(&comp, "test.draw", BLUE, (100, 100));
    let (_d, _dw) = pen_program(&comp, "test.other", GREEN, (600, 100));
    assert_eq!(comp.focus(), "window\ttest.other\ttest.other");
    let notifier: ExtIdleNotifierV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("ext-idle-notify");
    comp.must("pen-in 150 140");
    let _n = notifier.get_idle_notification(300, &c.seat, &c.qh, 0);
    for (n, does) in (1..).zip(["pen-button 1 press", "pen-button 1 release", "pen-out"]) {
        c.until("idle", |s| s.idled.get(&0) == Some(&n));
        comp.must(does);
        c.until(does, |s| s.resumed.get(&0) == Some(&n));
        assert_eq!(comp.focus(), "window\ttest.draw\ttest.draw", "{does}");
    }
    assert_eq!(c.state.kb_focus, Some(w.surface.id()));
}

/// With the window switcher open (Alt+Tab) the pen is the pointer: a tap on a window's card brings that window to the front, as a
/// click does, and no program hears it, though its window is under the card. Once the switcher is closed the pen is a pen again.
#[test]
fn a_tap_with_the_window_switcher_open_picks_a_window() {
    let _l = limit(60, "the pen in the switcher");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut b, bw) = pen_program(&comp, "test.other", GREEN, (400, 200));
    let (mut a, aw) = pen_program(&comp, "test.draw", BLUE, (300, 200));
    comp.must("pen-in 350 250");
    a.until("the pen", |st| st.pen_on == Some(aw.surface.id()));
    comp.must("key-down alt");
    comp.must("key Tab");
    a.until("the pen gone", |st| st.pen_on.is_none());
    let cards = comp.must("switcher");
    let card = cards.iter().map(|l| l.split('\t').collect::<Vec<_>>()).find(|c| c[1] == "test.other").expect("its card");
    let ((x, y), (w, h)) = (pair(card[2], ','), pair(card[3], 'x'));
    comp.must(&format!("pen-move {} {}", x + w / 2, y + h / 2));
    comp.must("pen-down");
    comp.must("pen-up");
    assert!(comp.must("switcher").is_empty(), "the tap closed it");
    comp.must("key-up alt");
    assert_eq!(comp.focus(), "window\ttest.other\ttest.other");
    comp.must("pen-move 650 350");
    b.until("the pen", |st| st.pen_on == Some(bw.surface.id()));
    for c in [&mut a, &mut b] {
        let ev = heard(c);
        assert!(!ev.iter().any(|e| e == "pen down" || e == "pen up") && c.state.buttons.is_empty(), "{ev:?} {:?}", c.state.buttons);
    }
}

/// A program asks to move and to resize its window with the serial of the pen's tip, as with a button's: the window follows the
/// pen until the tip lifts or the pen is taken away. Another program asking with that serial moves nothing.
#[test]
fn a_program_moves_and_resizes_its_window_with_the_pens_tip() {
    let _l = limit(60, "moving with the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut b, bw) = program(&comp, "test.other", GREEN, (600, 300));
    let (mut c, w) = pen_program(&comp, "test.draw", BLUE, (100, 100));
    let at = |comp: &Compositor| comp.window("test.draw").unwrap().at;

    // the program's own title bar held with the tip: another program asks to move its window with that press
    let serial = tip_down(&comp, &mut c, (150, 110));
    bw.toplevel._move(&b.seat, serial);
    b.roundtrip();
    comp.must("pen-move 160 110");
    assert_eq!(comp.window("test.other").unwrap().at, (600, 300), "the other program's window stays");
    comp.must("pen-move 150 110");
    heard(&mut c);
    // the program asks itself: its window follows the pen
    w.toplevel._move(&c.seat, serial);
    c.roundtrip();
    comp.must("pen-move 250 160");
    assert_eq!(at(&comp), (200, 150), "the window follows the pen");
    // the program was told the pen left when the move began, and heard nothing more of it
    let ev = heard(&mut c);
    assert_eq!(ev, ["pen pressure 0", "pen up", "pen proximity_out", "pen frame"], "{ev:?}");
    // the tip lifts: the move ends, and the pen is the program's again where it is
    comp.must("pen-up");
    comp.must("pen-move 251 160");
    assert_eq!(at(&comp), (200, 150), "the window stays");
    c.until("the pen back in", |st| st.pen_on == Some(w.surface.id()));
    comp.must("pen-out");

    // a resize from the bottom right corner, the arrows for it meanwhile
    let serial = tip_down(&comp, &mut c, (490, 340));
    w.toplevel.resize(&c.seat, serial, ResizeEdge::BottomRight);
    c.roundtrip();
    comp.must("pen-move 530 360");
    c.until("the size the pen gives it", |st| st.wins[w.index].size == (340, 220));
    assert_eq!(look(&comp), "se-resize");
    comp.must("pen-up");
    comp.must("pen-out");

    // the pen is taken away in the middle of a move: the window stays where it is, and follows the pen's next stroke no more
    let serial = tip_down(&comp, &mut c, (250, 160));
    w.toplevel._move(&c.seat, serial);
    c.roundtrip();
    comp.must("pen-move 260 170");
    comp.must("pen-unplug");
    assert_eq!(at(&comp), (210, 160));
    heard(&mut c);
    tip_down(&comp, &mut c, (300, 200));
    comp.must("pen-move 350 250");
    assert_eq!(at(&comp), (210, 160), "the window stays");
    assert!(heard(&mut c).contains(&"pen motion 140 90".into()), "the program has the pen");
}

/// Super and the pen moves a window as Super and the mouse does, also one whose program takes the pen, and the compositor's own
/// resize grip outside a window is the pen's as well: the program hears nothing of either.
#[test]
fn the_compositors_own_moves_and_grips_take_the_pen() {
    let _l = limit(60, "the compositor's parts and the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, w) = pen_program(&comp, "test.draw", BLUE, (100, 100));
    comp.must("key-down super");
    comp.must("pen-in 200 200");
    comp.must("pen-down");
    comp.must("pen-move 230 240");
    comp.must("pen-up");
    assert_eq!(comp.window("test.draw").unwrap().at, (130, 140), "Super and the pen move the window");
    let ev = heard(&mut c);
    assert!(ev.is_empty(), "the program hears nothing of it: {ev:?}");
    comp.must("key-up super");
    // 3 pixels right of the window
    comp.must("pen-move 433 240");
    assert_eq!(look(&comp), "e-resize");
    comp.must("pen-down");
    comp.must("pen-move 463 240");
    c.until("30 pixels wider", |st| st.wins[w.index].size == (330, 200));
    comp.must("pen-up");
    assert!(!heard(&mut c).contains(&"pen down".into()), "no press for the program");
}

/// A menu (xdg_popup) the program opens with the tip's serial, as with a button's: it shows, the pen on it is the menu's, and a tap
/// elsewhere is what is there's: in the program's own window its own, and in another program's that one's, with the keyboard, by
/// which the program with the menu knows to close it (toolkits do; the compositor has no menu grab, for the mouse neither).
#[test]
fn a_menu_opened_with_the_pen_goes_with_a_tap_elsewhere() {
    let _l = limit(60, "a menu opened with the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut b, bw) = pen_program(&comp, "test.other", GREEN, (600, 300));
    let (mut c, w) = pen_program(&comp, "test.draw", BLUE, (100, 100));
    let serial = tip_down(&comp, &mut c, (150, 140));
    c.until("the keyboard", |st| st.kb_focus == Some(w.surface.id()));
    let index = c.state.wins.len();
    c.state.wins.push(Win::default());
    let surface = c.compositor.create_surface(&c.qh, ());
    let xdg = c.wm_base.get_xdg_surface(&surface, &c.qh, index);
    let pos: XdgPositioner = c.wm_base.create_positioner(&c.qh, ());
    pos.set_size(120, 80);
    pos.set_anchor_rect(60, 50, 1, 1);
    pos.set_anchor(PopupAnchor::TopLeft);
    pos.set_gravity(Gravity::BottomRight);
    let popup = xdg.get_popup(Some(&w.xdg), &pos, &c.qh, index);
    popup.grab(&c.seat, serial);
    surface.commit();
    c.until("the menu's configure", |st| st.wins[index].configured);
    let buf = c.buffer(120, 80, 0xffff00ff);
    surface.attach(Some(&buf), 0, 0);
    surface.damage_buffer(0, 0, 120, 80);
    surface.commit();
    c.roundtrip();
    comp.wait(5, "the menu shown", |c| c.screenshot("HEADLESS-1").at(200, 190) == (255, 0, 255));

    // the tip lifts and taps an entry: the menu's own surface hears it
    comp.must("pen-up");
    comp.must("pen-move 200 190");
    comp.must("pen-down");
    comp.must("pen-up");
    c.until("the pen on the menu", |st| st.pen_on == Some(surface.id()));
    assert!(heard(&mut c).contains(&"pen motion 40 40".into()), "at its place in the menu");
    assert_eq!(c.state.kb_focus, Some(w.surface.id()), "the keyboard as it was");
    // a tap beside it in the program's window: that surface's
    comp.must("pen-move 350 280");
    comp.must("pen-down");
    c.until("the pen on the window", |st| st.pen_on == Some(w.surface.id()));
    comp.must("pen-up");
    heard(&mut c);
    // and one on another program: it hears it and has the keyboard, and the first one closes its menu
    comp.must("pen-move 700 400");
    comp.must("pen-down");
    b.until("the tap and the keyboard", |st| st.pen_on == Some(bw.surface.id()) && st.kb_focus == Some(bw.surface.id()));
    assert!(heard(&mut b).contains(&"pen down".into()));
    c.until("the keyboard gone", |st| st.kb_focus.is_none());
    popup.destroy();
    xdg.destroy();
    surface.destroy();
    c.roundtrip();
    comp.wait(5, "the menu gone", |c| c.screenshot("HEADLESS-1").at(200, 190) == (0, 0, 255));
    assert_eq!(heard(&mut c), ["pen proximity_out", "pen frame"], "nothing more of the pen for the first one");
}

/// Ctrl held for a press of the pen (to pick one more thing) is not a tap of Ctrl on its own, which is Find my mouse. (The mouse's
/// and a finger's: tests/keys.rs.)
#[test]
fn ctrl_held_for_a_press_of_the_pen_is_no_tap_of_ctrl() {
    let _l = limit(60, "Ctrl and the pen");
    // (the shortcuts' programs are not there: the log names each that was to start)
    let comp = Compositor::start_env(&["--size", "1000x600"], &[("PATH", "/nowhere")], |_| {});
    let (mut c, _w) = pen_program(&comp, "test.draw", BLUE, (100, 100));
    comp.must("pen-in 150 140");
    let side = format!("pen button {BTN_STYLUS:#x} pressed");
    for (press, release, pressed) in [("pen-down", "pen-up", "pen down"), ("pen-button 1 press", "pen-button 1 release", side.as_str())] {
        let from = comp.log_len();
        comp.must("key-down ctrl");
        comp.must(press);
        comp.must(release);
        comp.must("key-up ctrl");
        assert!(heard(&mut c).iter().any(|e| e == pressed), "{press} heard as the pen's");
        comp.must("key super+e");
        comp.wait(5, "what Super+E starts", |c| c.logged(from, "minos"));
        assert!(!comp.logged(from, "yggdrasil-panelctl"), "{press}: Ctrl alone was tapped\n{}", comp.log_tail(5));
    }
    let from = comp.log_len();
    comp.must("key ctrl");
    comp.wait(5, "what a tap of Ctrl starts", |c| c.logged(from, "yggdrasil-panelctl"));
}

/// A program's window (a menu, a dialog) goes as it is pressed, with the tip or a side button still down on it: the program is
/// told that it was let go and that the pen left, so its next press counts. The program behind hears neither.
#[test]
fn a_window_that_goes_as_it_is_pressed_is_let_go() {
    let _l = limit(60, "a window goes under the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut b, bw) = pen_program(&comp, "test.other", GREEN, (600, 300));
    let (mut c, w) = pen_program(&comp, "test.draw", BLUE, (50, 50));
    let button = |does: &str| format!("pen button {BTN_STYLUS:#x} {does}");
    let tip = ("pen-down", "pen-up", "pen down".to_string(), vec!["pen pressure 0".into(), "pen up".into()]);
    let side = ("pen-button 1 press", "pen-button 1 release", button("pressed"), vec![button("released")]);
    for (press, release, pressed, let_go) in [tip, side] {
        let menu = c.window("test.menu", "test.menu");
        c.draw(&menu, (300, 200), RED);
        comp.must(&format!("place {} 600 300 300 200", id_of(&comp, "test.menu")));
        comp.must("pen-in 700 400");
        comp.must(press);
        c.until("the press on the menu", |st| st.pen_on == Some(menu.surface.id()) && st.pen.contains(&pressed));
        heard(&mut c);
        menu.toplevel.destroy();
        menu.xdg.destroy();
        menu.surface.destroy();
        c.roundtrip();
        comp.wait(5, "the menu gone", |c| c.window("test.menu").is_none());
        comp.must("pen-move 710 400");
        let ev = heard(&mut c);
        let left: Vec<String> = let_go.into_iter().chain(["pen proximity_out".into(), "pen frame".into()]).collect();
        assert_eq!(ev, left, "{press}: let go, and the pen gone");
        assert!(heard(&mut b).is_empty(), "{press}: nothing of it for the program behind");
        comp.must(release);
        b.until("the pen on the program behind", |st| st.pen_on == Some(bw.surface.id()));
        let ev = heard(&mut b);
        assert_eq!(ev, ["pen proximity_in", "pen motion 110 100", "pen frame"], "{press}: nor its end");
        // the program's next press, on its other window
        comp.must("pen-move 100 100");
        comp.must(press);
        c.until("the next press", |st| st.pen_on == Some(w.surface.id()) && st.pen.contains(&pressed));
        comp.must("pen-out");
        heard(&mut c);
        heard(&mut b);
    }
}

/// The clipboard is for the program with the keyboard, which the pen's tap gives as a click does: one program copies with the tip's
/// serial, and the other is offered it once it is tapped.
#[test]
fn a_program_pastes_what_another_copied_after_a_tap_of_the_pen() {
    let _l = limit(60, "the clipboard and the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut b, _bw) = pen_program(&comp, "test.other", GREEN, (600, 300));
    let _bdev = data_device(&mut b);
    let (mut a, _aw) = pen_program(&comp, "test.draw", BLUE, (100, 100));
    let serial = tip_down(&comp, &mut a, (150, 140));
    let m: WlDataDeviceManager = a.globals.bind(&a.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device = m.get_data_device(&a.seat, &a.qh, ());
    let source = m.create_data_source(&a.qh, Dragged);
    source.offer(MIME.into());
    device.set_selection(Some(&source), serial);
    a.roundtrip();
    b.roundtrip();
    assert!(log(|l| l.clipboard.is_none()), "nothing for a program without the keyboard");
    comp.must("pen-up");
    comp.must("pen-move 700 400");
    comp.must("pen-down");
    until(&mut [&mut a, &mut b], "the clipboard offered", |l| l.clipboard.is_some());
    let (read, write) = std::io::pipe().unwrap();
    log(|l| l.clipboard.as_ref().unwrap().receive(MIME.into(), write.as_fd()));
    drop(write);
    until(&mut [&mut a, &mut b], "the first program asked for it", |l| l.sent > 0);
    assert_eq!(read_all(read), WORDS);
}

/// The drag over the receiving program `t`: it is offered the text, takes it as a copy, and once the tip has lifted it reads it;
/// the dragging program is told the drop finished.
fn dropped_on(comp: &Compositor, programs: &mut [&mut Client]) {
    until(programs, "the receiver offered the drag", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == MIME));
    let (serial, offer) = log(|l| l.entered.clone()).unwrap();
    offer.accept(serial, Some(MIME.into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    until(programs, "the dragging program told the choice", |l| l.action == Some(DndAction::Copy));
    comp.must("pen-up");
    until(programs, "the drop", |l| l.dropped);
    let (mut read, write) = std::io::pipe().unwrap();
    offer.receive(MIME.into(), write.as_fd());
    drop(write);
    until(programs, "the dragging program asked for the text", |l| l.sent > 0);
    let mut got = vec![];
    read.read_to_end(&mut got).unwrap();
    assert_eq!(got, WORDS, "what was dropped arrived");
    offer.finish();
    until(programs, "the dragging program told the drop finished", |l| l.finished);
    assert!(!log(|l| l.cancelled), "not cancelled");
}

/// A program that hears the pen itself drags with the tip down on its window, as GTK's do: to another place of its own window,
/// and to another program. The drag's picture is at the pen and the pointer a closed hand; the programs are told of the drag and
/// hear nothing of the pen while it lasts; when the tip lifts the drop arrives, and the pen is again who's is under it.
#[test]
fn what_the_pen_drags_arrives_in_the_program_itself_and_in_another_one() {
    let _l = limit(60, "drags with the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut s, sw) = pen_program(&comp, "test.source", BLUE, (50, 100));
    let sdev = data_device(&mut s);
    let serial = tip_down(&comp, &mut s, (100, 150));
    heard(&mut s);
    let picture = icon(&s, RED);
    start_drag(&mut s, &sw, MIME, serial, Some(&picture));
    assert_eq!(icon_at(&comp, RGB_RED), Some((100, 150)), "the picture at the pen");
    assert_eq!(look(&comp), "grabbing");
    comp.must("pen-move 200 200");
    assert_eq!(icon_at(&comp, RGB_RED), Some((200, 200)), "the picture goes with the pen");
    assert_eq!(look(&comp), "grabbing", "the closed hand over a window too");
    picture.offset(20, 10);
    picture.commit();
    s.roundtrip();
    assert_eq!(icon_at(&comp, RGB_RED), Some((220, 210)), "where its program moved it, seen from the pen");
    dropped_on(&comp, &mut [&mut s]);
    assert_eq!(icon_at(&comp, RGB_RED), None, "the picture gone with the drop");
    assert_eq!(look(&comp), "default");
    let ev = heard(&mut s);
    let left = ["pen pressure 0", "pen up", "pen proximity_out", "pen frame"];
    assert_eq!(ev[..4], left, "the program told the pen left as the drag began: {ev:?}");
    assert_eq!(ev[4..], ["pen proximity_in", "pen motion 150 100", "pen frame"], "and that it is back after the drop: {ev:?}");
    comp.must("pen-out");
    sdev.release();
    log(|l| *l = Log::default());

    // to another program, which takes the pen too
    let (mut t, tw) = pen_program(&comp, "test.target", GREEN, (600, 100));
    let _tdev = data_device(&mut t);
    let serial = tip_down(&comp, &mut s, (100, 150));
    start_drag(&mut s, &sw, MIME, serial, None);
    heard(&mut s);
    comp.must("pen-move 700 200");
    until(&mut [&mut s, &mut t], "the receiver offered the drag", |l| l.entered.is_some());
    // off it and on again: it is told the drag left, and offered it anew
    comp.must("pen-move 480 200");
    until(&mut [&mut s, &mut t], "the receiver told the drag left", |l| l.left);
    log(|l| l.entered = None);
    comp.must("pen-move 710 200");
    assert!(heard(&mut t).is_empty(), "nothing of the pen for the receiver");
    dropped_on(&comp, &mut [&mut s, &mut t]);
    t.until("the pen in the receiver", |st| st.pen_on == Some(tw.surface.id()));
    let ev = heard(&mut t);
    assert_eq!(ev, ["pen proximity_in", "pen motion 110 100", "pen frame"], "no press or lift of the drag's: {ev:?}");
    // a next stroke is an ordinary one
    comp.must("pen-down");
    assert!(heard(&mut t).contains(&"pen down".into()));
}

/// A side button that is still down as the tip lifts from a drag or a move is no press for the program under it then, nor is its
/// end heard there: it went down elsewhere. The next one counts.
#[test]
fn a_side_button_held_through_a_drag_is_no_press_under_the_drop() {
    let _l = limit(60, "a side button in a drag");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut s, sw) = pen_program(&comp, "test.source", BLUE, (50, 100));
    let (mut t, tw) = pen_program(&comp, "test.target", GREEN, (600, 100));
    let _tdev = data_device(&mut t);
    for before in [true, false] {
        log(|l| *l = Log::default());
        let serial = tip_down(&comp, &mut s, (100, 150));
        if before {
            comp.must("pen-button 1 press");
        }
        start_drag(&mut s, &sw, MIME, serial, None);
        comp.must("pen-move 700 200");
        if !before {
            comp.must("pen-button 1 press");
        }
        dropped_on(&comp, &mut [&mut s, &mut t]);
        t.until("the pen", |st| st.pen_on == Some(tw.surface.id()));
        comp.must("pen-button 1 release");
        comp.must("pen-move 701 200");
        let ev = heard(&mut t);
        assert_eq!(
            ev,
            ["pen proximity_in", "pen motion 100 100", "pen frame", "pen motion 101 100", "pen frame"],
            "pressed before the drag: {before}"
        );
        comp.must("pen-button 1 press");
        assert_eq!(heard(&mut t), [&format!("pen button {BTN_STYLUS:#x} pressed"), "pen frame"], "the next one");
        comp.must("pen-out");
        heard(&mut t);
    }
    // the program's own window, moved with the tip
    let serial = tip_down(&comp, &mut s, (100, 150));
    comp.must("pen-button 1 press");
    sw.toplevel._move(&s.seat, serial);
    s.roundtrip();
    comp.must("pen-move 110 160");
    assert_eq!(comp.window("test.source").unwrap().at, (60, 110), "the window follows the pen");
    heard(&mut s);
    comp.must("pen-up");
    comp.must("pen-button 1 release");
    assert_eq!(heard(&mut s), ["pen proximity_in", "pen motion 50 50", "pen frame"], "after the move");
}

/// A program can drag only with a tip that went down on its own window: another one's, with the serial it was told, is cancelled
/// for it, and the stroke goes on. So is one asked for with a tip that has lifted.
#[test]
fn a_program_drags_only_with_a_tip_down_on_itself() {
    let _l = limit(60, "a drag with another program's tip");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut a, aw) = pen_program(&comp, "test.draw", BLUE, (50, 100));
    let (mut b, bw) = pen_program(&comp, "test.other", GREEN, (600, 100));
    let serial = tip_down(&comp, &mut a, (100, 150));
    heard(&mut a);
    let pointer = comp.must("pointer-look");
    start_drag(&mut b, &bw, MIME, serial, None);
    until(&mut [&mut b], "the other program told its drag is cancelled", |l| l.cancelled);
    assert_eq!(comp.must("pointer-look"), pointer, "no closed hand");
    comp.must("pen-move 110 160");
    assert!(heard(&mut a).contains(&"pen motion 60 60".into()), "the stroke is still the first program's");
    comp.must("pen-up");
    heard(&mut a);
    log(|l| *l = Log::default());
    start_drag(&mut a, &aw, MIME, serial, None);
    comp.must("pen-move 120 160");
    assert_eq!(heard(&mut a), ["pen motion 70 60", "pen frame"], "the pen is still the program's");
    assert_eq!(comp.must("pointer-look"), pointer, "no closed hand");
}

/// The tip lifts over nothing that takes the drag (the background, and a program that did not accept it): the dragging program is
/// told it is cancelled, and the drag's look is gone.
#[test]
fn a_drag_with_the_pen_let_go_over_nothing_is_cancelled() {
    let _l = limit(60, "a drag with the pen let go over nothing");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut s, sw) = pen_program(&comp, "test.source", BLUE, (50, 100));
    let (mut t, _tw) = pen_program(&comp, "test.target", GREEN, (600, 100));
    let _tdev = data_device(&mut t);
    for (to, what) in [("480 400", "the background"), ("700 200", "a program that does not take it")] {
        log(|l| *l = Log::default());
        let serial = tip_down(&comp, &mut s, (100, 150));
        let picture = icon(&s, RED);
        start_drag(&mut s, &sw, MIME, serial, Some(&picture));
        comp.must(&format!("pen-move {to}"));
        comp.must("pen-up");
        until(&mut [&mut s, &mut t], &format!("cancelled over {what}"), |l| l.cancelled);
        assert!(!log(|l| l.dropped), "{what}: no drop");
        assert_eq!((icon_at(&comp, RGB_RED), look(&comp).as_str()), (None, "default"), "{what}");
        comp.must("pen-out");
    }
}

/// The pen is taken away in the middle of a drag (out of reach with its tip never told lifted, its tablet unplugged), or the
/// screen locks: the drag ends without a drop, though the program under it had taken it.
#[test]
fn a_drag_ends_without_a_drop_when_the_pen_goes() {
    let _l = limit(60, "the pen goes in the middle of a drag");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut s, sw) = pen_program(&comp, "test.source", BLUE, (50, 100));
    let (mut t, tw) = pen_program(&comp, "test.target", GREEN, (600, 100));
    let _tdev = data_device(&mut t);
    let mut locker = None;
    for end in ["pen-out", "pen-unplug", "lock"] {
        log(|l| *l = Log::default());
        let serial = tip_down(&comp, &mut s, (100, 150));
        let picture = icon(&s, RED);
        start_drag(&mut s, &sw, MIME, serial, Some(&picture));
        comp.must("pen-move 700 200");
        until(&mut [&mut s, &mut t], "the receiver offered the drag", |l| l.entered.is_some());
        let (serial, offer) = log(|l| l.entered.clone()).unwrap();
        offer.accept(serial, Some(MIME.into()));
        offer.set_actions(DndAction::Copy, DndAction::Copy);
        until(&mut [&mut t, &mut s], "the choice", |l| l.action == Some(DndAction::Copy));
        heard(&mut t);
        if end == "lock" {
            let mut l = Locker::ask(&comp);
            l.draw(0, RED);
            l.until_told();
            locker = Some(l);
        } else {
            comp.must(end);
        }
        until(&mut [&mut s, &mut t], &format!("{end}: cancelled"), |l| l.cancelled && l.left);
        assert!(!log(|l| l.dropped), "{end}: no drop");
        if end != "lock" {
            assert_eq!((icon_at(&comp, RGB_RED), look(&comp).as_str()), (None, "default"), "{end}");
            t.until("the pointer where the pen was", |st| st.pointer_on == Some(tw.surface.id()));
        }
        assert!(heard(&mut t).is_empty(), "{end}: nothing of the pen for the receiver");
    }
    locker.unwrap().unlock(&comp);
    comp.must("pen-up");
    comp.must("pen-move 701 200");
    let ev = heard(&mut t);
    assert_eq!(ev[..3], ["pen proximity_in", "pen motion 100 100", "pen frame"], "after the lock the pen is a pen again: {ev:?}");
    assert!(ev.contains(&"pen motion 101 100".into()) && !ev.iter().any(|e| e == "pen down" || e == "pen up"), "{ev:?}");
}

/// The dragging program dies in the middle: the drag's look ends with it, the program under the pen is told the drag left, and
/// hears no press, though the tip is still down: that went down elsewhere. The next one is its own.
#[test]
fn a_drag_with_the_pen_ends_with_its_program() {
    let _l = limit(60, "a dragging program dies");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut s, sw) = pen_program(&comp, "test.source", BLUE, (50, 100));
    let (mut t, tw) = pen_program(&comp, "test.target", GREEN, (600, 100));
    let _tdev = data_device(&mut t);
    let serial = tip_down(&comp, &mut s, (100, 150));
    let picture = icon(&s, RED);
    start_drag(&mut s, &sw, MIME, serial, Some(&picture));
    comp.must("pen-move 700 200");
    until(&mut [&mut s, &mut t], "the receiver offered the drag", |l| l.entered.is_some());
    drop((sw, picture, s));
    comp.wait(10, "the window gone", |c| c.window("test.source").is_none());
    comp.must("pen-move 710 200");
    until(&mut [&mut t], "the receiver told the drag left", |l| l.left);
    assert_eq!((icon_at(&comp, RGB_RED), look(&comp).as_str()), (None, "default"));
    let ev = heard(&mut t);
    assert!(ev.is_empty() && !log(|l| l.dropped), "nothing of a press made elsewhere: {ev:?}");
    comp.must("pen-up");
    t.until("the pen", |st| st.pen_on == Some(tw.surface.id()));
    let ev = heard(&mut t);
    assert_eq!(ev, ["pen proximity_in", "pen motion 110 100", "pen frame"], "{ev:?}");
    comp.must("pen-down");
    assert!(heard(&mut t).contains(&"pen down".into()));
}

/// A program that takes tablet-v2 while the pen is near, over its window (it has only just started), has the pen from then on.
#[test]
fn a_program_that_takes_tablet_v2_late_hears_the_pen() {
    let _l = limit(60, "tablet-v2 taken under the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, w) = program(&comp, "test.draw", BLUE, (100, 100));
    comp.must("pen-in 150 140");
    c.until("the pen as the pointer", |st| st.pointer_on == Some(w.surface.id()));
    take_tablet(&mut c);
    c.until("the pen itself", |st| st.pen_on == Some(w.surface.id()) && st.pointer_on.is_none());
    assert_eq!(heard(&mut c), ["pen proximity_in", "pen motion 50 40", "pen frame"]);
}

/// The mouse, a finger and the pen are each their own: a finger's touches and drag go on beside a stroke of the pen; a mouse that
/// moves leaves a stroke alone, and takes the pointer from a pen at rest near the glass until the pen moves again.
#[test]
fn the_mouse_and_a_finger_beside_the_pen() {
    let _l = limit(60, "the mouse and a finger beside the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut a, aw) = pen_program(&comp, "test.draw", BLUE, (50, 100));
    let (mut b, bw) = program(&comp, "test.plain", GREEN, (600, 100));
    comp.must("touch-down 0 700 200");
    comp.must("touch-up 0");
    b.until("the seat has touch", |s| s.seat_caps & 4 != 0);
    b.touch();
    // a stroke, and a finger on the other program meanwhile
    tip_down(&comp, &mut a, (100, 150));
    comp.must("touch-down 1 700 200");
    comp.must("pen-move 110 150 0.5");
    comp.must("touch-move 1 710 200");
    b.until("the finger", |s| s.touches.contains(&("motion", 1, 110.0, 100.0)));
    let ev = heard(&mut a);
    assert!(ev.contains(&"pen motion 60 50".into()) && !ev.iter().any(|e| e.contains("out")), "{ev:?}");
    comp.must("touch-up 1");
    // the mouse in the middle of the stroke
    comp.must("pointer 700 210");
    comp.must("pen-move 120 150 0.5");
    let ev = heard(&mut a);
    assert!(ev.contains(&"pen motion 70 50".into()) && !ev.iter().any(|e| e.contains("out")), "{ev:?}");
    // (the look that the stroke's program gives the pen is not the mouse's)
    comp.must("pointer 700 200");
    hide_pen(&mut a);
    assert_eq!(look(&comp), "default");
    comp.must("pen-up");
    heard(&mut a);

    // the pen rests near the glass: a mouse that moves has the pointer, and its click is its own
    comp.must("pointer 700 200");
    comp.must("click");
    b.until("the mouse's click", |s| s.pointer_on == Some(bw.surface.id()) && s.released.len() == 1);
    assert_eq!(heard(&mut a), ["pen proximity_out", "pen frame"]);
    comp.must("pointer 100 150");
    a.until("the mouse in the pen's program", |s| s.pointer_on == Some(aw.surface.id()));
    assert!(heard(&mut a).is_empty(), "no pen while the mouse has the pointer");
    // the pen moves: it is the pen again
    comp.must("pen-move 121 150");
    a.until("the pointer gone", |s| s.pointer_on.is_none());
    assert_eq!(heard(&mut a), ["pen proximity_in", "pen motion 71 50", "pen frame"]);
    // a click, and a turn of the wheel, of a mouse that lies still: the pointer's, where the pen is
    comp.must("click");
    a.until("the click", |s| s.buttons == [LEFT] && s.released == [LEFT] && s.pointer_at == (71.0, 50.0));
    comp.must("pen-move 122 150");
    a.until("the pen again", |s| s.pen_on.is_some() && s.pointer_on.is_none());
    comp.must("wheel 1");
    a.until("the wheel", |s| s.axis.len() == 1 && s.pointer_on.is_some());
    assert_eq!(a.state.pen_on, None);
}

/// A drag with the mouse goes on as it was while a pen comes near and moves over other windows, and ends with the button.
#[test]
fn a_drag_with_the_mouse_stays_the_mouses_beside_the_pen() {
    let _l = limit(60, "a mouse's drag beside the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut s, sw) = program(&comp, "test.source", BLUE, (50, 100));
    let (mut t, _tw) = pen_program(&comp, "test.target", GREEN, (600, 100));
    let _tdev = data_device(&mut t);
    comp.must("pointer 100 150");
    comp.must("press");
    s.until("the press", |st| st.button_serial != 0);
    let serial = s.state.button_serial;
    start_drag(&mut s, &sw, MIME, serial, None);
    comp.must("pen-in 700 200");
    until(&mut [&mut s, &mut t], "the receiver offered the drag, where the pointer is now", |l| l.entered.is_some());
    assert!(heard(&mut t).is_empty(), "no pen in the middle of the mouse's drag");
    assert_eq!(look(&comp), "grabbing");
    comp.must("release");
    until(&mut [&mut s, &mut t], "the drag's end", |l| l.cancelled);
    t.until("the pen", |st| st.pen_on.is_some());
}

/// The pen rests near the glass and what is under it changes: a pop-up comes and goes. The pen is at once on what is seen there,
/// so a tap counts there without a move first, as with the mouse; a stroke stays with what got the press. Nobody is back for it:
/// the idle time goes on.
#[test]
fn a_tap_goes_to_what_came_under_a_pen_at_rest() {
    let _l = limit(60, "a pop-up under a pen at rest");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut a, aw) = pen_program(&comp, "test.draw", BLUE, (50, 100));
    let mut p = comp.connect();
    p.input();
    comp.must("pen-in 100 150");
    heard(&mut a);
    let notifier: ExtIdleNotifierV1 = a.globals.bind(&a.qh, 1..=1, ()).expect("ext-idle-notify");
    let _n = notifier.get_idle_notification(300, &a.seat, &a.qh, 0);
    a.until("idle", |s| s.idled.get(&0) == Some(&1));
    let come = |p: &mut Client| {
        let l = p.layer_with(0, Layer::Overlay, "test-popup", Anchor::Top | Anchor::Left, (300, 300), 0, KeyboardInteractivity::None);
        p.draw_layer(&l, RED);
        l
    };
    // a pop-up of a program that knows no pen: the pen is the pointer there
    let l = come(&mut p);
    p.until("the pointer on it", |s| s.pointer_on == Some(l.surface.id()) && s.pointer_at == (100.0, 150.0));
    assert_eq!(heard(&mut a), ["pen proximity_out", "pen frame"]);
    assert_eq!(a.state.resumed.get(&0), None, "nobody is back");
    comp.must("pen-down");
    p.until("the tap on it", |s| s.buttons == [LEFT]);
    comp.must("pen-up");
    l.layer.destroy();
    l.surface.destroy();
    p.roundtrip();
    p.state.pointer_on = None;
    a.until("the pen back", |s| s.pen_on == Some(aw.surface.id()));
    // one that comes in the middle of a stroke leaves it alone
    comp.must("pen-down");
    heard(&mut a);
    let l = come(&mut p);
    comp.must("pen-move 110 150 0.5");
    p.roundtrip();
    assert_eq!(p.state.pointer_on, None, "the stroke is not the pop-up's");
    let ev = heard(&mut a);
    assert!(ev.contains(&"pen motion 60 50".into()) && !ev.iter().any(|e| e.contains("out")), "{ev:?}");
    comp.must("pen-up");
    p.until("the pointer on it after the lift", |s| s.pointer_on == Some(l.surface.id()));
}

/// The screen is off: a tap of the tip is a tap of the wake gesture (two within half a second), as a finger's, and reaches no
/// program, nor does its lift.
#[test]
fn a_dark_screen_wakes_on_two_taps_of_the_pen() {
    let _l = limit(60, "the pen on a dark screen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut a, _aw) = pen_program(&comp, "test.draw", BLUE, (50, 100));
    let (mut b, _bw) = program(&comp, "test.plain", GREEN, (600, 100));
    let off = |comp: &Compositor| comp.must("outputs").iter().any(|l| l.contains("power=off"));
    for (at, name) in [("100 150", "a program that takes the pen"), ("700 200", "one that does not")] {
        std::thread::sleep(Duration::from_millis(650));
        comp.must(&format!("pen-in {at}"));
        comp.must("power HEADLESS-1 off");
        comp.must("pen-down");
        comp.must("pen-up");
        assert!(off(&comp), "{name}: one tap leaves the screen off");
        comp.must("pen-down");
        assert!(!off(&comp), "{name}: the second tap turns it on");
        comp.must("pen-up");
        let ev = heard(&mut a);
        assert!(!ev.iter().any(|e| e == "pen down" || e == "pen up"), "{name}: no tap reached it: {ev:?}");
        b.roundtrip();
        assert!(b.state.buttons.is_empty() && b.state.released.is_empty(), "{name}: nor as the pointer");
        comp.must("pen-out");
    }
    // the next tap is an ordinary one
    tip_down(&comp, &mut a, (100, 150));
}

#[test]
fn the_lock_screen_takes_the_pen_from_the_programs_behind_it() {
    let _l = limit(60, "the pen and the lock");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, w) = pen_program(&comp, "test.draw", BLUE, (100, 100));
    tip_down(&comp, &mut c, (150, 140));
    comp.must("pen-button 1 press");
    heard(&mut c);

    // the screen locks with the tip and a side button still down on the window: the program is told both went up and the pen left
    let mut l = Locker::ask(&comp);
    l.c.input();
    take_tablet(&mut l.c);
    l.draw(0, RED);
    l.until_told();
    let ev = heard(&mut c);
    let told = |e: &str| ev.iter().filter(|w| *w == e).count();
    assert_eq!((told("pen up"), told("pen proximity_out"), told("pen down")), (1, 1, 0), "{ev:?}");

    // the pen goes on over where the window is, lifts, comes back and is pressed: the program hears none of it, the lock screen
    // what began there
    comp.must("pen-move 160 150 0.5");
    let ev = heard(&mut l.c);
    assert!(!ev.iter().any(|e| e == "pen down"), "the press before the lock is not the lock screen's: {ev:?}");
    comp.must("pen-up");
    comp.must("pen-button 1 release");
    comp.must("pen-out");
    let ev = heard(&mut l.c);
    assert!(!ev.iter().any(|e| e == "pen up" || e.contains("button")), "nor its end: {ev:?}");
    comp.must("pen-in 180 150");
    comp.must("pen-down");
    l.c.until("the lock screen's press", |st| st.pen.iter().any(|e| e == "pen down"));
    comp.must("pen-up");
    assert!(heard(&mut c).is_empty(), "nothing of the pen behind the lock");
    no_pointer(&c);
    l.unlock(&comp);
    c.until("the pen back after the lock", |st| st.pen_on == Some(w.surface.id()));
}

/// A pointer lock (a game's) becomes active only when the pointer is in its window: not while the program there hears the pen.
#[test]
fn a_pointer_lock_waits_for_the_mouse() {
    let _l = limit(60, "a pointer lock and the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, w) = pen_program(&comp, "test.game", BLUE, (100, 100));
    let (_k, p) = c.input();
    comp.must("pen-in 150 140");
    let _lock = c.lock_pointer(&w, &p);
    comp.must("pen-move 160 140");
    c.roundtrip();
    assert!(c.state.held.is_empty(), "no lock while the pen is there: {:?}", c.state.held);
    assert!(heard(&mut c).contains(&"pen motion 60 40".into()));
    comp.must("pointer-move 5 0");
    c.until("locked", |s| s.held == ["locked"]);
    comp.must("pen-move 170 140");
    c.until("let go as the pen is back", |s| s.held == ["locked", "unlocked"]);
    comp.must("pen-out");
    c.until("locked again", |s| s.held == ["locked", "unlocked", "locked"]);
}

// ------------------------------------------------------------------ X11 programs

/// An X11 program hears the pen from XWayland, which takes tablet-v2: where the pen is, the tip as button 1 once, and after it the
/// mouse where the mouse is.
#[test]
fn an_x11_program_hears_the_pen_once() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "the pen on an X11 program");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    x.window(b"x11draw\0X11draw\0", pointer_events());
    place_x11(&comp, "X11draw", (100, 100));
    x11_drawn(&comp, (100, 100));
    comp.must("pen-in 150 140");
    comp.must("pen-move 160 150");
    x.motion(&mut [], (160, 150));
    // what comes until the program hears the pen's end: each press and lift, and where
    comp.must("pen-down 0.5");
    comp.must("pen-move 170 160 0.7");
    comp.must("pen-up");
    comp.must("pen-button 2 press");
    comp.must("pen-button 2 release");
    let mut seen = vec![];
    x.until(&mut [], "the presses", |e| {
        match e {
            Event::ButtonPress(b) => seen.push(("press", b.detail, b.event_x, b.event_y)),
            Event::ButtonRelease(b) => seen.push(("release", b.detail, b.event_x, b.event_y)),
            _ => {}
        }
        (seen.len() == 4).then_some(())
    });
    assert_eq!(seen, [("press", 1, 60, 50), ("release", 1, 70, 60), ("press", 3, 70, 60), ("release", 3, 70, 60)]);
    assert!(comp.focus().contains("X11draw"), "the tip gave it the keyboard: {}", comp.focus());
    // the pen goes, the mouse moves: the pointer is the mouse's
    comp.must("pen-out");
    comp.must("pointer 300 200");
    x.motion(&mut [], (300, 200));
    comp.must("press");
    let at = x.until(&mut [], "the mouse's press, and none before it", |e| match e {
        Event::ButtonPress(b) => Some((b.event_x, b.event_y)),
        _ => None,
    });
    assert_eq!(at, (200, 100));
    comp.must("release");
}

/// What the pen does on an X11 window waits for the X server to have the window's new place, as with the mouse and a finger: the
/// program hears the tap where it was made.
#[test]
fn a_tap_on_an_x11_window_that_just_moved_lands_where_it_was_made() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "the pen on an X11 window that moved");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let x = X11::connect(&display);
    x.window(b"x11draw\0X11draw\0", pointer_events());
    place_x11(&comp, "X11draw", (600, 300));
    x11_drawn(&comp, (600, 300));
    // (the X server knows the pen: it has been over the window once)
    comp.must("pen-in 700 400");
    comp.must("pen-move 701 400");
    x.motion(&mut [], (701, 400));
    comp.must("pen-out");
    let id = id_of(&comp, "X11draw");
    // (a few times: which of the two it reads first, the window's place or the pen, is the X server's)
    for (x0, y0) in [(100, 100), (600, 300)].into_iter().cycle().take(8) {
        let from = comp.log_len();
        while_stopped(xwayland_of(&comp).expect("an Xwayland"), || {
            comp.must(&format!("place {id} {x0} {y0} 300 200"));
            comp.must(&format!("pen-in {} {}", x0 + 50, y0 + 40));
            comp.must("pen-down");
            comp.must(&format!("pen-move {} {}", x0 + 70, y0 + 60));
            comp.must("pen-up");
        });
        // (in the window, and on the X screen)
        let mut seen = vec![];
        x.until(&mut [], "the tap", |e| {
            match e {
                Event::ButtonPress(b) => seen.push(("press", (b.event_x, b.event_y), (b.root_x, b.root_y))),
                Event::ButtonRelease(b) => seen.push(("release", (b.event_x, b.event_y), (b.root_x, b.root_y))),
                _ => {}
            }
            (seen.len() == 2).then_some(())
        });
        let there = seen == [("press", (50, 40), (x0 + 50, y0 + 40)), ("release", (70, 60), (x0 + 70, y0 + 60))];
        assert!(there || waited_out(&comp, from), "at {x0},{y0}: {seen:?}\n{}", comp.log_tail(20));
        comp.must("pen-out");
    }

    // the window is gone before the X server gets on: the tap, or the side button, was for it, and the program behind it hears
    // neither, nor its end
    let (mut c, w) = pen_program(&comp, "test.draw", BLUE, (600, 300));
    for (does, ends) in [("pen-down", "pen-up"), ("pen-button 1 press", "pen-button 1 release")] {
        comp.must(&format!("activate {id}"));
        comp.must(&format!("place {id} 100 100 300 200"));
        comp.must("pen-in 200 200");
        x.motion(&mut [&mut c], (200, 200));
        heard(&mut c);
        while_stopped(xwayland_of(&comp).expect("an Xwayland"), || {
            comp.must(&format!("place {id} 600 300 300 200"));
            for c in ["pen-move 700 400", does, &format!("minimize {id}"), ends] {
                comp.must(c);
            }
        });
        c.until("the pen on the program behind", |st| st.pen_on == Some(w.surface.id()));
        let ev = heard(&mut c);
        assert!(!ev.iter().any(|e| ["down", "up", "pressed", "released"].iter().any(|what| e.ends_with(what))), "{does}: {ev:?}");
    }
}

/// Right after another X11 window came to the front, the pen's tap and its side button are for that one, where they are made, as a
/// mouse's click is (tests/x11.rs). When XWayland does not take the new order in time they still come where the pen is, and a stroke
/// goes on in its window whatever comes over it.
#[test]
fn the_pen_right_after_the_order_changed_is_for_the_window_that_is_seen() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "the pen after the order changed");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let x = X11::connect(&display);
    let open = |class: &str, at: (i32, i32)| {
        let win = x.window(format!("{class}\0{class}\0").as_bytes(), pointer_events());
        place_x11(&comp, class, at);
        x11_drawn(&comp, at);
        (win, id_of(&comp, class))
    };
    let ((a, ida), (b, idb)) = (open("Aa", (100, 100)), open("Bb", (200, 150)));
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    // (the window, and the place on the X screen, of the next press or release)
    let next = |what: &str| {
        x.until(&mut [], what, |e| match e {
            Event::ButtonPress(e) => Some(("press", e.event, (e.root_x, e.root_y))),
            Event::ButtonRelease(e) => Some(("release", e.event, (e.root_x, e.root_y))),
            _ => None,
        })
    };
    // Bb in front, with the pen over both
    let before = || {
        comp.must(&format!("activate {idb}"));
        comp.must("pen-in 300 200");
        x.motion(&mut [], (300, 200));
        for ends in ["pen-down", "pen-up"] {
            comp.must(ends);
            assert_eq!(next(ends).1, b, "Bb is in front");
        }
    };
    for (does, ends) in [("pen-down", "pen-up"), ("pen-button 1 press", "pen-button 1 release")].into_iter().cycle().take(6) {
        for in_vain in [false, true] {
            before();
            let from = comp.log_len();
            while_stopped(xwayland, || {
                for cmd in [&format!("activate {ida}"), "pen-move 320 230", does] {
                    comp.must(cmd);
                }
                if in_vain {
                    comp.wait(5, "the press to go out", |_| waited_out(&comp, from));
                }
            });
            let press = next(does);
            comp.must(ends);
            let release = next(ends);
            assert_eq!((press.0, press.2), ("press", (320, 230)), "{does}, in vain: {in_vain}\n{}", comp.log_tail(20));
            assert_eq!((release.0, release.2), ("release", (320, 230)), "{ends}");
            assert!(press.1 == a || waited_out(&comp, from), "{does} went to the window behind\n{}", comp.log_tail(20));
            comp.must("pen-out");
        }
    }

    // a stroke in Bb, and Aa comes over it
    before();
    comp.must("pen-down");
    assert_eq!(next("the stroke"), ("press", b, (300, 200)));
    while_stopped(xwayland, || {
        for cmd in [&format!("activate {ida}"), "pen-move 310 210", "pen-move 330 240", "pen-up"] {
            comp.must(cmd);
        }
    });
    assert_eq!(next("the stroke's end"), ("release", b, (330, 240)));
}

/// An X11 window that moved under a pen at rest near the glass: the taps after it land where they are made in the window as it is
/// now, the first as well.
#[test]
fn taps_land_right_in_an_x11_window_that_moved_under_a_pen_at_rest() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window moves under the pen");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11draw\0X11draw\0", pointer_events());
    place_x11(&comp, "X11draw", (100, 100));
    x11_drawn(&comp, (100, 100));
    comp.must("pen-in 380 280");
    let id = id_of(&comp, "X11draw");
    for at in [(100, 100), (330, 230), (200, 150)] {
        comp.must(&format!("place {id} {} {} 300 200", at.0, at.1));
        x11_drawn(&comp, at);
        comp.wait(5, "the X server has the window's place", |_| {
            let on = x.conn.translate_coordinates(win, x.root, 0, 0).unwrap().reply().unwrap();
            (on.dst_x as i32, on.dst_y as i32) == at
        });
        for tap in ["the first tap", "the second"] {
            comp.must("pen-down");
            comp.must("pen-up");
            let mut seen = vec![];
            x.until(&mut [], tap, |e| {
                match e {
                    Event::ButtonPress(b) => seen.push((b.event_x as i32, b.event_y as i32)),
                    Event::ButtonRelease(b) => seen.push((b.event_x as i32, b.event_y as i32)),
                    _ => {}
                }
                (seen.len() == 2).then_some(())
            });
            let there = (380 - at.0, 280 - at.1);
            assert_eq!(seen, [there, there], "{tap} with the window at {at:?}\n{}", comp.log_tail(20));
        }
    }
}

/// An X11 window (a menu, a notification) goes as it is pressed, with the tip or a side button: XWayland hears that it was let
/// go, so the next press on another X11 window counts.
#[test]
fn the_next_press_counts_when_an_x11_window_went_as_it_was_pressed() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window goes under the pen");
    // (its log has what XWayland asks of it: the menu's surface goes a moment after its window)
    let debug = [("YGGDRASIL_COMPOSITOR_DEBUG", "1"), ("WAYLAND_DEBUG", "client")];
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &debug, |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11other\0X11other\0", pointer_events());
    place_x11(&comp, "X11other", (50, 50));
    x11_drawn(&comp, (50, 50));
    comp.must("pen-in 100 100");
    for (press, release) in [("pen-down", "pen-up"), ("pen-button 1 press", "pen-button 1 release")] {
        let menu = x.window(b"x11menu\0X11menu\0", pointer_events());
        place_x11(&comp, "X11menu", (600, 300));
        x11_drawn(&comp, (600, 300));
        comp.must("pen-move 700 400");
        comp.must(press);
        let pressed = |on| move |e: &Event| matches!(e, Event::ButtonPress(b) if b.event == on).then_some(());
        x.until(&mut [], &format!("{press} on the menu"), pressed(menu));
        let from = comp.log_len();
        x.conn.destroy_window(menu).unwrap();
        x.conn.flush().unwrap();
        comp.wait(10, "the menu gone, and its surface", |c| {
            let gone = |l: &String| l.contains("wl_surface") && l.contains("destroy()");
            c.log.lock().unwrap()[from..].iter().any(gone) && c.window("X11menu").is_none()
        });
        comp.must(release);
        comp.must("pen-move 100 100");
        comp.must(press);
        x.until(&mut [], &format!("the next {press}"), pressed(win));
        comp.must(release);
    }
}

/// An X11 program moves its window with the pen as with the mouse (_NET_WM_MOVERESIZE while the tip is down on it), until the tip
/// lifts.
#[test]
fn an_x11_window_moves_with_the_pen() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "moving an X11 window with the pen");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11draw\0X11draw\0", pointer_events());
    place_x11(&comp, "X11draw", (100, 100));
    x11_drawn(&comp, (100, 100));
    comp.must("pen-in 150 110");
    comp.must("pen-down");
    x.until(&mut [], "the tip", |e| matches!(e, Event::ButtonPress(_)).then_some(()));
    // as programs send it, to the root window (8: move)
    let moveresize = x.conn.intern_atom(false, b"_NET_WM_MOVERESIZE").unwrap().reply().unwrap().atom;
    let ask = ClientMessageEvent::new(32, win, moveresize, [150, 110, 8, 1, 1]);
    x.conn.send_event(false, x.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ask).unwrap();
    x.conn.flush().unwrap();
    comp.wait(5, "the window follows the pen", |c| {
        // (the request comes through the X server: a pen that moves on until then)
        c.must("pen-move 251 160");
        c.must("pen-move 250 160");
        c.window("X11draw").unwrap().at == (200, 150)
    });
    comp.must("pen-up");
    comp.must("pen-move 300 200");
    assert_eq!(comp.window("X11draw").unwrap().at, (200, 150), "and stays when the tip lifts");
}

/// A Wayland program drags a file with the pen onto an X11 program: that is told of the drag and where the pen is (XDND), takes
/// it, and reads the file's address once the tip has lifted.
#[test]
fn a_file_dragged_with_the_pen_onto_an_x11_program_arrives_there() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drag with the pen onto an X11 program");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11target\0X11target\0", EventMask::NO_EVENT);
    x.conn.change_property32(PropMode::REPLACE, win, x.aware, AtomEnum::ATOM, &[XDND]).unwrap();
    x.conn.flush().unwrap();
    place_x11(&comp, "X11target", (600, 100));
    x11_drawn(&comp, (600, 100));
    let (mut s, sw) = pen_program(&comp, "test.source", BLUE, (50, 100));
    let serial = tip_down(&comp, &mut s, (100, 150));
    start_drag(&mut s, &sw, URI_MIME, serial, None);
    comp.must("pen-move 700 200");
    let enter = x.message(&mut [&mut s], x.enter, "XdndEnter");
    assert!(enter[2..].contains(&x.uri), "a file's address offered: {enter:?}");
    let position = x.message(&mut [&mut s], x.position, "XdndPosition");
    assert_eq!((position[0], position[2]), (enter[0], xy(700, 200)), "where the pen is");
    x.send(enter[0], x.status, [win, 1, 0, 0, x.copy]);
    until(&mut [&mut s], "the dragging program told the choice", |l| l.action == Some(DndAction::Copy));
    comp.must("pen-up");
    let dropped = x.message(&mut [&mut s], x.drop, "XdndDrop");
    let into = x.conn.intern_atom(false, b"DROPPED").unwrap().reply().unwrap().atom;
    x.conn.convert_selection(win, x.selection, x.uri, into, dropped[2]).unwrap();
    x.conn.flush().unwrap();
    let property = x.until(&mut [&mut s], "the file's address given to the X11 program", |e| match e {
        Event::SelectionNotify(n) if n.requestor == win => Some(n.property),
        _ => None,
    });
    assert_eq!(property, into, "given, not refused");
    let got = x.conn.get_property(true, win, into, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap().value;
    assert_eq!(got, URI, "what was dropped arrived");
    x.send(enter[0], x.finished, [win, 1, x.copy, 0, 0]);
    until(&mut [&mut s], "the dragging program told the drop finished", |l| l.finished);
    assert!(!log(|l| l.cancelled), "not cancelled");
}

/// An X11 program can drag only with the tip, and with one that went down on itself: another program's stroke goes on as it was,
/// and a side button drags nothing.
#[test]
fn an_x11_program_drags_only_with_a_tip_down_on_itself() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 drag with another program's tip");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    place_x11(&comp, "X11source", (600, 100));
    x11_drawn(&comp, (600, 100));
    let (mut a, _aw) = pen_program(&comp, "test.draw", BLUE, (50, 100));
    // it takes XdndSelection as if it dragged; the window manager has heard of it once it has the title set after it
    let asks = |title: &str| {
        x.conn.set_selection_owner(win, x.selection, x11rb::CURRENT_TIME).unwrap();
        x.conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes()).unwrap();
        x.conn.flush().unwrap();
        comp.wait(5, "the program's title", |c| c.window("X11source").is_some_and(|w| w.title == title));
    };
    tip_down(&comp, &mut a, (100, 150));
    heard(&mut a);
    asks("another program's tip");
    comp.must("pen-move 110 160");
    assert_eq!(heard(&mut a), ["pen motion 60 60", "pen frame"], "the stroke is still its program's");
    comp.must("pen-up");
    comp.must("pen-move 700 200");
    comp.must("pen-button 1 press");
    asks("a side button");
    assert_eq!(x.target_at((100, 150)), None, "no stand-in for the Wayland windows: no drag");
    comp.must("pen-button 1 release");
    comp.must("pen-down");
    x11_takes_the_drag(&x, win, x11rb::CURRENT_TIME, (100, 150));
}

/// An X11 program drags with the press it had last: the pen's tip with a finger already down on it, or a finger beside the tip.
#[test]
fn an_x11_program_drags_with_its_latest_press() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "an X11 drag with the latest press");
    let (pen, finger) = (("pen-down", "pen-move"), ("touch-down 0 650 150", "touch-move 0"));
    for (first, (last, moves)) in [(finger.0, pen), (pen.0, finger)] {
        log(|l| *l = Log::default());
        let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
        let x = X11::connect(&display);
        let win = x.window(b"x11source\0X11source\0", pointer_events());
        place_x11(&comp, "X11source", (600, 100));
        x11_drawn(&comp, (600, 100));
        let (mut t, _tw) = pen_program(&comp, "test.target", GREEN, (50, 100));
        let _tdev = data_device(&mut t);
        comp.must("pen-in 700 200");
        comp.must(first);
        comp.must(last);
        let stand_in = x11_takes_the_drag(&x, win, x11rb::CURRENT_TIME, (100, 150));
        comp.must(&format!("{moves} 100 150"));
        x.send(stand_in, x.enter, [win, XDND << 24, x.uri, 0, 0]);
        x.send(stand_in, x.position, [win, 0, xy(100, 150), x11rb::CURRENT_TIME, x.copy]);
        x.message(&mut [&mut t], x.status, "XdndStatus");
        comp.must(&format!("{moves} 110 150"));
        until(&mut [&mut t], &format!("the drag over the Wayland program ({last}, after {first})"), |l| l.entered.is_some());
    }
}

/// And the other way: an X11 program that hears the pen from XWayland drags a file with it onto a Wayland program.
#[test]
fn a_file_dragged_with_the_pen_from_an_x11_program_arrives_in_a_wayland_one() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a drag with the pen from an X11 program");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = X11::connect(&display);
    let win = x.window(b"x11source\0X11source\0", pointer_events());
    place_x11(&comp, "X11source", (600, 100));
    x11_drawn(&comp, (600, 100));
    let (mut t, tw) = pen_program(&comp, "test.target", GREEN, (50, 100));
    let _tdev = data_device(&mut t);
    comp.must("pen-in 700 200");
    comp.must("pen-down");
    let pressed = x.until(&mut [&mut t], "the tip heard as a press", |e| match e {
        Event::ButtonPress(b) => Some(b.time),
        _ => None,
    });
    let stand_in = x11_takes_the_drag(&x, win, pressed, (100, 150));
    // over the Wayland window: the X11 program follows the pen, with its drag icon around it (a window of its own over the
    // others, which is passed over), and tells the stand-in, and the Wayland one is offered the file
    comp.must("pen-move 100 150");
    let moved = x.motion(&mut [&mut t], (100, 150));
    let icon = x.conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff0000).override_redirect(1);
    x.conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, icon, x.root, 68, 118, 64, 64, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    x.conn.map_window(icon).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the drag icon around the pen", |c| c.screenshot("HEADLESS-1").count((98, 148, 24, 4), RGB_RED) == 96);
    x.send(stand_in, x.enter, [win, XDND << 24, x.uri, 0, 0]);
    x.send(stand_in, x.position, [win, 0, xy(100, 150), moved, x.copy]);
    x.message(&mut [&mut t], x.status, "XdndStatus");
    comp.must("pen-move 110 150");
    until(&mut [&mut t], "the Wayland program offered the file", |l| l.entered.is_some() && l.mimes.iter().any(|m| m == URI_MIME));
    let (serial, offer) = log(|l| l.entered.clone()).unwrap();
    offer.accept(serial, Some(URI_MIME.into()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    t.roundtrip();
    comp.must("pen-move 120 150");
    let moved = x.motion(&mut [&mut t], (120, 150));
    x.send(stand_in, x.position, [win, 0, xy(120, 150), moved, x.copy]);
    let status = x.message(&mut [&mut t], x.status, "XdndStatus once the Wayland program took it");
    assert_eq!((status[1] & 1, status[4]), (1, x.copy), "taken as a copy: {status:?}");
    // the tip lifts: the drop, and the file's address through the pipe
    comp.must("pen-up");
    let released = x.until(&mut [&mut t], "the lift", |e| match e {
        Event::ButtonRelease(b) => Some(b.time),
        _ => None,
    });
    x.send(stand_in, x.drop, [win, 0, released, 0, 0]);
    until(&mut [&mut t], "the drop", |l| l.dropped);
    let (read, write) = std::io::pipe().unwrap();
    offer.receive(URI_MIME.into(), write.as_fd());
    drop(write);
    let asked = x.asked(&mut [&mut t], x.selection);
    x.give(&asked, URI);
    assert_eq!(read_all(read), URI, "what was dropped arrived");
    offer.finish();
    let finished = x.message(&mut [&mut t], x.finished, "XdndFinished");
    assert_eq!((finished[0], finished[1] & 1), (stand_in, 1), "{finished:?}");
    // and the pen is the Wayland program's
    x.conn.destroy_window(icon).unwrap();
    x.conn.flush().unwrap();
    comp.wait(10, "the drag icon gone", |c| c.screenshot("HEADLESS-1").count((98, 148, 24, 4), RGB_RED) == 0);
    comp.must("pen-move 121 150");
    t.until("the pen", |st| st.pen_on == Some(tw.surface.id()));
    assert!(!heard(&mut t).contains(&"pen down".into()), "no press of the drag's");
}
