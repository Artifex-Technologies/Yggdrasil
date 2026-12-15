//! The pen through tablet-v2 (src/pen.rs), with the headless backend's pen (`pen-in`, `pen-move`, `pen-down`, `pen-up`,
//! `pen-button`, `pen-out`): a program that took tablet-v2 hears the pen as a pen (its type, the eraser end, proximity, motion,
//! pressure and tilt, the tip, its buttons, frames) and nothing of it as the pointer, and can set the pen's look; a program
//! that did not hears it as the pointer, as before (the tip the left button, the side buttons the right and middle ones);
//! the pen goes from one to the other as it moves; a program moves its window with the pen's tip held on it; the lock screen
//! takes the pen from the programs behind it.

mod common;

use common::*;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;
use wayland_protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::ZwpTabletManagerV2,
    zwp_tablet_seat_v2::{self, ZwpTabletSeatV2},
    zwp_tablet_tool_v2::{self, ZwpTabletToolV2},
    zwp_tablet_v2::ZwpTabletV2,
};

const BLUE: u32 = 0xff0000ff;
const GREEN: u32 = 0xff00ff00;
const RED: u32 = 0xffff0000;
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
            E::ProximityIn { serial, .. } => {
                st.pen_serial = serial;
                "proximity_in".to_string()
            }
            E::ProximityOut => "proximity_out".into(),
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

/// A program with a window of one colour at 100,100 (400x300), its keyboard and pointer taken.
fn program(comp: &Compositor, app_id: &str, argb: u32, at: (i32, i32)) -> (Client, Window) {
    let mut c = comp.connect();
    let _ = c.input();
    let w = c.window(app_id, app_id);
    c.draw(&w, (400, 300), argb);
    let id = {
        let lines = comp.must("clients");
        let line = lines.iter().find(|l| l.split('\t').nth(1) == Some(app_id)).unwrap_or_else(|| panic!("{app_id} in {lines:?}"));
        line.split('\t').next().unwrap().to_string()
    };
    comp.must(&format!("place {id} {} {} 400 300", at.0, at.1));
    c.roundtrip();
    (c, w)
}

#[test]
fn a_tablet_v2_program_hears_the_pen_as_a_pen() {
    let _l = limit(60, "the pen through tablet-v2");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, w) = program(&comp, "test.draw", BLUE, (100, 100));
    let _ts = take_tablet(&mut c);
    let at = comp.window("test.draw").unwrap().at;

    // the pen comes near over the window: the program is told of the tool (a pen), then it came in, where, and a frame
    comp.must(&format!("pen-in {} {}", at.0 + 50, at.1 + 40));
    c.until("the pen came in", |st| st.pen.iter().any(|e| e == "pen frame"));
    assert_eq!(c.state.pen_types.values().collect::<Vec<_>>(), ["pen"], "one tool, a pen");
    let ev = heard(&mut c);
    assert_eq!(ev, ["pen proximity_in", "pen distance 6553", "pen motion 50 40", "pen frame"], "{ev:?}");

    // it moves pressing a little, tilted: motion, pressure (0 to 65535) and tilt (degrees) in one frame
    comp.must(&format!("pen-move {} {} 0.5 10 -20", at.0 + 60, at.1 + 45));
    let ev = heard(&mut c);
    assert_eq!(ev, ["pen motion 60 45", "pen pressure 32767", "pen tilt 10 -20", "pen frame"], "{ev:?}");

    // the tip touches the glass, a side button goes down and up, the tip lifts: as a pen's, each in a frame
    comp.must("pen-down");
    comp.must("pen-button 1 press");
    comp.must("pen-button 1 release");
    comp.must("pen-up");
    let ev = heard(&mut c);
    assert_eq!(
        ev,
        [
            "pen down",
            "pen frame",
            &format!("pen button {BTN_STYLUS:#x} pressed"),
            "pen frame",
            &format!("pen button {BTN_STYLUS:#x} released"),
            "pen frame",
            "pen pressure 0",
            "pen up",
            // Smithay tells the program again where the tool is once the tip's implicit grab ends
            "pen motion 60 45",
            "pen frame"
        ],
        "{ev:?}"
    );
    // the tip gave the window the keyboard, as a click does
    assert_eq!(comp.focus(), "window\ttest.draw\ttest.draw");

    // the program sets the pen's look (hidden, as a drawing program does over its canvas): the pointer shows it
    let tool = c.state.pen_types.keys().next().cloned().unwrap();
    let tool = ZwpTabletToolV2::from_id(&c.conn, tool).unwrap();
    tool.set_cursor(c.state.pen_serial, None, 0, 0);
    c.roundtrip();
    assert_eq!(comp.must("pointer-look"), ["hidden\tprogram"]);

    // nothing of it came as the pointer
    assert!(c.state.buttons.is_empty(), "no pointer button: {:?}", c.state.buttons);
    assert_ne!(c.state.pointer_on, Some(w.surface.id()), "the pointer never entered the window");

    // the pen goes away: out, and the pointer has its arrow again
    comp.must("pen-out");
    let ev = heard(&mut c);
    assert_eq!(ev, ["pen proximity_out", "pen frame"], "{ev:?}");
    assert_eq!(comp.must("pointer-look")[0].rsplit('\t').next(), Some("default"));

    // the eraser end is a tool of its own, of type eraser
    comp.must(&format!("pen-in {} {}", at.0 + 70, at.1 + 70));
    comp.must(&format!("pen-move {} {} 0.25", at.0 + 71, at.1 + 70));
    comp.must("pen-out");
    c.until("the pen's three frames", |st| st.pen.iter().filter(|e| e.ends_with("frame")).count() == 3);
    heard(&mut c);
    comp.must(&format!("pen-in {} {} eraser", at.0 + 80, at.1 + 80));
    comp.must(&format!("pen-move {} {} 0.75", at.0 + 81, at.1 + 80));
    comp.must("pen-down");
    c.until("the eraser down", |st| st.pen.iter().any(|e| e == "eraser down"));
    let ev = heard(&mut c);
    assert_eq!(
        ev,
        [
            "eraser proximity_in",
            "eraser distance 6553",
            "eraser motion 80 80",
            "eraser frame",
            "eraser motion 81 80",
            "eraser pressure 49151",
            "eraser frame",
            "eraser down",
            "eraser frame"
        ],
        "{ev:?}"
    );
    let mut types: Vec<_> = c.state.pen_types.values().cloned().collect();
    types.sort();
    assert_eq!(types, ["eraser", "pen"]);
    assert!(c.state.buttons.is_empty(), "no pointer button from the eraser either: {:?}", c.state.buttons);
}

