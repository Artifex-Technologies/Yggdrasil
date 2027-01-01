//! What Yggdrasil relies on from its compositor, checked on the
//! headless backend with the tests' own small clients (tests/common): the bar and the dock as layer-shell surfaces with their
//! reserved room, windows floating and centred in the free room and kept clear of the bar and the dock, maximize, snapping and
//! full screen, workspaces, the keyboard's focus, the lock covering every output, screen copies, screens off and on, and idle.
//!
//! Every test starts a compositor of its own in a private folder and has a time limit. Keys and clicks are made inside the
//! compositor through its control socket (no input device).

mod common;

use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

use common::*;
use wayland_client::Proxy;
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;
use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;
use wayland_protocols::wp::idle_inhibit::zv1::client::{
    zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, zwlr_output_power_v1::Mode,
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

// idle-inhibit's objects have no events
wayland_client::delegate_noop!(State: ZwpIdleInhibitManagerV1);
wayland_client::delegate_noop!(State: ZwpIdleInhibitorV1);

const RED: u32 = 0xffff0000;
const GREEN: u32 = 0xff00ff00;
const BLUE: u32 = 0xff0000ff;
const YELLOW: u32 = 0xffffff00;
const RGB_RED: (u8, u8, u8) = (255, 0, 0);
const RGB_GREEN: (u8, u8, u8) = (0, 255, 0);
const RGB_BLUE: (u8, u8, u8) = (0, 0, 255);
const RGB_YELLOW: (u8, u8, u8) = (255, 255, 0);

// xdg_toplevel states
const MAXIMIZED: u32 = 1;
const FULLSCREEN: u32 = 2;
const TILED_LEFT: u32 = 5;

// kernel key codes, as wl_keyboard reports them
const KEY_L: u32 = 38;
const KEY_S: u32 = 31;
const KEY_H: u32 = 35;
const KEY_I: u32 = 23;

/// Modifier keys: they reach the program with the keyboard (a shortcut takes only the key that completes it).
const MODIFIERS: [u32; 8] = [29, 42, 54, 56, 97, 100, 125, 126];

/// The keys a client got, without the modifiers.
fn typed(keys: &[(wayland_client::backend::ObjectId, u32)]) -> Vec<(wayland_client::backend::ObjectId, u32)> {
    keys.iter().filter(|(_, k)| !MODIFIERS.contains(k)).cloned().collect()
}

const BAR_H: u32 = 32;
const DOCK: (u32, u32) = (600, 64);

/// A bar (red, Top layer, across the top, reserving its height) and a dock (green, Top layer, centred at the bottom, reserving its
/// height), as the panel makes them.
fn bar_and_dock(c: &mut Client) -> (LayerSurf, LayerSurf) {
    let bar = c.layer_with(
        0,
        Layer::Top,
        "test-bar",
        Anchor::Top | Anchor::Left | Anchor::Right,
        (0, BAR_H),
        BAR_H as i32,
        KeyboardInteractivity::None,
    );
    c.draw_layer(&bar, RED);
    let dock = c.layer_with(0, Layer::Top, "test-dock", Anchor::Bottom, DOCK, DOCK.1 as i32, KeyboardInteractivity::None);
    c.draw_layer(&dock, GREEN);
    (bar, dock)
}

/// Draw a window again at the size the compositor last gave it (a program answers each configure with a commit), until the
/// compositor lists it at that size.
fn settle(comp: &Compositor, c: &mut Client, w: &Window, app_id: &str, argb: u32) -> WinInfo {
    let deadline = Instant::now() + Duration::from_secs(10);
    c.roundtrip();
    let now = comp.window(app_id).map(|i| i.size).unwrap_or((100, 100));
    c.draw(w, now, argb);
    loop {
        c.roundtrip();
        let given = c.state.wins[w.index].size;
        let info = comp.window(app_id).unwrap_or_else(|| panic!("{app_id} is listed"));
        if given.0 > 0 && given.1 > 0 && info.size != given {
            c.draw(w, given, argb);
        } else if Instant::now() > deadline || given.0 <= 0 || info.size == given {
            return info;
        }
        assert!(Instant::now() < deadline, "{app_id} did not settle at {given:?}: {info:?}");
    }
}

#[test]
fn the_bar_and_dock_reserve_their_room_and_windows_open_centred_in_the_rest() {
    let _l = limit(60, "layers and placement");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let _ = bar_and_dock(&mut c);
    let layers = comp.layers();
    let bar = layers.iter().find(|l| l.namespace == "test-bar").unwrap();
    assert_eq!((bar.layer.as_str(), bar.at, bar.size), ("Top", (0, 0), (1600, 32)), "the bar across the top");
    let dock = layers.iter().find(|l| l.namespace == "test-dock").unwrap();
    assert_eq!((dock.at, dock.size), ((500, 836), (600, 64)), "the dock centred at the bottom");

    // a pop-up that keeps out of the reserved room (exclusive zone 0, as the panel's menus) starts under the bar
    let pop =
        c.layer_with(0, Layer::Overlay, "test-popup", Anchor::Top | Anchor::Left | Anchor::Right, (0, 300), 0, KeyboardInteractivity::None);
    assert_eq!(c.state.layer_configures[&pop.index].last(), Some(&(1600, 300)));
    c.draw_layer(&pop, YELLOW);
    let popup = comp.layers().into_iter().find(|l| l.namespace == "test-popup").unwrap();
    assert_eq!(popup.at, (0, 32), "under the bar, not over it");
    pop.layer.destroy();
    pop.surface.destroy();
    c.roundtrip();

    // a window opens floating and centred in the free room (0,32 1600x804)
    let a = c.window("test.a", "A");
    assert_eq!(c.state.wins[a.index].size, (0, 0), "a floating window chooses its own size");
    c.draw(&a, (400, 300), BLUE);
    let info = comp.window("test.a").unwrap();
    assert_eq!(info.rect(), (600, 284, 400, 300), "centred in the free room: {info:?}");
    assert!(info.has("floating") && info.has("active"), "{info:?}");

    // one that asks for more than the free room is made as big as the room less the outer gap (8) and centred, as the
    // session's keep-clear open() does
    let b = c.window("test.b", "B");
    c.draw(&b, (1600, 900), YELLOW);
    assert_eq!(c.state.wins[b.index].size, (1584, 788), "told the free room's size less the gap");
    let info = settle(&comp, &mut c, &b, "test.b", YELLOW);
    assert_eq!(info.rect(), (8, 40, 1584, 788), "{info:?}");

    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.at(800, 10), RGB_RED, "the bar over everything at the top");
    assert_eq!(pic.at(800, 870), RGB_GREEN, "the dock at the bottom");
    assert_eq!(pic.at(800, 450), RGB_YELLOW, "the window in front");
    assert!(pic.fills((8, 40, 1584, 788), RGB_YELLOW, 10), "the window fills the free room less the gap (its corners rounded)");
}

