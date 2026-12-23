//! X11 programs through XWayland on the headless backend: what a window manager must do for them. Skipped where XWayland
//! is not installed.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::*;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt, CreateWindowAux, EventMask, ImageFormat, PropMode, Rectangle, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;

/// The compositor with XWayland (tests/common), and the X display it printed.
fn with_xwayland() -> (Compositor, String) {
    with_xwayland_on(&["--size", "640x480"], |_| {})
}

#[test]
fn a_window_that_waits_to_be_told_it_has_the_focus_is_made_active_and_given_it() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window's focus");
    let (comp, display) = with_xwayland();
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &str| conn.intern_atom(false, n.as_bytes()).unwrap().reply().unwrap().atom;
    let (protocols, take_focus, delete, active) =
        (atom("WM_PROTOCOLS"), atom("WM_TAKE_FOCUS"), atom("WM_DELETE_WINDOW"), atom("_NET_ACTIVE_WINDOW"));

    // a window as Wine makes them: "globally active" (its input hint False, WM_TAKE_FOCUS among its protocols), and it
    // never sets the focus itself: it waits to be told it is the active window
    let win = conn.generate_id().unwrap();
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        win,
        root,
        0,
        0,
        300,
        200,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().background_pixel(0x0000ff).event_mask(EventMask::FOCUS_CHANGE),
    )
    .unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"game\0test.wine\0").unwrap();
    conn.change_property32(PropMode::REPLACE, win, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, &[1, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
    conn.change_property32(PropMode::REPLACE, win, protocols, AtomEnum::ATOM, &[delete, take_focus]).unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();

    comp.wait(10, "the window listed", |c| c.window("test.wine").is_some());
    comp.wait(10, "the window has the keyboard", |c| c.focus().contains("test.wine"));
    let start = Instant::now();
    let (mut is_active, mut has_focus) = (false, false);
    while start.elapsed() < Duration::from_secs(5) && !(is_active && has_focus) {
        let a = conn.get_property(false, root, active, AtomEnum::WINDOW, 0, 1).unwrap().reply().unwrap();
        is_active = a.value32().and_then(|mut v| v.next()) == Some(win);
        has_focus = conn.get_input_focus().unwrap().reply().unwrap().focus == win;
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(is_active, "_NET_ACTIVE_WINDOW names the window");
    assert!(has_focus, "the window has the X input focus");
}

/// What an X11 window asks for before it is shown, which the window manager reads when it is mapped (EWMH, ICCCM): full screen
/// or maximized (`_NET_WM_STATE`: games, programs that restore a maximized window) from its first frame, and back to the place
/// it would have had when that ends; Steam's maximize is ignored, as its requests are, and it may still size itself; a window
/// that asks to start minimized (WM_HINTS) is minimized from the start, never told it is shown until it is brought back.
#[test]
fn an_x11_window_opens_as_it_asked_before_it_was_shown() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::xproto::{ClientMessageEvent, ConfigureWindowAux};
    let _l = limit(60, "what an X11 window asked for before it was shown");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let (net_state, full, vert, horz, hidden, wm_state) = (
        atom(b"_NET_WM_STATE"),
        atom(b"_NET_WM_STATE_FULLSCREEN"),
        atom(b"_NET_WM_STATE_MAXIMIZED_VERT"),
        atom(b"_NET_WM_STATE_MAXIMIZED_HORZ"),
        atom(b"_NET_WM_STATE_HIDDEN"),
        atom(b"WM_STATE"),
    );
    // a 300x200 window of this class with these states set before it is mapped, and WM_HINTS' initial state Iconic if asked
    let open = |class: &[u8], states: &[u32], iconic: bool| {
        let win = conn.generate_id().unwrap();
        conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        conn.change_property32(PropMode::REPLACE, win, net_state, AtomEnum::ATOM, states).unwrap();
        if iconic {
            // flags StateHint, initial_state IconicState
            conn.change_property32(PropMode::REPLACE, win, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, &[2, 0, 3, 0, 0, 0, 0, 0, 0]).unwrap();
        }
        conn.map_window(win).unwrap();
        conn.flush().unwrap();
        win
    };
    // what the program is told: its _NET_WM_STATE, and its WM_STATE
    let told = |win: u32| {
        let s = conn.get_property(false, win, net_state, AtomEnum::ATOM, 0, 32).unwrap().reply().unwrap();
        let w = conn.get_property(false, win, wm_state, wm_state, 0, 2).unwrap().reply().unwrap();
        (s.value32().map(|v| v.collect::<Vec<u32>>()).unwrap_or_default(), w.value32().and_then(|mut v| v.next()))
    };
    // the program ends a state as programs do: a _NET_WM_STATE remove message to the root
    let end = |win: u32, a: u32, b: u32| {
        let ev = ClientMessageEvent::new(32, win, net_state, [0, a, b, 1, 0]);
        conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev).unwrap();
        conn.flush().unwrap();
    };

    let f = open(b"full\0Full\0", &[full], false);
    comp.wait(10, "the window full screen", |c| c.window("Full").is_some_and(|w| w.has("fullscreen") && w.rect() == (0, 0, 800, 600)));
    end(f, full, 0);
    comp.wait(10, "the window back at its own size", |c| c.window("Full").is_some_and(|w| !w.has("fullscreen") && w.size == (300, 200)));

    // (a little short of the screen: the session's gaps)
    let m = open(b"max\0Max\0", &[vert, horz], false);
    comp.wait(10, "the window maximized", |c| c.window("Max").is_some_and(|w| w.has("maximized") && w.size.0 > 700 && w.size.1 > 500));
    end(m, vert, horz);
    comp.wait(10, "the window back at its own size", |c| c.window("Max").is_some_and(|w| !w.has("maximized") && w.size == (300, 200)));

    let s = open(b"steam\0steam\0", &[vert, horz], false);
    comp.wait(10, "Steam's window", |c| c.window("steam").is_some_and(|w| !w.has("maximized")));
    let (states, _) = told(s);
    assert!(!states.contains(&vert) && !states.contains(&horz), "Steam is told it is not maximized: {states:?}");
    conn.configure_window(s, &ConfigureWindowAux::new().width(400).height(300)).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "Steam's window at the size it asked for", |c| c.window("steam").is_some_and(|w| w.size == (400, 300)));

    // asked to start minimized: minimized at once, the keyboard left with Steam's window, and told Iconic, never Normal (Wine
    // restores a minimized window when WM_STATE says Normal)
    let i = open(b"iconic\0Iconic\0", &[], true);
    comp.wait(10, "the window listed minimized", |c| c.window("Iconic").is_some_and(|w| w.has("minimized")));
    assert!(comp.focus().contains("steam"), "the keyboard stays where it was: {}", comp.focus());
    let until = |what: &str, ok: &dyn Fn(&[u32], Option<u32>) -> bool| {
        let start = Instant::now();
        loop {
            let (states, wm) = told(i);
            if ok(&states, wm) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{what}: _NET_WM_STATE {states:?}, WM_STATE {wm:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // and hidden from the start (_NET_WM_STATE_HIDDEN): Smithay marked it so only in its own copy of the state (YGG-176)
    until("told it is minimized and hidden", &|states, wm| states.contains(&hidden) && wm == Some(3));
    // brought back (the dock): shown, told so, with the keyboard; minimized again: told Iconic and hidden
    comp.must(&format!("activate {}", client_of(&comp, "Iconic")));
    comp.wait(10, "the window shown", |c| c.window("Iconic").is_some_and(|w| !w.has("minimized")));
    comp.wait(10, "the window has the keyboard", |c| c.focus().contains("Iconic"));
    until("told it is shown", &|states, wm| !states.contains(&hidden) && wm == Some(1));
    comp.must(&format!("minimize {}", client_of(&comp, "Iconic")));
    until("told it is minimized again", &|states, wm| states.contains(&hidden) && wm == Some(3));
}

/// YGG-473: an X11 window shown full screen or maximized that leaves that state at once, before XWayland has made its surface
/// (a program that takes its state back as it starts, or any under load: CI saw it), goes back to its own size all the same.
/// Its place was found by its surface, which it did not have yet, so it kept the screen's size.
#[test]
fn an_x11_window_that_leaves_its_state_at_once_goes_back_to_its_own_size() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::xproto::ClientMessageEvent;
    let _l = limit(60, "an X11 window leaving its state at once");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let (net_state, full, vert, horz) = (
        atom(b"_NET_WM_STATE"),
        atom(b"_NET_WM_STATE_FULLSCREEN"),
        atom(b"_NET_WM_STATE_MAXIMIZED_VERT"),
        atom(b"_NET_WM_STATE_MAXIMIZED_HORZ"),
    );
    for (class, name, states) in [(&b"full\0Full\0"[..], "Full", [full, 0]), (&b"max\0Max\0"[..], "Max", [vert, horz])] {
        let win = conn.generate_id().unwrap();
        conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        let asked: Vec<u32> = states.into_iter().filter(|a| *a != 0).collect();
        conn.change_property32(PropMode::REPLACE, win, net_state, AtomEnum::ATOM, &asked).unwrap();
        conn.map_window(win).unwrap();
        // and with it the state ended, as programs end it (a _NET_WM_STATE remove message to the root): the window manager
        // has both before XWayland can make the window's surface
        let ev = ClientMessageEvent::new(32, win, net_state, [0, states[0], states[1], 1, 0]);
        conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev).unwrap();
        conn.flush().unwrap();
        comp.wait(10, "the window back at its own size", |c| {
            c.window(name).is_some_and(|w| !w.has("fullscreen") && !w.has("maximized") && w.size == (300, 200))
        });
    }
}