#[test]
fn a_program_without_tablet_v2_gets_the_pen_as_the_pointer() {
    let _l = limit(60, "the pen as the pointer");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut a, aw) = program(&comp, "test.plain", GREEN, (50, 100));
    let (mut b, _bw) = program(&comp, "test.draw", BLUE, (550, 100));
    let _ts = take_tablet(&mut b);
    let ai = comp.window("test.plain").unwrap();
    let bi = comp.window("test.draw").unwrap();

    // over A, which did not take tablet-v2: the pen moves the pointer, the tip is the left button, the first side button the
    // right one
    comp.must(&format!("pen-in {} {}", ai.at.0 + 30, ai.at.1 + 20));
    a.until("the pointer in A", |st| st.pointer_on == Some(aw.surface.id()));
    comp.must(&format!("pen-move {} {} 0.5", ai.at.0 + 40, ai.at.1 + 25));
    a.until("the pointer moved", |st| st.pointer_at == (40.0, 25.0));
    comp.must("pen-down");
    comp.must("pen-up");
    comp.must("pen-button 1 press");
    comp.must("pen-button 1 release");
    a.until("two presses", |st| st.buttons.len() == 2);
    assert_eq!(a.state.buttons, [LEFT, RIGHT]);
    assert_eq!(comp.must("cursor"), [format!("{} {}", ai.at.0 + 40, ai.at.1 + 25)]);
    assert!(heard(&mut b).is_empty(), "B heard nothing of the pen over A");

    // across to B, which took it: A sees the pointer leave, B hears the pen come in (and not the pointer)
    comp.must(&format!("pen-move {} {}", bi.at.0 + 10, bi.at.1 + 10));
    a.until("the pointer left A", |st| st.pointer_on.is_none());
    let ev = heard(&mut b);
    assert_eq!(ev, ["pen proximity_in", "pen motion 10 10", "pen frame"], "{ev:?}");
    assert_eq!(b.state.pointer_on, None, "B was not entered by the pointer");
    // and back: B told the pen left, A has the pointer again
    comp.must(&format!("pen-move {} {}", ai.at.0 + 60, ai.at.1 + 60));
    let ev = heard(&mut b);
    assert_eq!(ev, ["pen proximity_out", "pen frame"], "{ev:?}");
    a.until("the pointer back in A", |st| st.pointer_on == Some(aw.surface.id()) && st.pointer_at == (60.0, 60.0));

    // a stroke begun on A stays A's (the pointer's) even across B, until the tip lifts
    comp.must("pen-down");
    comp.must(&format!("pen-move {} {}", bi.at.0 + 20, bi.at.1 + 20));
    comp.must("pen-up");
    a.until("the third press", |st| st.buttons.len() == 3);
    assert!(heard(&mut b).is_empty(), "B heard nothing of a stroke begun on A");
    // lifted over B: the next motion is B's
    comp.must(&format!("pen-move {} {}", bi.at.0 + 21, bi.at.1 + 20));
    let ev = heard(&mut b);
    assert_eq!(ev, ["pen proximity_in", "pen motion 21 20", "pen frame"], "{ev:?}");
}