#[test]
fn windows_keep_clear_of_a_dock_that_appears_and_come_back_from_maximize_at_a_normal_size() {
    let _l = limit(60, "keep clear");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let bar = c.layer_with(
        0,
        Layer::Top,
        "test-bar",
        Anchor::Top | Anchor::Left | Anchor::Right,
        (0, BAR_H),
        BAR_H as i32,
        KeyboardInteractivity::None,
    );
    c.draw_layer(&bar, RED);
    // free room 0,32 1600x868: an 800x840 window opens at 400,46 and reaches 886, under where the dock will be
    let w = c.window("test.tall", "Tall");
    c.draw(&w, (800, 840), BLUE);
    assert_eq!(comp.window("test.tall").unwrap().rect(), (400, 46, 800, 840));
    // and one that asks for all of the screen gets the free room less the gap
    let big = c.window("test.big", "Big");
    c.draw(&big, (1600, 900), YELLOW);
    assert_eq!(settle(&comp, &mut c, &big, "test.big", YELLOW).rect(), (8, 40, 1584, 852));
    let dock = c.layer_with(0, Layer::Top, "test-dock", Anchor::Bottom, DOCK, DOCK.1 as i32, KeyboardInteractivity::None);
    c.draw_layer(&dock, GREEN);
    // the dock's room is 836..900: the window is moved up and shortened to the 804 rows left (placement.rs's `fit`)
    let info = settle(&comp, &mut c, &w, "test.tall", BLUE);
    assert_eq!(info.rect(), (400, 32, 800, 804), "{info:?}");
    let info = settle(&comp, &mut c, &big, "test.big", YELLOW);
    assert_eq!(info.rect(), (8, 32, 1584, 804), "{info:?}");

    // maximize (the program asks), then back: a window as big as the free room comes back at three quarters of it, centred
    big.toplevel.set_maximized();
    c.roundtrip();
    assert!(c.state.wins[big.index].states.contains(&MAXIMIZED));
    let info = settle(&comp, &mut c, &big, "test.big", YELLOW);
    assert_eq!(info.rect(), maximized_over_dock((0, 32, 1600, 804)), "maximized to the free room, less the gap over the dock: {info:?}");
    assert!(info.has("maximized"));
    big.toplevel.unset_maximized();
    c.roundtrip();
    assert!(!c.state.wins[big.index].states.contains(&MAXIMIZED));
    let info = settle(&comp, &mut c, &big, "test.big", YELLOW);
    assert_eq!(info.rect(), (200, 133, 1200, 603), "a normal size, centred (placement.rs's `normal`): {info:?}");

    // a small window comes back where it was
    let s = c.window("test.small", "Small");
    c.draw(&s, (400, 300), YELLOW);
    let before = comp.window("test.small").unwrap().rect();
    s.toplevel.set_maximized();
    c.roundtrip();
    settle(&comp, &mut c, &s, "test.small", YELLOW);
    s.toplevel.unset_maximized();
    c.roundtrip();
    let info = settle(&comp, &mut c, &s, "test.small", YELLOW);
    assert_eq!(info.rect(), before);
}

/// A screen that gets smaller (another mode, then another scale) or goes: floating windows are pulled back inside the free room
/// of their screen, none left partly off it, on other desktops too (in the test machine, Settings hung off the right of a
/// 1920x1080 screen switched to 1280x1024).
/// A program that opens its window at exactly the screen's size (it remembers the size it had when it was last closed) is
/// left alone as it opens, like a borderless game. Maximized and brought back, it must not come back at that same size: the
/// window would go from one size of the whole screen to another and never get smaller (2026-11-29, an editor on my PC:
/// "Super+Up was just different variations of full screen").
#[test]
fn a_window_that_opened_at_the_screens_size_comes_back_from_maximize_at_a_normal_size() {
    let _l = limit(60, "back from maximize");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let w = c.window("test.remembers", "Remembers");
    c.draw(&w, (1600, 900), BLUE);
    assert_eq!(settle(&comp, &mut c, &w, "test.remembers", BLUE).rect(), (0, 0, 1600, 900), "as it opened: the whole screen");
    w.toplevel.set_maximized();
    c.roundtrip();
    let info = settle(&comp, &mut c, &w, "test.remembers", BLUE);
    assert!(info.has("maximized"), "{info:?}");
    w.toplevel.unset_maximized();
    c.roundtrip();
    let info = settle(&comp, &mut c, &w, "test.remembers", BLUE);
    assert!(!info.has("maximized"));
    assert_eq!(info.rect(), (200, 113, 1200, 675), "three quarters of the room, centred: {info:?}");
    // and from there it maximizes and comes back to that size, as any window does
    w.toplevel.set_maximized();
    c.roundtrip();
    settle(&comp, &mut c, &w, "test.remembers", BLUE);
    w.toplevel.unset_maximized();
    c.roundtrip();
    assert_eq!(settle(&comp, &mut c, &w, "test.remembers", BLUE).rect(), (200, 113, 1200, 675));
}

/// A program's ordinary window that opened at the whole screen's size while there was no bar yet (the first program of a
/// session, with a size it remembered) is not left under the bar and the dock when they appear. A Wayland window never
/// chooses its own place, so the screen's size at the screen's corner is no borderless game here: it only means there was
/// no bar when it opened.
#[test]
fn a_window_that_opened_at_the_screens_size_is_cleared_when_the_bar_appears() {
    let _l = limit(60, "a screen-sized window and the bar");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let w = c.window("test.early", "Early");
    c.draw(&w, (1600, 900), BLUE);
    assert_eq!(settle(&comp, &mut c, &w, "test.early", BLUE).rect(), (0, 0, 1600, 900), "as it opened: no bar yet");
    let _bar_and_dock = bar_and_dock(&mut c);
    c.roundtrip();
    let free = (0, BAR_H as i32, 1600, 900 - BAR_H as i32 - DOCK.1 as i32);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let info = settle(&comp, &mut c, &w, "test.early", BLUE);
        if info.rect() == free {
            break;
        }
        assert!(Instant::now() < deadline, "still at {:?}, the free room is {free:?}", info.rect());
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn windows_are_pulled_back_inside_a_screen_that_gets_smaller_or_goes() {
    let _l = limit(60, "windows inside a smaller screen");
    let comp = Compositor::start(&["--size", "1920x1080"]);
    let mut c = comp.connect();
    let _ = bar_and_dock(&mut c);
    // as Settings opens: 1060x720, centred in the free room 0,32 1920x984
    let s = c.window("test.settings", "Settings");
    c.draw(&s, (1060, 720), BLUE);
    assert_eq!(comp.window("test.settings").unwrap().rect(), (430, 164, 1060, 720));
    // a wide one on the second desktop
    comp.must("key super+ctrl+2");
    let d = c.window("test.other", "Other");
    c.draw(&d, (800, 300), YELLOW);
    assert_eq!(comp.window("test.other").unwrap().rect(), (560, 374, 800, 300));
    comp.must("key super+ctrl+1");

    // 1280x1024: both moved in from the right edge (bare: no dock there), size and height kept
    comp.must("resize HEADLESS-1 1280x1024");
    assert_eq!(comp.window("test.settings").unwrap().rect(), (220, 164, 1060, 720));
    let other = comp.window("test.other").unwrap();
    assert_eq!((other.rect(), other.workspace), ((480, 374, 800, 300), 2));
    let pic = comp.screenshot("HEADLESS-1");
    assert!(pic.fills((230, 174, 1040, 700), RGB_BLUE, 0), "the whole window on the screen");

    // scale 2 (640x512 to lay out, free room 0,32 640x416): longer than the room, made the room less the gap; the wide one
    // only as wide, and up out of the dock's room
    comp.must("scale HEADLESS-1 2");
    assert_eq!(settle(&comp, &mut c, &s, "test.settings", BLUE).rect(), (8, 40, 624, 400));
    assert_eq!(c.state.wins[d.index].size, (624, 300), "the one on the second desktop told its new size");
    comp.must("key super+ctrl+2");
    assert_eq!(settle(&comp, &mut c, &d, "test.other", YELLOW).rect(), (8, 148, 624, 300));
    comp.must("key super+ctrl+1");

    // a window on a second screen, unplugged: on the first at its place there, then pulled in
    assert_eq!(comp.must("add-output 1024x768"), ["HEADLESS-2"]);
    comp.must("pointer 900 300");
    let e = c.window("test.e", "E");
    c.draw(&e, (400, 300), BLUE);
    assert_eq!(comp.window("test.e").unwrap().rect(), (952, 234, 400, 300), "centred on the second screen");
    comp.must("remove-output HEADLESS-2");
    assert_eq!(comp.window("test.e").unwrap().rect(), (240, 148, 400, 300));
}

#[test]
fn shortcuts_maximize_snap_and_minimize() {
    let _l = limit(60, "shortcuts");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let _ = bar_and_dock(&mut c);
    let w = c.window("test.w", "W");
    c.draw(&w, (400, 300), BLUE);
    assert_eq!(comp.focus(), "window\ttest.w\tW");

    // Super+Up maximizes to the free room (less the gap over the dock), again restores (the session's yggdrasil-snap up)
    comp.must("key super+Up");
    c.roundtrip();
    assert!(c.state.wins[w.index].states.contains(&MAXIMIZED));
    assert_eq!(settle(&comp, &mut c, &w, "test.w", BLUE).rect(), maximized_over_dock((0, 32, 1600, 804)));
    comp.must("key super+Up");
    c.roundtrip();
    assert_eq!(settle(&comp, &mut c, &w, "test.w", BLUE).rect(), (600, 284, 400, 300));

    // Super+Left: the left half of the free room; Super+Down minimizes it as it is (the session's yggdrasil-snap down)
    comp.must("key super+Left");
    c.roundtrip();
    assert!(c.state.wins[w.index].states.contains(&TILED_LEFT));
    let info = settle(&comp, &mut c, &w, "test.w", BLUE);
    assert_eq!(info.rect(), (0, 32, 800, 804));
    assert!(info.has("left"));
    comp.must("key super+Down");
    let info = comp.window("test.w").unwrap();
    assert!(info.has("minimized"), "{info:?}");
    assert_eq!(comp.focus(), "none");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((600, 284, 400, 300), RGB_BLUE), 0, "a minimized window is not drawn");

    // brought back it is on its half again, and its own place and size are not forgotten: maximized and restored, it has them
    comp.must(&format!("activate {}", number_of(&comp, "test.w")));
    assert_eq!(comp.window("test.w").unwrap().rect(), (0, 32, 800, 804));
    comp.must("key super+Up");
    c.roundtrip();
    settle(&comp, &mut c, &w, "test.w", BLUE);
    comp.must("key super+Up");
    c.roundtrip();
    assert_eq!(settle(&comp, &mut c, &w, "test.w", BLUE).rect(), (600, 284, 400, 300));
}