/// An X11 window that asked to be full screen or maximized before it was shown is laid out by that state from the start, as a
/// Wayland window whose state is still pending is (YGG-164): every place the window manager tells it (ConfigureNotify) is the
/// whole screen at 0,0 for full screen, and the free room for maximized; it is never told first the place and size a floating
/// window would have had (before, it was told its centred floating place, then the full screen one).
#[test]
fn an_x11_window_that_maps_full_screen_or_maximized_is_told_only_that_place() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window laid out by its state from the start");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let (net_state, full, vert, horz) = (
        atom(b"_NET_WM_STATE"),
        atom(b"_NET_WM_STATE_FULLSCREEN"),
        atom(b"_NET_WM_STATE_MAXIMIZED_VERT"),
        atom(b"_NET_WM_STATE_MAXIMIZED_HORZ"),
    );
    // a 300x200 window of this class with these states set before it is mapped, hearing where it is put
    let open = |class: &[u8], states: &[u32]| {
        let win = conn.generate_id().unwrap();
        let aux = CreateWindowAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
        conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        conn.change_property32(PropMode::REPLACE, win, net_state, AtomEnum::ATOM, states).unwrap();
        conn.map_window(win).unwrap();
        conn.flush().unwrap();
        win
    };
    // what the window was told after it was mapped (0.3 s for the last of it): the sizes of every ConfigureNotify, and the
    // places of the window manager's own (sent, in the root's coordinates; the server's are within the window's frame)
    let told = |win: u32| {
        let (mut sizes, mut places) = (vec![], vec![]);
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(300) {
            while let Some(e) = conn.poll_for_event().unwrap() {
                if let x11rb::protocol::Event::ConfigureNotify(c) = e {
                    if c.window == win {
                        sizes.push((c.width, c.height));
                        if c.response_type & 0x80 != 0 {
                            places.push((c.x, c.y));
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (sizes, places)
    };

    let f = open(b"full\0Full\0", &[full]);
    comp.wait(10, "the window full screen", |c| c.window("Full").is_some_and(|w| w.has("fullscreen") && w.rect() == (0, 0, 800, 600)));
    let (sizes, places) = told(f);
    assert!(!places.is_empty(), "the full screen window told where it is");
    assert!(sizes.iter().all(|s| *s == (800, 600)), "the full screen window told only the screen's size: {sizes:?}");
    assert!(places.iter().all(|p| *p == (0, 0)), "the full screen window told only 0,0: {places:?}");

    let m = open(b"max\0Max\0", &[vert, horz]);
    comp.wait(10, "the window maximized", |c| c.window("Max").is_some_and(|w| w.has("maximized") && w.size.0 > 700 && w.size.1 > 500));
    let r = comp.window("Max").unwrap().rect();
    let (sizes, places) = told(m);
    assert!(!places.is_empty(), "the maximized window told where it is");
    assert!(sizes.iter().all(|s| (s.0 as i32, s.1 as i32) == (r.2, r.3)), "the maximized window told only its size {r:?}: {sizes:?}");
    assert!(places.iter().all(|p| (p.0 as i32, p.1 as i32) == (r.0, r.1)), "the maximized window told only its place {r:?}: {places:?}");
}

/// Under variable refresh on the hardware backend only a full screen window's own frames start a refresh of its screen
/// (udev.rs, `vrr_flip`; tests/fullscreen.rs has the rest of which commits count). Proton games are X11 windows, found from
/// their surface through XWayland's association and full screen by their X window's state: such a window's frames count as
/// its screen's game frames, and none once it has left full screen.
#[test]
fn a_full_screen_x11_windows_frames_are_its_screens_game_frames() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::xproto::{ChangeGCAux, ClientMessageEvent, CreateGCAux, Rectangle};
    let _l = limit(60, "a full screen X11 window's frames");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let (net_state, full) = (atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_FULLSCREEN"));
    // a game as Proton opens one: full screen asked for before it is shown
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x0000ff);
    conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"game\0Game\0").unwrap();
    conn.change_property32(PropMode::REPLACE, win, net_state, AtomEnum::ATOM, &[full]).unwrap();
    conn.map_window(win).unwrap();
    let gc = conn.generate_id().unwrap();
    conn.create_gc(gc, win, &CreateGCAux::new()).unwrap();
    conn.flush().unwrap();
    // the game draws a frame (all of its window in one colour); the frame is on the screen once its middle has that colour
    let draw = |rgb: u32| {
        conn.change_gc(gc, &ChangeGCAux::new().foreground(rgb)).unwrap();
        conn.poly_fill_rectangle(win, gc, &[Rectangle { x: 0, y: 0, width: 800, height: 600 }]).unwrap();
        conn.flush().unwrap();
    };
    let shown = |what: &str, at: (i32, i32), rgb: (u8, u8, u8)| {
        comp.wait(10, what, |c| c.screenshot("HEADLESS-1").count((at.0, at.1, 40, 40), rgb) == 40 * 40);
    };
    comp.wait(10, "the window full screen", |c| c.window("Game").is_some_and(|w| w.has("fullscreen") && w.rect() == (0, 0, 800, 600)));
    // (its very first picture may come before XWayland has tied its surface to the X window, and then cannot count: the next
    // one does, which is all the pacing needs)
    shown("its first frame", (380, 280), (0, 0, 255));
    let mut n = comp.game_commits("HEADLESS-1");
    for (rgb, on_screen) in [(0xff0000, (255, 0, 0)), (0x00ff00, (0, 255, 0)), (0xffff00, (255, 255, 0))] {
        draw(rgb);
        shown("its next frame", (380, 280), on_screen);
        let now = comp.game_commits("HEADLESS-1");
        assert!(now > n, "its frame counted: {now} after {n}");
        n = now;
    }

    // the game leaves full screen (a _NET_WM_STATE remove message to the root, as programs send it): a window like any other
    let ev = ClientMessageEvent::new(32, win, net_state, [0, full, 0, 1, 0]);
    conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window back at its own size", |c| c.window("Game").is_some_and(|w| !w.has("fullscreen") && w.size == (300, 200)));
    let left = comp.game_commits("HEADLESS-1");
    let at = comp.window("Game").unwrap().at;
    draw(0xff00ff);
    shown("its frame out of full screen", (at.0 + 130, at.1 + 80), (255, 0, 255));
    assert_eq!(comp.game_commits("HEADLESS-1"), left, "a window that left full screen paces nothing");
}

/// X11 programs show the desktop's pointer (YGG-10): the compositor sets Xcursor.theme and Xcursor.size in XWayland's X
/// resources (libXcursor reads them), with Xft.dpi beside them, and sets them again when the pointer's theme changes.
#[test]
fn x11_programs_are_told_the_pointers_theme_and_size() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "the X11 pointer theme");
    let (comp, display) = with_xwayland();
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let resources = || {
        let r = conn.get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, 1 << 16).unwrap().reply().unwrap();
        String::from_utf8_lossy(&r.value).into_owned()
    };
    let wait_for = |want: &[&str]| {
        let start = Instant::now();
        loop {
            let r = resources();
            if want.iter().all(|w| r.lines().any(|l| l == *w)) {
                return r;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "waited for {want:?}; the resources are {r:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // at the start: some theme, a size, and the DPI of scale 1
    let r = wait_for(&["Xft.dpi:\t96"]);
    assert!(r.lines().any(|l| l.starts_with("Xcursor.theme:\t")) && r.lines().any(|l| l.starts_with("Xcursor.size:\t")), "{r:?}");
    // ygg-theme sets another on the running compositor: X11 programs are told, each name once, Xft.dpi kept
    comp.must("cursor-theme Adwaita 32");
    let r = wait_for(&["Xcursor.theme:\tAdwaita", "Xcursor.size:\t32"]);
    assert_eq!(r.lines().filter(|l| l.starts_with("Xcursor.theme:")).count(), 1, "{r:?}");
    assert!(r.lines().any(|l| l == "Xft.dpi:\t96"), "{r:?}");
}

/// What X11 programs are told of the screen: the X screen's size, the resolutions RandR offers (a game picks from those: the
/// first, preferred one, and the widest and tallest of them all) and Xft.dpi ("" while unset).
type Told = ((u16, u16), (u16, u16), (u16, u16), String);

/// A screen told as one size: the X screen, the preferred resolution and the largest one offered all `size`.
fn told(size: (u16, u16), dpi: &str) -> Told {
    (size, size, size, dpi.to_string())
}

fn x11_told(conn: &impl Connection, root: u32) -> Told {
    let g = conn.get_geometry(root).unwrap().reply().unwrap();
    let res = conn.randr_get_screen_resources_current(root).unwrap().reply().unwrap();
    let output = conn.randr_get_output_info(res.outputs[0], res.config_timestamp).unwrap().reply().unwrap();
    let preferred = res.modes.iter().find(|m| output.modes.first() == Some(&m.id)).map_or((0, 0), |m| (m.width, m.height));
    let largest = (res.modes.iter().map(|m| m.width).max().unwrap_or(0), res.modes.iter().map(|m| m.height).max().unwrap_or(0));
    let r = conn.get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, 1 << 16).unwrap().reply().unwrap();
    let dpi = String::from_utf8_lossy(&r.value).lines().find_map(|l| l.strip_prefix("Xft.dpi:\t").map(str::to_string));
    ((g.width, g.height), preferred, largest, dpi.unwrap_or_default())
}

/// What X11 programs are told on a 1920x1200 screen at 125 % once Xft.dpi is set, the X screen's size as their connection
/// starts with it.
fn x11_told_at_125(stretch: bool) -> Told {
    let (_comp, display) = with_xwayland_on(&["--output", "1920x1200@1.25"], |dir| {
        if stretch {
            std::fs::write(dir.join("home/.config/yggdrasil/xwayland.conf"), "stretch = true\n").unwrap();
        }
    });
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = &conn.setup().roots[screen];
    let start = Instant::now();
    loop {
        let (_, preferred, largest, dpi) = x11_told(&conn, root.root);
        if !dpi.is_empty() {
            return ((root.width_in_pixels, root.height_in_pixels), preferred, largest, dpi);
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no Xft.dpi");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn x11_programs_draw_at_the_screens_resolution_unless_stretched() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "X11 at the screen's resolution");
    // XWayland is told the screen in pixels and the DPI of 125 %: a game is offered 1920x1200, a GTK program keeps its size
    assert_eq!(x11_told_at_125(false), told((1920, 1200), "120"));
    // stretch = true in xwayland.conf: the old way, the scaled-down size stretched to the screen and nothing larger offered
    // to a game (Xwayland 26.1 offers the screen's own resolution too when told it), the DPI of scale 1
    assert_eq!(x11_told_at_125(true), told((1536, 960), "96"));
}

/// The same while the compositor runs: stretched, the screen goes to 150 % and to 2560x1440; then xwayland.conf switches
/// stretch off and on.
#[test]
fn x11_programs_follow_the_screens_scale_and_stretch_while_running() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "X11 following the scale");
    let conf = |dir: &std::path::Path, stretch: bool| {
        std::fs::write(dir.join("home/.config/yggdrasil/xwayland.conf"), format!("stretch = {stretch}\n")).unwrap();
    };
    let (comp, display) = with_xwayland_on(&["--output", "1920x1200@1.25"], |dir| conf(dir, true));
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    // each X screen size X11 programs are told on the way (RRScreenChangeNotify)
    conn.randr_select_input(root, x11rb::protocol::randr::NotifyMask::SCREEN_CHANGE).unwrap();
    let sizes_told = || {
        let mut sizes = vec![];
        while let Some(e) = conn.poll_for_event().unwrap() {
            if let x11rb::protocol::Event::RandrScreenChangeNotify(c) = e {
                sizes.push((c.width, c.height));
            }
        }
        sizes
    };
    let wait_for = |want: Told| {
        let start = Instant::now();
        loop {
            let now = x11_told(&conn, root);
            if now == want {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "waited for {want:?}; X11 programs are told {now:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    wait_for(told((1536, 960), "96"));
    sizes_told();
    // stretched at 150 %: the new scaled-down size, never the screen's own 1920x1200 on the way (XWayland is told the
    // resolution with the new scale, so Xwayland 26.1 does not make the X screen that large for a moment)
    comp.must("scale HEADLESS-1 1.5");
    wait_for(told((1280, 800), "96"));
    let on_the_way = sizes_told();
    assert!(on_the_way.iter().all(|&(w, h)| w <= 1536 && h <= 960), "X11 programs were told the X screen is {on_the_way:?}");
    // a mode that 150 % does not divide: 1706.67 is 1707, as Smithay rounds the screen's size it tells XWayland (Smithay tells
    // XWayland the screen's own mode, then the compositor this one)
    comp.must("resize HEADLESS-1 2560x1440");
    wait_for(told((1707, 960), "96"));
    // stretch off: the screen's own resolution, the DPI of 150 %
    conf(&comp.dir, false);
    wait_for(told((2560, 1440), "144"));
    // the scale changed without stretch: X11 programs draw at the new scale (the DPI of 125 %)
    comp.must("scale HEADLESS-1 1.25");
    wait_for(told((2560, 1440), "120"));
    // and stretch on again: the scaled-down size at 125 %
    conf(&comp.dir, true);
    wait_for(told((2048, 1152), "96"));
}

#[test]
fn an_x11_windows_picture_is_copied_for_the_docks_preview() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window's copy");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    // a red window: the X server paints its background, XWayland hands the picture over
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff0000).event_mask(EventMask::EXPOSURE);
    conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"x11copy\0X11copy\0").unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"Copied").unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    let start = Instant::now();
    while comp.window("X11copy").is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "the X11 window opens: {:?}", comp.must("windows"));
        std::thread::sleep(Duration::from_millis(50));
    }
    // listed once XWayland has made its surface, which may still be waiting for its first picture: drawn red a moment later
    let on_screen = comp.window("X11copy").unwrap();
    let start = Instant::now();
    while comp.screenshot("HEADLESS-1").count((on_screen.at.0 + 20, on_screen.at.1 + 20, 100, 100), (255, 0, 0)) <= 9000 {
        assert!(start.elapsed() < Duration::from_secs(10), "red on the screen: {on_screen:?}");
        std::thread::sleep(Duration::from_millis(50));
    }

    // the dock's way: the window list, then a copy of the window alone
    let mut p = comp.connect();
    let _list = p.toplevel_list();
    let listed = p.listed("X11copy").expect("the X11 window is listed");
    assert_eq!(listed.title, "Copied");
    let (i, session) = p.capture_window(&listed.handle);
    let size = p.state.caps[i].size.expect("a size for the copy");
    assert_eq!(size, (300, 200), "the window's own size");
    let f = p.begin_copy(i, &session, size, 0);
    let (pic, bytes) = p.end_copy(f, 5.0).expect("the X11 window's copy");
    assert_eq!(pic.count((0, 0, 300, 200), (255, 0, 0)), 300 * 200, "all of it red, as on the screen");
    let clear = bytes.chunks(4).filter(|px| px[3] != 255).count();
    assert_eq!(
        clear,
        0,
        "opaque, as the panel draws it (alpha of the first pixels: {:?})",
        bytes.chunks(4).take(4).map(|p| p[3]).collect::<Vec<_>>()
    );

    // minimized, it gives its last picture at once to the list's next opening (a connection of its own), as a Wayland window
    // does (tests/capture.rs): XWayland keeps its picture, the compositor draws it on its own
    comp.must(&format!("minimize {}", client_of(&comp, "X11copy")));
    comp.wait(10, "the X11 window minimized", |c| c.window("X11copy").is_some_and(|w| w.has("minimized")));
    let mut p = comp.connect();
    let _list = p.toplevel_list();
    let listed = p.listed("X11copy").expect("the minimized X11 window is listed");
    let asked = Instant::now();
    let (i, session) = p.capture_window(&listed.handle);
    let f = p.begin_copy(i, &session, (300, 200), 0);
    let (pic, _) = p.end_copy(f, 5.0).expect("the minimized X11 window's copy");
    assert!(asked.elapsed() < Duration::from_millis(700), "within the panel's wait for a picture: {:?}", asked.elapsed());
    assert_eq!(pic.count((0, 0, 300, 200), (255, 0, 0)), 300 * 200, "its last picture, all of it red");
}