#[test]
fn a_program_moves_its_window_with_the_pens_tip() {
    let _l = limit(60, "moving with the pen");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, w) = program(&comp, "test.draw", BLUE, (100, 100));
    let _ts = take_tablet(&mut c);
    let at = comp.window("test.draw").unwrap().at;
    comp.must(&format!("pen-in {} {}", at.0 + 50, at.1 + 10));
    comp.must("pen-down");
    c.until("the tip down", |st| st.pen.iter().any(|e| e == "pen down"));
    heard(&mut c);
    // the program's own title bar held with the tip: it asks to move with the tip's serial, and the window follows the pen
    w.toplevel._move(&c.seat, c.state.pen_down_serial);
    c.roundtrip();
    comp.must(&format!("pen-move {} {}", at.0 + 150, at.1 + 60));
    comp.wait(10, "the window moved", |comp| comp.window("test.draw").unwrap().at == (at.0 + 100, at.1 + 50));
    // the program was told the pen left when the move began, and heard nothing more of it
    let ev = heard(&mut c);
    assert_eq!(ev, ["pen pressure 0", "pen up", "pen proximity_out", "pen frame"], "{ev:?}");
    // the tip lifts: the move ends, and the pen is the program's again where it is
    comp.must("pen-up");
    comp.must(&format!("pen-move {} {}", at.0 + 151, at.1 + 60));
    assert_eq!(comp.window("test.draw").unwrap().at, (at.0 + 100, at.1 + 50), "the window stays");
    c.until("the pen back in", |st| st.pen.iter().any(|e| e == "pen proximity_in"));
}

#[test]
fn the_lock_screen_takes_the_pen_from_the_programs_behind_it() {
    let _l = limit(60, "the pen and the lock");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let (mut c, _w) = program(&comp, "test.draw", BLUE, (100, 100));
    let _ts = take_tablet(&mut c);
    let at = comp.window("test.draw").unwrap().at;
    comp.must(&format!("pen-in {} {}", at.0 + 50, at.1 + 40));
    comp.must("pen-down");
    c.until("the tip down", |st| st.pen.iter().any(|e| e == "pen down"));
    heard(&mut c);

    // the screen locks with the tip still down on the window: the program is told the tip lifted and the pen left
    let mut l = comp.connect();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).expect("ext-session-lock");
    let lock = mgr.lock(&l.qh, ());
    let ls: WlSurface = l.compositor.create_surface(&l.qh, ());
    let o = l.wl_outputs[0].clone();
    let _lsurf = lock.get_lock_surface(&ls, &o, &l.qh, 0);
    l.until("locked", |st| st.locked && st.lock_sizes.contains_key(&0));
    let (lw, lh) = l.state.lock_sizes[&0];
    let buf = l.buffer(lw as i32, lh as i32, RED);
    ls.attach(Some(&buf), 0, 0);
    ls.damage_buffer(0, 0, lw as i32, lh as i32);
    ls.commit();
    l.roundtrip();
    let ev = heard(&mut c);
    // (the motion, where the pen already was, is the tip's grab's last before it ends)
    assert_eq!(ev, ["pen motion 50 40", "pen pressure 0", "pen up", "pen proximity_out", "pen frame"], "{ev:?}");

    // the pen goes on over where the window is, lifts, comes back and is pressed: the program hears none of it
    comp.must(&format!("pen-move {} {} 0.5", at.0 + 60, at.1 + 50));
    comp.must("pen-up");
    comp.must(&format!("pen-move {} {}", at.0 + 70, at.1 + 50));
    comp.must("pen-down");
    comp.must("pen-up");
    comp.must("pen-out");
    comp.must(&format!("pen-in {} {}", at.0 + 80, at.1 + 50));
    comp.must("pen-down");
    assert!(heard(&mut c).is_empty(), "nothing of the pen behind the lock");
    assert!(c.state.buttons.is_empty(), "nor as the pointer: {:?}", c.state.buttons);
}