/// A dock that appears between a program's wish for full screen and its first picture of that size pushed the window aside, as if it
/// were still floating, and asked it for a smaller size (YGG-569).
#[test]
fn a_window_about_to_be_full_screen_is_not_moved_clear_of_a_dock() {
    let _l = limit(60, "about to be full screen");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let w = c.window("test.game", "Game");
    c.draw(&w, (640, 480), BLUE);
    w.toplevel.set_fullscreen(None);
    c.roundtrip();
    assert_eq!(c.state.wins[w.index].size, (1600, 900));
    let dock = c.layer_with(0, Layer::Top, "test-dock", Anchor::Bottom, DOCK, DOCK.1 as i32, KeyboardInteractivity::None);
    c.draw_layer(&dock, GREEN);
    c.roundtrip();
    assert_eq!(c.state.wins[w.index].size, (1600, 900), "asked for the whole screen still");
    assert_eq!(comp.window("test.game").unwrap().at, (0, 0));
    assert_eq!(settle(&comp, &mut c, &w, "test.game", BLUE).rect(), (0, 0, 1600, 900));
}

/// `send` of a window on a desktop that is not shown said ok and did nothing (YGG-569).
#[test]
fn a_window_is_sent_to_a_desktop_from_any_other() {
    let _l = limit(60, "sent from another desktop");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let [one, two] = ["test.one", "test.two"].map(|name| {
        let w = c.window(name, name);
        c.draw(&w, (400, 300), BLUE);
        let id = comp.must("active")[0].split('\t').next().unwrap().to_string();
        (w, id)
    });
    let on = |app: &str| comp.window(app).unwrap().workspace;
    let send = |(_, id): &(Window, String), n: u32| comp.ctl(&format!("send {id} {n}"));
    send(&one, 2).unwrap();
    assert_eq!((on("test.one"), on("test.two")), (2, 1));
    // from a desktop that is not shown to another one
    send(&one, 5).unwrap();
    assert_eq!((on("test.one"), comp.must("workspace")), (5, vec!["1".to_string()]));
    assert_eq!(comp.must("workspaces").len(), 5);
    // and to the one that shows: there it is the window in use, and the desktop it was alone on goes
    send(&one, 1).unwrap();
    assert_eq!((on("test.one"), comp.must("workspaces").len()), (1, 4));
    assert!(comp.must("active")[0].starts_with(&format!("{}\t", one.1)));
    // a minimized one is on none
    comp.must(&format!("minimize {}", two.1));
    assert!(send(&two, 3).unwrap_err().contains("minimized"));
}

#[test]
fn a_full_screen_window_covers_the_bar_and_the_dock() {
    let _l = limit(60, "full screen");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let _ = bar_and_dock(&mut c);
    let w = c.window("test.game", "Game");
    c.draw(&w, (640, 480), BLUE);
    w.toplevel.set_fullscreen(None);
    c.roundtrip();
    assert!(c.state.wins[w.index].states.contains(&FULLSCREEN));
    assert_eq!(c.state.wins[w.index].size, (1600, 900));
    let info = settle(&comp, &mut c, &w, "test.game", BLUE);
    assert_eq!(info.rect(), (0, 0, 1600, 900));
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((0, 0, 1600, 900), RGB_BLUE), 1600 * 900, "nothing of the bar or the dock over a full screen window");
    w.toplevel.unset_fullscreen();
    c.roundtrip();
    let info = settle(&comp, &mut c, &w, "test.game", BLUE);
    assert_eq!(info.rect(), (480, 194, 640, 480), "back where it was");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.at(800, 10), RGB_RED, "the bar is back in front");
}

#[test]
fn workspaces_switch_and_take_windows_along() {
    let _l = limit(60, "workspaces");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let mut c = comp.connect();
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    assert_eq!(comp.must("workspace"), ["1"]);

    // Super+Ctrl+2: the second desktop, empty; A stays on the first
    comp.must("key super+ctrl+2");
    assert_eq!(comp.must("workspace"), ["2"]);
    let info = comp.window("test.a").unwrap();
    assert_eq!(info.workspace, 1, "{info:?}");
    assert_eq!(comp.focus(), "none", "nothing to type into on an empty desktop");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((0, 0, 1280, 720), RGB_BLUE), 0, "A is not shown on the second desktop");

    // a window opened here belongs here; Super+Ctrl+Shift+1 sends it to the first
    let b = c.window("test.b", "B");
    c.draw(&b, (300, 200), YELLOW);
    assert_eq!(comp.window("test.b").unwrap().workspace, 2);
    assert_eq!(comp.focus(), "window\ttest.b\tB");
    comp.must("key super+ctrl+shift+1");
    assert_eq!(comp.window("test.b").unwrap().workspace, 1);
    assert_eq!(comp.focus(), "none");

    // Super+Ctrl+Left goes back to the first: both there, the keyboard on the one used last
    comp.must("key super+ctrl+Left");
    assert_eq!(comp.must("workspace"), ["1"]);
    let pic = comp.screenshot("HEADLESS-1");
    assert!(pic.count((0, 0, 1280, 720), RGB_BLUE) > 0 && pic.count((0, 0, 1280, 720), RGB_YELLOW) > 0, "A and B both shown");
    assert!(comp.focus().starts_with("window\t"), "a window has the keyboard: {}", comp.focus());
    assert!(comp.windows().iter().all(|w| w.workspace == 1));
}