#[test]
fn xwayland_starts_when_the_first_x11_program_connects() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "XWayland on the first X11 program");
    // DISPLAY is known at once, and nothing of XWayland runs while no X11 program does
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(xwayland_of(&comp), None, "no Xwayland before an X11 program connects");
    // the first X11 program: XWayland starts, and the window it maps at once is managed (shown, in the window list)
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    assert!(xwayland_of(&comp).is_some(), "Xwayland runs once a program has connected");
    let root = conn.setup().roots[screen].root;
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x00ff00);
    conn.create_window(0, win, root, 0, 0, 200, 150, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"first\0First\0").unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    let start = Instant::now();
    while comp.window("First").is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "the first X11 program's window is managed: {:?}", comp.must("windows"));
        std::thread::sleep(Duration::from_millis(50));
    }
    // a second program connects to the same XWayland
    let (second, _) = x11rb::connect(Some(&display)).expect("a second X11 program");
    drop(second);
    let pid = xwayland_of(&comp);
    assert!(pid.is_some());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(xwayland_of(&comp), pid, "one XWayland for every X11 program");
    // when the compositor ends, the display's files go with it (XWayland started, and not)
    let files = |d: &str| {
        let n = d.trim_start_matches(':');
        [format!("/tmp/.X11-unix/X{n}"), format!("/tmp/.X{n}-lock")]
    };
    assert!(files(&display).iter().all(|f| std::path::Path::new(f).exists()));
    drop(conn);
    drop(comp);
    assert!(files(&display).iter().all(|f| !std::path::Path::new(f).exists()), "{display}'s files removed");
    let (idle, d2) = with_xwayland_on(&["--size", "800x600"], |_| {});
    drop(idle);
    assert!(files(&d2).iter().all(|f| !std::path::Path::new(f).exists()), "{d2}'s files removed, XWayland never started");
}

/// Programs on libxcb (Xlib's too: nearly every X11 program) come through the display's abstract socket first, x11rb (the
/// other tests' programs) only through its socket file: the first program on the abstract one starts XWayland as well, its
/// window is managed, and a program through the file then reaches the same XWayland.
#[test]
fn xwayland_starts_when_the_first_x11_program_comes_through_the_abstract_socket() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixStream};
    use x11rb::rust_connection::{DefaultStream, RustConnection};
    let _l = limit(60, "XWayland on the abstract socket");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let name = format!("/tmp/.X11-unix/X{}", display.trim_start_matches(':'));
    let stream = UnixStream::connect_addr(&SocketAddr::from_abstract_name(name).unwrap()).expect("the display's abstract socket");
    let (stream, _) = DefaultStream::from_unix_stream(stream).unwrap();
    let conn = RustConnection::connect_to_stream(stream, 0).expect("XWayland answers on the abstract socket");
    let pid = xwayland_of(&comp);
    assert!(pid.is_some(), "Xwayland runs once a program has connected");
    let root = conn.setup().roots[0].root;
    let win = conn.generate_id().unwrap();
    conn.create_window(0, win, root, 0, 0, 200, 150, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"abstract\0Abstract\0").unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window managed", |c| c.window("Abstract").is_some());
    let (second, _) = x11rb::connect(Some(&display)).expect("a program through the socket file");
    drop(second);
    assert_eq!(xwayland_of(&comp), pid, "one XWayland for both sockets");
}

#[test]
fn an_x11_programs_own_icon_is_kept_for_the_dock() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "X11 windows' own icons");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let net_wm_icon = conn.intern_atom(false, b"_NET_WM_ICON").unwrap().reply().unwrap().atom;
    // a 2x2 red icon and a 64x64 blue one, as programs offer several sizes
    let mut icon = vec![2u32, 2];
    icon.extend([0xffff0000u32; 4]);
    icon.extend([64, 64]);
    icon.extend(std::iter::repeat_n(0xff0000ffu32, 64 * 64));
    let window = |class: &[u8], with_icon: bool| {
        let win = conn.generate_id().unwrap();
        conn.create_window(0, win, root, 0, 0, 200, 150, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        if with_icon {
            conn.change_property32(PropMode::REPLACE, win, net_wm_icon, AtomEnum::CARDINAL, &icon).unwrap();
        }
        conn.map_window(win).unwrap();
        conn.flush().unwrap();
        win
    };
    let dir = comp.dir.join("run/yggdrasil-window-icons");
    let read_png = |name: &str| -> Option<(u32, u32, Vec<u8>)> {
        let f = std::fs::File::open(dir.join(name)).ok()?;
        let mut r = png::Decoder::new(std::io::BufReader::new(f)).read_info().ok()?;
        let mut buf = vec![0; r.output_buffer_size()];
        let info = r.next_frame(&mut buf).ok()?;
        Some((info.width, info.height, buf[..4].to_vec()))
    };
    let wait = |name: &str| {
        let start = Instant::now();
        loop {
            if let Some(got) = read_png(name) {
                return got;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{name} kept in {}", dir.display());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // set before the window shows: kept at once, the 64 one, blue
    window(b"withicon\0Withicon\0", true);
    assert_eq!(wait("Withicon.png"), (64, 64, vec![0, 0, 255, 255]));
    // set after it shows: kept once its title changes
    let late = window(b"lateicon\0Lateicon\0", false);
    std::thread::sleep(Duration::from_millis(300));
    assert!(read_png("Lateicon.png").is_none(), "no icon yet");
    conn.change_property32(PropMode::REPLACE, late, net_wm_icon, AtomEnum::CARDINAL, &icon).unwrap();
    conn.change_property8(PropMode::REPLACE, late, AtomEnum::WM_NAME, AtomEnum::STRING, b"Now with an icon").unwrap();
    conn.flush().unwrap();
    assert_eq!(wait("Lateicon.png").0, 64);
    // no half-written files left beside them
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| !n.starts_with('.')), "{names:?}");
}

#[test]
fn xwayland_starts_again_after_it_went_away() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "XWayland started again after a crash");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let show = |class: &[u8]| {
        let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
        let root = conn.setup().roots[screen].root;
        let win = conn.generate_id().unwrap();
        conn.create_window(0, win, root, 0, 0, 200, 150, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        conn.map_window(win).unwrap();
        conn.flush().unwrap();
        conn
    };
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}: {:?}\n{}", comp.must("windows"), comp.log_tail(10));
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let _before = show(b"before\0Before\0");
    wait("the first window managed", &|| comp.window("Before").is_some());
    let first = xwayland_of(&comp).expect("an Xwayland");
    // XWayland crashes: its windows go, and it waits to start again on the same display
    unsafe { libc::kill(first as i32, libc::SIGKILL) };
    wait("its window gone", &|| comp.window("Before").is_none());
    wait("the crashed one gone", &|| xwayland_of(&comp).is_none());
    let said = format!("it starts again with the next X11 program (DISPLAY={display})");
    wait("said so", &|| comp.log.lock().unwrap().iter().any(|l| l.contains(&said)));
    // the next X11 program, on the same DISPLAY: a new XWayland, and its window managed
    let _after = show(b"after\0After\0");
    wait("the next program's window managed", &|| comp.window("After").is_some());
    let second = xwayland_of(&comp).expect("a new Xwayland");
    assert_ne!(first, second);
}

/// The XSETTINGS an X11 program reads: the manager's window (the owner of _XSETTINGS_S0) and its settings, as name to value
/// (numbers as text), with the serial.
fn xsettings(conn: &impl Connection) -> Option<(u32, std::collections::HashMap<String, String>)> {
    let atom = |n: &[u8]| conn.intern_atom(false, n).ok()?.reply().ok().map(|r| r.atom);
    let (sel, prop) = (atom(b"_XSETTINGS_S0")?, atom(b"_XSETTINGS_SETTINGS")?);
    let owner = conn.get_selection_owner(sel).ok()?.reply().ok()?.owner;
    if owner == 0 {
        return None;
    }
    let b = conn.get_property(false, owner, prop, prop, 0, 1 << 16).ok()?.reply().ok()?.value;
    let u32_at = |i: usize| -> Option<u32> { Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)) };
    let pad = |n: usize| n + (4 - n % 4) % 4;
    let (serial, n) = (u32_at(4)?, u32_at(8)?);
    let mut out = std::collections::HashMap::new();
    let mut i = 12;
    for _ in 0..n {
        let kind = *b.get(i)?;
        let len = u16::from_le_bytes(b.get(i + 2..i + 4)?.try_into().ok()?) as usize;
        let name = String::from_utf8_lossy(b.get(i + 4..i + 4 + len)?).into_owned();
        i += 4 + pad(len) + 4;
        let value = match kind {
            0 => {
                i += 4;
                (u32_at(i - 4)? as i32).to_string()
            }
            1 => {
                let l = u32_at(i)? as usize;
                let v = String::from_utf8_lossy(b.get(i + 4..i + 4 + l)?).into_owned();
                i += 4 + pad(l);
                v
            }
            _ => return None,
        };
        out.insert(name, value);
    }
    Some((serial, out))
}

#[test]
fn x11_programs_get_xsettings_and_their_changes() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "XSETTINGS");
    let ini = |dir: &std::path::Path, theme: &str| {
        let d = dir.join("home/.config/gtk-3.0");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("settings.ini"),
            format!(
                "[Settings]\ngtk-theme-name={theme}\ngtk-icon-theme-name=Test-Icons\ngtk-font-name=Test Sans 11\ngtk-xft-antialias=1\n"
            ),
        )
        .unwrap();
    };
    let (comp, display) = with_xwayland_on(&["--output", "1920x1200@1.25"], |dir| ini(dir, "Test-Theme"));
    let (conn, _) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let until = |what: &str, ok: &dyn Fn(&std::collections::HashMap<String, String>) -> bool| {
        let start = Instant::now();
        loop {
            if let Some((serial, s)) = xsettings(&conn) {
                if ok(&s) {
                    return (serial, s);
                }
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{what}: {:?}", xsettings(&conn));
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // GTK's own settings, the DPI of 125 % and the pointer
    let (first, s) = until("the settings", &|s| s.contains_key("Net/ThemeName"));
    assert_eq!(s["Net/ThemeName"], "Test-Theme");
    assert_eq!(s["Net/IconThemeName"], "Test-Icons");
    assert_eq!(s["Gtk/FontName"], "Test Sans 11");
    assert_eq!(s["Xft/Antialias"], "1");
    assert_eq!(s["Xft/DPI"], (120 * 1024).to_string(), "96 x 1.25, in 1024ths");
    assert!(s.contains_key("Gtk/CursorThemeName") && s.contains_key("Gtk/CursorThemeSize"), "{s:?}");
    // a new pointer theme: told at once, at X11's scale
    comp.must("cursor-theme Adwaita 32");
    let (second, s) = until("the new pointer", &|s| s.get("Gtk/CursorThemeName").map(String::as_str) == Some("Adwaita"));
    assert_eq!(s["Gtk/CursorThemeSize"], "40");
    assert!(second > first, "a new serial");
    // GTK's theme changed in settings.ini (ygg-theme): told within the compositor's look at its files
    ini(&comp.dir, "Other-Theme");
    until("the new theme", &|s| s.get("Net/ThemeName").map(String::as_str) == Some("Other-Theme"));
}

/// The control socket's number for a window (its `clients` line).
fn client_of(comp: &Compositor, class: &str) -> String {
    let lines = comp.must("clients");
    let line = lines.iter().find(|l| l.split('\t').nth(1) == Some(class)).unwrap_or_else(|| panic!("{class} in {lines:?}"));
    line.split('\t').next().unwrap().to_string()
}

#[test]
fn closing_asks_a_program_that_takes_part_and_ends_one_that_does_not() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "closing X11 windows");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let open = |class: &[u8], polite: bool| {
        let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
        let root = conn.setup().roots[screen].root;
        let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
        let (protocols, delete) = (atom(b"WM_PROTOCOLS"), atom(b"WM_DELETE_WINDOW"));
        let win = conn.generate_id().unwrap();
        conn.create_window(0, win, root, 0, 0, 200, 150, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        if polite {
            conn.change_property32(PropMode::REPLACE, win, protocols, AtomEnum::ATOM, &[delete]).unwrap();
        }
        conn.map_window(win).unwrap();
        conn.flush().unwrap();
        (conn, delete)
    };
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}: {:?}", comp.must("windows"));
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // a program that takes part in WM_DELETE_WINDOW is asked, and stays connected to decide
    let (polite, delete) = open(b"polite\0Polite\0", true);
    wait("the polite window", &|| comp.window("Polite").is_some());
    comp.wait(10, "Polite asked to close", |c| c.ctl(&format!("close {}", client_of(c, "Polite"))).is_ok());
    let start = Instant::now();
    let asked = loop {
        match polite.poll_for_event() {
            Ok(Some(x11rb::protocol::Event::ClientMessage(m))) if m.data.as_data32()[0] == delete => break true,
            Ok(_) => {}
            Err(e) => panic!("the polite program was cut off: {e}"),
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no WM_DELETE_WINDOW came");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(asked);
    assert!(polite.get_input_focus().unwrap().reply().is_ok(), "still connected: it decides itself");
    // one that does not take part is ended (XKillClient), not left running without a window
    let (rude, _) = open(b"rude\0Rude\0", false);
    wait("the rude window", &|| comp.window("Rude").is_some());
    comp.wait(10, "Rude closed", |c| c.ctl(&format!("close {}", client_of(c, "Rude"))).is_ok());
    wait("the rude window gone", &|| comp.window("Rude").is_none());
    let start = Instant::now();
    loop {
        if rude.get_input_focus().map(|c| c.reply().is_err()).unwrap_or(true) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "the program that cannot be asked is still connected");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A program hides its window and shows it again while the pointer rests on it: XWayland gives the window a new surface, and
/// the pointer is in that one from then on, so the program hears it move (a full screen game that does this would otherwise
/// get no mouse at all, as the pointer cannot leave its window).
#[test]
fn an_x11_window_shown_again_under_the_resting_pointer_hears_it_move() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "the pointer in an X11 window shown again");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x00ff00).event_mask(EventMask::POINTER_MOTION);
    conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"prog\0Prog\0").unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window managed", |c| c.window("Prog").is_some());
    comp.wait(10, "Prog placed", |c| c.ctl(&format!("place {} 100 100 300 200", client_of(c, "Prog"))).is_ok());
    // A window is listed as soon as the program shows it; the pointer can be in it only once XWayland has made its surface
    // (then it is active) and drawn it (its green, away from where the pointer goes).
    let shown = |c: &Compositor| {
        c.window("Prog").is_some_and(|w| w.at == (100, 100) && w.states.iter().any(|s| s == "active"))
            && c.screenshot("HEADLESS-1").count((110, 220, 100, 50), (0, 255, 0)) == 100 * 50
    };
    comp.wait(10, "the window drawn where it was placed", shown);
    // the pointer to `at` on the screen: does the program hear it move there, in its window (within 2 s)?
    let heard_at = |at: (i32, i32)| {
        comp.must(&format!("pointer {} {}", at.0, at.1));
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            while let Some(e) = conn.poll_for_event().expect("the X11 connection") {
                if let x11rb::protocol::Event::MotionNotify(m) = e {
                    if m.event == win && (m.event_x as i32, m.event_y as i32) == (at.0 - 100, at.1 - 100) {
                        return true;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    };
    assert!(heard_at((250, 200)), "the program hears the pointer in its window");
    // hidden and shown again while the pointer rests on it, back where it was (gone from the screen in between)
    conn.unmap_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window hidden", |c| {
        c.window("Prog").is_none() && c.screenshot("HEADLESS-1").count((110, 220, 100, 50), (0, 255, 0)) == 0
    });
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window drawn again where it was", shown);
    // the pointer moves within it: heard
    comp.must("pointer 260 200");
    assert!(heard_at((270, 210)), "the program hears the pointer in its window shown again");
}

