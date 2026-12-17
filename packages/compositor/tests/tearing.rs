//! Tearing for full screen games (YGG-157) on the headless backend: wp_tearing_control_v1 offered, and what a frame's picture
//! on top asks (the `frames` command's `tearing NAME` line: headless never flips asynchronously; the hardware backend decides
//! from the same ask, tearing.rs and udev.rs). A full screen window that committed the async hint asks; the hint counts from
//! the next commit; a window that is not full screen does not; an Overlay layer in front is over it; the hint is gone once its
//! object is. A program's misuse (a second object for a surface, requests after its surface is gone) ends only that program's
//! connection, never the compositor. The ctl client runs only with --socket (the harness's own socket).

mod common;

use std::time::{Duration, Instant};

use common::*;
use wayland_protocols::wp::tearing_control::v1::client::wp_tearing_control_v1::{PresentationHint, WpTearingControlV1};

const BLUE: u32 = 0xff0000ff;
const YELLOW: u32 = 0xffffff00;
const SCREEN: (i32, i32) = (1600, 900);

/// What the last frame's picture on top asked: "asked", "over" or "-".
fn tearing(comp: &Compositor) -> String {
    comp.must("frames").iter().find_map(|l| l.strip_prefix("tearing HEADLESS-1 ")).unwrap_or("").to_string()
}

/// The screen's passes so far (a pass looks at the scene again).
fn passes(comp: &Compositor) -> u64 {
    comp.must("frames").iter().find_map(|l| l.strip_prefix("output HEADLESS-1 passes=")?.split(' ').next()?.parse().ok()).unwrap_or(0)
}

fn start() -> (Compositor, Client) {
    let comp = Compositor::start(&["--size", "1600x900"]);
    let c = comp.connect();
    (comp, c)
}

/// A full screen window whose tearing object says `hint`, drawn at the screen's size and settled there.
fn game(comp: &Compositor, c: &mut Client, hint: PresentationHint) -> (Window, WpTearingControlV1) {
    let w = c.window("test.game", "Game");
    let t = c.tearing_control().get_tearing_control(&w.surface, &c.qh, ());
    t.set_presentation_hint(hint);
    c.draw(&w, (640, 480), BLUE);
    w.toplevel.set_fullscreen(None);
    let deadline = Instant::now() + Duration::from_secs(10);
    while c.state.wins[w.index].size != SCREEN {
        assert!(Instant::now() < deadline, "the game was never asked to fill the screen");
        c.roundtrip();
        std::thread::sleep(Duration::from_millis(20));
    }
    c.draw(&w, SCREEN, BLUE);
    comp.wait(10, "the game fills the screen", |comp| comp.window("test.game").is_some_and(|i| i.rect() == (0, 0, SCREEN.0, SCREEN.1)));
    (w, t)
}

/// A new picture for the game, which commits whatever hint is pending.
fn redraw(c: &mut Client, w: &Window, colour: u32) {
    c.draw(w, SCREEN, colour);
}

#[test]
fn the_tearing_global_is_offered() {
    let _l = limit(30, "the tearing global");
    let (_comp, c) = start();
    let v = c.globals.contents().clone_list().into_iter().find(|g| g.interface == "wp_tearing_control_manager_v1").map(|g| g.version);
    assert_eq!(v, Some(1));
}

#[test]
fn a_full_screen_game_that_asks_is_what_the_frame_asks() {
    let _l = limit(60, "a game that asks");
    let (comp, mut c) = start();
    let (_w, _t) = game(&comp, &mut c, PresentationHint::Async);
    comp.wait(5, "the frame asks for tearing", |comp| tearing(comp) == "asked");
}

#[test]
fn a_game_that_asks_for_vsync_does_not() {
    let _l = limit(60, "a game that asks for vsync");
    let (comp, mut c) = start();
    let (w, _t) = game(&comp, &mut c, PresentationHint::Vsync);
    redraw(&mut c, &w, YELLOW);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(tearing(&comp), "-");
}

#[test]
fn the_hint_counts_from_the_next_commit() {
    let _l = limit(60, "the hint double-buffered");
    let (comp, mut c) = start();
    let (w, t) = game(&comp, &mut c, PresentationHint::Async);
    comp.wait(5, "the frame asks", |comp| tearing(comp) == "asked");
    // set, not committed: a pass that looks at the scene again (a bar's new picture) still finds it asking
    t.set_presentation_hint(PresentationHint::Vsync);
    c.roundtrip();
    let bar = c.layer_with(0, Layer::Top, "test-bar", Anchor::Top | Anchor::Left | Anchor::Right, (0, 28), 28, KeyboardInteractivity::None);
    let before = passes(&comp);
    c.draw_layer(&bar, 0xff202030);
    comp.wait(5, "a pass after the bar's picture", |comp| passes(comp) > before);
    assert_eq!(tearing(&comp), "asked", "the hint changed before its commit");
    // committed: the next frame no longer asks
    redraw(&mut c, &w, YELLOW);
    comp.wait(5, "the frame asks no more", |comp| tearing(comp) == "-");
}