/// The panel's desktops wait on `watch` (no asking every few seconds): a line at once, one when a window opens or the desktop
/// shown changes, and nothing while nothing that shows changes (the pointer moving, the same desktop asked for again).
#[test]
fn a_watch_hears_the_desktops_change_and_nothing_else() {
    use std::io::{BufRead, BufReader, Write};
    let _l = limit(60, "desktops watch");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let mut s = std::os::unix::net::UnixStream::connect(&comp.ctl).unwrap();
    s.write_all(b"watch\n").unwrap();
    let mut r = BufReader::new(s);
    // the lines that come within `ms`
    let mut heard = |ms: u64| {
        r.get_ref().set_read_timeout(Some(Duration::from_millis(ms))).unwrap();
        let mut n = vec![];
        let mut line = String::new();
        while r.read_line(&mut line).is_ok_and(|k| k > 0) {
            n.push(line.trim_end().to_string());
            line.clear();
        }
        n
    };
    assert_eq!(heard(2000), ["desktops"], "one at once");
    assert!(heard(400).is_empty(), "nothing while nothing happens");
    comp.must("pointer 300 300");
    comp.must("pointer 600 400");
    assert!(heard(400).is_empty(), "the pointer moving is not the desktops changing");

    let mut c = comp.connect();
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    assert_eq!(heard(1000), ["desktops"], "a window came to the first desktop");
    comp.must("workspace 2");
    assert_eq!(heard(1000), ["desktops"], "the second desktop shown");
    comp.must("workspace 2");
    assert!(heard(400).is_empty(), "the same one again changes nothing");
    comp.must("workspace 1");
    assert_eq!(heard(1000), ["desktops"], "back to the first");

    // YGG-145: a held button alone says nothing; a window being moved says "move", and "moved" when it is let go (the panel
    // looks for a drag to the notch only in between)
    let (_k, _p) = c.input();
    let r = comp.window("test.a").unwrap().rect();
    let at = (r.0 + 60, r.1 + 60);
    comp.must(&format!("pointer {} {}", at.0, at.1));
    c.until("the pointer on the window", |st| st.pointer_on == Some(a.surface.id()));
    c.state.button_serial = 0;
    comp.must("press");
    c.until("the press", |st| st.button_serial != 0);
    assert!(heard(400).is_empty(), "a press moves no window");
    a.toplevel._move(&c.seat, c.state.button_serial);
    c.roundtrip();
    comp.must(&format!("pointer {} {}", at.0 + 40, at.1 + 20));
    assert_eq!(heard(1000), ["move"], "the window follows the pointer");
    comp.must(&format!("pointer {} {}", at.0 + 80, at.1 + 30));
    assert!(heard(400).is_empty(), "said once while it lasts");
    comp.must("release");
    assert_eq!(heard(1000), ["moved"], "let go");
}

#[test]
fn the_keyboard_follows_clicks_new_windows_and_an_exclusive_panel() {
    let _l = limit(60, "keyboard focus");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    assert!(c.state.keymap, "a keymap is sent");
    let a = c.window("test.a", "A");
    c.draw(&a, (600, 400), BLUE);
    c.roundtrip();
    assert_eq!(c.state.kb_focus, Some(a.surface.id()), "a new window gets the keyboard");

    // the terminal stand-in: typing reaches the window with the keyboard
    comp.must("type ls");
    c.roundtrip();
    assert_eq!(c.state.keys, [(a.surface.id(), KEY_L), (a.surface.id(), KEY_S)]);

    // a second window takes it; snapped to the left half, A shows to its right
    let b = c.window("test.b", "B");
    c.draw(&b, (300, 200), YELLOW);
    c.roundtrip();
    assert_eq!(c.state.kb_focus, Some(b.surface.id()));
    comp.must("key super+Left");
    c.roundtrip();
    settle(&comp, &mut c, &b, "test.b", YELLOW);
    let ra = comp.window("test.a").unwrap().rect();
    // a click on A (right of B) gives it the keyboard and raises it
    comp.must(&format!("pointer {} {}", ra.0 + ra.2 - 20, ra.1 + 20));
    comp.must("click");
    c.roundtrip();
    assert_eq!(c.state.kb_focus, Some(a.surface.id()));
    assert_eq!(comp.focus(), "window\ttest.a\tA");
    assert!(comp.window("test.a").unwrap().has("active"));
    comp.must("type hi");
    c.roundtrip();
    assert_eq!(&typed(&c.state.keys)[2..], [(a.surface.id(), KEY_H), (a.surface.id(), KEY_I)]);
    // and back to B by a click on it
    comp.must("pointer 20 400");
    comp.must("click");
    c.roundtrip();
    assert_eq!(c.state.kb_focus, Some(b.surface.id()));

    // a panel that asks for the keyboard exclusively (the start menu) gets it as soon as it shows...
    let menu = c.layer_with(0, Layer::Overlay, "test-menu", Anchor::Top | Anchor::Left, (300, 400), 0, KeyboardInteractivity::Exclusive);
    c.draw_layer(&menu, GREEN);
    c.roundtrip();
    assert_eq!(comp.focus(), "layer\ttest-menu\tHEADLESS-1");
    assert_eq!(c.state.kb_focus, Some(menu.surface.id()));
    comp.must("type s");
    c.roundtrip();
    assert_eq!(c.state.keys.last(), Some(&(menu.surface.id(), KEY_S)));
    // ...one that asks on demand (a notification) does not take it
    let toast = c.layer_with(0, Layer::Overlay, "test-toast", Anchor::Top | Anchor::Right, (300, 80), 0, KeyboardInteractivity::OnDemand);
    c.draw_layer(&toast, YELLOW);
    assert_eq!(comp.focus(), "layer\ttest-menu\tHEADLESS-1");
    // and when the menu closes, the keyboard goes back to the window (the session's layer.closed rule)
    menu.layer.destroy();
    menu.surface.destroy();
    c.roundtrip();
    c.roundtrip();
    assert_eq!(comp.focus(), "window\ttest.b\tB");
    assert_eq!(c.state.kb_focus, Some(b.surface.id()));
}

/// A pop-up panel that asks for the keyboard on demand (the panel's `yggdrasil-popup`), on output `output`, clicked so it has
/// the keyboard.
fn clicked_popup(comp: &Compositor, c: &mut Client, output: usize, name: &str) -> LayerSurf {
    let p = c.layer_with(output, Layer::Overlay, name, Anchor::Top | Anchor::Left, (300, 200), 0, KeyboardInteractivity::OnDemand);
    c.draw_layer(&p, GREEN);
    let (x, y) = if output == 0 { (20, 20) } else { (1300, 20) };
    comp.must(&format!("pointer {x} {y}"));
    comp.must("click");
    c.roundtrip();
    let out = if output == 0 { "HEADLESS-1" } else { "HEADLESS-2" };
    assert_eq!(comp.focus(), format!("layer\t{name}\t{out}"), "a click on an on-demand panel gives it the keyboard");
    assert_eq!(c.state.kb_focus, Some(p.surface.id()));
    p
}