/// A program hides a window and shows it again while the compositor is busy with others that open, so it hears of both before it
/// sees the surface XWayland made for the first showing (YGG-551). That surface must not become the window's: the panel was
/// told of a window that never closes, and its icon stayed in the dock.
#[test]
fn an_x11_window_shown_again_while_others_open_leaves_none_behind_in_the_list() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "an X11 window shown again while others open");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let mut c = comp.connect();
    let _list = c.toplevel_list();
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    for _ in 0..5 {
        let wins: Vec<u32> = (0..20)
            .map(|_| {
                let win = conn.generate_id().unwrap();
                let aux = CreateWindowAux::new().background_pixel(0x00ff00).event_mask(EventMask::VISIBILITY_CHANGE);
                conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
                conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"prog\0Prog\0").unwrap();
                win
            })
            .collect();
        for win in &wins {
            conn.map_window(*win).unwrap();
        }
        conn.flush().unwrap();
        // the first is on the screen for XWayland (its surface is made), the others are still being shown
        while !matches!(conn.wait_for_event().unwrap(), x11rb::protocol::Event::VisibilityNotify(v) if v.window == wins[0]) {}
        conn.unmap_window(wins[0]).unwrap();
        conn.map_window(wins[0]).unwrap();
        conn.flush().unwrap();
        comp.wait(20, "every window listed", |c| c.windows().len() == wins.len());
        std::thread::sleep(Duration::from_millis(200));
        for win in &wins {
            conn.destroy_window(*win).unwrap();
        }
        conn.flush().unwrap();
        comp.wait(20, "every window gone", |c| c.windows().is_empty());
        c.roundtrip();
    }
    let left = c.state.listed.iter().filter(|l| !l.closed).count();
    assert_eq!(left, 0, "windows the panel is still told of when all are gone");
}