#[test]
fn a_window_that_is_not_full_screen_does_not_ask() {
    let _l = limit(60, "a window not full screen");
    let (comp, mut c) = start();
    let (w, _t) = game(&comp, &mut c, PresentationHint::Async);
    comp.wait(5, "the frame asks", |comp| tearing(comp) == "asked");
    w.toplevel.unset_fullscreen();
    c.roundtrip();
    let size = c.state.wins[w.index].size;
    c.draw(&w, if size.0 > 0 && size.1 > 0 { size } else { (640, 480) }, BLUE);
    comp.wait(5, "no full screen window, no ask", |comp| tearing(comp) == "-");
}

#[test]
fn an_overlay_layer_in_front_of_the_game_is_over_it() {
    let _l = limit(60, "an overlay over the game");
    let (comp, mut c) = start();
    let (_w, _t) = game(&comp, &mut c, PresentationHint::Async);
    comp.wait(5, "the frame asks", |comp| tearing(comp) == "asked");
    // a notification-like picture in the Overlay layer stays in front of a full screen window
    let note = c.layer_with(0, Layer::Overlay, "test-note", Anchor::Top | Anchor::Right, (300, 80), 0, KeyboardInteractivity::None);
    c.draw_layer(&note, 0xff303040);
    comp.wait(5, "the overlay is over the game", |comp| tearing(comp) == "over");
    note.layer.destroy();
    note.surface.destroy();
    c.roundtrip();
    comp.wait(5, "the game asks again once the overlay is gone", |comp| tearing(comp) == "asked");
}

#[test]
fn destroying_the_tearing_object_goes_back_to_vsync_at_the_next_commit() {
    let _l = limit(60, "the tearing object destroyed");
    let (comp, mut c) = start();
    let (w, t) = game(&comp, &mut c, PresentationHint::Async);
    comp.wait(5, "the frame asks", |comp| tearing(comp) == "asked");
    t.destroy();
    redraw(&mut c, &w, YELLOW);
    comp.wait(5, "the frame asks no more", |comp| tearing(comp) == "-");
    // a new object for the same surface is allowed once the first is gone
    let again = c.tearing_control().get_tearing_control(&w.surface, &c.qh, ());
    again.set_presentation_hint(PresentationHint::Async);
    redraw(&mut c, &w, BLUE);
    comp.wait(5, "the new object's hint counts", |comp| tearing(comp) == "asked");
}

#[test]
fn a_second_tearing_object_for_a_surface_ends_only_that_program() {
    let _l = limit(60, "a second tearing object");
    let (comp, _keep) = start();
    let mut by = comp.connect();
    let bystander = by.window("test.bystander", "Bystander");
    by.draw(&bystander, (200, 150), BLUE);
    comp.wait(5, "the bystander listed", |comp| comp.window("test.bystander").is_some());

    let mut c = comp.connect();
    let w = c.window("test.twice", "Twice");
    c.draw(&w, (200, 150), YELLOW);
    let m = c.tearing_control();
    let _a = m.get_tearing_control(&w.surface, &c.qh, ());
    let _b = m.get_tearing_control(&w.surface, &c.qh, ());
    let _ = c.conn.flush();
    // only read from here (YGG-467): the compositor sends the error and closes the connection, and a request written after
    // that (a roundtrip's sync) fails with a broken pipe before the error is read, so the error would never be seen
    let deadline = Instant::now() + Duration::from_secs(5);
    while c.conn.protocol_error().is_none() {
        assert!(Instant::now() < deadline, "no protocol error for the second object");
        if c.queue.blocking_dispatch(&mut c.state).is_err() {
            break;
        }
    }
    let e = c.conn.protocol_error().expect("a protocol error for the second object");
    assert_eq!((e.object_interface.as_str(), e.code), ("wp_tearing_control_manager_v1", 0), "{e:?}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(comp.window("test.bystander").is_some(), "{:?}", comp.ctl("windows"));
}

#[test]
fn requests_after_the_surface_is_gone_do_nothing() {
    let _l = limit(60, "a tearing object after its surface");
    let (comp, mut c) = start();
    let w = c.window("test.gone", "Gone");
    c.draw(&w, (200, 150), YELLOW);
    let t = c.tearing_control().get_tearing_control(&w.surface, &c.qh, ());
    t.set_presentation_hint(PresentationHint::Async);
    w.surface.commit();
    // the surface goes first (its window with it), then the tearing object is used: it is inert, as the protocol says
    w.toplevel.destroy();
    w.xdg.destroy();
    w.surface.destroy();
    c.roundtrip();
    t.set_presentation_hint(PresentationHint::Vsync);
    t.set_presentation_hint(PresentationHint::Async);
    t.destroy();
    c.roundtrip();
    assert!(c.conn.protocol_error().is_none(), "{:?}", c.conn.protocol_error());
    std::thread::sleep(Duration::from_millis(300));
    let mut other = comp.connect();
    let o = other.window("test.after", "After");
    other.draw(&o, (200, 150), BLUE);
    comp.wait(5, "the compositor still serves a new window", |comp| comp.window("test.after").is_some());
}