#[test]
fn the_keyboard_leaves_a_panel_that_goes_however_it_goes() {
    let _l = limit(60, "keyboard back from a panel");
    let comp = Compositor::start(&["--output", "1280x720", "--output", "1280x720"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    c.roundtrip();
    let a_has_it = |comp: &Compositor, c: &mut Client, how: &str| {
        c.roundtrip();
        assert_eq!(comp.focus(), "window\ttest.a\tA", "{how}: the keyboard is the window's again");
        c.state.keys.clear();
        comp.must("type s");
        c.roundtrip();
        assert_eq!(typed(&c.state.keys), [(a.surface.id(), KEY_S)], "{how}: keys reach the window");
    };
    let p = clicked_popup(&comp, &mut c, 0, "test-popup");
    // unmapped (a null buffer)
    p.surface.attach(None, 0, 0);
    p.surface.commit();
    a_has_it(&comp, &mut c, "unmapped");

    // destroyed as a program should (the role first)
    let p = clicked_popup(&comp, &mut c, 0, "test-popup-2");
    p.layer.destroy();
    p.surface.destroy();
    a_has_it(&comp, &mut c, "destroyed");

    // its surface destroyed while the layer object lives on (a program ending its surfaces in the wrong order): the keyboard
    // must not stay with a surface that is no more
    let p = clicked_popup(&comp, &mut c, 0, "test-popup-3");
    p.surface.destroy();
    a_has_it(&comp, &mut c, "its surface destroyed");

    // its screen unplugged
    let _p = clicked_popup(&comp, &mut c, 1, "test-popup-4");
    comp.must("remove-output HEADLESS-2");
    a_has_it(&comp, &mut c, "its screen went");

    // `layers` tells what each panel asks of the keyboard, `focus` who has it
    let _p = clicked_popup(&comp, &mut c, 0, "test-popup-5");
    let line = comp.must("layers").into_iter().find(|l| l.contains("test-popup-5")).unwrap();
    assert_eq!(line, "HEADLESS-1\ttest-popup-5\tOverlay\t0,0\t300x200\ton-demand");
}

/// A window closing while a panel's pop-up has the keyboard (the calendar open while a program ends): the pop-up keeps it,
/// since what is typed belongs to what is open; once the pop-up goes, the keyboard goes to the window now in front.
#[test]
fn a_window_closing_leaves_the_keyboard_with_the_panel_that_has_it() {
    let _l = limit(60, "a window closing under a pop-up");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    let b = c.window("test.b", "B");
    c.draw(&b, (400, 300), YELLOW);
    c.roundtrip();
    assert_eq!(comp.focus(), "window\ttest.b\tB");
    let p = clicked_popup(&comp, &mut c, 0, "test-popup");

    b.toplevel.destroy();
    b.xdg.destroy();
    b.surface.destroy();
    c.roundtrip();
    comp.wait(10, "B gone", |c| c.window("test.b").is_none());
    c.roundtrip();
    assert_eq!(comp.focus(), "layer\ttest-popup\tHEADLESS-1", "the pop-up keeps the keyboard when a window closes");
    c.state.keys.clear();
    comp.must("type s");
    c.roundtrip();
    assert_eq!(typed(&c.state.keys), [(p.surface.id(), KEY_S)], "keys still reach the pop-up");

    p.layer.destroy();
    p.surface.destroy();
    c.roundtrip();
    c.roundtrip();
    assert_eq!(comp.focus(), "window\ttest.a\tA", "the pop-up gone, the window in front has the keyboard");
    c.state.keys.clear();
    comp.must("type s");
    c.roundtrip();
    assert_eq!(typed(&c.state.keys), [(a.surface.id(), KEY_S)], "keys reach A");
}

/// A program refused as a second locker cannot unlock the session: it still holds its lock object after "finished" (not a
/// destructor), and its unlock_and_destroy must not end the lock another program holds (Smithay 0.7.0 passed it on to the
/// compositor without saying whose lock it was: a lock screen bypass).
#[test]
fn a_refused_locker_cannot_unlock_the_session() {
    let _l = limit(60, "a refused locker unlocking");
    let comp = Compositor::start(&["--size", "800x600"]);
    // the lock screen locks
    let mut l = comp.connect();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).expect("ext-session-lock");
    let lock = mgr.lock(&l.qh, ());
    let s = l.compositor.create_surface(&l.qh, ());
    let _ls = lock.get_lock_surface(&s, &l.wl_outputs[0], &l.qh, 0);
    l.until("locked", |s| s.locked && !s.lock_sizes.is_empty());
    assert_eq!(comp.must("lock")[0], "locked");
    // another program asks to lock, is refused, and asks to unlock all the same
    let mut a = comp.connect();
    let mgr2: ExtSessionLockManagerV1 = a.globals.bind(&a.qh, 1..=1, ()).unwrap();
    let lock2 = mgr2.lock(&a.qh, ());
    a.until("refused", |s| s.lock_finished);
    lock2.unlock_and_destroy();
    let _ = a.conn.flush();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(comp.must("lock")[0], "locked", "the session stays locked: only the lock screen that locked it may unlock it");
    // the lock screen itself still can
    lock.unlock_and_destroy();
    l.roundtrip();
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

/// A program refused as a second locker cannot put up a lock screen of its own: its lock surface is neither shown nor given
/// the keyboard (it would see the password typed into it), and the real lock screen keeps the screen and the keys.
#[test]
fn a_refused_locker_cannot_show_its_own_lock_screen() {
    let _l = limit(60, "a refused locker's lock surface");
    let comp = Compositor::start(&["--size", "800x600"]);
    let draw = |c: &mut Client, s: &wayland_client::protocol::wl_surface::WlSurface, i: usize, argb: u32| {
        c.until("its configure", |st| st.lock_sizes.contains_key(&i));
        let (w, h) = c.state.lock_sizes[&i];
        let b = c.buffer(w as i32, h as i32, argb);
        s.attach(Some(&b), 0, 0);
        s.damage_buffer(0, 0, w as i32, h as i32);
        s.commit();
        c.roundtrip();
    };
    // the real lock screen, red
    let mut l = comp.connect();
    let (_lk, _lp) = l.input();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
    let lock = mgr.lock(&l.qh, ());
    let s = l.compositor.create_surface(&l.qh, ());
    let _ls = lock.get_lock_surface(&s, &l.wl_outputs[0], &l.qh, 0);
    l.until("locked", |st| st.locked);
    draw(&mut l, &s, 0, RED);
    assert_eq!(comp.screenshot("HEADLESS-1").count((0, 0, 800, 600), RGB_RED), 800 * 600);
    // a refused locker makes a lock surface of its own, blue
    let mut a = comp.connect();
    let (_ak, _ap) = a.input();
    let mgr2: ExtSessionLockManagerV1 = a.globals.bind(&a.qh, 1..=1, ()).unwrap();
    let lock2 = mgr2.lock(&a.qh, ());
    a.until("refused", |st| st.lock_finished);
    let s2 = a.compositor.create_surface(&a.qh, ());
    let _ls2 = lock2.get_lock_surface(&s2, &a.wl_outputs[0], &a.qh, 0);
    a.roundtrip();
    std::thread::sleep(Duration::from_millis(300));
    a.roundtrip();
    if a.state.lock_sizes.contains_key(&0) {
        let (w, h) = a.state.lock_sizes[&0];
        let b = a.buffer(w as i32, h as i32, BLUE);
        s2.attach(Some(&b), 0, 0);
        s2.damage_buffer(0, 0, w as i32, h as i32);
        s2.commit();
        a.roundtrip();
    }
    // the screen is still the real lock's, and so are the keys
    assert_eq!(comp.screenshot("HEADLESS-1").count((0, 0, 800, 600), RGB_RED), 800 * 600, "the real lock screen is still shown");
    comp.must("type x");
    l.roundtrip();
    a.roundtrip();
    assert!(a.state.keys.is_empty(), "no key reached the refused locker: {:?}", a.state.keys);
    assert_eq!(l.state.keys.len(), 1, "the real lock screen got the key");
    lock.unlock_and_destroy();
    l.roundtrip();
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

#[test]
fn the_lock_covers_every_output_and_takes_all_input_until_unlocked() {
    let _l = limit(60, "session lock");
    let comp = Compositor::start(&["--output", "1280x720", "--output", "1024x768@2"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let w = c.window("test.secret", "Secret");
    c.draw(&w, (400, 300), BLUE);
    c.roundtrip();
    assert_eq!(c.state.kb_focus, Some(w.surface.id()));

    // the locker: a client of its own, one lock surface per output
    let mut l = comp.connect();
    let (_lk, _lp) = l.input();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).expect("ext-session-lock");
    let lock = mgr.lock(&l.qh, ());
    let mut surfaces = vec![];
    for (i, o) in l.wl_outputs.clone().iter().enumerate() {
        let s = l.compositor.create_surface(&l.qh, ());
        let ls = lock.get_lock_surface(&s, o, &l.qh, i);
        surfaces.push((s, ls));
    }
    l.until("the lock surfaces' sizes", |s| s.lock_sizes.len() == 2);
    assert_eq!(l.state.lock_sizes[&0], (1280, 720));
    assert_eq!(l.state.lock_sizes[&1], (512, 384), "logical size at scale 2");
    l.until("locked", |s| s.locked);
    for (i, (s, _)) in surfaces.iter().enumerate() {
        let (w, h) = l.state.lock_sizes[&i];
        let scale = if i == 1 { 2 } else { 1 };
        let b = l.buffer(w as i32 * scale, h as i32 * scale, RED);
        s.set_buffer_scale(scale);
        s.attach(Some(&b), 0, 0);
        s.damage_buffer(0, 0, w as i32 * scale, h as i32 * scale);
        s.commit();
    }
    l.roundtrip();
    assert_eq!(comp.must("lock"), ["locked", "HEADLESS-1\t1280x720", "HEADLESS-2\t512x384"]);

    // every output shows the lock, nothing of the session
    let one = comp.screenshot("HEADLESS-1");
    assert_eq!(one.count((0, 0, 1280, 720), RGB_RED), 1280 * 720);
    let two = comp.screenshot("HEADLESS-2");
    assert_eq!(two.count((0, 0, 1024, 768), RGB_RED), 1024 * 768);

    // the keyboard is the lock's: keys and clicks never reach the window
    assert_eq!(comp.focus(), "lock\tHEADLESS-1");
    c.roundtrip();
    assert_ne!(c.state.kb_focus, Some(w.surface.id()), "the window lost the keyboard");
    comp.must("type hi");
    comp.must("pointer 640 360");
    comp.must("click");
    comp.must("key super+ctrl+2");
    c.roundtrip();
    l.roundtrip();
    assert!(c.state.keys.is_empty(), "no key reached the window: {:?}", c.state.keys);
    // the lock got every key, Super+Ctrl+2 too: no shortcut runs while locked (only the media keys
    // do: below)
    assert_eq!(l.state.keys.iter().map(|(_, k)| *k).collect::<Vec<_>>(), [KEY_H, KEY_I, 125, 29, 3]);
    assert_eq!(comp.must("workspace"), ["1"], "Super+Ctrl+2 did nothing while locked");

    // a second locker is refused
    let mut l2 = comp.connect();
    let mgr2: ExtSessionLockManagerV1 = l2.globals.bind(&l2.qh, 1..=1, ()).unwrap();
    let _lock2 = mgr2.lock(&l2.qh, ());
    l2.until("the second lock refused", |s| s.lock_finished);
    assert!(!l2.state.locked);

    // unlock: the session shows again and the keyboard goes back to the window
    lock.unlock_and_destroy();
    l.roundtrip();
    assert_eq!(comp.must("lock"), ["unlocked"]);
    let one = comp.screenshot("HEADLESS-1");
    assert!(one.count((0, 0, 1280, 720), RGB_BLUE) > 0);
    assert_eq!(comp.focus(), "window\ttest.secret\tSecret");
}

#[test]
fn a_locker_that_dies_leaves_the_screen_locked() {
    let _l = limit(60, "lock crash");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let w = c.window("test.secret", "Secret");
    c.draw(&w, (400, 300), BLUE);
    {
        let mut l = comp.connect();
        let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
        let lock = mgr.lock(&l.qh, ());
        let s = l.compositor.create_surface(&l.qh, ());
        let _ls = lock.get_lock_surface(&s, &l.wl_outputs[0], &l.qh, 0);
        l.until("locked", |s| s.locked && !s.lock_sizes.is_empty());
        // the connection ends here without unlocking (a crash)
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(comp.must("lock")[0], "locked", "the session stays locked (ext-session-lock requires it)");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((0, 0, 800, 600), RGB_BLUE), 0, "nothing of the session shows");
    c.roundtrip();

    // a new locker may take over (yggdrasil-idle starts one again) and unlock
    let mut l = comp.connect();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
    let lock = mgr.lock(&l.qh, ());
    let s = l.compositor.create_surface(&l.qh, ());
    let _ls = lock.get_lock_surface(&s, &l.wl_outputs[0], &l.qh, 0);
    l.until("the new locker holds the lock", |s| s.locked && !s.lock_sizes.is_empty());
    let b = l.buffer(800, 600, RED);
    s.attach(Some(&b), 0, 0);
    s.commit();
    l.roundtrip();
    assert_eq!(comp.must("lock"), ["locked", "HEADLESS-1\t800x600"]);
    lock.unlock_and_destroy();
    l.roundtrip();
    assert_eq!(comp.must("lock"), ["unlocked"]);
    assert!(comp.screenshot("HEADLESS-1").count((0, 0, 800, 600), RGB_BLUE) > 0);
}

/// A lock given up (`destroy`) once it was confirmed never unlocks the session: a protocol error, and the session stays locked
/// with nothing of it shown. The next locker takes over and can unlock, and the session is usable again. A refused locker's lock
/// given up leaves the lock another program holds alone. (One given up before `locked`: tests/lock.rs.)
#[test]
fn a_confirmed_lock_given_up_never_unlocks_the_session() {
    let _l = limit(60, "a lock given up");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let w = c.window("test.secret", "Secret");
    c.draw(&w, (400, 300), BLUE);
    c.roundtrip();
    let mut a = comp.connect();
    let mgr: ExtSessionLockManagerV1 = a.globals.bind(&a.qh, 1..=1, ()).expect("ext-session-lock");
    let lock = mgr.lock(&a.qh, ());
    a.until("locked", |s| s.locked);
    lock.destroy();
    // (the lock object is gone on this side, so the error names none: only its code tells)
    let e = a.protocol_error("a confirmed lock given up");
    assert_eq!(e.code, 0, "invalid_destroy: {e:?}");
    drop(a);
    assert_eq!(comp.must("lock"), ["locked"], "a confirmed lock given up leaves the session locked");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((0, 0, 800, 600), RGB_BLUE), 0, "nothing of the session shows");
    c.roundtrip();

    // the next locker takes over
    let mut l = comp.connect();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
    let lock = mgr.lock(&l.qh, ());
    let s = l.compositor.create_surface(&l.qh, ());
    let _ls = lock.get_lock_surface(&s, &l.wl_outputs[0], &l.qh, 0);
    l.until("the next locker holds the lock", |s| s.locked && !s.lock_sizes.is_empty());
    let b = l.buffer(800, 600, RED);
    s.attach(Some(&b), 0, 0);
    s.commit();
    l.roundtrip();
    // a refused locker gives its own lock up
    let mut r = comp.connect();
    let mgr2: ExtSessionLockManagerV1 = r.globals.bind(&r.qh, 1..=1, ()).unwrap();
    let refused = mgr2.lock(&r.qh, ());
    r.until("refused", |s| s.lock_finished);
    refused.destroy();
    r.roundtrip();
    assert_eq!(comp.must("lock"), ["locked", "HEADLESS-1\t800x600"], "the lock another program holds stays");
    assert_eq!(comp.screenshot("HEADLESS-1").count((0, 0, 800, 600), RGB_RED), 800 * 600, "and is still shown");
    // and its own locker unlocks
    lock.unlock_and_destroy();
    l.roundtrip();
    assert_eq!(comp.must("lock"), ["unlocked"]);
    assert_eq!(comp.focus(), "window\ttest.secret\tSecret", "the window has the keyboard again");
    assert!(comp.screenshot("HEADLESS-1").count((0, 0, 800, 600), RGB_BLUE) > 0, "and shows");
}

#[test]
fn only_the_media_keys_work_on_the_lock_screen() {
    let _l = limit(30, "media keys while locked");
    // shortcuts of the test's own (shortcuts.conf in the private home): each leaves a file behind when it runs
    let comp = Compositor::start_with(&["--size", "640x480"], |dir| {
        let conf = dir.join("home/.config/yggdrasil");
        std::fs::create_dir_all(&conf).unwrap();
        let text = format!("XF86AudioMute = exec touch {0}/muted\nSuper+E = exec touch {0}/files\n", dir.display());
        std::fs::write(conf.join("shortcuts.conf"), text).unwrap();
    });
    let ran = |name: &str| {
        let p = comp.dir.join(name);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !p.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        p.exists()
    };
    let mut l = comp.connect();
    let (_k, _p) = l.input();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
    let lock = mgr.lock(&l.qh, ());
    let s = l.compositor.create_surface(&l.qh, ());
    let _ls = lock.get_lock_surface(&s, &l.wl_outputs[0], &l.qh, 0);
    l.until("locked", |s| s.locked && !s.lock_sizes.is_empty());

    comp.must("key XF86AudioMute");
    assert!(ran("muted"), "the mute key works on the lock screen");
    comp.must("key super+e");
    assert!(!ran("files"), "Super+E does not start anything while locked");
    l.roundtrip();
    let keys: Vec<u32> = l.state.keys.iter().map(|(_, k)| *k).collect();
    assert_eq!(keys, [125, 18], "the lock got Super+E, not the mute key");

    lock.unlock_and_destroy();
    l.roundtrip();
    comp.must("key super+e");
    assert!(ran("files"), "unlocked, Super+E runs again");
}

#[test]
fn screen_copies_return_what_is_shown() {
    let _l = limit(90, "screencopy");
    let comp = Compositor::start(&["--output", "1280x720", "--output", "800x600@2"]);
    let mut c = comp.connect();
    let bar = c.layer_with(
        0,
        Layer::Top,
        "test-bar",
        Anchor::Top | Anchor::Left | Anchor::Right,
        (0, BAR_H),
        BAR_H as i32,
        KeyboardInteractivity::None,
    );
    c.draw_layer(&bar, RED);
    let w = c.window("test.w", "W");
    c.draw(&w, (400, 300), BLUE);
    let mgr: ZwlrScreencopyManagerV1 = c.globals.bind(&c.qh, 1..=3, ()).expect("wlr-screencopy");

    // the whole output: the same picture as the compositor's own screenshot
    let (pic, st) = copy(&mut c, &mgr, 0, None, false);
    assert_eq!((pic.w, pic.h), (1280, 720));
    assert_eq!(st.buffer, Some((1, 1280, 720, 1280 * 4)));
    let shot = comp.screenshot("HEADLESS-1");
    assert!(pic.rgb == shot.rgb, "the copy is the screen");
    assert_eq!(pic.at(10, 10), RGB_RED);

    // a part of it: the window's rectangle, all blue (but for its rounded corners)
    let r = comp.window("test.w").unwrap().rect();
    let (part, _) = copy(&mut c, &mgr, 0, Some(r), false);
    assert_eq!((part.w, part.h), (400, 300));
    assert!(part.fills((0, 0, 400, 300), RGB_BLUE, 10));

    // a part of the scale 2 output is twice as many pixels each way
    let (half, _) = copy(&mut c, &mgr, 1, Some((10, 10, 100, 50)), false);
    assert_eq!((half.w, half.h), (200, 100));

    // with damage: the first copy at once, the next only after something changed
    let (_, first) = copy(&mut c, &mgr, 0, None, true);
    assert!(!first.damage.is_empty());
    let i = c.state.copies.len();
    c.state.copies.push(CopyState::default());
    let frame = mgr.capture_output(0, &c.wl_outputs[0], &c.qh, i);
    c.until("the buffer size", |s| s.copies[i].buffer_done);
    let (pool, file) = c.pool(1280 * 720 * 4);
    let buf = pool.create_buffer(0, 1280, 720, 1280 * 4, wayland_client::protocol::wl_shm::Format::Xrgb8888, &c.qh, ());
    frame.copy_with_damage(&buf);
    for _ in 0..10 {
        c.roundtrip();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!c.state.copies[i].ready, "no change, no copy yet");
    c.draw(&w, (400, 300), YELLOW);
    c.until("the copy after a change", |s| s.copies[i].ready);
    let mut data = vec![0u8; 1280 * 720 * 4];
    file.read_exact_at(&mut data, 0).unwrap();
    let after = Picture::from_xrgb(1280, 720, 1280 * 4, &data);
    assert!(after.fills(r, RGB_YELLOW, 10), "the change is in the copy");

    // while locked, a copy shows the lock and nothing else
    let mut l = comp.connect();
    let lmgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
    let lock = lmgr.lock(&l.qh, ());
    let s = l.compositor.create_surface(&l.qh, ());
    let _ls = lock.get_lock_surface(&s, &l.wl_outputs[0], &l.qh, 0);
    l.until("locked", |s| s.locked && s.lock_sizes.contains_key(&0));
    let (pic, _) = copy(&mut c, &mgr, 0, None, false);
    assert_eq!(pic.count((0, 0, 1280, 720), RGB_YELLOW), 0, "the window does not show through the lock");
    assert_eq!(pic.count((0, 0, 1280, 720), RGB_RED), 0, "nor the bar");
}

#[test]
fn a_copy_into_a_wrong_buffer_is_a_protocol_error() {
    let _l = limit(30, "screencopy error");
    let comp = Compositor::start(&["--size", "640x480"]);
    let mut c = comp.connect();
    let mgr: ZwlrScreencopyManagerV1 = c.globals.bind(&c.qh, 1..=3, ()).unwrap();
    c.state.copies.push(CopyState::default());
    let frame = mgr.capture_output(0, &c.wl_outputs[0], &c.qh, 0);
    c.until("the buffer size", |s| s.copies[0].buffer_done);
    let (pool, _f) = c.pool(100 * 100 * 4);
    let buf = pool.create_buffer(0, 100, 100, 400, wayland_client::protocol::wl_shm::Format::Xrgb8888, &c.qh, ());
    frame.copy(&buf);
    assert!(c.queue.roundtrip(&mut c.state).is_err(), "a buffer of the wrong size ends the connection");
    // the compositor goes on
    assert_eq!(comp.must("outputs").len(), 1);
}

#[test]
fn grim_takes_the_same_screenshot() {
    let _l = limit(60, "grim");
    let grim = std::path::Path::new("/usr/bin/grim");
    if !grim.exists() {
        assert!(std::env::var_os("YGGDRASIL_TEST_APPS_REQUIRED").is_none(), "grim is not installed");
        eprintln!("skipped: /usr/bin/grim is not installed");
        return;
    }
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let w = c.window("test.w", "W");
    c.draw(&w, (300, 200), BLUE);
    let file = comp.dir.join("grim.png");
    let mut cmd = std::process::Command::new(grim);
    cmd.args(["-o", "HEADLESS-1"]).arg(&file).env_clear();
    cmd.env("XDG_RUNTIME_DIR", comp.dir.join("run"))
        .env("WAYLAND_DISPLAY", comp.wayland.file_name().unwrap())
        .env("HOME", comp.dir.join("home"));
    let out = dies_with_test(&mut cmd).output().expect("grim runs");
    assert!(out.status.success(), "grim: {}", String::from_utf8_lossy(&out.stderr));
    let pic = Picture::load(&file);
    let shot = comp.screenshot("HEADLESS-1");
    assert_eq!((pic.w, pic.h), (800, 600));
    assert!(pic.rgb == shot.rgb, "grim's picture is the screen");
    assert!(pic.fills((250, 200, 300, 200), RGB_BLUE, 10));
}

#[test]
fn screens_go_off_and_on_through_output_power() {
    let _l = limit(30, "output power");
    let comp = Compositor::start(&["--outputs", "2", "--size", "640x480"]);
    let mut c = comp.connect();
    let w = c.window("test.w", "W");
    c.draw(&w, (200, 100), BLUE);
    let mgr: ZwlrOutputPowerManagerV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("wlr-output-power");
    let p0 = mgr.get_output_power(&c.wl_outputs[0], &c.qh, 0);
    let _p1 = mgr.get_output_power(&c.wl_outputs[1], &c.qh, 1);
    c.until("the modes", |s| s.power.len() == 2);
    assert_eq!(c.state.power[&0], 1, "on at start");

    // off, as yggdrasil-idle does after the idle time: black, and listed as off
    p0.set_mode(Mode::Off);
    c.until("off", |s| s.power[&0] == 0);
    assert!(comp.must("outputs")[0].ends_with(" power=off"));
    assert!(!comp.must("outputs")[1].contains("power=off"), "only that one");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((0, 0, 640, 480), (0, 0, 0)), 640 * 480);
    // on again at the first input
    p0.set_mode(Mode::On);
    c.until("on", |s| s.power[&0] == 1);
    assert!(comp.screenshot("HEADLESS-1").count((0, 0, 640, 480), RGB_BLUE) > 0);
    // the control socket switches too, and the program holding the control hears it
    comp.must("power HEADLESS-1 off");
    c.until("told off", |s| s.power[&0] == 0);
    comp.must("power HEADLESS-1 on");
    c.until("told on", |s| s.power[&0] == 1);
}

#[test]
fn idle_is_told_after_the_timeout_and_input_ends_it() {
    let _l = limit(30, "idle");
    let comp = Compositor::start(&["--size", "640x480"]);
    let mut c = comp.connect();
    let notifier: ExtIdleNotifierV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("ext-idle-notify");
    let _n = notifier.get_idle_notification(300, &c.seat, &c.qh, 0);
    c.until("idle after 300 ms", |s| s.idled.get(&0) == Some(&1));
    assert_eq!(c.state.resumed.get(&0), None);
    comp.must("pointer 100 100");
    c.until("resumed at the first input", |s| s.resumed.get(&0) == Some(&1));
    comp.must("key shift");
    c.until("idle again", |s| s.idled.get(&0) == Some(&2));
}

#[test]
fn a_program_that_ends_while_keeping_the_screen_awake_lets_it_sleep() {
    let _l = limit(30, "the idle inhibitor of a program that ended");
    let comp = Compositor::start(&["--size", "640x480"]);
    let mut c = comp.connect();
    let notifier: ExtIdleNotifierV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("ext-idle-notify");
    {
        // a video player keeps the screen awake while its window shows ...
        let mut v = comp.connect();
        let w = v.window("test.video", "Video");
        v.draw(&w, (200, 100), BLUE);
        let inhibit: ZwpIdleInhibitManagerV1 = v.globals.bind(&v.qh, 1..=1, ()).expect("idle-inhibit");
        let _inhibitor = inhibit.create_inhibitor(&w.surface, &v.qh, ());
        v.roundtrip();
        let _n = notifier.get_idle_notification(300, &c.seat, &c.qh, 0);
        std::thread::sleep(Duration::from_millis(900));
        c.roundtrip();
        assert_eq!(c.state.idled.get(&0), None, "no idle while it plays");
        // ... and ends without letting go (it crashed or was killed): its connection closes, the inhibitor never destroyed
    }
    // the screen may sleep again (YGG-88: the dead surface stayed listed, and idle never came again in the session)
    c.until("idle once the program has gone", |s| s.idled.get(&0) == Some(&1));
}

/// A window's number in `clients`.
fn number_of(comp: &Compositor, app_id: &str) -> String {
    let lines = comp.must("clients");
    let line = lines.iter().find(|l| l.split('\t').nth(1) == Some(app_id)).unwrap_or_else(|| panic!("{app_id} in {lines:?}"));
    line.split('\t').next().unwrap().to_string()
}

/// A program asked to close while it is not drawn (minimized, or on another workspace) may need frames to act on it: an
/// eframe program closes in its next frames, and a hidden window got none, so a sign-out and a restart found Minos still
/// open (2026-11-20). After asking, the compositor answers its frame requests for a while.
#[test]
fn a_hidden_window_asked_to_close_gets_the_frames_to_close_in() {
    let _l = limit(60, "a hidden window asked to close");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let mut c = comp.connect();
    let frames_come = |c: &mut Client, w: &Window, n: u32, what: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while c.frames(w) < n {
            assert!(std::time::Instant::now() < deadline, "{what}: {} frames of {n}", c.frames(w));
            std::thread::sleep(Duration::from_millis(20));
            c.roundtrip();
        }
    };
    for (app, how) in [("test.min", "minimized"), ("test.away", "on another workspace")] {
        let w = c.window(app, "Hidden");
        c.draw(&w, (400, 300), BLUE);
        if how == "minimized" {
            comp.must(&format!("minimize {}", number_of(&comp, app)));
            comp.wait(10, "minimized", |c| c.window(app).is_some_and(|i| i.has("minimized")));
        } else {
            comp.must("workspace 2");
        }
        // a frame asked for while hidden is not answered: nothing of it is drawn
        c.frame(&w);
        std::thread::sleep(Duration::from_millis(300));
        c.roundtrip();
        assert_eq!(c.frames(&w), 0, "{how}: no frames while hidden");
        // asked to close: the close comes, and so do the frames it closes in (eframe repaints twice to close)
        comp.must(&format!("close {}", number_of(&comp, app)));
        c.roundtrip();
        assert!(c.state.wins[w.index].close_asked, "{how}: asked to close");
        frames_come(&mut c, &w, 1, how);
        c.frame(&w);
        frames_come(&mut c, &w, 2, how);
        w.toplevel.destroy();
        w.xdg.destroy();
        w.surface.destroy();
        c.roundtrip();
        comp.wait(10, "closed", |c| c.window(app).is_none());
        comp.must("workspace 1");
    }
}