/// The mouse lies still and an X11 window moves under it, or comes under it from elsewhere (YGG-516). The X server works out where in
/// the window a click lands from the window's place as it knows it, so what the pointer is told may not come before that place.
/// XWayland stands still each time: it then finds the window's new place and the pointer's together, as on a busy computer.
#[test]
fn a_click_at_rest_lands_where_it_is_in_an_x11_window_that_came_or_moved() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "clicks at rest in an X11 window");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let mut c = comp.connect();
    c.input();
    let below = c.layer_with(0, Layer::Background, "test-below", Anchor::Top | Anchor::Left, (1000, 600), 0, KeyboardInteractivity::None);
    c.draw_layer(&below, 0xff0000ff);
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let win = conn.generate_id().unwrap();
    let mask = EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE;
    let aux = CreateWindowAux::new().background_pixel(0x00ff00).event_mask(mask);
    conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"prog\0Prog\0").unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window managed", |c| c.window("Prog").is_some());
    let id = client_of(&comp, "Prog");
    let place = |x: i32, y: i32| comp.must(&format!("place {id} {x} {y} 300 200"));
    comp.wait(10, "Prog placed", |c| c.ctl(&format!("place {id} 100 100 300 200")).is_ok());
    comp.wait(10, "the window drawn", |c| c.screenshot("HEADLESS-1").count((110, 220, 100, 50), (0, 255, 0)) == 100 * 50);
    comp.must("pointer 250 200");
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    // the motions and presses the program hears until the button is let go, once the X server has the mouse there in its window
    let clicked = |at: (i16, i16), click: &dyn Fn(), what: &str| {
        let start = Instant::now();
        loop {
            let q = conn.query_pointer(win).unwrap().reply().unwrap();
            if (q.root_x, q.root_y, q.win_x, q.win_y) == (250, 200, at.0, at.1) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{what}: the X server has the mouse elsewhere than {at:?}: {q:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
        click();
        let (mut moved, mut pressed) = (vec![], vec![]);
        loop {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}: no click, {moved:?} {pressed:?}");
            match conn.poll_for_event().expect("the X11 connection") {
                Some(x11rb::protocol::Event::MotionNotify(m)) => moved.push((m.event_x, m.event_y)),
                Some(x11rb::protocol::Event::ButtonPress(p)) => pressed.push((p.event_x, p.event_y)),
                Some(x11rb::protocol::Event::ButtonRelease(_)) => return (moved, pressed),
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    };
    let click = || drop(comp.must("click"));
    clicked((150, 100), &click, "at first");

    // it moves under the mouse, and is maximized and goes back: the X server knows, the program hears nothing but the click
    while_stopped(xwayland, || drop(place(200, 150)));
    assert_eq!(clicked((50, 50), &click, "moved"), (vec![], vec![(50, 50)]), "moved");
    let max = |on: &str| while_stopped(xwayland, || drop(comp.must(&format!("maximize {id} {on}"))));
    max("on");
    let at = comp.window("Prog").unwrap().at;
    let at = (250 - at.0 as i16, 200 - at.1 as i16);
    assert_eq!(clicked(at, &click, "maximized"), (vec![], vec![at]), "maximized");
    max("off");
    assert_eq!(clicked((50, 50), &click, "back"), (vec![], vec![(50, 50)]), "back");
    // the button held and the mouse moved after that: counted from its new place too
    while_stopped(xwayland, || drop(place(100, 100)));
    let drag = || ["press", "pointer 260 210", "release"].iter().for_each(|c| drop(comp.must(c)));
    assert_eq!(clicked((150, 100), &drag, "dragged"), (vec![(160, 110)], vec![(150, 100)]), "dragged");
    comp.must("pointer 250 200");

    // it comes under the mouse from elsewhere: the X server takes its place soon, or takes longer than it is waited for, or the
    // click does not wait (it goes to the window all the same, and the next one lands where it is)
    for (ms, at_once) in [(20, false), (300, false), (0, true)] {
        place(600, 380);
        comp.wait(10, "the window elsewhere", |c| c.screenshot("HEADLESS-1").count((610, 500, 100, 50), (0, 255, 0)) == 100 * 50);
        c.until("the pointer on what is below", |s| s.pointer_on.is_some());
        while_stopped(xwayland, || {
            place(180, 120);
            std::thread::sleep(Duration::from_millis(ms));
            if at_once {
                click();
            }
            c.roundtrip();
            assert!(ms == 20 || c.state.pointer_on.is_none(), "{ms} ms: the pointer is on the window");
            assert_eq!(c.state.buttons.len(), 0, "what is below hears no click");
        });
        if at_once {
            comp.wait(10, "the click at once", |_| {
                matches!(conn.poll_for_event().expect("the X11 connection"), Some(x11rb::protocol::Event::ButtonRelease(_)))
            });
        }
        assert_eq!(clicked((70, 80), &click, "from elsewhere").1, [(70, 80)], "from elsewhere, after {ms} ms");
    }
}

/// An X11 menu shown under a mouse at rest and moved right after, as the program finds its place: a click lands where the mouse is in
/// it. The X server had read the pointer's place in the menu for where it was first, so it is told again.
#[test]
fn a_click_at_rest_lands_where_it_is_in_an_x11_menu_that_moved_as_it_came() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "clicks at rest in an X11 menu");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    comp.must("pointer 250 200");
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let red = |c: &Compositor| c.screenshot("HEADLESS-1").count((190, 130, 180, 180), (255, 0, 0));
    for n in 1..=12 {
        let menu = conn.generate_id().unwrap();
        let aux = CreateWindowAux::new().background_pixel(0xff0000).override_redirect(1).event_mask(EventMask::BUTTON_PRESS);
        conn.create_window(0, menu, root, 230, 180, 200, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        conn.map_window(menu).unwrap();
        conn.flush().unwrap();
        std::thread::sleep(Duration::from_millis(2));
        conn.configure_window(menu, &ConfigureWindowAux::new().x(180).y(120)).unwrap();
        conn.flush().unwrap();
        comp.wait(10, "the menu drawn where it went", |c| red(c) == 180 * 180);
        comp.must("click");
        let start = Instant::now();
        let at = loop {
            if let Some(x11rb::protocol::Event::ButtonPress(p)) = conn.poll_for_event().expect("the X11 connection") {
                break (p.event_x, p.event_y);
            }
            assert!(start.elapsed() < Duration::from_secs(5), "menu {n}: no click");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(at, (70, 80), "menu {n}");
        conn.destroy_window(menu).unwrap();
        conn.flush().unwrap();
        comp.wait(10, "the menu gone", |c| red(c) == 0);
    }
}

/// X11 menus and tooltips are drawn over every panel: while one lies over an alert (the Overlay layer), the screen does not count as
/// showing the desktop (YGG-516), and it does from the start once it is gone. One beside it changes nothing.
#[test]
fn an_x11_menu_over_an_alert_hides_it() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 menu over an alert");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let mut c = comp.connect();
    let alert = c.layer_with(0, Layer::Overlay, "test-alert", Anchor::Top | Anchor::Right, (300, 100), 0, KeyboardInteractivity::None);
    c.draw_layer(&alert, 0xff0000ff);
    let shown = |c: &Compositor| c.must("shown HEADLESS-1")[0].parse::<u128>().unwrap();
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    // 200 px wide and high, its middle below the alert
    let menu = |x: i32| {
        let menu = conn.generate_id().unwrap();
        let aux = CreateWindowAux::new().background_pixel(0xff0000).override_redirect(1);
        conn.create_window(0, menu, root, x as i16, 50, 200, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        conn.map_window(menu).unwrap();
        conn.flush().unwrap();
        comp.wait(10, "the menu drawn", |c| c.screenshot("HEADLESS-1").count((x + 10, 150, 80, 80), (255, 0, 0)) == 80 * 80);
        menu
    };
    menu(450);
    assert_ne!(shown(&comp), 0, "beside it");
    let over = menu(550);
    assert_eq!(shown(&comp), 0, "over it");
    let since = Instant::now();
    conn.destroy_window(over).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the menu gone", |c| shown(c) != 0);
    assert!(shown(&comp) <= since.elapsed().as_millis(), "from the start");
}

#[test]
fn an_x11_menu_is_drawn_where_it_was_made_at_a_fractional_scale() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 menu at 125 %");
    // at 125 % X11 programs draw in the screen's pixels: a menu made at (500, 250), 125 x 125, is there on the screen
    // the compositor's debug lines, XWayland's own messages and its Wayland requests (WAYLAND_DEBUG) go into the log, for the
    // report of a failure (YGG-115: under load XWayland has sent the menu's surface its serial and then never its picture)
    let (comp, display) =
        with_xwayland_env(&["--output", "1600x900@1.25"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1"), ("WAYLAND_DEBUG", "client")], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let menu = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff0000).override_redirect(1);
    conn.create_window(0, menu, root, 500, 250, 125, 125, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.map_window(menu).unwrap();
    conn.flush().unwrap();
    let start = Instant::now();
    loop {
        let shot = comp.screenshot("HEADLESS-1");
        let inside = shot.count((505, 255, 115, 115), (255, 0, 0));
        if inside == 115 * 115 {
            // and nothing of it a quarter further out, where a rounded scale would put it
            assert_eq!(shot.count((640, 320, 40, 40), (255, 0, 0)), 0, "drawn only where it was made");
            break;
        }
        if start.elapsed() >= Duration::from_secs(10) {
            // where the red is, if anywhere: a quarter further out means its place was taken at scale 1, none means not drawn
            let (mut x0, mut y0, mut x1, mut y1, mut n) = (usize::MAX, usize::MAX, 0, 0, 0);
            for y in 0..shot.h {
                for x in 0..shot.w {
                    if shot.at(x, y) == (255, 0, 0) {
                        (x0, y0, x1, y1, n) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y), n + 1);
                    }
                }
            }
            // and what X and the compositor know of it: mapped for X (a map_state of 2 is Viewable), the windows listed
            let state = conn.get_window_attributes(menu).ok().and_then(|c| c.reply().ok()).map(|a| a.map_state);
            // the X server's own view (YGG-115): the root's and the menu's size, and the menu's middle pixel as X holds it
            // (red: XWayland painted it and did not send it; anything else: it was never painted)
            let geometry = |w| conn.get_geometry(w).ok().and_then(|c| c.reply().ok()).map(|g| (g.x, g.y, g.width, g.height));
            let pixel = conn
                .get_image(ImageFormat::Z_PIXMAP, menu, 62, 62, 1, 1, !0)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|i| i.data.iter().take(4).map(|b| format!("{b:02x}")).collect::<String>());
            // XWayland's process: what it waits on, and its Unix sockets' queues (Send-Q left: the compositor does not read
            // what XWayland sent; both empty: XWayland never sent it, or holds it in its own buffer)
            let xwayland = xwayland_of(&comp);
            let process = xwayland.as_ref().map(|p| {
                let wchan = std::fs::read_to_string(format!("/proc/{p}/wchan")).unwrap_or_default();
                let state = std::fs::read_to_string(format!("/proc/{p}/stat")).unwrap_or_default();
                let state = state.rsplit(')').next().and_then(|r| r.split_whitespace().next()).unwrap_or("?").to_string();
                let sockets = std::process::Command::new("ss")
                    .args(["-xpn"])
                    .output()
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .filter(|l| l.contains(&format!("pid={p},")))
                            .map(|l| l.split_whitespace().take(5).collect::<Vec<_>>().join(" "))
                            .collect::<Vec<_>>()
                            .join("; ")
                    })
                    .unwrap_or_default();
                format!("Xwayland {p} state {state} waiting in {wchan:?}, sockets: {sockets}")
            });
            panic!(
                "the menu where it was made: {inside} red pixels of {}; red on the screen: {n} pixels in {x0},{y0} to {x1},{y1}; \
                 X's map state of it: {state:?}; X's root {:?} and menu {:?}, the menu's middle pixel in X {pixel:?}; {process:?}; \
                 windows: {:?}\n{}",
                115 * 115,
                geometry(root),
                geometry(menu),
                comp.ctl("windows"),
                comp.log_tail(60)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// GTK and Chromium draw their own shadow inside their X window once the window manager says it reads _GTK_FRAME_EXTENTS (how
/// wide the shadow is), as Smithay's does. The window is the part inside the shadow: its X window goes where any X11 window's
/// would, and that part is listed, drawn and clicked exactly where the X server has it. When the shadow goes (GTK drops it when
/// maximized) and comes back, the window keeps its place and size: its X window is placed around it anew. Only the inner edge
/// of the shadow takes clicks (where GTK keeps its resize border); further out they reach what is behind.
#[test]
fn an_x11_window_with_its_own_shadow_is_drawn_and_clicked_where_its_x_window_is() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window with its own shadow");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &str| conn.intern_atom(false, n.as_bytes()).unwrap().reply().unwrap().atom;
    let (extents, motif) = (atom("_GTK_FRAME_EXTENTS"), atom("_MOTIF_WM_HINTS"));
    // a 300x200 window in a 20 pixel shadow, as GTK makes one: the shadow green here, the window a red child inside it, with
    // its own title bar (Motif: no decorations), so the compositor draws no controls on it
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x00ff00).event_mask(EventMask::BUTTON_PRESS);
    conn.create_window(0, win, root, 0, 0, 340, 240, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    let inner = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff0000).event_mask(EventMask::BUTTON_PRESS);
    conn.create_window(0, inner, win, 20, 20, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.map_window(inner).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"x11shadow\0X11shadow\0").unwrap();
    conn.change_property32(PropMode::REPLACE, win, motif, motif, &[2, 0, 0, 0, 0]).unwrap();
    let shadow = |px: u32| {
        // left, right, top, bottom; and the program lays its window out inside the shadow, as GTK does
        conn.change_property32(PropMode::REPLACE, win, extents, AtomEnum::CARDINAL, &[px; 4]).unwrap();
        conn.configure_window(inner, &ConfigureWindowAux::new().x(px as i32).y(px as i32)).unwrap();
        conn.flush().unwrap();
    };
    shadow(20);
    conn.map_window(win).unwrap();
    conn.flush().unwrap();

    // the X window where the X server has it, and its size
    let x_window = || {
        let at = conn.translate_coordinates(win, root, 0, 0).unwrap().reply().unwrap();
        let size = conn.get_geometry(win).unwrap().reply().unwrap();
        (at.dst_x as i32, at.dst_y as i32, size.width as i32, size.height as i32)
    };
    // the window listed at `window` with its X window at `x`; and with `drawn`, its picture there: all of the window red,
    // nothing of the program's shadow (the compositor draws its own)
    let settled = |window: (i32, i32, i32, i32), x: (i32, i32, i32, i32), drawn: bool| {
        let start = Instant::now();
        loop {
            let listed = comp.window("X11shadow").map(|w| w.rect());
            let now = x_window();
            let (red, green) = if drawn {
                let shot = comp.screenshot("HEADLESS-1");
                (shot.fills(window, (255, 0, 0), 10), shot.count((0, 0, 800, 600), (0, 255, 0)))
            } else {
                (true, 0)
            };
            if listed == Some(window) && now == x && red && green == 0 {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "listed at {listed:?} (wanted {window:?}), the X window at {now:?} (wanted {x:?}), the window all red: {red}, \
                 {green} green pixels\n{}",
                comp.log_tail(20)
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // a click at 130,120 lands 50,40 into the window in X too, and at 130,120 of the X screen
    let click_lands = || {
        while conn.poll_for_event().unwrap().is_some() {}
        comp.must("pointer 130 120");
        comp.must("click");
        let start = Instant::now();
        loop {
            match conn.poll_for_event().unwrap() {
                Some(x11rb::protocol::Event::ButtonPress(e)) => {
                    assert_eq!((e.event, e.event_x, e.event_y, e.root_x, e.root_y), (inner, 50, 40, 130, 120), "where the click landed");
                    return;
                }
                Some(_) => {}
                None => {
                    assert!(start.elapsed() < Duration::from_secs(5), "the click reached the window: {}", comp.log_tail(20));
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    };

    // its X window goes where one without a shadow would (the first window 60,60 in from the screen's corner)
    let window = (80, 80, 300, 200);
    settled(window, (60, 60, 340, 240), true);
    click_lands();
    // the shadow goes: the window stays where it is and as big, its X window is now just the window
    shadow(0);
    settled(window, window, true);
    click_lands();
    // and comes back: the X window is placed around the window again, where it first was
    shadow(20);
    settled(window, (60, 60, 340, 240), true);
    click_lands();

    // maximized, the window fills the free room less the gaps, its shadow around it until the program drops it (as GTK does);
    // restored, it is back where it was and as big, and so is its X window once the shadow is back
    let id = client_of(&comp, "X11shadow");
    comp.must(&format!("maximize {id} on"));
    comp.wait(10, "the window maximized", |c| c.window("X11shadow").is_some_and(|w| w.has("maximized")));
    let room = maximized_in((0, 0, 800, 600));
    settled(room, (room.0 - 20, room.1 - 20, room.2 + 40, room.3 + 40), false);
    shadow(0);
    settled(room, room, false);
    comp.must(&format!("maximize {id} off"));
    settled(window, window, false);
    shadow(20);
    settled(window, (60, 60, 340, 240), true);
    click_lands();

    // Only the edge of the shadow takes clicks, where GTK keeps its resize border (GTK 3 takes them 10 pixels out from its
    // window, GTK 4 12): further out a click reaches what is behind, here a Wayland window. XWayland does not hand on the X
    // input shape that says so.
    let mut c = comp.connect();
    let behind = c.window("test.behind", "Behind");
    c.draw(&behind, (200, 150), 0xff0000ff);
    c.roundtrip();
    comp.wait(10, "the window behind listed", |c| c.window("test.behind").is_some());
    comp.must(&format!("place {} 300 100 200 150", client_of(&comp, "test.behind")));
    let active = |app: &str| comp.must("active").iter().any(|l| l.split('\t').nth(1) == Some(app));
    comp.must(&format!("activate {id}"));
    comp.wait(10, "the X11 window in front", |_| active("X11shadow"));
    // 12 pixels right of the window, in its shadow
    while conn.poll_for_event().unwrap().is_some() {}
    comp.must("pointer 392 150");
    comp.must("click");
    comp.wait(10, "the window behind given the click", |_| active("test.behind"));
    // 5 pixels out it is the X11 window's, in X in its shadow (the first press it gets: the click 12 pixels out sent it none)
    comp.must(&format!("activate {id}"));
    comp.wait(10, "the X11 window in front again", |_| active("X11shadow"));
    comp.must("pointer 385 150");
    comp.must("click");
    let start = Instant::now();
    loop {
        match conn.poll_for_event().unwrap() {
            Some(x11rb::protocol::Event::ButtonPress(e)) => {
                assert_eq!((e.event, e.event_x, e.event_y), (win, 325, 90), "where the click in the shadow landed");
                break;
            }
            Some(_) => {}
            None => {
                assert!(start.elapsed() < Duration::from_secs(5), "the click reached the shadow: {}", comp.log_tail(20));
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

/// A program that draws its own shadow but leaves the window's controls to the compositor (no Motif hints) gets the
/// compositor's grips just outside the window, over its shadow: a press there is the grip's, not the shadow's, and dragging
/// it resizes the window, its X window following with the shadow around it.
#[test]
fn the_grips_of_an_x11_window_lie_over_its_own_shadow() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "grips over an X11 window's shadow");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let extents = conn.intern_atom(false, b"_GTK_FRAME_EXTENTS").unwrap().reply().unwrap().atom;
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff0000).event_mask(EventMask::BUTTON_PRESS);
    conn.create_window(0, win, root, 0, 0, 340, 240, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"x11grips\0X11grips\0").unwrap();
    conn.change_property32(PropMode::REPLACE, win, extents, AtomEnum::CARDINAL, &[20; 4]).unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    let x_window = || {
        let at = conn.translate_coordinates(win, root, 0, 0).unwrap().reply().unwrap();
        let size = conn.get_geometry(win).unwrap().reply().unwrap();
        (at.dst_x as i32, at.dst_y as i32, size.width as i32, size.height as i32)
    };
    comp.wait(10, "the window shown", |c| c.window("X11grips").is_some_and(|w| w.rect() == (80, 80, 300, 200)));
    // and drawn: an X11 window is listed when it maps, before XWayland pairs it with its Wayland surface, and until then it
    // has no grips (free_floating needs the surface), so a press in between was lost (YGG-207); a person cannot press a
    // window's edge before it shows either
    comp.wait(10, "the window drawn", |c| c.screenshot("HEADLESS-1").at(200, 180) == (255, 0, 0));
    // 3 pixels right of the window: its right grip (the compositor's are 6 pixels wide), dragged 30 pixels further right
    comp.must("pointer 383 180");
    comp.must("press");
    comp.must("pointer 413 180");
    comp.must("release");
    let start = Instant::now();
    loop {
        let (listed, now) = (comp.window("X11grips").map(|w| w.rect()), x_window());
        if listed == Some((80, 80, 330, 200)) && now == (60, 60, 370, 240) {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "after the drag: listed at {listed:?}, the X window at {now:?}\n{}",
            comp.log_tail(20)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The edge of its shadow where an X11 program takes clicks (GTK 3's resize border, 10 pixels out from its window) is in the
/// program's own pixels: at 125 % X11 programs draw in the screen's, so the edge is 8 logical pixels wide. A click 9 out
/// reaches what is behind (the X server finds no window of the program there), one 4 out is the program's.
#[test]
fn the_clickable_edge_of_an_x11_shadow_is_in_the_programs_pixels() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "the edge of an X11 shadow at 125 %");
    let (comp, display) = with_xwayland_on(&["--output", "1600x900@1.25"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &str| conn.intern_atom(false, n.as_bytes()).unwrap().reply().unwrap().atom;
    let (extents, motif) = (atom("_GTK_FRAME_EXTENTS"), atom("_MOTIF_WM_HINTS"));
    // a 350x250 window in a 25 pixel shadow, in the program's pixels (280x200 in 20 here), with its own title bar
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff0000).event_mask(EventMask::BUTTON_PRESS);
    conn.create_window(0, win, root, 0, 0, 400, 300, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"x11edge\0X11edge\0").unwrap();
    conn.change_property32(PropMode::REPLACE, win, motif, motif, &[2, 0, 0, 0, 0]).unwrap();
    conn.change_property32(PropMode::REPLACE, win, extents, AtomEnum::CARDINAL, &[25; 4]).unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    // its X window at 60,60 (75,75 in the program's pixels)
    comp.wait(10, "the window shown", |c| c.window("X11edge").is_some_and(|w| w.rect() == (80, 80, 280, 200)));
    // a Wayland window behind it, reaching out past its right edge (at 360)
    let mut c = comp.connect();
    let behind = c.window("test.behind", "Behind");
    c.draw(&behind, (200, 150), 0xff0000ff);
    c.roundtrip();
    comp.wait(10, "the window behind listed", |c| c.window("test.behind").is_some());
    comp.must(&format!("place {} 260 100 200 150", client_of(&comp, "test.behind")));
    let id = client_of(&comp, "X11edge");
    let active = |app: &str| comp.must("active").iter().any(|l| l.split('\t').nth(1) == Some(app));
    comp.must(&format!("activate {id}"));
    comp.wait(10, "the X11 window in front", |_| active("X11edge"));
    // 9 pixels right of the window (11.25 of the program's, past its border)
    while conn.poll_for_event().unwrap().is_some() {}
    comp.must("pointer 369 180");
    comp.must("click");
    comp.wait(10, "the window behind given the click", |_| active("test.behind"));
    // 4 pixels out (5 of the program's) it is the X11 window's, in X in its shadow: 304,120 into its X window here
    comp.must(&format!("activate {id}"));
    comp.wait(10, "the X11 window in front again", |_| active("X11edge"));
    comp.must("pointer 364 180");
    comp.must("click");
    let start = Instant::now();
    loop {
        match conn.poll_for_event().unwrap() {
            Some(x11rb::protocol::Event::ButtonPress(e)) => {
                assert_eq!((e.event, e.event_x, e.event_y), (win, 380, 150), "where the click in the shadow landed");
                break;
            }
            Some(_) => {}
            None => {
                assert!(start.elapsed() < Duration::from_secs(5), "the click reached the shadow: {}", comp.log_tail(20));
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

/// A program may write anything into _GTK_FRAME_EXTENTS, and Smithay reads each side as 0 to 65535 (one above i32::MAX as
/// none): sides that add up to 2^31, a side of i32::MAX on the left and top or on the right and bottom, sides above i32::MAX,
/// a shadow far wider than its window, and one side of 300 (just past MAX_SHADOW), set before the window is shown and on a
/// shown one, then maximized and restored. The compositor must survive each (a debug build: an overflow ends it), and a
/// shadow no program draws is not believed, so the window stays as its X window was made: listed, drawn, clicked and copied
/// as all of it (before, the first two ended the compositor, and the third and the fifth grew the X window to 65535x65535 and
/// 2000x2000 around a window of no size; later the window was listed as all of its X window but drawn, clicked and copied as
/// Smithay takes it, less the whole shadow: nothing of it, or a strip 40 pixels wide).
#[test]
fn absurd_x11_shadows_do_not_bring_the_compositor_down() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "absurd X11 shadows");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let extents = conn.intern_atom(false, b"_GTK_FRAME_EXTENTS").unwrap().reply().unwrap().atom;
    let shadow = |win: u32, sides: [u32; 4]| {
        conn.change_property32(PropMode::REPLACE, win, extents, AtomEnum::CARDINAL, &sides).unwrap();
        conn.flush().unwrap();
    };
    let x_window = |win: u32| {
        let at = conn.translate_coordinates(win, root, 0, 0).unwrap().reply().unwrap();
        let size = conn.get_geometry(win).unwrap().reply().unwrap();
        (at.dst_x as i32, at.dst_y as i32, size.width as i32, size.height as i32)
    };
    // a command, and the window's line in `windows` (place, size, states): a compositor that stopped answering ends the test
    // with what it printed last
    let ask = |cmd: &str, after: &str| {
        comp.ctl(cmd).unwrap_or_else(|e| panic!("the compositor ended after {after} ({cmd}: {e}): {}", comp.log_tail(60)))
    };
    let line = |class: &str, after: &str| {
        ask("windows", after).iter().map(|l| l.split('\t').map(String::from).collect::<Vec<_>>()).find(|p| p[0] == class)
    };
    // soon listed at `window` (by default where its X window is), with its X window at `x` (by default anywhere)
    type Rect = Option<(i32, i32, i32, i32)>;
    let settled = |class: &str, win: u32, window: Rect, x: Rect, after: &str| {
        let start = Instant::now();
        loop {
            let listed = line(class, after).map(|p| {
                let (at, size) = (pair(&p[2], ','), pair(&p[3], 'x'));
                (at.0, at.1, size.0, size.1)
            });
            let now = x_window(win);
            if listed.is_some() && listed == Some(window.unwrap_or(now)) && x.is_none_or(|x| x == now) {
                return now;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "after {after}: listed at {listed:?}, the X window at {now:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // soon all of its X window `x` drawn (the window's red; its controls at the top right left out), and a click at its
    // middle lands there in X: the window is all of its X window for drawing and clicks too, not only where it is listed
    let whole = |win: u32, x: (i32, i32, i32, i32), after: &str| {
        let start = Instant::now();
        while !comp.screenshot("HEADLESS-1").fills((x.0, x.1 + 30, x.2, x.3 - 30), (255, 0, 0), 10) {
            assert!(start.elapsed() < Duration::from_secs(10), "after {after}: all of the X window {x:?} drawn\n{}", comp.log_tail(20));
            std::thread::sleep(Duration::from_millis(50));
        }
        while conn.poll_for_event().unwrap().is_some() {}
        ask(&format!("pointer {} {}", x.0 + x.2 / 2, x.1 + x.3 / 2), after);
        ask("click", after);
        let start = Instant::now();
        loop {
            match conn.poll_for_event().unwrap() {
                Some(x11rb::protocol::Event::ButtonPress(e)) => {
                    let middle = ((x.2 / 2) as i16, (x.3 / 2) as i16);
                    assert_eq!((e.event, e.event_x, e.event_y), (win, middle.0, middle.1), "after {after}: where the click landed");
                    return;
                }
                Some(_) => {}
                None => {
                    assert!(start.elapsed() < Duration::from_secs(5), "after {after}: the click reached the window\n{}", comp.log_tail(20));
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    };
    // the dock's way to its preview: the window list, then a copy of the window alone
    let mut dock = comp.connect();
    let _list = dock.toplevel_list();
    let max = i32::MAX as u32;
    let all = [[1 << 30; 4], [max, 0, max, 0], [0, max, 0, max], [u32::MAX; 4], [1000; 4], [300, 0, 0, 0]];
    for (i, sides) in all.into_iter().enumerate() {
        let class = format!("Absurd{i}");
        let win = conn.generate_id().unwrap();
        let aux = CreateWindowAux::new().background_pixel(0xff0000).event_mask(EventMask::BUTTON_PRESS);
        conn.create_window(0, win, root, 0, 0, 340, 240, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, format!("absurd\0{class}\0").as_bytes())
            .unwrap();
        shadow(win, sides);
        conn.map_window(win).unwrap();
        conn.flush().unwrap();
        let shown = format!("a window shown with the shadow {sides:?}");
        let made = settled(&class, win, None, None, &shown);
        assert_eq!((made.2, made.3), (340, 240), "the X window as it was made");
        whole(win, made, &shown);
        // and its preview is all of it too
        dock.until("the window listed", |s| s.listed.iter().any(|l| l.app_id == class && !l.closed));
        let listed = dock.listed(&class).unwrap();
        let (copy, session) = dock.capture_window(&listed.handle);
        assert_eq!(dock.state.caps[copy].size, Some((340, 240)), "after {shown}: the size of its copy");
        let f = dock.begin_copy(copy, &session, (340, 240), 0);
        let (pic, _) = dock.end_copy(f, 5.0).unwrap_or_else(|e| panic!("after {shown}: its copy: {e:?}"));
        assert_eq!(pic.count((0, 0, 340, 240), (255, 0, 0)), 340 * 240, "after {shown}: all of its copy red");
        // on the shown window: a real shadow (the X window is placed around the window), then the absurd one again (the X
        // window is just the window again)
        shadow(win, [20; 4]);
        settled(&class, win, Some(made), Some((made.0 - 20, made.1 - 20, 380, 280)), "a real shadow");
        shadow(win, sides);
        let again = format!("the shadow {sides:?} on a shown window");
        settled(&class, win, Some(made), Some(made), &again);
        whole(win, made, &again);
        let id = client_of(&comp, &class);
        ask(&format!("maximize {id} on"), "the window maximized");
        let start = Instant::now();
        while !line(&class, "the window maximized").is_some_and(|p| p[5].split(',').any(|s| s == "maximized")) {
            assert!(start.elapsed() < Duration::from_secs(10), "the window maximized: {}", comp.log_tail(20));
            std::thread::sleep(Duration::from_millis(50));
        }
        settled(&class, win, None, None, "the window maximized");
        ask(&format!("maximize {id} off"), "the window restored");
        settled(&class, win, Some(made), Some(made), "the window restored");
        whole(win, made, "the window restored");
        conn.destroy_window(win).unwrap();
        conn.flush().unwrap();
        comp.wait(10, "the window gone", |c| c.window(&class).is_none());
    }
    std::thread::sleep(Duration::from_millis(300));
    ask("windows", "all of it");
}

/// A shadow that leaves nothing of its X window is no shadow a program draws either, however narrow its sides: a 100x100 X
/// window that says it has 60 pixels of shadow on each side is listed, drawn and clicked as all of its X window, which is not
/// made bigger (before, the window was of no size: listed and given the keyboard, but neither drawn nor clickable, and its X
/// window was grown to 120x120 around it). When the program sizes its X window itself, its shadow is taken again for the new
/// size and the window keeps its place: made 220x220, the shadow fits and the window is the 100x100 inside it; made 100x100
/// again, it is all of its X window again (before, a window of no size). Maximized, it is all of the room, as it was placed,
/// though the shadow would fit there.
#[test]
fn an_x11_shadow_that_leaves_no_window_is_not_believed() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 shadow that leaves no window");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &str| conn.intern_atom(false, n.as_bytes()).unwrap().reply().unwrap().atom;
    let (extents, motif) = (atom("_GTK_FRAME_EXTENTS"), atom("_MOTIF_WM_HINTS"));
    // red all over, with its own title bar (Motif: no decorations): the compositor's controls would cover a window this small
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff0000).event_mask(EventMask::BUTTON_PRESS);
    conn.create_window(0, win, root, 0, 0, 100, 100, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"x11wide\0X11wide\0").unwrap();
    conn.change_property32(PropMode::REPLACE, win, motif, motif, &[2, 0, 0, 0, 0]).unwrap();
    conn.change_property32(PropMode::REPLACE, win, extents, AtomEnum::CARDINAL, &[60; 4]).unwrap();
    // the program sizes its X window itself
    let resize = |px: u32| {
        conn.configure_window(win, &ConfigureWindowAux::new().width(px).height(px)).unwrap();
        conn.flush().unwrap();
    };
    let x_window = || {
        let at = conn.translate_coordinates(win, root, 0, 0).unwrap().reply().unwrap();
        let size = conn.get_geometry(win).unwrap().reply().unwrap();
        (at.dst_x as i32, at.dst_y as i32, size.width as i32, size.height as i32)
    };
    // soon listed at `window` with its X window at `x`, all of the window drawn; and a click at its middle lands there in X
    let settled = |window: (i32, i32, i32, i32), x: (i32, i32, i32, i32), after: &str| {
        let start = Instant::now();
        loop {
            let (listed, now) = (comp.window("X11wide").map(|w| w.rect()), x_window());
            let red = comp.screenshot("HEADLESS-1").fills(window, (255, 0, 0), 10);
            if listed == Some(window) && now == x && red {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "after {after}: listed at {listed:?} (wanted {window:?}), the X window at {now:?} (wanted {x:?}), the window \
                 all red: {red}\n{}",
                comp.log_tail(20)
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let middle = (window.0 + window.2 / 2, window.1 + window.3 / 2);
        while conn.poll_for_event().unwrap().is_some() {}
        comp.must(&format!("pointer {} {}", middle.0, middle.1));
        comp.must("click");
        let start = Instant::now();
        loop {
            match conn.poll_for_event().unwrap() {
                Some(x11rb::protocol::Event::ButtonPress(e)) => {
                    let into = ((middle.0 - x.0) as i16, (middle.1 - x.1) as i16);
                    assert_eq!((e.event, e.event_x, e.event_y), (win, into.0, into.1), "after {after}: where the click landed");
                    return;
                }
                Some(_) => {}
                None => {
                    assert!(start.elapsed() < Duration::from_secs(5), "after {after}: the click reached the window\n{}", comp.log_tail(20));
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    };

    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    // the first window's place, 60,60 in from the screen's corner: all of its X window, as the program made it
    let window = (60, 60, 100, 100);
    settled(window, window, "a 100x100 X window shown with 60 pixels of shadow on each side");
    // the program makes its X window big enough for the shadow: it is believed, the window keeps its place and its X window
    // goes around it
    resize(220);
    settled(window, (0, 0, 220, 220), "the X window made 220x220");
    // and smaller than the shadow again: the window, where it is, is all of its X window
    resize(100);
    settled(window, window, "the X window made 100x100 again");
    // maximized: all of the room is the window and its X window
    let id = client_of(&comp, "X11wide");
    comp.must(&format!("maximize {id} on"));
    comp.wait(10, "the window maximized", |c| c.window("X11wide").is_some_and(|w| w.has("maximized")));
    let room = maximized_in((0, 0, 800, 600));
    settled(room, room, "the window maximized");
}

/// An X11 program that leaves the window's controls to the compositor but has buttons of its own in both top corners (as
/// Spotify does) gets the compositor's bar above its picture (src/corners.rs): the window keeps its outer rectangle, its X
/// window moves down by the bar's height and is that much shorter, and the close button is in the bar.
#[test]
fn an_x11_window_with_buttons_in_both_top_corners_gets_a_bar_and_its_x_window_moves_below_it() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window's bar");
    let (comp, display) = with_xwayland_on(&["--size", "1600x900"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x141418);
    conn.create_window(0, win, root, 0, 0, 800, 500, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"x11bar\0X11bar\0").unwrap();
    // its own buttons: light child windows, two at the left end of its top strip and one (an avatar) at the right end
    for (x, y, w, h) in [(12, 6, 18, 18), (40, 6, 18, 18), (764, 4, 24, 24)] {
        let b = conn.generate_id().unwrap();
        conn.create_window(0, b, win, x, y, w, h, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new().background_pixel(0xe6e6e6))
            .unwrap();
        conn.map_window(b).unwrap();
    }
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window shown", |c| c.window("X11bar").is_some());
    let (x, y, w, h) = comp.window("X11bar").unwrap().rect();
    let x_window = || {
        let at = conn.translate_coordinates(win, root, 0, 0).unwrap().reply().unwrap();
        let size = conn.get_geometry(win).unwrap().reply().unwrap();
        (at.dst_x as i32, at.dst_y as i32, size.width as i32, size.height as i32)
    };
    let start = Instant::now();
    while x_window() != (x, y + 30, w, h - 30) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the X window at {:?}, the window at {:?}\n{}",
            x_window(),
            (x, y, w, h),
            comp.log_tail(20)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(comp.window("X11bar").unwrap().rect(), (x, y, w, h), "listed as before: the bar and the picture together");
    let red = |c: &Compositor| {
        let p = c.screenshot("HEADLESS-1").at((x + w - 4 - 14) as usize, (y + 15) as usize);
        (p.0 as i32 - 255).abs() < 9 && (p.1 as i32 - 95).abs() < 9 && (p.2 as i32 - 87).abs() < 9
    };
    comp.wait(5, "the close button in the bar", red);
    let p = comp.screenshot("HEADLESS-1").at((x + 20) as usize, (y + 30 + 14) as usize);
    assert!(p.0 > 200 && p.1 > 200, "the program's own first button, below the bar: {p:?}");
}

/// While the window switcher is open no program has the keyboard (YGG-246): an X11 window loses the X input focus as it opens
/// (FocusOut), so Alt's release reaches no X11 program either; Escape gives it back (FocusIn), and letting go of Alt gives it to
/// the chosen window.
#[test]
fn an_x11_window_loses_the_input_focus_while_the_switcher_is_open() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window and the switcher");
    let (comp, display) = with_xwayland();
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    // two windows that take the focus when given it ("passive": their input hint True, no WM_TAKE_FOCUS)
    let mut wins = vec![];
    for class in [&b"one\0test.x1\0"[..], &b"two\0test.x2\0"[..]] {
        let win = conn.generate_id().unwrap();
        let aux = CreateWindowAux::new().background_pixel(0x0000ff).event_mask(EventMask::FOCUS_CHANGE);
        conn.create_window(x11rb::COPY_DEPTH_FROM_PARENT, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        conn.change_property32(PropMode::REPLACE, win, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, &[1, 1, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        conn.map_window(win).unwrap();
        conn.flush().unwrap();
        wins.push(win);
    }
    let (one, two) = (wins[0], wins[1]);
    comp.wait(10, "the second window has the keyboard", |c| c.focus().contains("test.x2"));
    // waits until the X input focus is on `want` (0: nobody), and says which windows heard FocusIn and FocusOut meanwhile
    let focus_on = |want: u32| {
        let start = Instant::now();
        let (mut ins, mut outs) = (vec![], vec![]);
        loop {
            let now = conn.get_input_focus().unwrap().reply().unwrap().focus;
            // the events that came before the answer (the focus change's own among them) are read with it
            while let Some(e) = conn.poll_for_event().unwrap() {
                match e {
                    x11rb::protocol::Event::FocusIn(f) => ins.push(f.event),
                    x11rb::protocol::Event::FocusOut(f) => outs.push(f.event),
                    _ => {}
                }
            }
            if now == want {
                return (ins, outs);
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "the X input focus never went to {want:#x}: it is on {now:#x} (in {ins:?}, out {outs:?})"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    focus_on(two);

    // Alt+Tab: the window in front loses the X input focus while the switcher is open
    comp.must("key-down alt");
    comp.must("key Tab");
    let (_, outs) = focus_on(0);
    assert!(outs.contains(&two), "FocusOut on the window left: {outs:?}");
    // Escape: it has it again
    comp.must("key Escape");
    let (ins, _) = focus_on(two);
    assert!(ins.contains(&two), "FocusIn on it again: {ins:?}");
    comp.must("key-up alt");

    // Alt+Tab and Alt let go: the other window has it
    comp.must("key-down alt");
    comp.must("key Tab");
    focus_on(0);
    comp.must("key-up alt");
    let (ins, _) = focus_on(one);
    assert!(ins.contains(&one), "FocusIn on the chosen window: {ins:?}");
    comp.wait(10, "the first window has the keyboard", |c| c.focus().contains("test.x1"));
}

/// An X11 window made as Wine makes them, on its own connection: `class` (WM_CLASS), a background of `rgb`, at (0,0) `size`;
/// with `states` (_NET_WM_STATE) and `kind` (_NET_WM_WINDOW_TYPE: a name such as b"_NET_WM_WINDOW_TYPE_DIALOG") asked before it
/// is shown, transient for `parent` when given, and _NET_WM_PID `pid` when given. Mapped.
struct Opened {
    conn: x11rb::rust_connection::RustConnection,
    win: u32,
}

struct Ask<'a> {
    class: &'a [u8],
    rgb: u32,
    size: (u16, u16),
    states: &'a [&'a [u8]],
    kind: Option<&'a [u8]>,
    parent: Option<u32>,
    pid: Option<u32>,
}

fn open_x11(display: &str, a: Ask) -> Opened {
    let (conn, screen) = x11rb::connect(Some(display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let win = conn.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(a.rgb);
    conn.create_window(0, win, root, 0, 0, a.size.0, a.size.1, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, a.class).unwrap();
    let states: Vec<u32> = a.states.iter().map(|s| atom(s)).collect();
    conn.change_property32(PropMode::REPLACE, win, atom(b"_NET_WM_STATE"), AtomEnum::ATOM, &states).unwrap();
    if let Some(k) = a.kind {
        conn.change_property32(PropMode::REPLACE, win, atom(b"_NET_WM_WINDOW_TYPE"), AtomEnum::ATOM, &[atom(k)]).unwrap();
    }
    if let Some(p) = a.parent {
        conn.change_property32(PropMode::REPLACE, win, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[p]).unwrap();
    }
    if let Some(pid) = a.pid {
        conn.change_property32(PropMode::REPLACE, win, atom(b"_NET_WM_PID"), AtomEnum::CARDINAL, &[pid]).unwrap();
    }
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    Opened { conn, win }
}

/// Is the middle of this window drawn in `rgb` on the screen (it is in front there)?
fn in_front(comp: &Compositor, app_id: &str, rgb: (u8, u8, u8)) -> bool {
    let Some(w) = comp.window(app_id) else { return false };
    let (x, y, ww, hh) = w.rect();
    comp.screenshot("HEADLESS-1").count((x + ww / 2 - 10, y + hh / 2 - 10, 20, 20), rgb) == 400
}

/// A Wine or Proton message box over its full screen game (YGG-156): a dialog transient for the game. It shows in front of the
/// game and has the keyboard, and stays so when the game is clicked or brought forward from the dock: before, a click on the
/// game put the game over it, and the game, which Wine disables while the box is up, looked frozen. A modal dialog of a window
/// that is not full screen comes forward with the keyboard too; one that is not modal comes forward but leaves the keyboard
/// to its window.
#[test]
fn a_dialog_stays_in_front_of_its_full_screen_window_and_takes_the_keyboard() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "a dialog in front of its full screen window");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    const RED: (u8, u8, u8) = (255, 0, 0);
    const GREEN: (u8, u8, u8) = (0, 255, 0);
    let game = open_x11(
        &display,
        Ask {
            class: b"game.exe\0game.exe\0",
            rgb: 0xff0000,
            size: (800, 600),
            states: &[b"_NET_WM_STATE_FULLSCREEN"],
            kind: None,
            parent: None,
            pid: None,
        },
    );
    comp.wait(10, "the game full screen", |c| c.window("game.exe").is_some_and(|w| w.has("fullscreen")));
    comp.wait(10, "the game drawn", |c| in_front(c, "game.exe", RED));
    let box_ = open_x11(
        &display,
        Ask {
            class: b"msgbox\0Msgbox\0",
            rgb: 0x00ff00,
            size: (240, 120),
            states: &[b"_NET_WM_STATE_SKIP_TASKBAR"],
            kind: Some(b"_NET_WM_WINDOW_TYPE_DIALOG"),
            parent: Some(game.win),
            pid: None,
        },
    );
    comp.wait(10, "the message box in front", |c| in_front(c, "Msgbox", GREEN));
    comp.wait(10, "the message box has the keyboard", |c| c.focus().contains("Msgbox"));

    // a click on the game, away from the box: the box stays in front, with the keyboard
    let (bx, by, bw, bh) = comp.window("Msgbox").unwrap().rect();
    let away = if bx > 100 { (bx / 2, by + bh / 2) } else { (bx + bw + (800 - bx - bw) / 2, by + bh / 2) };
    comp.must(&format!("pointer {} {}", away.0, away.1));
    comp.must("click left");
    std::thread::sleep(Duration::from_millis(300));
    assert!(in_front(&comp, "Msgbox", GREEN), "the box in front after a click on the game: {:?}", comp.windows());
    assert!(comp.focus().contains("Msgbox"), "the box keeps the keyboard: {}", comp.focus());
    // the game brought forward as the dock does
    comp.must(&format!("activate {}", client_of(&comp, "game.exe")));
    std::thread::sleep(Duration::from_millis(300));
    assert!(in_front(&comp, "Msgbox", GREEN), "the box in front after the game was activated: {:?}", comp.windows());
    assert!(comp.focus().contains("Msgbox"), "the box has the keyboard: {}", comp.focus());
    // answered: the keyboard goes back to the game
    drop(box_);
    comp.wait(10, "the box gone", |c| c.window("Msgbox").is_none());
    comp.wait(10, "the game has the keyboard again", |c| c.focus().contains("game.exe"));
    drop(game);
    comp.wait(10, "the game gone", |c| c.window("game.exe").is_none());

    // a window that is not full screen, with a modal dialog and one that is not modal
    let main = open_x11(
        &display,
        Ask { class: b"main\0Main\0", rgb: 0xff0000, size: (500, 400), states: &[], kind: None, parent: None, pid: None },
    );
    comp.wait(10, "the main window", |c| c.focus().contains("Main"));
    let tool = open_x11(
        &display,
        Ask {
            class: b"find\0Find\0",
            rgb: 0x0000ff,
            size: (150, 100),
            states: &[],
            kind: Some(b"_NET_WM_WINDOW_TYPE_DIALOG"),
            parent: Some(main.win),
            pid: None,
        },
    );
    comp.wait(10, "the Find dialog has the keyboard", |c| c.focus().contains("Find"));
    let (mx, my, _, _) = comp.window("Main").unwrap().rect();
    let (fx, fy, fw, fh) = comp.window("Find").unwrap().rect();
    // a spot of the main window the dialog does not cover
    let spot = [(mx + 5, my + 5), (mx + 495, my + 395), (mx + 5, my + 395), (mx + 495, my + 5)]
        .into_iter()
        .find(|&(x, y)| !(x >= fx && x < fx + fw && y >= fy && y < fy + fh))
        .unwrap();
    comp.must(&format!("pointer {} {}", spot.0, spot.1));
    comp.must("click left");
    comp.wait(10, "the main window has the keyboard (the dialog is not modal)", |c| c.focus().contains("Main"));
    assert!(in_front(&comp, "Find", (0, 0, 255)), "the Find dialog still in front of its window: {:?}", comp.windows());
    let modal = open_x11(
        &display,
        Ask {
            class: b"ask\0Ask\0",
            rgb: 0x00ff00,
            size: (150, 100),
            states: &[b"_NET_WM_STATE_MODAL"],
            kind: Some(b"_NET_WM_WINDOW_TYPE_DIALOG"),
            parent: Some(main.win),
            pid: None,
        },
    );
    comp.wait(10, "the modal dialog has the keyboard", |c| c.focus().contains("Ask"));
    comp.must(&format!("pointer {} {}", spot.0, spot.1));
    comp.must("click left");
    std::thread::sleep(Duration::from_millis(300));
    assert!(comp.focus().contains("Ask"), "the modal dialog keeps the keyboard: {}", comp.focus());
    assert!(in_front(&comp, "Ask", GREEN), "the modal dialog in front: {:?}", comp.windows());
    drop((tool, modal, main));
}

/// Wine's helper windows (YGG-156): a tool window or one that must not be activated (Wine marks both skip-taskbar and
/// skip-pager) and a 1x1 window are drawn, but take no keyboard when they are shown and are not in the window list (the
/// dock's) or the switcher. A click on one still gives it the keyboard.
#[test]
fn helper_windows_take_no_keyboard_and_are_not_listed() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "helper windows");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let mut p = comp.connect();
    let _list = p.toplevel_list();
    let main = open_x11(
        &display,
        Ask { class: b"main\0Main\0", rgb: 0xff0000, size: (300, 200), states: &[], kind: None, parent: None, pid: None },
    );
    comp.wait(10, "the main window has the keyboard", |c| c.focus().contains("Main"));
    let tool = open_x11(
        &display,
        Ask {
            class: b"palette\0Palette\0",
            rgb: 0x0000ff,
            size: (120, 200),
            states: &[b"_NET_WM_STATE_SKIP_TASKBAR", b"_NET_WM_STATE_SKIP_PAGER"],
            kind: Some(b"_NET_WM_WINDOW_TYPE_UTILITY"),
            parent: None,
            pid: None,
        },
    );
    let tiny =
        open_x11(&display, Ask { class: b"tiny\0Tiny\0", rgb: 0x00ff00, size: (1, 1), states: &[], kind: None, parent: None, pid: None });
    comp.wait(10, "both shown", |c| c.window("Palette").is_some() && c.window("Tiny").is_some());
    comp.wait(10, "the palette drawn", |c| in_front(c, "Palette", (0, 0, 255)));
    std::thread::sleep(Duration::from_millis(300));
    assert!(comp.focus().contains("Main"), "the keyboard stays with the main window: {}", comp.focus());
    p.roundtrip();
    assert!(p.listed("Main").is_some(), "the main window is listed");
    assert!(p.listed("Palette").is_none() && p.listed("Tiny").is_none(), "the helpers are not listed");
    comp.must("key-down alt");
    comp.must("key Tab");
    let cards = comp.must("switcher");
    comp.must("key-up alt");
    assert!(!cards.iter().any(|l| l.contains("Palette") || l.contains("Tiny")), "not in the switcher: {cards:?}");
    // clicked where the main window (in front again: the switcher chose it) does not cover it, the palette has the keyboard
    let (x, y, w, h) = comp.window("Palette").unwrap().rect();
    let (_, my, _, mh) = comp.window("Main").unwrap().rect();
    assert!(y + h > my + mh + 4, "a part of the palette below the main window: {:?}", comp.windows());
    comp.must(&format!("pointer {} {}", x + w / 2, (my + mh + y + h) / 2));
    comp.must("click left");
    comp.wait(10, "the clicked palette has the keyboard", |c| c.focus().contains("Palette"));
    drop((main, tool, tiny));
}

/// `_NET_ACTIVE_WINDOW` (YGG-156): Wine 10 and later bring a window to the foreground by asking the window manager. A request
/// from the program that has the keyboard (it names its active window, or the window is of the same program) is granted; one
/// from elsewhere does not take the keyboard, and the window is marked as wanting attention instead.
#[test]
fn an_activation_request_from_the_program_with_the_keyboard_is_granted() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::xproto::ClientMessageEvent;
    let _l = limit(60, "activation requests");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let a = open_x11(
        &display,
        Ask { class: b"one\0One\0", rgb: 0xff0000, size: (300, 200), states: &[], kind: None, parent: None, pid: Some(4001) },
    );
    comp.wait(10, "One has the keyboard", |c| c.focus().contains("One"));
    let b = open_x11(
        &display,
        Ask { class: b"two\0Two\0", rgb: 0x00ff00, size: (300, 200), states: &[], kind: None, parent: None, pid: Some(4001) },
    );
    comp.wait(10, "Two has the keyboard", |c| c.focus().contains("Two"));
    let other = open_x11(
        &display,
        Ask { class: b"other\0Other\0", rgb: 0x0000ff, size: (300, 200), states: &[], kind: None, parent: None, pid: Some(4002) },
    );
    comp.wait(10, "Other has the keyboard", |c| c.focus().contains("Other"));
    let root = a.conn.setup().roots[0].root;
    let atom = |n: &[u8]| a.conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let (active, net_state, attention) = (atom(b"_NET_ACTIVE_WINDOW"), atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_DEMANDS_ATTENTION"));
    // source 1 (an application), the time, the window the program has active now
    let ask = |win: u32, current: u32| {
        let ev = ClientMessageEvent::new(32, win, active, [1, 0, current, 0, 0]);
        a.conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev).unwrap();
        a.conn.flush().unwrap();
    };
    // Other has the keyboard: One (another program) asks, and does not get it; it wants attention
    ask(a.win, b.win);
    let start = Instant::now();
    loop {
        let s = a.conn.get_property(false, a.win, net_state, AtomEnum::ATOM, 0, 32).unwrap().reply().unwrap();
        if s.value32().is_some_and(|mut v| v.any(|x| x == attention)) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "One marked as wanting attention");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(comp.focus().contains("Other"), "the keyboard stays with Other: {}", comp.focus());
    // Two given the keyboard (the dock); then One, of the same program, asks naming Two as its active window: granted
    comp.must(&format!("activate {}", client_of(&comp, "Two")));
    comp.wait(10, "Two has the keyboard", |c| c.focus().contains("Two"));
    ask(a.win, b.win);
    comp.wait(10, "One has the keyboard, as asked", |c| c.focus().contains("One"));
    // the same program, naming no window: granted by its _NET_WM_PID
    ask(b.win, 0);
    comp.wait(10, "Two has the keyboard, as asked", |c| c.focus().contains("Two"));
    drop((a, b, other));
}

/// Sets it when dropped.
struct Over<'a>(&'a AtomicBool);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// YGG-480: a game that picked a smaller resolution than the screen's (RandR, which XWayland emulates by stretching a window of
/// that size at the screen's corner), its window then made another size, many times: XWayland stays, and so does every X11
/// program. The window manager resized the frame around the window before the window: while the frame was already smaller than
/// the resolution and the window was not, XWayland showed that much of the smaller picture, a protocol error that disconnects it.
#[test]
fn xwayland_stays_when_a_window_of_a_picked_resolution_is_resized() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "windows of a picked resolution");
    // with XWayland's own messages in the log: they name the protocol error
    let (comp, display) = with_xwayland_env(&["--size", "2560x1440"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let game = open_x11(
        &display,
        Ask { class: b"game\0Game\0", rgb: 0xff0000, size: (1280, 720), states: &[], kind: None, parent: None, pid: None },
    );
    let conn = &game.conn;
    // no window decorations, as games ask (Motif: flags MWM_HINTS_DECORATIONS, decorations 0): all of the window is its picture
    let motif = conn.intern_atom(false, b"_MOTIF_WM_HINTS").unwrap().reply().unwrap().atom;
    conn.change_property32(PropMode::REPLACE, game.win, motif, motif, &[2, 0, 0, 0, 0]).unwrap().check().unwrap();
    comp.wait(10, "the game's window", |c| c.window("Game").is_some());
    let id = client_of(&comp, "Game");
    // the game picks 1920x1080
    let root = conn.setup().roots[0].root;
    let res = conn.randr_get_screen_resources_current(root).unwrap().reply().unwrap();
    let mode = res.modes.iter().find(|m| (m.width, m.height) == (1920, 1080)).expect("1920x1080 offered").id;
    let rotation = x11rb::protocol::randr::Rotation::ROTATE0;
    conn.randr_set_crtc_config(res.crtcs[0], 0, res.config_timestamp, 0, 0, mode, rotation, &res.outputs).unwrap().reply().unwrap();
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    let place = |x: i32, y: i32, w: i32, h: i32| {
        comp.must(&format!("place {id} {x} {y} {w} {h}"));
    };
    place(0, 0, 1920, 1080);
    // stretched to the whole screen: XWayland emulates the resolution, so what follows is tried with it
    let stretched = |c: &Compositor| c.screenshot("HEADLESS-1").count((2500, 1400, 20, 20), (255, 0, 0)) == 400;
    comp.wait(10, "the window stretched to the screen", stretched);
    // XWayland as on a loaded machine: other programs keep it busy, drawing, and it has the processor only for moments. It then
    // stops between two requests of one program (the window manager's too) and shows the windows as they are at that moment.
    let busy: Vec<_> = (0..2)
        .map(|_| {
            let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
            let screen = conn.setup().roots[screen].clone();
            let (pixmap, gc) = (conn.generate_id().unwrap(), conn.generate_id().unwrap());
            conn.create_pixmap(screen.root_depth, pixmap, screen.root, 1000, 1000).unwrap();
            conn.create_gc(gc, pixmap, &Default::default()).unwrap();
            (conn, pixmap, gc)
        })
        .collect();
    let over = AtomicBool::new(false);
    std::thread::scope(|threads| {
        // (also when the test fails: the threads end, XWayland left running)
        let _end = Over(&over);
        for (conn, pixmap, gc) in &busy {
            threads.spawn(|| {
                let all = Rectangle { x: 0, y: 0, width: 1000, height: 1000 };
                while !over.load(Ordering::Relaxed) {
                    for _ in 0..4 {
                        let _ = conn.poly_fill_rectangle(*pixmap, *gc, &[all]);
                    }
                    if conn.get_input_focus().ok().and_then(|c| c.reply().ok()).is_none() {
                        return;
                    }
                }
            });
        }
        threads.spawn(|| {
            let pid = xwayland as i32;
            // SAFETY: signals to the test's own XWayland, until it is gone
            while !over.load(Ordering::Relaxed) && unsafe { libc::kill(pid, libc::SIGSTOP) } == 0 {
                // longer than the X server lets one program go on (5 ms)
                std::thread::sleep(Duration::from_millis(6));
                unsafe { libc::kill(pid, libc::SIGCONT) };
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        // made smaller, made narrower and taller, and moved to the corner as it is made smaller
        let places =
            [(0, 0, 1880, 1040), (0, 0, 1920, 1080), (0, 0, 1880, 1200), (60, 60, 1920, 1080), (0, 0, 1880, 1040), (0, 0, 1920, 1080)];
        for round in 0..25 {
            for (x, y, w, h) in places {
                place(x, y, w, h);
                // a frame's time and more: XWayland shows its windows once the compositor has drawn the last picture
                std::thread::sleep(Duration::from_millis(20));
                assert!(
                    xwayland_of(&comp) == Some(xwayland) && conn.get_input_focus().unwrap().reply().is_ok(),
                    "XWayland was disconnected in round {round}, by the window placed at {x},{y} {w}x{h}: {}",
                    comp.log_tail(5)
                );
            }
        }
    });
    comp.wait(10, "the window stretched to the screen still", stretched);
}
