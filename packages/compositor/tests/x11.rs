//! X11 programs through XWayland on the headless backend: what a window manager must do for them. Skipped where XWayland
//! is not installed.

mod common;

use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::*;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    AtomEnum, ColormapAlloc, ConfigureWindowAux, ConnectionExt, CreateWindowAux, EventMask, ImageFormat, PropMode, Rectangle, StackMode,
    WindowClass,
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
/// it would have had when that ends; a window that asks to start minimized (WM_HINTS) is minimized from the start, never told it is
/// shown until it is brought back. And what it asks for once it is shown, as Steam does with the buttons that it draws itself.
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
    // the program ends or begins a state as programs do: a _NET_WM_STATE message to the root (0 remove, 1 add)
    let ask = |win: u32, what: u32, a: u32, b: u32| {
        let ev = ClientMessageEvent::new(32, win, net_state, [what, a, b, 1, 0]);
        conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev).unwrap();
        conn.flush().unwrap();
    };
    let end = |win: u32, a: u32, b: u32| ask(win, 0, a, b);

    let f = open(b"full\0Full\0", &[full], false);
    comp.wait(10, "the window full screen", |c| c.window("Full").is_some_and(|w| w.has("fullscreen") && w.rect() == (0, 0, 800, 600)));
    end(f, full, 0);
    comp.wait(10, "the window back at its own size", |c| c.window("Full").is_some_and(|w| !w.has("fullscreen") && w.size == (300, 200)));

    // (a little short of the screen: the session's gaps)
    let m = open(b"max\0Max\0", &[vert, horz], false);
    comp.wait(10, "the window maximized", |c| c.window("Max").is_some_and(|w| w.has("maximized") && w.size.0 > 700 && w.size.1 > 500));
    end(m, vert, horz);
    comp.wait(10, "the window back at its own size", |c| c.window("Max").is_some_and(|w| !w.has("maximized") && w.size == (300, 200)));

    let s = open(b"steam\0steam\0", &[], false);
    comp.wait(10, "the third window", |c| c.window("steam").is_some_and(|w| w.size == (300, 200)));
    // "not maximized", asked for by a window that is not (Steam at its start): it stays as it is, and may size itself after it
    end(s, vert, horz);
    conn.configure_window(s, &ConfigureWindowAux::new().width(400).height(300)).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window at the size it asked for", |c| c.window("steam").is_some_and(|w| w.size == (400, 300)));
    let states = told(s).0;
    assert!(!states.contains(&vert) && !states.contains(&horz), "told it is maximized: {states:?}");
    // its own maximize button, twice
    ask(s, 1, vert, horz);
    comp.wait(10, "the window maximized by its own button", |c| c.window("steam").is_some_and(|w| w.has("maximized") && w.size.0 > 700));
    end(s, vert, horz);
    comp.wait(10, "the window restored by it", |c| c.window("steam").is_some_and(|w| !w.has("maximized") && w.size == (400, 300)));

    // asked to start minimized: minimized at once, the keyboard left with the third window, and told Iconic, never Normal (Wine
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
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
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
    // (a window that moves within a tenth of a second after the mouse: its place is told again before the click)
    std::thread::sleep(Duration::from_millis(150));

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

    // it comes under the mouse from elsewhere: the X server takes its place soon, or takes longer than it is waited for, or a
    // click comes first (which waits as well)
    for (ms, at_once) in [(20, false), (300, false), (0, true)] {
        let from = comp.log_len();
        place(600, 380);
        comp.wait(10, "the window elsewhere", |c| c.screenshot("HEADLESS-1").count((610, 500, 100, 50), (0, 255, 0)) == 100 * 50);
        heard_of(&comp, from, (600, 380, 300, 200));
        c.until("the pointer on what is below", |s| s.pointer_on.is_some());
        while_stopped(xwayland, || {
            place(180, 120);
            std::thread::sleep(Duration::from_millis(ms));
            if at_once {
                click();
            }
            c.roundtrip();
            assert!(ms != 300 || c.state.pointer_on.is_none(), "{ms} ms: the pointer is on the window");
            assert_eq!(c.state.buttons.len(), 0, "what is below hears no click");
        });
        if at_once {
            let pressed = clicked((70, 80), &|| (), "the click that came first").1;
            assert!(pressed == [(70, 80)] || waited_out(&comp, from), "the click that came first: {pressed:?}");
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

/// An X11 window that comes under a mouse at rest gets it once the X server has its place there, and a tenth of a second later when
/// that takes long, though nothing else happens on the desktop meanwhile. So the mouse leaves what was there neither before that nor
/// much later. XWayland stands still all the time.
#[test]
fn the_mouse_goes_to_an_x11_window_that_came_under_it_after_a_tenth_of_a_second_at_the_latest() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "the mouse and an X11 window that came under it");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let mut c = comp.connect();
    c.input();
    let below = c.layer_with(0, Layer::Background, "test-below", Anchor::Top | Anchor::Left, (1000, 600), 0, KeyboardInteractivity::None);
    c.draw_layer(&below, 0xff0000ff);
    let _prog = Game::open(&comp, &display, "Prog", (300, 200));
    let id = client_of(&comp, "Prog");
    let place = |x: i32, y: i32| comp.must(&format!("place {id} {x} {y} 300 200"));
    comp.must("pointer 250 200");
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    for _ in 0..5 {
        let from = comp.log_len();
        place(600, 380);
        heard_of(&comp, from, (600, 380, 300, 200));
        c.until("the pointer on what is below", |s| s.pointer_on.is_some());
        while_stopped(xwayland, || {
            let placed = Instant::now();
            place(180, 120);
            // (no request of this program's own: that would wake the compositor)
            while c.state.pointer_on.is_some() {
                assert!(placed.elapsed() < Duration::from_secs(5), "the mouse is still on what was there");
                c.read();
                std::thread::sleep(Duration::from_millis(2));
            }
            let after = placed.elapsed();
            assert!(after >= Duration::from_millis(100), "the X server was waited for {after:?} only");
        });
    }
}

/// An X11 window shown under a mouse at rest, for the first time and again, where the window manager puts it or full screen at once (a
/// game that starts): a click lands in it where the mouse is. Also on a busy computer, where XWayland shows the window
/// before it has it at that place.
#[test]
fn a_click_at_rest_lands_where_it_is_in_an_x11_window_just_shown() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "clicks at rest in an X11 window just shown");
    let (comp, display) = with_xwayland_env(&["--size", "1280x800"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    comp.must("pointer 700 500");
    let shown = |n: usize| {
        let full = n.is_multiple_of(3);
        let mut prog = Game::new(&display, "Prog", if full { (1280, 800) } else { (1000, 600) });
        for again in [false, true] {
            if again && n.is_multiple_of(2) {
                prog.new_window((900, 640));
            }
            if full {
                prog.map_full_screen();
            } else {
                prog.map();
            }
            comp.wait(10, "the window", |c| in_front(c, "Prog", (0x80, 0x80, 0x80)));
            let what = format!("window {n}, full screen {full}, again {again}");
            let (from, at) = (comp.log_len(), comp.window("Prog").unwrap().at);
            let at = ("Prog", (700 - at.0, 500 - at.1));
            comp.must("click");
            let heard = presses(&comp, &what, &[&prog]);
            assert!(heard == at || waited_out(&comp, from), "{what}: {heard:?}, wanted {at:?}\n{}", comp.log_tail(20));
            // and soon a click waits for nothing, also in one that is where its program made it: the X server never says that it moved
            comp.wait(10, &format!("{what}: a click that does not wait"), |c| {
                let from = c.log_len();
                c.must("click");
                presses(c, &what, &[&prog]) == at && !c.logged(from, "input waited")
            });
            prog.conn.unmap_window(prog.win).unwrap();
            prog.conn.flush().unwrap();
            comp.wait(10, "the window gone", |c| c.window("Prog").is_none());
        }
    };
    (0..6).for_each(shown);
    while_xwayland_is_slow(xwayland_of(&comp).expect("an Xwayland"), &display, || (0..18).for_each(shown));
}

/// The screen's scale changes while the mouse lies still on an X11 window, or the pen rests over it. X11 programs draw at that scale,
/// so the window and the mouse in it are elsewhere on the X screen then: a click (a tap) right after the change lands where the mouse
/// (the pen) is, as does a later one.
/// A window on a workspace that is not shown goes with the scale too, and hears a click in its far corner later.
#[test]
fn a_click_at_rest_lands_where_it_is_after_the_screens_scale_changed() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "clicks at rest after the scale changed");
    let (comp, display) = with_xwayland_env(&["--size", "1280x800"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let away = Game::open(&comp, &display, "Away", (300, 200));
    comp.must(&format!("place {} 200 100 300 200", client_of(&comp, "Away")));
    comp.must(&format!("send {} 2", client_of(&comp, "Away")));
    let prog = Game::open(&comp, &display, "Prog", (300, 200));
    comp.must(&format!("place {} 20 20 300 200", client_of(&comp, "Prog")));
    // (XWayland cuts fractions off, where the pen is)
    for (rests, click, less) in [("pointer 220 170", &["click"][..], 0), ("pen-in 220 170", &["pen-down", "pen-up"], 1)] {
        comp.must(rests);
        for scale in [1.5, 1.0, 2.0, 1.25, 1.0, 1.5] {
            let from = comp.log_len();
            comp.must(&format!("scale HEADLESS-1 {scale}"));
            let on_x = |n: i32| (n as f64 * scale) as i32;
            let at = (on_x(200), on_x(150));
            for when in ["at once", "later"] {
                let what = format!("{rests}, the scale now {scale}, {when}");
                for c in click {
                    comp.must(c);
                }
                let (_, heard) = presses(&comp, &what, &[&prog]);
                let there = (at.0 - less..=at.0).contains(&heard.0) && (at.1 - less..=at.1).contains(&heard.1);
                assert!(there || when == "at once" && waited_out(&comp, from), "{what}: {heard:?}, wanted {at:?}\n{}", comp.log_tail(20));
                std::thread::sleep(Duration::from_millis(100));
            }
            let x = (on_x(200), on_x(100), on_x(300), on_x(200));
            away.settles(&comp, &format!("the scale now {scale}, not shown"), false, (200, 100, 300, 200), x);
        }
    }
    comp.must("pen-out");
    comp.must("workspace 2");
    comp.must("pointer 480 280");
    comp.must("click");
    assert_eq!(presses(&comp, "shown again", &[&prog, &away]), ("Away", (420, 270)));
}

/// A click in the part that an X11 window just became larger by is the window's, though its picture is the smaller one for a moment
/// more, and so is a turn of the wheel. They went to what is behind the window. XWayland does not get on just then.
#[test]
fn a_click_where_an_x11_window_just_grew_to_is_the_windows() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "clicks where an X11 window just grew to");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let behind = Game::open(&comp, &display, "Behind", (800, 500));
    comp.must(&format!("place {} 50 50 800 500", client_of(&comp, "Behind")));
    let prog = Game::open(&comp, &display, "Prog", (200, 150));
    let id = client_of(&comp, "Prog");
    comp.must("pointer 500 380");
    for (round, what) in ["click", "wheel 1"].into_iter().cycle().enumerate().take(8) {
        // (in the last rounds with a shadow of its own around the window, as GTK draws one: its X window begins that far out)
        let shadow = if round < 4 { 0 } else { 20 };
        if round == 4 {
            let extents = prog.atom("_GTK_FRAME_EXTENTS");
            prog.conn.change_property32(PropMode::REPLACE, prog.win, extents, AtomEnum::CARDINAL, &[20; 4]).unwrap();
        }
        let from = comp.log_len();
        comp.must(&format!("place {id} 180 120 200 150"));
        let x = (180 - shadow, 120 - shadow, 200 + 2 * shadow, 150 + 2 * shadow);
        prog.settles(&comp, "small", false, (180, 120, 200, 150), x);
        heard_of(&comp, from, x);
        while_stopped(xwayland_of(&comp).expect("an Xwayland"), || {
            comp.must(&format!("place {id} 180 120 400 300"));
            comp.must(what);
        });
        let heard = presses(&comp, "grown", &[&prog, &behind]);
        let there = heard == ("Prog", (320 + shadow, 260 + shadow)) || waited_out(&comp, from);
        assert!(there && comp.focus().contains("Prog"), "{what}, round {round}: {heard:?}, {}\n{}", comp.focus(), comp.log_tail(20));
    }
}

/// A click on an X11 menu, notification, splash screen or tooltip waits for nothing, whether it placed itself or the window manager
/// placed it, also when the scale X11 programs draw at changed while it was open.
#[test]
fn a_click_on_an_x11_menu_or_splash_screen_does_not_wait() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "clicks on X11 menus and splash screens");
    let (comp, display) = with_xwayland_env(&["--size", "1500x900"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let shown: Vec<Game> = ["Itself", "MENU", "NOTIFICATION", "SPLASH", "TOOLTIP"]
        .into_iter()
        .zip([100, 300, 500, 700, 900])
        .map(|(kind, x)| {
            let prog = Game::new(&display, kind, (140, 100));
            if kind == "Itself" {
                let own = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().override_redirect(1);
                prog.conn.change_window_attributes(prog.win, &own).unwrap();
            } else {
                let (kinds, kind) = (prog.atom("_NET_WM_WINDOW_TYPE"), prog.atom(&format!("_NET_WM_WINDOW_TYPE_{kind}")));
                prog.conn.change_property32(PropMode::REPLACE, prog.win, kinds, AtomEnum::ATOM, &[kind]).unwrap();
            }
            prog.conn.configure_window(prog.win, &ConfigureWindowAux::new().x(x).y(300)).unwrap();
            prog.map();
            let there = |c: &Compositor| c.screenshot("HEADLESS-1").at(x as usize + 70, 350) == (0x80, 0x80, 0x80);
            comp.wait(10, "the X11 window", there);
            prog
        })
        .collect();
    for scale in [1.0, 1.5, 1.0] {
        let from = comp.log_len();
        comp.must(&format!("scale HEADLESS-1 {scale}"));
        for (prog, x) in shown.iter().zip([100, 300, 500, 700, 900]) {
            // (one that placed itself stays where it is on the X screen: it is elsewhere for as long as the scale is another one)
            if scale != 1.0 && prog.class == "Itself" {
                continue;
            }
            if scale != 1.0 {
                heard_of(&comp, from, (x, 300, 140, 100));
            }
            comp.must(&format!("pointer {} 350", x + 70));
            let from = comp.log_len();
            while prog.heard().is_some() {}
            comp.must("click");
            prog.will_hear(&comp, &format!("{} at {scale}", prog.class), Heard::Pressed((70.0 * scale) as i32, (50.0 * scale) as i32));
            // (the log is read a moment after it is written)
            std::thread::sleep(Duration::from_millis(50));
            assert!(!comp.logged(from, "input waited"), "{} at {scale}: the click waited\n{}", prog.class, comp.log_tail(20));
        }
    }
}

/// A click that waits for the X server is for the window it was made on, as a finger's tap is: when that one is gone by then (minimized
/// here), or something came over it, nobody hears any of it, and what comes next is heard as always.
#[test]
fn a_click_that_waits_is_nobodys_once_its_window_is_gone_or_covered() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "clicks that wait on a window that goes");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let mut c = comp.connect();
    c.input();
    let behind = c.window("behind", "Behind");
    c.draw(&behind, (700, 450), 0xff0000ff);
    comp.wait(10, "the Wayland window", |c| c.window("behind").is_some());
    comp.must(&format!("place {} 50 50 700 450", client_of(&comp, "behind")));
    let prog = Game::open(&comp, &display, "Prog", (300, 200));
    let (id, xwayland) = (client_of(&comp, "Prog"), xwayland_of(&comp).expect("an Xwayland"));
    // (the first finger ever gives the seat its touchscreen)
    comp.must("touch-down 0 900 580");
    comp.must("touch-up 0");
    c.touch();
    for (what, finger) in ["stays", "minimized", "covered"].into_iter().flat_map(|w| [(w, false), (w, true)]) {
        let from = comp.log_len();
        comp.must(&format!("activate {id}"));
        comp.must(&format!("place {id} 150 120 300 200"));
        heard_of(&comp, from, (150, 120, 300, 200));
        comp.must("pointer 300 250");
        let [down, up] = if finger { ["touch-down 0 300 250", "touch-up 0"] } else { ["press", "release"] };
        c.roundtrip();
        while prog.heard().is_some() {}
        (c.state.buttons, c.state.released, c.state.touches) = Default::default();
        let mut cover = None;
        while_stopped(xwayland, || {
            comp.must(&format!("place {id} 180 150 300 200"));
            comp.must(down);
            comp.must(up);
            match what {
                "minimized" => _ = comp.must(&format!("minimize {id}")),
                "covered" => {
                    let l =
                        c.layer_with(0, Layer::Overlay, "cover", Anchor::Top | Anchor::Left, (500, 400), 0, KeyboardInteractivity::None);
                    c.draw_layer(&l, 0xff303030);
                    cover = Some(l);
                }
                _ => {}
            }
            // as long as it may wait, and longer
            std::thread::sleep(Duration::from_millis(150));
        });
        c.roundtrip();
        let others = (c.state.buttons.len(), c.state.released.len(), c.state.touches.len());
        assert_eq!(others, (0, 0, 0), "{what}, a finger: {finger}: heard by what is there now\n{}", comp.log_tail(20));
        if what == "stays" {
            // (it waited as long as it may: where the X server had the window before)
            assert_eq!(presses(&comp, what, &[&prog]).0, "Prog");
            continue;
        }
        // the next one is what is there now's
        comp.must(down);
        comp.must(up);
        c.until("the next one", |s| if finger { s.touches.iter().any(|t| t.0 == "up") } else { s.released.len() == 1 });
        let downs = if finger { c.state.touches.iter().filter(|t| t.0 == "down").count() } else { c.state.buttons.len() };
        assert_eq!(downs, 1, "{what}, a finger: {finger}: the next one\n{}", comp.log_tail(20));
        if let Some(l) = cover {
            l.layer.destroy();
            l.surface.destroy();
            c.roundtrip();
        }
    }
}

/// A program that leaves full screen and closes its window while a button is held on it (it quits as it is clicked): the desktop
/// answers right after the button is let go. It stood still for the tenth of a second the X server may take.
#[test]
fn a_button_let_go_over_a_window_that_went_does_not_hold_up_the_desktop() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a button let go over a window that went");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let _other = Game::open(&comp, &display, "Other", (300, 200));
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    let mut answers: Vec<Duration> = (0..5)
        .map(|_| {
            let game = Game::open(&comp, &display, "Game", (640, 400));
            game.full_screen(true);
            game.settles(&comp, "full screen", true, (0, 0, 1000, 600), (0, 0, 1000, 600));
            comp.must("pointer 700 500");
            while game.heard().is_some() {}
            comp.must("press");
            game.will_hear(&comp, "the press", Heard::Pressed(700, 500));
            // (the X server reads both in one go: it never has the window where the end of full screen puts it)
            let leaves = game.wants_full_screen(false);
            while_stopped(xwayland, || {
                game.ask(leaves);
                game.conn.destroy_window(game.win).unwrap();
                game.conn.flush().unwrap();
            });
            comp.wait(10, "the game gone", |c| c.window("Game").is_none());
            comp.must("release");
            // (the first answer may still come in the turn of its loop in which the button was let go)
            let asked = Instant::now();
            (0..3).for_each(|_| _ = comp.must("clock"));
            asked.elapsed()
        })
        .collect();
    // (a computer that is busy is late for its own reasons now and then)
    answers.sort();
    assert!(answers[2] < Duration::from_millis(50), "the desktop's next answers took {answers:?}");
}

/// A click waits until the X server has its window where it is seen, but not longer than a tenth of a second, as the X server may be
/// held up for long; and one on a window that did not change does not wait at all.
#[test]
fn a_click_waits_for_the_x_server_a_tenth_of_a_second_at_most() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "how long a click waits for the X server");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let _prog = Game::open(&comp, &display, "Prog", (300, 200));
    let mut c = comp.connect();
    let other = c.window("other", "Other");
    c.draw(&other, (300, 200), 0xff0000ff);
    comp.wait(10, "the other window", |c| c.window("other").is_some());
    let (id, id_other) = (client_of(&comp, "Prog"), client_of(&comp, "other"));
    let place = |id: &str, x: i32, y: i32| comp.must(&format!("place {id} {x} {y} 300 200"));
    place(&id_other, 600, 350);
    let from = comp.log_len();
    place(&id, 180, 120);
    heard_of(&comp, from, (180, 120, 300, 200));
    comp.must("pointer 250 200");
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    // (the click gives the window the keyboard as it goes out)
    let clicked = || comp.focus().contains("Prog");
    for moved in [false, true, false] {
        comp.must(&format!("activate {id_other}"));
        comp.wait(10, "the keyboard elsewhere", |_| !clicked());
        let from = comp.log_len();
        while_stopped(xwayland, || {
            if moved {
                place(&id, 200, 150);
            }
            let sent = Instant::now();
            comp.must("click");
            if !moved {
                return assert!(clicked(), "a click on a window that did not change waits");
            }
            std::thread::sleep(Duration::from_millis(80));
            let already = clicked();
            assert!(!already || sent.elapsed() >= Duration::from_millis(100), "not waited for the X server");
            // (nothing else happens on the desktop, and to be asked would wake it: the first answer after that says it)
            std::thread::sleep(Duration::from_millis(300));
            assert!(clicked(), "the click is still waiting");
        });
        if moved {
            heard_of(&comp, from, (200, 150, 300, 200));
        }
    }
}

wayland_client::delegate_noop!(State: ignore ZwpVirtualKeyboardManagerV1);
wayland_client::delegate_noop!(State: ignore ZwpVirtualKeyboardV1);

/// An on-screen keyboard (tests/vkbd.rs) with the session's keymap.
fn on_screen_keyboard(c: &mut Client) -> ZwpVirtualKeyboardV1 {
    c.input();
    c.until("the keymap", |s| !s.keymap_text.is_empty());
    let mgr: ZwpVirtualKeyboardManagerV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("zwp_virtual_keyboard_manager_v1");
    let keyboard = mgr.create_virtual_keyboard(&c.seat, &c.qh, ());
    let (file, text) = (c.dir.join("osk-keymap"), format!("{}\0", c.state.keymap_text));
    std::fs::write(&file, &text).unwrap();
    // (1: XKB_KEYMAP_FORMAT_TEXT_V1)
    keyboard.keymap(1, std::fs::File::open(&file).unwrap().as_fd(), text.len() as u32);
    c.roundtrip();
    keyboard
}

/// What the hands do after a press that waits for the X server comes after it, each once and in its order: the mouse moved with the
/// button held, the button let go, the wheel, also over another window, a key; a finger moved and lifted, one that the touchscreen
/// cancels, a key of the on-screen keyboard, a finger on a Wayland panel. All of it is where the windows are seen, on the X screen
/// too; in the same order when the X server is held up for longer than it is waited for.
#[test]
fn what_follows_a_press_that_waits_comes_after_it() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::Event::{ButtonPress, ButtonRelease, KeyPress, MotionNotify};
    let _l = limit(90, "what follows a press that waits");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let open = |name: &str| {
        let prog = Game::open(&comp, &display, name, (300, 200));
        let events = EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::KEY_PRESS;
        let events = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(events);
        prog.conn.change_window_attributes(prog.win, &events).unwrap().check().unwrap();
        prog
    };
    // (the second one has the keyboard)
    let (other, prog) = (open("Other"), open("Prog"));
    let place = |g: &Game, x: i32, y: i32| comp.must(&format!("place {} {x} {y} 300 200", client_of(&comp, &g.class)));
    // what one heard, `wanted` or more, from the first that is no movement on: which button or key, where in it and on the X screen
    type Heard = (&'static str, u8, (i16, i16), (i16, i16));
    let heard = |g: &Game, wanted: usize| {
        let (mut last, mut heard) = (Instant::now(), Vec::<Heard>::new());
        while heard.len() < wanted || last.elapsed() < Duration::from_millis(50) {
            let what = match g.conn.poll_for_event().unwrap() {
                Some(MotionNotify(e)) => ("moved", 0, (e.event_x, e.event_y), (e.root_x, e.root_y)),
                Some(ButtonPress(e)) => ("press", e.detail, (e.event_x, e.event_y), (e.root_x, e.root_y)),
                Some(ButtonRelease(e)) => ("release", e.detail, (e.event_x, e.event_y), (e.root_x, e.root_y)),
                Some(KeyPress(e)) => ("key", e.detail, (e.event_x, e.event_y), (e.root_x, e.root_y)),
                Some(_) => continue,
                None if last.elapsed() > Duration::from_secs(5) => break,
                None => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
            };
            last = Instant::now();
            // (a movement to where it is already is none)
            if what.0 != "moved" || heard.last().is_some_and(|l| l.2 != what.2) {
                heard.push(what);
            }
        }
        heard
    };
    let mut osk = comp.connect();
    let keyboard = on_screen_keyboard(&mut osk);
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    // (XWayland drops the very first tap when it is over at once)
    comp.must("touch-down 0 900 100");
    std::thread::sleep(Duration::from_millis(20));
    comp.must("touch-up 0");
    let corner = (Anchor::Bottom | Anchor::Right, (50, 50));
    let panel = osk.layer_with(0, Layer::Top, "test-panel", corner.0, corner.1, 0, KeyboardInteractivity::None);
    osk.draw_layer(&panel, 0xff0000ff);
    osk.touch();
    // the place of the mouse or the finger in each window, and on the screen
    let at = |x: i16, y: i16| ((x - 180, y - 120), (x, y));
    let at_other = |x: i16, y: i16| ((x - 180, y - 350), (x, y));
    for (finger, held) in [(false, 3), (true, 3), (false, 300), (true, 300)] {
        let from = comp.log_len();
        for (g, y) in [(&prog, 20), (&other, 380)] {
            place(g, 600, y);
            g.settles(&comp, "elsewhere", false, (600, y, 300, 200), (600, y, 300, 200));
            heard_of(&comp, from, (600, y, 300, 200));
        }
        // (the mouse is not where the finger comes down: X has one pointer for both)
        comp.must(if finger { "pointer 540 300" } else { "pointer 250 200" });
        while prog.heard().or(other.heard()).is_some() {}
        while_stopped(xwayland, || {
            place(&prog, 180, 120);
            place(&other, 180, 350);
            let mouse = ["press", "pointer 260 210", "pointer-move 10 10", "release", "wheel 1"];
            let further = ["pointer 250 400", "wheel 1", "pointer 260 410", "wheel 1", "key a"];
            let touch = ["touch-down 0 250 200", "touch-move 0 260 210", "touch-up 0", "touch-down 0 260 210", "touch-cancel"];
            for what in if finger { touch.to_vec() } else { [mouse, further].concat() } {
                comp.must(what);
                std::thread::sleep(Duration::from_millis(1));
            }
            if finger {
                // (A, as the kernel counts the keys; X adds 8)
                keyboard.key(1, 30, 1);
                keyboard.key(2, 30, 0);
                osk.roundtrip();
                comp.must("touch-down 1 975 575");
                comp.must("touch-up 1");
            }
            std::thread::sleep(Duration::from_millis(held));
        });
        let wheel = |at| [("press", 5, at), ("release", 5, at)];
        let wanted = if finger {
            let touch = [("press", 1, at(250, 200)), ("moved", 0, at(260, 210)), ("release", 1, at(260, 210))];
            let cancelled = [("press", 1, at(260, 210)), ("release", 1, at(260, 210)), ("key", 38, at(260, 210))];
            vec![(&prog, [touch, cancelled].concat())]
        } else {
            let mouse = [("press", 1, at(250, 200)), ("moved", 0, at(260, 210)), ("moved", 0, at(270, 220)), ("release", 1, at(270, 220))];
            let further = [&wheel(at_other(250, 400))[..], &[("moved", 0, at_other(260, 410))], &wheel(at_other(260, 410))];
            vec![(&prog, [&mouse[..], &wheel(at(270, 220)), &[("key", 38, at(260, 410))]].concat()), (&other, further.concat())]
        };
        for (g, wanted) in wanted {
            let heard = heard(g, wanted.len());
            let same = heard.iter().map(|h| (h.0, h.1)).eq(wanted.iter().map(|w| (w.0, w.1)));
            // (XWayland cuts fractions off, a finger's twice)
            let near = |a: (i16, i16), b: (i16, i16)| (b.0 - 2..=b.0).contains(&a.0) && (b.1 - 2..=b.1).contains(&a.1);
            // (a key goes to its window wherever the pointer is)
            let in_it = heard.iter().zip(&wanted).all(|(h, w)| h.0 == "key" || near(h.2, w.2 .0));
            let on_screen = heard.iter().zip(&wanted).all(|(h, w)| near(h.3, w.2 .1)) || waited_out(&comp, from);
            let what = format!("a finger {finger}, held up {held} ms, {}", g.class);
            assert!(same && in_it && on_screen, "{what}: {heard:?}, wanted {wanted:?}\n{}", comp.log_tail(40));
        }
        if finger {
            osk.until("the finger on the panel", |s| s.touches.len() >= 4);
            let heard: Vec<&str> = osk.state.touches.drain(..).map(|t| t.0).collect();
            assert_eq!(heard, ["down", "frame", "up", "frame"], "the panel");
        }
    }
}

/// A click that waits for the X server as the screen is locked goes to its window (to XWayland, as its Wayland messages say) before
/// that: it was made on the desktop, and the lock screen hears nothing of it.
#[test]
fn a_click_that_waits_as_the_screen_is_locked_is_the_windows() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a click that waits as the screen is locked");
    let (comp, display) =
        with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1"), ("WAYLAND_DEBUG", "client")], |_| {});
    let prog = Game::open(&comp, &display, "Prog", (300, 200));
    let id = client_of(&comp, "Prog");
    comp.must(&format!("place {id} 600 380 300 200"));
    prog.settles(&comp, "elsewhere", false, (600, 380, 300, 200), (600, 380, 300, 200));
    comp.must("pointer 250 200");
    // (its left button)
    let pressed = |c: &Compositor| c.logged(0, ", 272, 1)");
    let mut lock = None;
    while_stopped(xwayland_of(&comp).expect("an Xwayland"), || {
        comp.must(&format!("place {id} 180 120 300 200"));
        comp.must("click");
        lock = Some(Locker::ask(&comp));
    });
    let mut lock = lock.unwrap();
    lock.c.input();
    lock.draw(0, 0xffff0000);
    lock.until_told();
    comp.wait(5, "the window's press", pressed);
    comp.must("click right");
    lock.c.until("a click on the lock screen", |s| !s.released.is_empty());
    assert_eq!(lock.c.state.buttons, [0x111], "what the lock screen hears");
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
        // (its right half: the menu at 450 lies under the left one of that at 550, in the same red)
        comp.wait(10, "the menu drawn", |c| c.screenshot("HEADLESS-1").count((x + 110, 150, 80, 80), (255, 0, 0)) == 80 * 80);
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

    // maximized, the window fills the free room, its shadow around it until the program drops it (as GTK does);
    // restored, it is back where it was and as big, and so is its X window once the shadow is back
    let id = client_of(&comp, "X11shadow");
    comp.must(&format!("maximize {id} on"));
    comp.wait(10, "the window maximized", |c| c.window("X11shadow").is_some_and(|w| w.has("maximized")));
    let room = (0, 0, 800, 600);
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
    let room = (0, 0, 800, 600);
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
        let p = c.screenshot("HEADLESS-1").at((x + 4 + 14) as usize, (y + 15) as usize);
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
    // waits until _NET_ACTIVE_WINDOW names `want` (0: none), and that it still does a moment later
    let property = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW").unwrap().reply().unwrap().atom;
    let active = |want: u32| {
        let named = || {
            let said = conn.get_property(false, root, property, AtomEnum::WINDOW, 0, 1).unwrap().reply().unwrap();
            said.value32().and_then(|mut v| v.next()).unwrap_or(0)
        };
        let start = Instant::now();
        while named() != want {
            assert!(start.elapsed() < Duration::from_secs(10), "_NET_ACTIVE_WINDOW is {:#x}, not {want:#x}", named());
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(named(), want, "and it stays so");
    };
    active(two);

    // Alt+Tab: the window in front loses the X input focus while the switcher is open, and none is the active one (YGG-259)
    comp.must("key-down alt");
    comp.must("key Tab");
    let (_, outs) = focus_on(0);
    assert!(outs.contains(&two), "FocusOut on the window left: {outs:?}");
    active(0);
    // Escape: it has it again
    comp.must("key Escape");
    let (ins, _) = focus_on(two);
    assert!(ins.contains(&two), "FocusIn on it again: {ins:?}");
    active(two);
    comp.must("key-up alt");

    // Alt+Tab and Alt let go: the other window has it
    comp.must("key-down alt");
    comp.must("key Tab");
    focus_on(0);
    comp.must("key-up alt");
    let (ins, _) = focus_on(one);
    assert!(ins.contains(&one), "FocusIn on the chosen window: {ins:?}");
    active(one);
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

/// What a window may have done to it (_MOTIF_WM_HINTS), as Wine writes it: closed too while it is enabled, only moved while the
/// program has disabled it (a message box of its is up).
fn enabled(o: &Opened, yes: bool) {
    const FUNCTIONS: u32 = 1;
    const MOVE: u32 = 1 << 2;
    const CLOSE: u32 = 1 << 5;
    let hints = o.conn.intern_atom(false, b"_MOTIF_WM_HINTS").unwrap().reply().unwrap().atom;
    let value = [FUNCTIONS, if yes { MOVE | CLOSE } else { MOVE }, 0, 0, 0];
    o.conn.change_property32(PropMode::REPLACE, o.win, hints, hints, &value).unwrap();
    o.conn.flush().unwrap();
}

/// A message box of a Windows program that is not full screen (YGG-398). Wine never says that a dialog is modal; it disables the
/// window the dialog belongs to. A click on that window leaves the keyboard with the box, and a small tool window that must be answered
/// takes it as it opens. Enabled again, the window has the keyboard as ever; a program that is not Wine's and cannot be closed is
/// not disabled.
#[test]
fn a_window_that_wine_disabled_leaves_the_keyboard_to_its_dialog() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "a disabled window's dialog");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let open = |class: &[u8], size: (u16, u16), states: &[&[u8]], parent: Option<u32>| {
        let kind = parent.map(|_| &b"_NET_WM_WINDOW_TYPE_DIALOG"[..]);
        open_x11(&display, Ask { class, rgb: 0xff0000, size, states, kind, parent, pid: None })
    };
    // a click on the window, where none of its dialogs covers it
    let click = |app_id: &str| {
        let (x, y, w, h) = comp.window(app_id).unwrap().rect();
        let others: Vec<_> = comp.windows().iter().filter(|o| o.app_id != app_id).map(|o| o.rect()).collect();
        let free =
            |&(px, py): &(i32, i32)| !others.iter().any(|&(x, y, w, h)| px >= x - 8 && px < x + w + 8 && py >= y - 40 && py < y + h + 8);
        let spots = [(x + 5, y + 5), (x + w - 5, y + h - 5), (x + 5, y + h - 5), (x + w - 5, y + 5)];
        let (px, py) = spots.into_iter().find(free).expect("a spot of the window that is free");
        comp.must(&format!("pointer {px} {py}"));
        comp.must("click left");
        std::thread::sleep(Duration::from_millis(300));
    };

    // (Valve's Wine gives a program that is no Steam game this class)
    let other = open(b"steam_proton\0steam_proton\0", (500, 400), &[], None);
    enabled(&other, false);
    let asks = open(b"box\0Box\0", (150, 100), &[b"_NET_WM_STATE_SKIP_TASKBAR"], Some(other.win));
    comp.wait(10, "its message box has the keyboard", |c| c.focus().contains("Box"));
    click("steam_proton");
    assert!(comp.focus().contains("Box"), "and keeps it: {}", comp.focus());
    drop((asks, other));
    comp.wait(10, "both gone", |c| c.windows().is_empty());

    let main = open(b"tool.exe\0tool.exe\0", (500, 400), &[], None);
    enabled(&main, true);
    comp.wait(10, "the program has the keyboard", |c| c.focus().contains("tool.exe"));
    enabled(&main, false);
    let ask = open(b"ask\0Ask\0", (150, 100), &[b"_NET_WM_STATE_SKIP_TASKBAR"], Some(main.win));
    comp.wait(10, "the message box has the keyboard", |c| c.focus().contains("Ask"));
    click("tool.exe");
    assert!(comp.focus().contains("Ask"), "the box keeps the keyboard: {}", comp.focus());
    comp.must(&format!("activate {}", client_of(&comp, "tool.exe")));
    std::thread::sleep(Duration::from_millis(300));
    assert!(comp.focus().contains("Ask"), "nor does the dock take it from it: {}", comp.focus());

    // the box asks in turn (it is disabled too), in a small tool window: Wine marks that as it marks its helpers
    enabled(&ask, false);
    let sure = open(b"sure\0sure.exe\0", (120, 80), &[b"_NET_WM_STATE_SKIP_TASKBAR", b"_NET_WM_STATE_SKIP_PAGER"], Some(ask.win));
    comp.wait(10, "the tool window shown", |c| c.window("sure.exe").is_some());
    std::thread::sleep(Duration::from_millis(300));
    assert!(comp.focus().contains("Ask"), "of a window that is not Wine's: a helper as ever: {}", comp.focus());
    drop(sure);
    enabled(&ask, true);
    enabled(&main, true);
    drop(ask);
    comp.wait(10, "answered: the program has the keyboard", |c| c.focus().contains("tool.exe"));
    enabled(&main, false);
    let pick = open(b"tool.exe\0pick.exe\0", (150, 100), &[b"_NET_WM_STATE_SKIP_TASKBAR", b"_NET_WM_STATE_SKIP_PAGER"], Some(main.win));
    comp.wait(10, "the tool window that must be answered has the keyboard", |c| c.focus().contains("pick.exe"));
    click("tool.exe");
    assert!(comp.focus().contains("pick.exe"), "and keeps it: {}", comp.focus());

    // a palette that opens meanwhile is a helper: the one to be answered is there already
    let helper = [&b"_NET_WM_STATE_SKIP_TASKBAR"[..], b"_NET_WM_STATE_SKIP_PAGER"];
    let palette = open(b"tool.exe\0palette.exe\0", (100, 80), &helper, Some(main.win));
    comp.wait(10, "the palette shown", |c| c.window("palette.exe").is_some());
    std::thread::sleep(Duration::from_millis(300));
    assert!(comp.focus().contains("pick.exe"), "the palette takes nothing: {}", comp.focus());
    click("tool.exe");
    assert!(comp.focus().contains("pick.exe"), "nor by a click on their window: {}", comp.focus());
    drop(palette);

    // enabled again with its dialog still open: a click on it is for it
    enabled(&main, true);
    std::thread::sleep(Duration::from_millis(200));
    click("tool.exe");
    assert!(comp.focus().contains("tool.exe"), "the enabled window has the keyboard: {}", comp.focus());
    drop((pick, main));
    comp.wait(10, "both gone", |c| c.windows().is_empty());

    // a program that is not Wine's, whose window cannot be closed: its dialog that is not modal leaves it the keyboard
    let main = open(b"main\0Main\0", (500, 400), &[], None);
    enabled(&main, false);
    comp.wait(10, "the other program", |c| c.focus().contains("Main"));
    let find = open(b"find\0Find\0", (150, 100), &[], Some(main.win));
    comp.wait(10, "its dialog", |c| c.focus().contains("Find"));
    click("Main");
    assert!(comp.focus().contains("Main"), "the window clicked has the keyboard: {}", comp.focus());
    drop((find, main));
}

/// An X11 window that has the keyboard has the X input focus too, also after a program has taken it away without a word to the window
/// manager (YGG-398). A menu that takes the focus itself (dmenu, Wine's own) and closes leaves it with the root window, and a program can set
/// it to nobody: the window had no keys then until another one was used. One that insists is left alone.
#[test]
fn the_x_focus_comes_back_to_the_window_with_the_keyboard() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::xproto::InputFocus;
    use x11rb::protocol::Event;
    let _l = limit(60, "the X focus lost and given back");
    let (comp, display) = with_xwayland();
    let main = open_x11(
        &display,
        Ask { class: b"main\0Main\0", rgb: 0xff0000, size: (300, 200), states: &[], kind: None, parent: None, pid: None },
    );
    let watch = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::KEY_PRESS | EventMask::FOCUS_CHANGE);
    main.conn.change_window_attributes(main.win, &watch).unwrap();
    main.conn.flush().unwrap();
    let on = || main.conn.get_input_focus().unwrap().reply().unwrap().focus;
    let wait_for = |want: u32, what: &str| {
        let start = Instant::now();
        while on() != want {
            assert!(start.elapsed() < Duration::from_secs(5), "{what}: the X focus is on {:#x}, not {want:#x}", on());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let key_comes = |what: &str| {
        while main.conn.poll_for_event().unwrap().is_some() {}
        comp.must("key a");
        let start = Instant::now();
        loop {
            if let Some(Event::KeyPress(_)) = main.conn.poll_for_event().unwrap() {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{what}: no key comes");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    comp.wait(10, "the window has the keyboard", |c| c.focus().contains("Main"));
    wait_for(main.win, "at first");
    key_comes("at first");

    // a menu that takes the focus itself: it keeps it while it is open
    let (menu, screen) = x11rb::connect(Some(&display)).unwrap();
    let root = menu.setup().roots[screen].root;
    let popup = menu.generate_id().unwrap();
    let aux = CreateWindowAux::new().background_pixel(0xff00).override_redirect(1);
    menu.create_window(0, popup, root, 20, 20, 100, 100, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    menu.map_window(popup).unwrap();
    menu.set_input_focus(InputFocus::PARENT, popup, x11rb::CURRENT_TIME).unwrap();
    menu.flush().unwrap();
    wait_for(popup, "the menu open");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(on(), popup, "the menu keeps it while it is open");
    menu.unmap_window(popup).unwrap();
    menu.flush().unwrap();
    wait_for(main.win, "the menu closed");
    key_comes("the menu closed");

    // one menu closes and the next opens, which asks for the focus with the time of the key that did it, as ICCCM wants: it has it
    let next = menu.generate_id().unwrap();
    menu.create_window(0, next, root, 20, 20, 100, 100, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
    let stamp = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    menu.change_window_attributes(popup, &stamp).unwrap();
    let mut in_time = false;
    for _ in 0..8 {
        menu.map_window(popup).unwrap();
        menu.set_input_focus(InputFocus::PARENT, popup, x11rb::CURRENT_TIME).unwrap();
        menu.flush().unwrap();
        wait_for(popup, "the menu open again");
        menu.change_property8(PropMode::REPLACE, popup, AtomEnum::WM_NAME, AtomEnum::STRING, b"now").unwrap();
        menu.flush().unwrap();
        let key = loop {
            if let Event::PropertyNotify(n) = menu.wait_for_event().unwrap() {
                break n.time;
            }
        };
        // (the server counts in milliseconds: the menu closes a few after the key)
        std::thread::sleep(Duration::from_millis(5));
        let closed = Instant::now();
        menu.unmap_window(popup).unwrap();
        menu.flush().unwrap();
        std::thread::sleep(Duration::from_millis(15));
        menu.map_window(next).unwrap();
        menu.set_input_focus(InputFocus::PARENT, next, key).unwrap();
        // answered: the server has done it all. A busy computer may need longer than the compositor waits (50 ms), and then the
        // focus has rightly been given back: once more
        menu.get_input_focus().unwrap().reply().unwrap();
        in_time = closed.elapsed() < Duration::from_millis(40);
        if in_time {
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(on(), next, "the next menu has the focus it asked for");
        }
        menu.unmap_window(next).unwrap();
        menu.flush().unwrap();
        wait_for(main.win, "the next menu closed");
        // (it is given back three times in a second at most)
        std::thread::sleep(Duration::from_millis(1100));
        if in_time {
            break;
        }
    }
    if !in_time {
        eprintln!("this computer is too busy: that the next menu keeps the focus is not looked at");
    }

    // set to nobody, and to whatever is under the pointer
    for nobody in [x11rb::NONE, u32::from(InputFocus::POINTER_ROOT)] {
        menu.set_input_focus(InputFocus::NONE, nobody, x11rb::CURRENT_TIME).unwrap();
        menu.flush().unwrap();
        menu.get_input_focus().unwrap().reply().unwrap();
        wait_for(main.win, "set to nobody");
        key_comes("set to nobody");
    }

    // a program that takes it away each time it is given back is left alone
    std::thread::sleep(Duration::from_millis(1200));
    while main.conn.poll_for_event().unwrap().is_some() {}
    let mut given = 0;
    menu.set_input_focus(InputFocus::NONE, x11rb::NONE, x11rb::CURRENT_TIME).unwrap();
    menu.flush().unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(900) {
        if let Some(Event::FocusIn(_)) = main.conn.poll_for_event().unwrap() {
            given += 1;
            menu.set_input_focus(InputFocus::NONE, x11rb::NONE, x11rb::CURRENT_TIME).unwrap();
            menu.flush().unwrap();
        }
    }
    assert!((1..=3).contains(&given), "given back {given} times");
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

/// A window that opens without taking the keyboard, minimized or as a helper of Wine's, is never told that it has it
/// (`_NET_WM_STATE_FOCUSED`), and the program in use hears nothing: not that it lost the keyboard, not even for a moment (YGG-184).
/// The keyboard stays with an open menu of the desktop's too.
#[test]
fn a_window_that_opens_out_of_the_way_leaves_the_one_in_use_active() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::{xproto::ChangeWindowAttributesAux, Event};
    let _l = limit(60, "windows that open out of the way");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let game = Game::open(&comp, &display, "Game", (400, 300));
    comp.wait(10, "the game has the keyboard", |c| c.focus().contains("Game"));
    let (state, focused) = (game.atom("_NET_WM_STATE"), game.atom("_NET_WM_STATE_FOCUSED"));
    let is_focused = |g: &Game| {
        let s = g.conn.get_property(false, g.win, state, AtomEnum::ATOM, 0, 32).unwrap().reply().unwrap();
        let focus = s.value32().is_some_and(|mut v| v.any(|a| a == focused));
        focus
    };
    comp.wait(10, "the game told so", |_| is_focused(&game));
    let listen = |g: &Game| {
        let aux = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        g.conn.change_window_attributes(g.win, &aux).unwrap().check().unwrap();
    };
    // how often a window's states changed since the last look
    let changes = |g: &Game| {
        g.conn.sync().unwrap();
        let events = std::iter::from_fn(|| g.conn.poll_for_event().unwrap());
        events.filter(|e| matches!(e, Event::PropertyNotify(p) if p.window == g.win && p.atom == state)).count()
    };
    listen(&game);

    let mut c = comp.connect();
    let mut menu = None;
    for with_menu in [false, true] {
        if with_menu {
            let on = KeyboardInteractivity::Exclusive;
            let l = c.layer_with(0, Layer::Overlay, "test-menu", Anchor::Bottom | Anchor::Left, (200, 100), 0, on);
            c.draw_layer(&l, 0xff303030);
            comp.wait(10, "the menu has the keyboard", |c| c.focus().contains("test-menu"));
            menu = Some(l);
            changes(&game);
        }
        let before = comp.focus();
        for (what, class) in [("minimized", "Iconic"), ("a helper", "Helper")] {
            let class = format!("{class}{with_menu}");
            let g = Game::new(&display, &class, (120, 80));
            if what == "minimized" {
                g.starts_minimized();
            } else {
                let quiet = [g.atom("_NET_WM_STATE_SKIP_TASKBAR"), g.atom("_NET_WM_STATE_SKIP_PAGER")];
                g.conn.change_property32(PropMode::REPLACE, g.win, state, AtomEnum::ATOM, &quiet).unwrap();
            }
            g.map();
            comp.wait(10, "its window", |c| c.window(&class).is_some_and(|w| w.has("minimized") == (what == "minimized")));
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(comp.focus(), before, "{what}: the keyboard stays where it is");
            assert_eq!(changes(&game), 0, "{what}: the game heard something of it");
            assert!(!is_focused(&g), "{what}: told that it has the keyboard");
        }
        assert!(is_focused(&game));
    }
    drop(menu);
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

/// A window's process is the one that the X server knows, not the number that the window gives itself: in a sandbox that is another
/// one (YGG-787). Shown again after it was hidden, it is asked for again.
#[test]
fn a_windows_process_is_the_x_servers_word() {
    let (comp, display) = with_xwayland();
    let mine = std::process::id();
    let lies = Ask { class: b"lies\0Lies\0", rgb: 0xc02020, size: (300, 200), states: &[], kind: None, parent: None, pid: Some(1) };
    let w = open_x11(&display, lies);
    let says = |c: &Compositor| -> Option<u32> {
        let lines = c.must("clients");
        let line = lines.iter().map(|l| l.split('\t').collect::<Vec<_>>()).find(|l| l[1] == "Lies")?;
        line.last()?.parse().ok()
    };
    comp.wait(10, "its process as the X server knows it", |c| says(c) == Some(mine));
    w.conn.unmap_window(w.win).unwrap();
    w.conn.flush().unwrap();
    comp.wait(10, "the window hidden", |c| says(c).is_none());
    w.conn.map_window(w.win).unwrap();
    w.conn.flush().unwrap();
    comp.wait(10, "its process once shown again", |c| says(c) == Some(mine));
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
    comp.wait(10, "the game's window", |c| in_front(c, "Game", (255, 0, 0)));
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
    while_xwayland_is_slow(xwayland, &display, || {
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

/// `then` with XWayland as on a loaded machine: other programs keep it busy, drawing, and it has the processor only for moments. It
/// then stops between two requests of one program (the window manager's too), shows the windows as they are at that moment and
/// hears of the pointer in the middle of a change.
fn while_xwayland_is_slow(xwayland: u32, display: &str, then: impl FnOnce()) {
    let busy: Vec<_> = (0..2)
        .map(|_| {
            let (conn, screen) = x11rb::connect(Some(display)).expect("connect to XWayland");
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
        then();
    });
}

/// Soon one of these programs hears a press: which, and where in its window.
fn presses<'a>(comp: &Compositor, what: &str, programs: &[&'a Game]) -> (&'a str, (i32, i32)) {
    let start = Instant::now();
    loop {
        for p in programs {
            while let Some(h) = p.heard() {
                if let Heard::Pressed(x, y) = h {
                    return (&p.class, (x, y));
                }
            }
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{what}: no press\n{}", comp.log_tail(20));
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Whether a program that heard a press there heard a finger at `want`: XWayland cuts its fractions off, twice.
fn by_a_finger(heard: (i32, i32), want: (i32, i32)) -> bool {
    let near = |is: i32, want: i32| (want - 2..=want).contains(&is);
    near(heard.0, want.0) && near(heard.1, want.1)
}

/// The compositor has heard from the X server that a window is here, since its log had `from` lines (`YGGDRASIL_COMPOSITOR_DEBUG` set): no
/// older word of it is on its way any more, that could pass for the answer to what is asked next.
fn heard_of(comp: &Compositor, from: usize, (x, y, w, h): Rect) {
    comp.wait(10, "the X server's word", |c| c.logged(from, &format!(" is at {x},{y} {w}x{h}")));
}

/// A game as SDL, GLFW and SFML make one: on a connection of its own, a window without decorations (Motif) that picks a
/// screen's resolution with RandR (XWayland leaves the screen as it is and emulates the resolution for this program alone) and
/// asks for full screen with _NET_WM_STATE. Its picture is as big as the resolution it draws at: grey, and in each corner a
/// quarter of its width and height red, green, blue and yellow.
struct Game {
    conn: x11rb::rust_connection::RustConnection,
    root: u32,
    win: u32,
    gc: u32,
    class: String,
}

type Rect = (i32, i32, i32, i32);

/// What a program hears of the pointer: where it is in its window, and the mouse's own movements (`reads_the_mouse`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Heard {
    Moved(i32, i32),
    Pressed(i32, i32),
    Mouse(i32, i32),
}

const CORNERS: [u32; 4] = [0xff0000, 0x00ff00, 0x0000ff, 0xffff00];
const GREY: u32 = 0x808080;

impl Game {
    /// Its window, not shown yet.
    fn new(display: &str, class: &str, size: (u16, u16)) -> Game {
        let (conn, screen) = x11rb::connect(Some(display)).expect("connect to XWayland");
        let (root, gc) = (conn.setup().roots[screen].root, conn.generate_id().unwrap());
        conn.create_gc(gc, root, &Default::default()).unwrap();
        let mut game = Game { conn, root, win: 0, gc, class: class.into() };
        game.new_window(size);
        game
    }

    /// Another window in the place of the one it had, not shown yet.
    fn new_window(&mut self, size: (u16, u16)) {
        let conn = &self.conn;
        if self.win != 0 {
            conn.destroy_window(self.win).unwrap();
        }
        let win = conn.generate_id().unwrap();
        let aux = CreateWindowAux::new()
            .background_pixel(GREY)
            .event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::ENTER_WINDOW | EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS);
        conn.create_window(0, win, self.root, 0, 0, size.0, size.1, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        let named = format!("{0}\0{0}\0", self.class);
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, named.as_bytes()).unwrap();
        let motif = self.atom("_MOTIF_WM_HINTS");
        conn.change_property32(PropMode::REPLACE, win, motif, motif, &[2, 0, 0, 0, 0]).unwrap();
        self.win = win;
    }

    /// The same, on the screen.
    fn open(comp: &Compositor, display: &str, class: &str, size: (u16, u16)) -> Game {
        let game = Game::new(display, class, size);
        game.map();
        comp.wait(10, "the game's window", |c| in_front(c, class, (0x80, 0x80, 0x80)));
        game
    }

    fn map(&self) {
        self.conn.map_window(self.win).unwrap();
        self.conn.flush().unwrap();
    }

    /// Its window asks to start minimized (WM_HINTS: flags StateHint, initial_state IconicState).
    fn starts_minimized(&self) {
        let hints = [2, 0, 3, 0, 0, 0, 0, 0, 0];
        self.conn.change_property32(PropMode::REPLACE, self.win, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, &hints).unwrap();
    }

    /// Its window is one that the program places itself, as a menu is (override-redirect), or no longer.
    fn places_itself(&self, itself: bool) {
        let aux = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().override_redirect(itself as u32);
        self.conn.change_window_attributes(self.win, &aux).unwrap();
        self.conn.flush().unwrap();
    }

    fn atom(&self, name: &str) -> u32 {
        self.conn.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom
    }

    /// Picks a resolution for a screen, as the toolkits do: everything else about it stays.
    fn pick(&self, output: &str, size: (u16, u16)) {
        let res = self.conn.randr_get_screen_resources_current(self.root).unwrap().reply().unwrap();
        let named = |o: &u32| {
            let i = self.conn.randr_get_output_info(*o, res.config_timestamp).unwrap().reply().unwrap();
            (i.name == output.as_bytes()).then_some((i.crtc, i.modes))
        };
        let (crtc, modes) = res.outputs.iter().find_map(named).unwrap_or_else(|| panic!("no {output} for X11 programs"));
        let mode = res.modes.iter().find(|m| modes.contains(&m.id) && (m.width, m.height) == size);
        let mode = mode.unwrap_or_else(|| panic!("{size:?} not offered on {output}")).id;
        let c = self.conn.randr_get_crtc_info(crtc, res.config_timestamp).unwrap().reply().unwrap();
        let r = self.conn.randr_set_crtc_config(crtc, 0, res.config_timestamp, c.x, c.y, mode, c.rotation, &c.outputs).unwrap().reply();
        assert_eq!(r.unwrap().status, x11rb::protocol::randr::SetConfig::SUCCESS, "{size:?} picked");
    }

    /// Asks for full screen, or to leave it (a _NET_WM_STATE message to the root).
    fn full_screen(&self, on: bool) {
        self.ask(self.wants_full_screen(on));
    }

    /// The message that asks for it.
    fn wants_full_screen(&self, on: bool) -> x11rb::protocol::xproto::ClientMessageEvent {
        let state = [on as u32, self.atom("_NET_WM_STATE_FULLSCREEN"), 0, 1, 0];
        x11rb::protocol::xproto::ClientMessageEvent::new(32, self.win, self.atom("_NET_WM_STATE"), state)
    }

    /// Sends the window manager a message.
    fn ask(&self, message: x11rb::protocol::xproto::ClientMessageEvent) {
        self.conn.send_event(false, self.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, message).unwrap();
        self.conn.flush().unwrap();
    }

    /// Where the X server has its window, and how big.
    fn x_window(&self) -> Rect {
        let at = self.conn.translate_coordinates(self.win, self.root, 0, 0).unwrap().reply().unwrap();
        let size = self.conn.get_geometry(self.win).unwrap().reply().unwrap();
        (at.dst_x as i32, at.dst_y as i32, size.width as i32, size.height as i32)
    }

    /// What the window manager told it since the last call: every place and size (the ConfigureNotify events it sends itself).
    fn told(&self) -> Vec<Rect> {
        let mut told = vec![];
        while let Some(e) = self.conn.poll_for_event().unwrap() {
            if let x11rb::protocol::Event::ConfigureNotify(c) = e {
                if c.window == self.win && c.response_type & 0x80 != 0 {
                    told.push((c.x as i32, c.y as i32, c.width as i32, c.height as i32));
                }
            }
        }
        told
    }

    /// Draws its picture for a resolution.
    fn draw(&self, (w, h): (i32, i32)) {
        let (cw, ch) = (w / 4, h / 4);
        let fill = |rgb: u32, (x, y, w, h): Rect| {
            let r = Rectangle { x: x as i16, y: y as i16, width: w as u16, height: h as u16 };
            self.conn.change_gc(self.gc, &x11rb::protocol::xproto::ChangeGCAux::new().foreground(rgb)).unwrap();
            self.conn.poly_fill_rectangle(self.win, self.gc, &[r]).unwrap();
        };
        fill(GREY, (0, 0, w, h));
        for (rgb, at) in CORNERS.into_iter().zip([(0, 0), (w - cw, 0), (0, h - ch), (w - cw, h - ch)]) {
            fill(rgb, (at.0, at.1, cw, ch));
        }
        self.conn.flush().unwrap();
    }

    /// Soon its window is listed at `at`, full screen or not, with its X window at `x`.
    fn settles(&self, comp: &Compositor, what: &str, full: bool, at: Rect, x: Rect) {
        let start = Instant::now();
        loop {
            let (listed, now) = (comp.window(&self.class), self.x_window());
            if listed.as_ref().is_some_and(|w| w.has("fullscreen") == full && w.rect() == at) && now == x {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{what}: the X window at {now:?} (wanted {x:?}), listed {listed:?} (wanted {at:?})\n{}",
                comp.log_tail(20)
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Soon the game is full screen as it should be: its window over the whole of `screen` (listed at `at`), its X window at
    /// `x`, and its picture, drawn at `x`'s size, on all of the screen.
    fn covers(&self, comp: &Compositor, what: &str, (screen, at): (&str, Rect), x: Rect) {
        let start = Instant::now();
        loop {
            self.settles(comp, what, true, at, x);
            self.draw((x.2, x.3));
            let Err(wrong) = whole_picture(&comp.screenshot(screen), (x.2, x.3)) else { return };
            assert!(start.elapsed() < Duration::from_secs(10), "{what}: {wrong}\n{}", comp.log_tail(20));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The pointer moved into each corner of the screen (`at`) and three quarters across it, and pressed there; on the first
    /// screen a finger put down there too: the game hears it at that place of its own picture (its X window at `x`).
    fn hears(&self, comp: &Compositor, what: &str, at: Rect, x: Rect) {
        // once the window manager has told it nothing for a while: XWayland does not stretch it for the moment that it is told
        while {
            std::thread::sleep(Duration::from_millis(100));
            !self.told().is_empty()
        } {}
        // (the last place on the screen, in the 256ths Wayland counts in)
        let far = |n: i32| n as f64 - 1.0 / 256.0;
        let spots = [(0.0, 0.0), (far(at.2), 0.0), (0.0, far(at.3)), (far(at.2), far(at.3)), (0.75 * at.2 as f64, 0.75 * at.3 as f64)];
        for ((px, py), finger) in spots.into_iter().flat_map(|p| [(p, false), (p, true)]) {
            if finger && (at.0, at.1) != (0, 0) {
                continue;
            }
            comp.must(&format!("pointer {} {}", at.0 + at.2 / 2, at.1 + at.3 / 2));
            self.told();
            let place = format!("{} {}", at.0 as f64 + px, at.1 as f64 + py);
            if finger {
                comp.must(&format!("touch-down 0 {place}"));
            } else {
                comp.must(&format!("pointer {place}"));
                comp.must("click");
            }
            let want = ((px * x.2 as f64 / at.2 as f64) as i32, (py * x.3 as f64 / at.3 as f64) as i32);
            let (start, mut moved) = (Instant::now(), None);
            let pressed = loop {
                match self.conn.poll_for_event().unwrap() {
                    Some(x11rb::protocol::Event::MotionNotify(m)) => moved = Some((m.event_x as i32, m.event_y as i32)),
                    Some(x11rb::protocol::Event::ButtonPress(b)) => break b,
                    Some(_) => {}
                    None => {
                        assert!(start.elapsed() < Duration::from_secs(5), "{what}: no press at {px},{py}\n{}", comp.log_tail(20));
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
            };
            if finger {
                // (only now: XWayland drops its very first tap when that is over at once)
                comp.must("touch-up 0");
            }
            let heard = (pressed.event_x as i32, pressed.event_y as i32);
            // (XWayland cuts fractions off, a finger's twice: a pixel or two less, never one outside of the picture)
            let less = if finger { 2 } else { 1 };
            let near = |is: i32, want: i32, size: i32| (want - less..=want).contains(&is) && (0..size).contains(&is);
            assert!(
                near(heard.0, want.0, x.2) && near(heard.1, want.1, x.3) && moved == Some(heard),
                "{what}: pressed at {heard:?}, moved to {moved:?}, wanted {want:?} ({px},{py} on the screen, a finger: {finger})"
            );
            let root = (pressed.root_x as i32, pressed.root_y as i32);
            assert_eq!(root, (x.0 + heard.0, x.1 + heard.1), "{what}: on the X screen");
        }
    }

    /// From now on it hears the mouse's own movements too, as a game that turns its camera by them (XInput 2's raw motion).
    fn reads_the_mouse(&self) {
        use x11rb::protocol::xinput::{ConnectionExt as _, EventMask, XIEventMask};
        self.conn.xinput_xi_query_version(2, 2).unwrap().reply().unwrap();
        // (1: every pointer)
        let mask = EventMask { deviceid: 1, mask: vec![XIEventMask::RAW_MOTION] };
        self.conn.xinput_xi_select_events(self.root, &[mask]).unwrap().check().unwrap();
    }

    /// The next it heard of the pointer, if anything (of the mouse, a movement of nothing is none).
    fn heard(&self) -> Option<Heard> {
        std::iter::from_fn(|| self.conn.poll_for_event().unwrap()).find_map(|e| match e {
            x11rb::protocol::Event::MotionNotify(m) => Some(Heard::Moved(m.event_x.into(), m.event_y.into())),
            // (it comes in when its window comes under the pointer, too)
            x11rb::protocol::Event::EnterNotify(e) => Some(Heard::Moved(e.event_x.into(), e.event_y.into())),
            x11rb::protocol::Event::ButtonPress(b) => Some(Heard::Pressed(b.event_x.into(), b.event_y.into())),
            x11rb::protocol::Event::XinputRawMotion(r) => {
                let by = |n: usize| r.axisvalues.get(n).map_or(0, |v| v.integral);
                Some(Heard::Mouse(by(0), by(1))).filter(|h| *h != Heard::Mouse(0, 0))
            }
            _ => None,
        })
    }

    /// Soon it hears this of the pointer, and no movement of the mouse that was none.
    fn will_hear(&self, comp: &Compositor, what: &str, want: Heard) {
        let (start, mut heard) = (Instant::now(), vec![]);
        while heard.last() != Some(&want) {
            let moved = heard.iter().any(|h| matches!(h, Heard::Mouse(..)));
            let late = start.elapsed() > Duration::from_secs(5);
            assert!(!moved && !late, "{what}: {want:?} wanted, heard {heard:?}\n{}", comp.log_tail(20));
            match self.heard() {
                Some(h) => heard.push(h),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    /// The pointer rests: soon the program hears where in its window that is, and a press right after is its own, at that place;
    /// `other` hears neither.
    fn rests_at(&self, comp: &Compositor, what: &str, (x, y): (i32, i32), other: &Game) {
        self.will_hear(comp, what, Heard::Moved(x, y));
        while other.heard().is_some() {}
        comp.must("click");
        self.will_hear(comp, what, Heard::Pressed(x, y));
        assert_eq!(other.heard(), None, "{what}: heard by {}", other.class);
    }

    /// Asks for full screen before it is shown, and is shown.
    fn map_full_screen(&self) {
        let (state, full) = (self.atom("_NET_WM_STATE"), self.atom("_NET_WM_STATE_FULLSCREEN"));
        self.conn.change_property32(PropMode::REPLACE, self.win, state, AtomEnum::ATOM, &[full]).unwrap();
        self.map();
    }
}

/// Whether a game's picture (`Game::draw`) of this size covers all of a screenshot: every pixel of its corners and of the grey
/// between them, but for the few where two colours meet (a stretched picture is smooth there). Else the first that is wrong.
/// The screenshot of a screen turned a quarter (`transform NAME 1`) is on its side: the panel's own.
fn whole_picture(shot: &Picture, (w, h): (i32, i32)) -> Result<(), String> {
    let turned = (shot.w > shot.h) != (w > h);
    let (sw, sh) = if turned { (shot.h as i32, shot.w as i32) } else { (shot.w as i32, shot.h as i32) };
    let at = |x: i32, y: i32| if turned { shot.at(y as usize, (sw - 1 - x) as usize) } else { shot.at(x as usize, y as usize) };
    let rgb = |c: u32| ((c >> 16) as u8, (c >> 8) as u8, c as u8);
    // where the corners end, and the pixels left out on each side of that: one of the picture's
    let (cw, ch) = ((w / 4) as f64 * sw as f64 / w as f64, (h / 4) as f64 * sh as f64 / h as f64);
    let (mx, my) = (1 + (sw as f64 / w as f64).ceil() as i32, 1 + (sh as f64 / h as f64).ceil() as i32);
    let (cw, ch) = (cw.round() as i32, ch.round() as i32);
    let (iw, ih) = (cw - mx, ch - my);
    let parts = [
        ("top left", CORNERS[0], (0, 0, iw, ih)),
        ("top right", CORNERS[1], (sw - iw, 0, iw, ih)),
        ("bottom left", CORNERS[2], (0, sh - ih, iw, ih)),
        ("bottom right", CORNERS[3], (sw - iw, sh - ih, iw, ih)),
        ("the middle, top to bottom", GREY, (cw + mx, 0, sw - 2 * (cw + mx), sh)),
        ("the middle, side to side", GREY, (0, ch + my, sw, sh - 2 * (ch + my))),
    ];
    for (part, colour, r) in parts {
        for (x, y) in (r.1..r.1 + r.3).flat_map(|y| (r.0..r.0 + r.2).map(move |x| (x, y))) {
            let (is, want) = (at(x, y), rgb(colour));
            // (pixman draws the outermost pixels of a stretched picture darker, OpenGL ES does not)
            let edge = x == 0 || y == 0 || x == sw - 1 || y == sh - 1;
            let ok = |is: u8, want: u8| is == want || edge && is < want && is >= want / 4;
            if !(ok(is.0, want.0) && ok(is.1, want.1) && ok(is.2, want.2)) {
                return Err(format!("{part} ({colour:06x}) is {is:02x?} at {x},{y} of the screen's picture"));
            }
        }
    }
    Ok(())
}

/// YGG-481: a game that picks a smaller resolution than the screen's and goes full screen. XWayland emulates the resolution by
/// stretching a window of exactly its size at the screen's corner, so that is what the X window has to be, while the window
/// covers the whole screen. Before, the X window was as big as the screen, and the game drew in its corner. The resolution
/// picked before full screen and after, changed and set back while full screen, and the window back at its own place and size
/// after it, the resolution still picked or set back before; a program that picked none is as big as the screen all along.
#[test]
fn a_full_screen_game_is_stretched_from_the_resolution_it_picked() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "a full screen game at a resolution it picked");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let at = (0, 0, 1280, 800);
    let screen = ("HEADLESS-1", at);
    let game = Game::open(&comp, &display, "Game", (640, 400));
    comp.must(&format!("place {} 200 100 640 400", client_of(&comp, "Game")));
    let window = (200, 100, 640, 400);
    game.settles(&comp, "a window", false, window, window);
    // the resolution first, full screen after
    game.pick("HEADLESS-1", (640, 400));
    game.full_screen(true);
    game.covers(&comp, "640x400 picked, then full screen", screen, (0, 0, 640, 400));
    game.hears(&comp, "at 640x400", at, (0, 0, 640, 400));
    // its copy (the dock's preview) is that picture too, as big as the screen
    let mut dock = comp.connect();
    let _list = dock.toplevel_list();
    let listed = dock.listed("Game").expect("the game is listed");
    let (i, session) = dock.capture_window(&listed.handle);
    assert_eq!(dock.state.caps[i].size, Some((1280, 800)), "the size of the game's copy");
    let f = dock.begin_copy(i, &session, (1280, 800), 0);
    let (copy, _) = dock.end_copy(f, 5.0).expect("the game's copy");
    assert_eq!(whole_picture(&copy, (640, 400)), Ok(()), "the game's copy");
    // another one while full screen, also of another shape, and the screen's own again
    for size in [(1024, 576), (800, 600), (640, 400), (1280, 800), (1024, 768)] {
        let x = (0, 0, size.0 as i32, size.1 as i32);
        game.pick("HEADLESS-1", size);
        game.covers(&comp, &format!("{size:?} picked while full screen"), screen, x);
        game.hears(&comp, &format!("at {size:?}"), at, x);
    }
    // it leaves full screen, its resolution still picked
    game.full_screen(false);
    game.settles(&comp, "left full screen with the resolution picked", false, window, window);
    // full screen again at once; the resolution set back first, then full screen left (SDL and GLFW do it so)
    game.full_screen(true);
    game.covers(&comp, "full screen again", screen, (0, 0, 1024, 768));
    game.pick("HEADLESS-1", (1280, 800));
    game.full_screen(false);
    game.settles(&comp, "the resolution set back, then full screen left", false, window, window);
    // full screen first, the resolution after
    game.full_screen(true);
    game.covers(&comp, "full screen at the screen's own resolution", screen, at);
    game.pick("HEADLESS-1", (640, 400));
    game.covers(&comp, "full screen, then 640x400 picked", screen, (0, 0, 640, 400));
    // another program meanwhile, which picked nothing
    let other = Game::open(&comp, &display, "Other", (640, 480));
    other.full_screen(true);
    other.covers(&comp, "a program that picked nothing", screen, at);
    other.hears(&comp, "a program that picked nothing", at, at);
    drop(other);
    comp.wait(10, "the other program gone", |c| c.window("Other").is_none());
    game.covers(&comp, "the game after the other program", screen, (0, 0, 640, 400));
}

/// The resolution picked, and full screen asked for (_NET_WM_STATE), before the window is first shown, as SDL and Wine do it: the
/// game is told only the resolution's size, never first the screen's, whether it made its window before it picked (XWayland lists
/// the resolution on the window at once) or after (only while the window is being shown). A request of its own for another place
/// and size while full screen is answered with what it has.
#[test]
fn a_full_screen_game_is_told_only_the_resolution_it_picked() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a game full screen from the start");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let (screen, x) = (("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 640, 400));
    for (class, window_first) in [("WindowFirst", true), ("ModeFirst", false)] {
        let mut game = Game::new(&display, class, (640, 400));
        game.pick("HEADLESS-1", (640, 400));
        if !window_first {
            game.new_window((640, 400));
        }
        game.map_full_screen();
        game.covers(&comp, class, screen, x);
        let told = game.told();
        assert!(!told.is_empty() && told.iter().all(|r| *r == x), "{class}: told {told:?} from the start");
        for ask in [(0, 0, 1280, 800), (50, 40, 800, 600), (0, 0, 640, 400)] {
            let aux = ConfigureWindowAux::new().x(ask.0).y(ask.1).width(ask.2 as u32).height(ask.3 as u32);
            game.conn.configure_window(game.win, &aux).unwrap();
            game.conn.flush().unwrap();
            let start = Instant::now();
            let mut told = vec![];
            while told.is_empty() {
                assert!(start.elapsed() < Duration::from_secs(5), "{class}: no answer to its request for {ask:?}");
                std::thread::sleep(Duration::from_millis(20));
                told = game.told();
            }
            assert!(told.iter().all(|r| *r == x), "{class}: told {told:?} for its request for {ask:?}");
            game.covers(&comp, &format!("{class} after its request for {ask:?}"), screen, x);
        }
    }
}

/// A game that asks for full screen in the moment it shows its window, before XWayland has made the window's surface (SDL's do, by
/// the machine's load): leaving full screen, its resolution still picked, it goes back to its own place and size as any other. A
/// window's old place is kept by its surface, which it did not have yet, so it stayed as big as the screen.
#[test]
fn a_full_screen_game_that_asked_as_it_was_shown_goes_back_to_its_own_size() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a game full screen as it is shown");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let game = Game::new(&display, "Game", (640, 400));
    game.pick("HEADLESS-1", (640, 400));
    let state = [1, game.atom("_NET_WM_STATE_FULLSCREEN"), 0, 1, 0];
    let ev = x11rb::protocol::xproto::ClientMessageEvent::new(32, game.win, game.atom("_NET_WM_STATE"), state);
    // in one go: the window manager has both before XWayland can make the surface
    game.conn.map_window(game.win).unwrap();
    game.conn.send_event(false, game.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev).unwrap();
    game.conn.flush().unwrap();
    game.covers(&comp, "asked as it was shown", ("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 640, 400));
    game.full_screen(false);
    game.settles(&comp, "left full screen", false, (60, 60, 640, 400), (60, 60, 640, 400));
}

/// A game that is shown full screen and asks for its own size in the same moment, before XWayland has made the window's surface: it
/// is full screen all the same, over the whole screen at each resolution it picks, and goes back to its own size after. It was taken
/// at that size, a full screen window as big as an ordinary one, since what places a window was looked up by its surface.
#[test]
fn a_full_screen_game_that_asks_for_a_size_as_it_is_shown_stays_full_screen() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a game that asks for a size as it is shown");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let game = Game::new(&display, "Game", (640, 400));
    // in one go: the window manager has both before XWayland can make the surface
    let (state, full) = (game.atom("_NET_WM_STATE"), game.atom("_NET_WM_STATE_FULLSCREEN"));
    game.conn.change_property32(PropMode::REPLACE, game.win, state, AtomEnum::ATOM, &[full]).unwrap();
    game.conn.map_window(game.win).unwrap();
    game.conn.configure_window(game.win, &ConfigureWindowAux::new().width(640).height(400)).unwrap();
    game.conn.flush().unwrap();
    let screen = ("HEADLESS-1", (0, 0, 1280, 800));
    game.covers(&comp, "shown full screen, asking for 640x400", screen, (0, 0, 1280, 800));
    for size in [(640, 400), (1024, 768), (1280, 800)] {
        game.pick("HEADLESS-1", size);
        game.covers(&comp, &format!("{size:?} picked"), screen, (0, 0, size.0 as i32, size.1 as i32));
    }
    game.full_screen(false);
    game.settles(&comp, "left full screen", false, (60, 60, 640, 400), (60, 60, 640, 400));
}

/// The pointer comes into a stretched game in one step and is pressed there, as by a tap on a remote screen: the game hears it at
/// that place of its picture. XWayland reckons with the stretching when the pointer moves, not when it comes in, and took it for
/// further right and down on the X screen: the press went to another program's window that was there, behind the game.
#[test]
fn a_press_as_the_pointer_comes_into_a_stretched_game_is_the_games() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a press as the pointer comes into a stretched game");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let behind = Game::open(&comp, &display, "Behind", (300, 200));
    comp.must(&format!("place {} 900 500 300 200", client_of(&comp, "Behind")));
    behind.settles(&comp, "the window behind", false, (900, 500, 300, 200), (900, 500, 300, 200));
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.pick("HEADLESS-1", (640, 400));
    game.full_screen(true);
    game.covers(&comp, "full screen", ("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 640, 400));
    comp.must("pointer 1000 600");
    comp.must("click");
    let press = |g: &Game| {
        std::iter::from_fn(|| g.conn.poll_for_event().unwrap()).find_map(|e| match e {
            x11rb::protocol::Event::ButtonPress(b) => Some((b.event_x, b.event_y)),
            _ => None,
        })
    };
    let start = Instant::now();
    let heard = loop {
        assert_eq!(press(&behind), None, "the window behind the game was pressed");
        if let Some(at) = press(&game) {
            break at;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "the game heard no press\n{}", comp.log_tail(20));
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(heard, (500, 300), "where the game heard it");
}

/// A press right as XWayland is at a new resolution, before a picture of the game at it: the screen shows one picture a second.
#[test]
fn a_press_before_the_first_picture_of_a_new_resolution_is_the_games() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "a press before the picture of a new resolution");
    let (comp, display) = with_xwayland_env(&["--output", "1280x800@1@1"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let launcher = Game::open(&comp, &display, "Launcher", (1000, 700));
    comp.must(&format!("place {} 100 50 1000 700", client_of(&comp, "Launcher")));
    launcher.settles(&comp, "the launcher", false, (100, 50, 1000, 700), (100, 50, 1000, 700));
    comp.must("pointer 900 600");
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.full_screen(true);
    game.covers(&comp, "full screen", ("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 1280, 800));
    let notified = |c: &Compositor| c.log.lock().unwrap().iter().filter(|l| l.contains(" is at 0,0 ")).count();
    for (size, at) in [((800, 600), (562, 450)), ((1280, 800), (900, 600)), ((640, 400), (450, 300))] {
        let before = notified(&comp);
        game.draw((size.0.into(), size.1.into()));
        game.pick("HEADLESS-1", size);
        comp.wait(10, "XWayland at the new resolution", |c| notified(c) > before);
        comp.must("click");
        game.will_hear(&comp, &format!("{size:?} picked, no picture of it yet"), Heard::Pressed(at.0, at.1));
        // (it may hear the pointer over it for the moment until then)
        let pressed = std::iter::from_fn(|| launcher.heard()).any(|h| matches!(h, Heard::Pressed(..)));
        assert!(!pressed, "{size:?} picked, no picture of it yet: heard by the launcher");
    }
}

/// The pointer rests, on the button of a launcher that started the game say, while the game becomes stretched, picks another
/// resolution or ends: whoever has the pointer then hears where it is, and a press is its own. XWayland changes where in the game
/// a place of the screen is, but leaves the pointer where it was on the X screen: that was outside of the game's smaller window,
/// so a second click pressed the launcher's button again, behind the game.
#[test]
fn a_press_with_a_resting_pointer_is_the_stretched_games() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "a resting pointer as a game is stretched");
    let (comp, display) = with_xwayland_env(&["--size", "1280x800"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let launcher = Game::open(&comp, &display, "Launcher", (1000, 700));
    comp.must(&format!("place {} 100 50 1000 700", client_of(&comp, "Launcher")));
    launcher.settles(&comp, "the launcher", false, (100, 50, 1000, 700), (100, 50, 1000, 700));
    comp.must("pointer 900 600");
    launcher.rests_at(&comp, "the launcher", (800, 550), &launcher);
    launcher.reads_the_mouse();

    // a program that picked nothing hears no movement of a pointer that rests, whatever its window does
    let plain = Game::open(&comp, &display, "Plain", (640, 400));
    let (id, at) = (client_of(&comp, "Plain"), (0, 0, 1280, 800));
    for full in [true, false, true] {
        plain.full_screen(full);
        comp.wait(10, "full screen or not", |c| c.window("Plain").is_some_and(|w| w.has("fullscreen") == full));
    }
    plain.covers(&comp, "a program that picked nothing", ("HEADLESS-1", at), at);
    comp.must(&format!("minimize {id}"));
    comp.must(&format!("activate {id}"));
    plain.covers(&comp, "minimized and back", ("HEADLESS-1", at), at);
    for program in [&plain, &launcher] {
        use x11rb::protocol::Event::{EnterNotify, MotionNotify, XinputRawMotion};
        // (XWayland makes one itself as the pointer comes in: it does when their window comes under it)
        let mut came_in = false;
        while let Some(e) = program.conn.poll_for_event().unwrap() {
            let own = matches!(e, MotionNotify(_)) && std::mem::take(&mut came_in);
            assert!(own || !matches!(e, MotionNotify(_) | XinputRawMotion(_)), "{} heard the pointer move: {e:?}", program.class);
            came_in |= matches!(e, EnterNotify(_));
        }
    }
    drop(plain);
    comp.wait(10, "the program gone", |c| c.window("Plain").is_none());

    // the resolution first, and shown full screen; the game killed
    let game = Game::new(&display, "Game", (640, 400));
    game.reads_the_mouse();
    game.pick("HEADLESS-1", (640, 400));
    game.map_full_screen();
    game.rests_at(&comp, "640x400 picked, shown full screen", (450, 300), &launcher);
    drop(game);
    launcher.rests_at(&comp, "the game killed", (800, 550), &launcher);

    // shown, then the resolution and full screen; its window closed
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.pick("HEADLESS-1", (640, 400));
    game.full_screen(true);
    game.rests_at(&comp, "640x400 picked, then full screen", (450, 300), &launcher);
    game.conn.destroy_window(game.win).unwrap();
    game.conn.flush().unwrap();
    launcher.rests_at(&comp, "the game closed", (800, 550), &game);
    drop(game);

    // an old game's window, which the window manager leaves alone (override-redirect): XWayland stretches it by itself
    let game = Game::new(&display, "Old", (640, 400));
    let alone = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().override_redirect(1);
    game.conn.change_window_attributes(game.win, &alone).unwrap();
    game.pick("HEADLESS-1", (640, 400));
    game.map();
    game.rests_at(&comp, "a window left alone", (450, 300), &launcher);
    drop(game);
    launcher.rests_at(&comp, "it is gone", (800, 550), &launcher);

    // full screen, then the resolution, and others while the pointer goes on resting: also before the game draws anything at the
    // new one (it loads), when nothing of it has reached the screen (the X server paints no background here)
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.full_screen(true);
    game.covers(&comp, "full screen", ("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 1280, 800));
    let none = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().background_pixmap(x11rb::NONE);
    game.conn.change_window_attributes(game.win, &none).unwrap();
    for (size, at) in [((640, 400), (450, 300)), ((800, 600), (562, 450)), ((1280, 800), (900, 600)), ((640, 400), (450, 300))] {
        game.pick("HEADLESS-1", size);
        game.rests_at(&comp, &format!("full screen, then {size:?} picked"), at, &launcher);
    }
    // full screen left and entered, minimized and back
    let id = client_of(&comp, "Game");
    comp.wait(10, "the game's place kept", |c| c.window("Game").is_some_and(|w| w.has("fullscreen")));
    game.full_screen(false);
    launcher.rests_at(&comp, "full screen left", (800, 550), &game);
    comp.must(&format!("activate {id}"));
    game.full_screen(true);
    game.rests_at(&comp, "full screen again", (450, 300), &launcher);
    comp.must(&format!("minimize {id}"));
    launcher.rests_at(&comp, "the game minimized", (800, 550), &game);
    comp.must(&format!("activate {id}"));
    game.rests_at(&comp, "the game brought back", (450, 300), &launcher);
    // XWayland hears it only once it stretches the game from the new resolution, however long it takes to get there
    while_xwayland_is_slow(xwayland_of(&comp).expect("an Xwayland"), &display, || {
        for (size, at) in [((800, 600), (562, 450)), ((640, 400), (450, 300))].repeat(15) {
            game.pick("HEADLESS-1", size);
            game.will_hear(&comp, &format!("{size:?} picked, XWayland slow"), Heard::Moved(at.0, at.1));
        }
    });
}

/// A game picks another resolution in the middle of a stroke of the pen on it: it hears at once where the pen is in the new picture, as
/// with a mouse's button held, and the next stroke begins there. A pen at rest is told of it once, and no more.
#[test]
fn a_stroke_goes_on_as_a_game_changes_its_resolution() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "a stroke as a game changes its resolution");
    let (comp, display) = with_xwayland_env(&["--size", "1280x800"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let launcher = Game::open(&comp, &display, "Launcher", (1000, 700));
    comp.must(&format!("place {} 100 50 1000 700", client_of(&comp, "Launcher")));
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.pick("HEADLESS-1", (640, 400));
    game.full_screen(true);
    game.covers(&comp, "full screen", ("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 640, 400));
    comp.must("pen-in 900 600");
    let mut at = (450, 300);
    game.will_hear(&comp, "the pen near", Heard::Moved(at.0, at.1));
    while launcher.heard().is_some() {}
    for (size, there) in [((800, 600), (562, 450)), ((1280, 800), (900, 600)), ((640, 400), (450, 300))].repeat(2) {
        comp.must("pen-down");
        game.will_hear(&comp, "the tip", Heard::Pressed(at.0, at.1));
        game.pick("HEADLESS-1", size);
        game.will_hear(&comp, &format!("{size:?} picked in the stroke"), Heard::Moved(there.0, there.1));
        comp.must("pen-up");
        at = there;
    }
    game.pick("HEADLESS-1", (800, 600));
    game.will_hear(&comp, "800x600 picked, the pen at rest", Heard::Moved(562, 450));
    game.settles(&comp, "800x600", true, (0, 0, 1280, 800), (0, 0, 800, 600));
    let from = comp.log_len();
    for _ in 0..5 {
        comp.must("cursor");
    }
    // (the log is read a moment after it is written)
    comp.log_len();
    assert!(!comp.logged(from, "pointer "), "a pen at rest is told of again and again\n{}", comp.log_tail(10));
    // (it may hear the pen over it for the moment until XWayland is at the new resolution)
    let pressed = std::iter::from_fn(|| launcher.heard()).any(|h| matches!(h, Heard::Pressed(..)));
    assert!(!pressed, "a press heard by the launcher");
}

/// A game puts the pointer into its window as it starts, before any X11 program showed one (GLFW does): XWayland emulates that with
/// a lock once the resting pointer is on the window, and drops the place it is told until that is over. A press landed nowhere,
/// until the mouse moved: the X server had the pointer outside of the game's smaller window.
#[test]
fn a_press_with_a_resting_pointer_is_a_games_that_put_the_pointer_into_its_window() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a press on a game that put the pointer into its window");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    comp.must("pointer 900 600");
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.conn.warp_pointer(x11rb::NONE, game.win, 0, 0, 0, 0, 320, 200).unwrap().check().unwrap();
    game.pick("HEADLESS-1", (640, 400));
    game.full_screen(true);
    game.covers(&comp, "full screen", ("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 640, 400));
    comp.must("click");
    game.will_hear(&comp, "a press at rest", Heard::Pressed(450, 300));
}

/// A press right after a game picked another resolution, before XWayland works with its window at that size, is the game's too, as
/// is a finger put down then: they wait for it (YGG-481). They went to the launcher behind the game, or to the wrong place in it: the
/// X server still had the pointer where the game's larger window was, and that window is smaller now.
#[test]
fn a_press_as_a_game_changes_its_resolution_is_the_games() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "presses as a game changes its resolution");
    let (comp, display) = with_xwayland_env(&["--size", "1280x800"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let launcher = Game::open(&comp, &display, "Launcher", (1000, 700));
    comp.must(&format!("place {} 100 50 1000 700", client_of(&comp, "Launcher")));
    launcher.settles(&comp, "the launcher", false, (100, 50, 1000, 700), (100, 50, 1000, 700));
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.full_screen(true);
    game.covers(&comp, "full screen", ("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 1280, 800));
    comp.must("pointer 900 600");
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    let (sizes, mut before) = ([(640, 400), (1280, 800), (800, 600), (640, 400), (800, 600), (1280, 800)], (1280, 800));
    // how many came at a time that says something: with XWayland held up as a stretch begins, as one changes or ends, and without
    let mut judged = [0, 0, 0];
    let enough = |judged: &[usize; 3]| judged[0] >= 8 && judged[1] >= 12 && judged[2] >= 18;
    // (on a busy computer more of them come too late to say something: there are more then)
    for n in 0..216 {
        if n >= 72 && enough(&judged) {
            break;
        }
        // half of the time XWayland does not get on just then, as on a busy computer; else the press is 0 to 8 ms after the
        // resolution. A third of them are a finger's.
        let (size, held, ms, finger) = (sizes[n % 6], n / 6 % 2 == 1, n as u64 * 5 % 9, n / 12 % 3 == 2);
        let what = format!("press {n}, XWayland held up: {held}, {ms} ms after {before:?} became {size:?}, a finger: {finger}");
        let from = comp.log_len();
        let press = || drop(comp.must(if finger { "touch-down 0 900 600" } else { "click" }));
        game.pick("HEADLESS-1", size);
        let known = if held {
            while_stopped(xwayland, || {
                press();
                std::thread::sleep(Duration::from_millis(3));
            });
            false
        } else {
            // (the window manager hears of the resolution, then of the name: before that a press is one on the old window)
            let name = format!("Game {n}");
            game.conn.change_property8(PropMode::REPLACE, game.win, AtomEnum::WM_NAME, AtomEnum::STRING, name.as_bytes()).unwrap();
            game.conn.flush().unwrap();
            std::thread::sleep(Duration::from_millis(ms));
            let known = comp.window("Game").is_some_and(|w| w.title == name);
            press();
            known
        };
        let (who, (x, y)) = presses(&comp, &what, &[&launcher, &game]);
        if finger {
            comp.must("touch-up 0");
        }
        // (XWayland cuts fractions off, a finger's twice, and a mouse pressed after a finger is where that was for X11 programs)
        let want = (900 * i32::from(size.0) / 1280, 600 * i32::from(size.1) / 800);
        let right = who == "Game" && (want.0 - 2..=want.0).contains(&x) && (want.1 - 2..=want.1).contains(&y);
        let says = (known || comp.logged(from, "input waited")) && (right || !waited_out(&comp, from));
        assert!(right || !says, "{what}: {who} at {x},{y}, wanted {want:?}\n{}", comp.log_tail(20));
        judged[if !held { 2 } else { usize::from(before != (1280, 800)) }] += says as usize;
        if who != "Game" {
            comp.must(&format!("activate {}", client_of(&comp, "Game")));
        }
        before = size;
    }
    assert!(enough(&judged), "of 36, 72 and 108 presses {judged:?} at a time that says something\n{}", comp.log_tail(20));
}

/// A press that the compositor finds together with a stretched game's picked resolution, made just before or just after it, as on a
/// busy computer, is the game's too, at the pointer's place in the new picture (YGG-481). The X server's word of the resolution comes
/// later still, but XWayland stretches the game no longer.
#[test]
fn a_press_found_together_with_a_picked_resolution_is_the_games() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "presses found together with a resolution");
    let (comp, display) = with_xwayland_env(&["--size", "1280x800"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let launcher = Game::open(&comp, &display, "Launcher", (1000, 700));
    comp.must(&format!("place {} 100 50 1000 700", client_of(&comp, "Launcher")));
    launcher.settles(&comp, "the launcher", false, (100, 50, 1000, 700), (100, 50, 1000, 700));
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.full_screen(true);
    comp.must("pointer 900 600");
    game.pick("HEADLESS-1", (640, 400));
    game.covers(&comp, "640x400 picked", ("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 640, 400));
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    for n in 0..16 {
        let (size, first, finger) = ([(800, 600), (640, 400)][n % 2], n / 2 % 2 == 0, n / 4 % 2 == 1);
        let what = format!("press {n}, before {size:?} was picked: {first}, a finger: {finger}");
        while game.heard().is_some() {}
        let from = comp.log_len();
        std::thread::scope(|threads| {
            while_stopped(comp.child.id(), || {
                let press = || {
                    threads.spawn(|| comp.must(if finger { "touch-down 0 900 600" } else { "click" }));
                    std::thread::sleep(Duration::from_millis(5));
                };
                if first {
                    press();
                }
                game.pick("HEADLESS-1", size);
                if n >= 8 {
                    game.draw((size.0.into(), size.1.into()));
                }
                // (XWayland tells the compositor of it just before it has nothing left to do)
                while !std::fs::read_to_string(format!("/proc/{xwayland}/stat")).unwrap().contains(") S ") {
                    std::thread::sleep(Duration::from_millis(1));
                }
                if !first {
                    press();
                }
            });
        });
        let (who, (x, y)) = presses(&comp, &what, &[&launcher, &game]);
        if finger {
            comp.must("touch-up 0");
        }
        // (XWayland cuts fractions off, a finger's twice, and a mouse pressed after a finger is where that was for X11 programs)
        let want = (900 * i32::from(size.0) / 1280, 600 * i32::from(size.1) / 800);
        let right = who == "Game" && (want.0 - 2..=want.0).contains(&x) && (want.1 - 2..=want.1).contains(&y);
        assert!(right || waited_out(&comp, from), "{what}: {who} at {x},{y}, wanted {want:?}\n{}", comp.log_tail(20));
        game.settles(&comp, &what, true, (0, 0, 1280, 800), (0, 0, size.0.into(), size.1.into()));
    }
}

/// XWayland stretches a game no longer though its window stays where it is, as big as it is: one of the size it picked, in the screen's
/// corner, that was full screen for a while, and then sets the screen's own resolution back. A press lands where the pointer rests;
/// it landed where that was in the stretched picture, as the end of the stretching was never told.
#[test]
fn a_press_lands_where_the_pointer_rests_once_a_game_is_no_longer_stretched_in_place() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a resting pointer as a stretching ends in place");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let game = Game::open(&comp, &display, "Game", (640, 400));
    let corner = (0, 0, 640, 400);
    comp.must(&format!("place {} 0 0 640 400", client_of(&comp, "Game")));
    game.settles(&comp, "in the corner", false, corner, corner);
    comp.must("pointer 300 200");
    for round in 0..3 {
        game.pick("HEADLESS-1", (640, 400));
        game.full_screen(true);
        game.covers(&comp, "full screen", ("HEADLESS-1", (0, 0, 1280, 800)), corner);
        game.full_screen(false);
        game.settles(&comp, "full screen left", false, corner, corner);
        while game.heard().is_some() {}
        game.pick("HEADLESS-1", (1280, 800));
        // (until it draws, the picture stretched last is what is seen)
        game.draw((640, 400));
        let what = format!("the screen's own resolution back, round {round}");
        game.will_hear(&comp, &what, Heard::Moved(300, 200));
        while game.heard().is_some() {}
        comp.must("click");
        game.will_hear(&comp, &what, Heard::Pressed(300, 200));
    }
}

/// The screen itself gets another resolution while a game is stretched over it: its X window stays as it is, and the pointer that rests on
/// the screen is at another place of its picture. The game hears that, and a press lands there.
#[test]
fn a_press_lands_where_the_pointer_rests_after_the_screen_changed_under_a_stretched_game() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a resting pointer as the screen changes under a game");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.pick("HEADLESS-1", (640, 400));
    game.full_screen(true);
    game.covers(&comp, "full screen", ("HEADLESS-1", (0, 0, 1280, 800)), (0, 0, 640, 400));
    comp.must("pointer 900 600");
    for (size, at) in [("1920x1080", (300, 222)), ("1280x800", (450, 300))] {
        while game.heard().is_some() {}
        comp.must(&format!("resize HEADLESS-1 {size}"));
        game.will_hear(&comp, &format!("the screen now {size}"), Heard::Moved(at.0, at.1));
        comp.must("click");
        game.will_hear(&comp, &format!("the screen now {size}"), Heard::Pressed(at.0, at.1));
    }
}

/// The same while the game has the pointer: with a button held on it, confined to its window (a strategy game), and locked (a
/// first person game), when it hears the pointer's movements alone: no place is one of them, until the lock ends.
#[test]
fn a_pointer_a_game_has_follows_its_resolution_without_a_jump() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::xproto::{CreateGCAux, GrabMode, GrabStatus};
    let _l = limit(120, "a pointer a game has as its resolution changes");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let launcher = Game::open(&comp, &display, "Launcher", (1000, 700));
    comp.must(&format!("place {} 100 50 1000 700", client_of(&comp, "Launcher")));
    launcher.settles(&comp, "the launcher", false, (100, 50, 1000, 700), (100, 50, 1000, 700));
    let game = Game::open(&comp, &display, "Game", (640, 400));
    game.pick("HEADLESS-1", (640, 400));
    game.full_screen(true);
    let screen = ("HEADLESS-1", (0, 0, 1280, 800));
    game.covers(&comp, "full screen", screen, (0, 0, 640, 400));
    comp.must("pointer 900 600");
    game.rests_at(&comp, "at 640x400", (450, 300), &launcher);
    game.reads_the_mouse();
    launcher.reads_the_mouse();

    // a button held
    comp.must("press");
    game.will_hear(&comp, "pressed", Heard::Pressed(450, 300));
    game.pick("HEADLESS-1", (800, 600));
    game.will_hear(&comp, "800x600 picked with a button held", Heard::Moved(562, 450));
    comp.must("release");
    game.covers(&comp, "at 800x600", screen, (0, 0, 800, 600));

    // confined
    let held = |cursor: u32| {
        let events = EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS;
        let (now, on) = (GrabMode::ASYNC, x11rb::CURRENT_TIME);
        let r = game.conn.grab_pointer(true, game.win, events, now, now, game.win, cursor, on).unwrap().reply().unwrap();
        assert_eq!(r.status, GrabStatus::SUCCESS, "the pointer grabbed");
    };
    let is = |how: &str| comp.wait(5, how, |c| c.must("pointer-held") == [how]);
    held(x11rb::NONE);
    is("confined");
    game.pick("HEADLESS-1", (640, 400));
    game.will_hear(&comp, "640x400 picked, the pointer confined", Heard::Moved(450, 300));
    game.covers(&comp, "at 640x400", screen, (0, 0, 640, 400));

    // locked: no pointer shown, and confined
    let (dot, cursor) = (game.conn.generate_id().unwrap(), game.conn.generate_id().unwrap());
    let gc = game.conn.generate_id().unwrap();
    game.conn.create_pixmap(1, dot, game.root, 1, 1).unwrap();
    game.conn.create_gc(gc, dot, &CreateGCAux::new().foreground(0)).unwrap();
    game.conn.poly_fill_rectangle(dot, gc, &[Rectangle { x: 0, y: 0, width: 1, height: 1 }]).unwrap();
    game.conn.create_cursor(cursor, dot, dot, 0, 0, 0, 0, 0, 0, 0, 0).unwrap();
    held(cursor);
    is("locked");
    let place = || {
        let p = game.conn.query_pointer(game.win).unwrap().reply().unwrap();
        (p.win_x as i32, p.win_y as i32)
    };
    while game.heard().is_some() {}
    assert_eq!(place(), (450, 300), "where the lock keeps it");
    game.pick("HEADLESS-1", (800, 600));
    game.covers(&comp, "800x600 picked, the pointer locked", screen, (0, 0, 800, 600));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!((game.heard(), place()), (None, (450, 300)), "the pointer moved as 800x600 was picked, though locked");
    // (16 of the screen are 10 of the game)
    comp.must("pointer-move 16 0");
    game.will_hear(&comp, "the mouse moved, the pointer locked", Heard::Mouse(10, 0));
    assert_eq!(place(), (460, 300), "moved by the mouse alone");
    while game.heard().is_some() {}
    game.conn.ungrab_pointer(x11rb::CURRENT_TIME).unwrap();
    game.conn.flush().unwrap();
    is("free");
    game.rests_at(&comp, "the lock ended", (460, 300), &launcher);

    // at the screen's own resolution it is told nothing as a lock ends: XWayland knew where the pointer is
    game.pick("HEADLESS-1", (1280, 800));
    game.covers(&comp, "at 1280x800", screen, screen.1);
    held(cursor);
    is("locked");
    while game.heard().is_some() {}
    game.conn.ungrab_pointer(x11rb::CURRENT_TIME).unwrap();
    game.conn.flush().unwrap();
    is("free");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(game.heard(), None, "told of the pointer as a lock ended, though it is not stretched");
    game.pick("HEADLESS-1", (800, 600));
    game.covers(&comp, "at 800x600 again", screen, (0, 0, 800, 600));

    // a button held on the game as it is minimized, and as it ends: once it is let go the window behind the game has the pointer,
    // a Wayland program's here (736,400 on the screen, by where the lock left the pointer)
    use wayland_client::Proxy;
    let mut behind = comp.connect();
    let w = behind.window("behind", "Behind");
    behind.draw(&w, (600, 400), 0xff00ff00);
    let _input = behind.input();
    comp.wait(10, "the Wayland window", |c| c.window("behind").is_some());
    comp.must(&format!("place {} 600 300 600 400", client_of(&comp, "behind")));
    for ends in [false, true] {
        let id = client_of(&comp, "Game");
        comp.must(&format!("activate {id}"));
        game.rests_at(&comp, "the game in front again", (460, 300), &launcher);
        comp.must("press");
        game.will_hear(&comp, "pressed", Heard::Pressed(460, 300));
        if ends {
            game.conn.destroy_window(game.win).unwrap();
            game.conn.flush().unwrap();
            comp.wait(10, "the game gone", |c| c.window("Game").is_none());
        } else {
            comp.must(&format!("minimize {id}"));
        }
        comp.must("release");
        behind.until("the pointer in the window behind", |s| s.pointer_on == Some(w.surface.id()) && s.pointer_at == (136.0, 100.0));
        behind.state.buttons.clear();
        comp.must("click");
        behind.until("a press of its own", |s| !s.buttons.is_empty());
    }
}

/// What the compositor is told of a stretched game's window is where it is shown, over the whole screen, whatever is done to its
/// X window: that has the size of the game's resolution, and is moved a pixel aside and back for XWayland to look at it again.
#[test]
fn the_compositor_hears_only_of_the_whole_screen_for_a_stretched_game() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "what is told of a stretched game");
    let (comp, display) = with_xwayland_env(&["--size", "1280x800"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let game = Game::new(&display, "Game", (640, 400));
    game.map_full_screen();
    let (screen, at) = ("HEADLESS-1", (0, 0, 1280, 800));
    game.covers(&comp, "full screen", (screen, at), at);
    let of_game = |l: &String| l.strip_prefix("x11: window ")?.split_once(" is at ").map(|(_, at)| at.to_string());
    let told = |comp: &Compositor| comp.log.lock().unwrap().iter().filter_map(of_game).collect::<Vec<_>>();
    let before = told(&comp).len();
    for size in [(640, 400), (800, 600)] {
        game.pick(screen, size);
        game.covers(&comp, "a resolution picked", (screen, at), (0, 0, size.0 as i32, size.1 as i32));
    }
    comp.wait(10, "the compositor told", |c| told(c).len() >= before + 2);
    let told = told(&comp).split_off(before);
    assert!(told.iter().all(|at| at == "0,0 1280x800"), "told of the game: {told:?}");
}

/// The screen changes under a game at a resolution it picked: its scale (X11 programs draw at it), `stretch` in xwayland.conf,
/// its own resolution, and turned. The X window keeps exactly the size of the game's resolution, in X pixels (1024 of them are
/// 683 of the desktop's at 150 %, and those are 1025), and its picture covers the screen as it is now: XWayland went on
/// stretching it to the size the screen had, since it does not look at its windows when a screen changes.
#[test]
fn a_full_screen_game_covers_its_screen_as_that_changes() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(180, "a full screen game on a changing screen");
    let (comp, display) = with_xwayland_on(&["--size", "1400x1050"], |_| {});
    let game = Game::open(&comp, &display, "Game", (1024, 768));
    let covers = |what: &str, (w, h): (i32, i32), (xw, xh): (i32, i32)| {
        game.covers(&comp, what, ("HEADLESS-1", (0, 0, w, h)), (0, 0, xw, xh));
        game.hears(&comp, what, (0, 0, w, h), (0, 0, xw, xh));
    };
    game.pick("HEADLESS-1", (1024, 768));
    game.full_screen(true);
    covers("at 100 %", (1400, 1050), (1024, 768));
    for (scale, size) in [("1.25", (1120, 840)), ("1.5", (933, 700)), ("1.75", (800, 600)), ("2", (700, 525))] {
        comp.must(&format!("scale HEADLESS-1 {scale}"));
        covers(&format!("the screen's scale now {scale}"), size, (1024, 768));
        game.pick("HEADLESS-1", (1280, 720));
        covers(&format!("1280x720 picked at scale {scale}"), size, (1280, 720));
        game.pick("HEADLESS-1", (1024, 768));
    }
    // 1280 pixels would be 731 of the desktop's at 175 %, and those 1279: the screen is drawn at 211/120, whose 728 are all of
    // them, and a resolution as wide as the screen is as wide as its window
    comp.must("scale HEADLESS-1 1.75");
    comp.must("resize HEADLESS-1 1280x800");
    game.pick("HEADLESS-1", (1280, 720));
    game.settles(&comp, "1280x720 at 175 % on a 1280x800 screen", true, (0, 0, 728, 455), (0, 0, 1280, 720));
    // stretched by the compositor: X11 programs draw at scale 1, the X screen is 1120x840
    game.pick("HEADLESS-1", (1024, 768));
    comp.must("resize HEADLESS-1 1400x1050");
    comp.must("scale HEADLESS-1 1.25");
    let conf = comp.dir.join("home/.config/yggdrasil/xwayland.conf");
    for (stretch, picked) in [(true, (800, 600)), (false, (1280, 720))] {
        std::fs::write(&conf, format!("stretch = {stretch}\n")).unwrap();
        let start = Instant::now();
        while x11_told(&game.conn, game.root).2 != (if stretch { (1120, 840) } else { (1400, 1050) }) {
            assert!(start.elapsed() < Duration::from_secs(10), "stretch = {stretch} not followed");
            std::thread::sleep(Duration::from_millis(50));
        }
        covers(&format!("stretch now {stretch}"), (1120, 840), (1024, 768));
        game.pick("HEADLESS-1", picked);
        covers(&format!("{picked:?} picked with stretch {stretch}"), (1120, 840), (picked.0 as i32, picked.1 as i32));
        game.pick("HEADLESS-1", (1024, 768));
    }
    // the screen's own resolution, and turned a quarter: the X window is the game's resolution on its side, as XWayland wants it
    comp.must("scale HEADLESS-1 1");
    comp.must("resize HEADLESS-1 1920x1080");
    covers("the screen now 1920x1080", (1920, 1080), (1024, 768));
    comp.must("transform HEADLESS-1 1");
    covers("the screen turned", (1080, 1920), (768, 1024));
    game.pick("HEADLESS-1", (800, 600));
    covers("800x600 picked on a turned screen", (1080, 1920), (600, 800));
    comp.must("transform HEADLESS-1 0");
    covers("the screen turned back", (1920, 1080), (800, 600));
    // a resolution larger than the screen becomes, by its scale (with `stretch` X11 programs have fewer pixels then) and by its own:
    // the picture is scaled down
    std::fs::write(&conf, "stretch = true\n").unwrap();
    game.pick("HEADLESS-1", (1680, 1050));
    covers("1680x1050 picked", (1920, 1080), (1680, 1050));
    for (what, change, (w, h)) in [
        ("on a screen of 1280x720 for X11 programs", ["scale HEADLESS-1 1.5"].as_slice(), (1280, 720)),
        ("on a 1280x800 screen", &["scale HEADLESS-1 1", "resize HEADLESS-1 1280x800"], (1280, 800)),
    ] {
        for c in change {
            comp.must(c);
        }
        game.covers(&comp, what, ("HEADLESS-1", (0, 0, w, h)), (0, 0, 1680, 1050));
        // (not at its far corner: the X server keeps the pointer on its own screen, which is smaller than the game's picture)
        comp.must(&format!("pointer 10 {}", h / 2));
        comp.must(&format!("pointer {} {}", w / 2, h / 2));
        game.will_hear(&comp, what, Heard::Moved(840, 525));
    }
}

/// Two screens: the game is stretched on the one it picked a resolution for, at that screen's corner, and covers the other at
/// that one's own size. The corner moves on the X screen (the other screen gets wider; at a new scale X11 programs draw larger),
/// XWayland goes on naming the old one: the game stays stretched. Its screen unplugged, it covers the one that is left; one
/// plugged in again is a new screen, for which nothing is picked yet.
#[test]
fn a_full_screen_game_is_stretched_on_the_screen_it_picked_a_resolution_for() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(180, "a full screen game on the second of two screens");
    let (comp, display) = with_xwayland_on(&["--outputs", "2", "--size", "1280x800"], |_| {});
    let game = Game::open(&comp, &display, "Game", (640, 400));
    // full screen on the screen its window is on; `size`: the X window's
    let covers = |what: &str, screen: &str, at: Rect, x: Rect| {
        game.covers(&comp, what, (screen, at), x);
        game.hears(&comp, what, at, x);
    };
    let full_on = |x: i32| {
        game.full_screen(false);
        comp.wait(10, "a window again", |c| c.window("Game").is_some_and(|w| !w.has("fullscreen")));
        comp.must(&format!("place {} {x} 100 640 400", client_of(&comp, "Game")));
        game.full_screen(true);
    };
    game.pick("HEADLESS-2", (640, 400));
    full_on(200);
    covers("on the first, 640x400 picked for the second", "HEADLESS-1", (0, 0, 1280, 800), (0, 0, 1280, 800));
    full_on(1500);
    covers("on the second, 640x400 picked for it", "HEADLESS-2", (1280, 0, 1280, 800), (1280, 0, 640, 400));
    game.pick("HEADLESS-1", (800, 600));
    game.pick("HEADLESS-2", (1280, 800));
    covers("on the second, 800x600 picked for the first", "HEADLESS-2", (1280, 0, 1280, 800), (1280, 0, 1280, 800));
    game.pick("HEADLESS-2", (1024, 768));
    covers("on the second, one picked for each", "HEADLESS-2", (1280, 0, 1280, 800), (1280, 0, 1024, 768));
    // the first screen wider, the second further right
    comp.must("resize HEADLESS-1 1920x1080");
    covers("the first screen wider", "HEADLESS-2", (1920, 0, 1280, 800), (1920, 0, 1024, 768));
    // X11 programs draw at the larger of the two scales: the second's corner is at 1920 * 1.5 for them
    comp.must("scale HEADLESS-2 1.5");
    covers("the second at 150 %", "HEADLESS-2", (1920, 0, 853, 533), (2880, 0, 1024, 768));
    // and at 853 * 1.5, half a pixel too few
    comp.must("resize HEADLESS-1 1280x800");
    comp.must("scale HEADLESS-1 1.5");
    covers("both at 150 %", "HEADLESS-2", (853, 0, 853, 533), (1280, 0, 1024, 768));
    comp.must("scale HEADLESS-1 1");
    comp.must("scale HEADLESS-2 1");
    covers("both as before", "HEADLESS-2", (1280, 0, 1280, 800), (1280, 0, 1024, 768));
    // unplugged: on the first, at the resolution picked for that one; plugged in again
    comp.must("remove-output HEADLESS-2");
    covers("the second unplugged", "HEADLESS-1", (0, 0, 1280, 800), (0, 0, 800, 600));
    comp.must("add-output 1280x800 HEADLESS-2");
    full_on(1500);
    covers("the second plugged in again", "HEADLESS-2", (1280, 0, 1280, 800), (1280, 0, 1280, 800));
    game.pick("HEADLESS-2", (640, 400));
    covers("640x400 picked for it again", "HEADLESS-2", (1280, 0, 1280, 800), (1280, 0, 640, 400));
}

/// A game at a resolution it picked, minimized and brought back, behind another window with Alt+Tab and in front again, on a
/// workspace that is left and shown again, the screen's scale and resolution changed while it is out of sight: it covers the
/// screen each time it shows. Then it ends as a program that is killed does, its resolution still picked: nothing of that is
/// left for the other programs, nor for the game started again.
#[test]
fn a_full_screen_game_covers_the_screen_when_it_comes_back() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "a full screen game out of sight and back");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let other = Game::open(&comp, &display, "Other", (300, 200));
    let of_other = comp.window("Other").unwrap().rect();
    let mut game = Game::open(&comp, &display, "Game", (640, 400));
    let id = client_of(&comp, "Game");
    let (at, x) = ((0, 0, 1280, 800), (0, 0, 640, 400));
    game.pick("HEADLESS-1", (640, 400));
    game.full_screen(true);
    let back = |what: &str| {
        game.covers(&comp, what, ("HEADLESS-1", at), x);
        game.hears(&comp, what, at, x);
    };
    back("full screen");
    comp.must(&format!("minimize {id}"));
    comp.wait(10, "the game minimized", |c| c.window("Game").is_some_and(|w| w.has("minimized")));
    comp.must(&format!("activate {id}"));
    back("minimized and back");
    comp.must("key alt+Tab");
    comp.wait(10, "the other window in front", |c| c.window("Other").is_some_and(|w| w.has("active")));
    comp.must("key alt+Tab");
    comp.wait(10, "the game in front", |c| c.window("Game").is_some_and(|w| w.has("active")));
    back("Alt+Tab to the other window and back");
    comp.must("workspace 2");
    comp.must("workspace 1");
    back("another workspace and back");
    // out of sight while the screen changes: its picture covers the screen as it is then (what is listed of it: the old size,
    // as for any full screen window)
    let picture = |what: &str| {
        let start = Instant::now();
        loop {
            game.draw((640, 400));
            let Err(wrong) = whole_picture(&comp.screenshot("HEADLESS-1"), (640, 400)) else { break };
            assert!(start.elapsed() < Duration::from_secs(10), "{what}: {wrong}; X window {:?}", game.x_window());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(game.x_window(), x, "{what}");
    };
    comp.must("workspace 2");
    comp.must("scale HEADLESS-1 1.25");
    comp.must("workspace 1");
    picture("the scale changed while it was on another workspace");
    comp.must(&format!("minimize {id}"));
    comp.must("resize HEADLESS-1 1920x1080");
    comp.must(&format!("activate {id}"));
    picture("the screen's resolution changed while it was minimized");
    comp.must("scale HEADLESS-1 1");
    comp.must("resize HEADLESS-1 1280x800");
    // killed: its connection to the X server ends, its resolution not set back
    drop(game);
    comp.wait(10, "the game gone", |c| c.window("Game").is_none());
    other.settles(&comp, "the other window after it", false, of_other, of_other);
    other.full_screen(true);
    other.covers(&comp, "the other program full screen", ("HEADLESS-1", at), at);
    drop(other);
    game = Game::open(&comp, &display, "Game", (640, 400));
    game.full_screen(true);
    game.covers(&comp, "the game started again", ("HEADLESS-1", at), at);
}

/// A full screen X11 window that was minimized and brought back goes back to its own place and size as it leaves full screen. That place
/// was lost with the minimizing, and the window stayed as big as the screen.
#[test]
fn a_full_screen_x11_window_minimized_and_back_keeps_its_own_place() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window's own place after full screen");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let game = Game::open(&comp, &display, "Game", (640, 400));
    let (id, own, screen) = (client_of(&comp, "Game"), (200, 100, 640, 400), (0, 0, 1280, 800));
    comp.must(&format!("place {id} 200 100 640 400"));
    game.settles(&comp, "placed", false, own, own);
    for round in 0..2 {
        game.full_screen(true);
        game.settles(&comp, "full screen", true, screen, screen);
        comp.must(&format!("minimize {id}"));
        comp.wait(10, "minimized", |c| c.window("Game").is_some_and(|w| w.has("minimized")));
        comp.must(&format!("activate {id}"));
        game.settles(&comp, "brought back", true, screen, screen);
        game.full_screen(false);
        game.settles(&comp, &format!("full screen left, round {round}"), false, own, own);
    }
}

/// XWayland names a program's picked resolutions in a property of its windows (_XWAYLAND_RANDR_EMU_MONITOR_RECTS), and any program
/// can write that on its own: too few or too many values, of another type or format, thousands of them, no size, a size beyond
/// any window's, another place. None of that is believed: a full screen window stays as big as the screen, the compositor and
/// XWayland run on, and a window that is not full screen keeps its size with values that would do.
#[test]
fn picked_resolutions_a_program_makes_up_are_ignored() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "picked resolutions a program makes up");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let game = Game::open(&comp, &display, "Game", (640, 400));
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    let (at, rects) = ((0, 0, 1280, 800), game.atom("_XWAYLAND_RANDR_EMU_MONITOR_RECTS"));
    // soon after the property changed, the window manager has answered everything asked of it before
    let settled = |what: &str, full: bool, at: Rect| {
        game.full_screen(full);
        game.told();
        game.conn.configure_window(game.win, &ConfigureWindowAux::new().width(at.2 as u32)).unwrap();
        game.conn.flush().unwrap();
        let start = Instant::now();
        let mut told = vec![];
        while told.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(5), "{what}: no answer from the window manager\n{}", comp.log_tail(20));
            std::thread::sleep(Duration::from_millis(5));
            told = game.told();
        }
        assert!(told.iter().all(|t| *t == at), "{what}: told {told:?}");
        game.settles(&comp, what, full, at, at);
    };
    let write = |kind: AtomEnum, values: &[u32]| {
        game.conn.change_property32(PropMode::REPLACE, game.win, rects, kind, values).unwrap();
    };
    // at the screen's corner, but not full screen
    comp.must(&format!("place {} 0 0 640 400", client_of(&comp, "Game")));
    write(AtomEnum::CARDINAL, &[0, 0, 320, 200]);
    settled("not full screen, 320x200 written", false, (0, 0, 640, 400));
    write(AtomEnum::CARDINAL, &[]);
    settled("full screen, nothing written", true, at);
    for values in [
        &[0, 0, 640][..],
        &[0, 0, 640, 400, 0],
        &[0, 0, 0, 0],
        &[0, 0, 640, 0],
        &[0, 0, 0, 400],
        &[0, 0, 32768, 400],
        &[0, 0, 640, 32768],
        // (more pixels than XWayland can make a picture of)
        &[0, 0, 32767, 32767],
        &[0, 0, 23171, 23170],
        &[0, 0, 65535, 65535],
        &[0, 0, 65536 + 640, 65536 + 400],
        &[0, 0, i32::MAX as u32, i32::MAX as u32],
        &[0, 0, u32::MAX, u32::MAX],
        &[10, 10, 640, 400],
        &[u32::MAX, u32::MAX, 640, 400],
        &[0, 0, 640, 400].repeat(17),
        &[0, 0, 640, 400].repeat(10000),
    ] {
        write(AtomEnum::CARDINAL, values);
        let some = &values[..values.len().min(8)];
        settled(&format!("{} values written: {some:?}", values.len()), true, at);
    }
    write(AtomEnum::ATOM, &[0, 0, 640, 400]);
    settled("atoms written", true, at);
    let bytes: Vec<u8> = [0u32, 0, 640, 400].iter().flat_map(|v| v.to_ne_bytes()).collect();
    game.conn.change_property8(PropMode::REPLACE, game.win, rects, AtomEnum::CARDINAL, &bytes).unwrap();
    settled("bytes written", true, at);
    let shorts = [0, 0, 640, 400];
    game.conn.change_property16(PropMode::REPLACE, game.win, rects, AtomEnum::CARDINAL, &shorts).unwrap();
    settled("16 bit values written", true, at);
    // and what XWayland would write is believed, whoever wrote it: also a size larger than the screen, up to a window's largest. (It
    // did stretch the window once, but does not for that: a click does not wait for it)
    game.pick("HEADLESS-1", (640, 400));
    game.settles(&comp, "640x400 picked", true, at, (0, 0, 640, 400));
    game.pick("HEADLESS-1", (1280, 800));
    game.settles(&comp, "the screen's own picked", true, at, at);
    comp.must("pointer 100 0");
    for (w, h) in [(640, 400), (1400, 1050), (32767, 1)] {
        write(AtomEnum::CARDINAL, &[0, 0, w, h]);
        game.conn.flush().unwrap();
        let what = format!("{w}x{h} written");
        game.settles(&comp, &what, true, at, (0, 0, w as i32, h as i32));
        comp.wait(10, &format!("{what}: a click that does not wait"), |c| {
            let start = Instant::now();
            c.must("click");
            presses(c, &what, &[&game]);
            start.elapsed() < Duration::from_millis(100)
        });
    }
    assert_eq!(xwayland_of(&comp), Some(xwayland), "the same XWayland all along");
}

/// A program may write its picked resolution anew thousands of times a second: that slows down its own window, not the desktop, which
/// answers all the while. Each of them had it wait for the X server, for 20 seconds in a row (YGG-481).
#[test]
fn a_program_that_writes_its_resolution_all_the_time_does_not_hold_up_the_desktop() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a resolution written all the time");
    let (comp, display) = with_xwayland_on(&["--size", "1280x800"], |_| {});
    let game = Game::open(&comp, &display, "Game", (640, 400));
    let (screen, rects) = (("HEADLESS-1", (0, 0, 1280, 800)), game.atom("_XWAYLAND_RANDR_EMU_MONITOR_RECTS"));
    game.full_screen(true);
    game.covers(&comp, "full screen", screen, (0, 0, 1280, 800));
    let write = |(w, h): (u32, u32)| {
        game.conn.change_property32(PropMode::REPLACE, game.win, rects, AtomEnum::CARDINAL, &[0, 0, w, h]).unwrap();
        game.conn.flush().unwrap();
    };
    let over = AtomicBool::new(false);
    std::thread::scope(|threads| {
        let _end = Over(&over);
        threads.spawn(|| {
            for size in [(640, 400), (800, 600)].into_iter().cycle().take_while(|_| !over.load(Ordering::Relaxed)) {
                write(size);
                std::thread::sleep(Duration::from_micros(200));
            }
        });
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            let asked = Instant::now();
            comp.must("focus");
            assert!(asked.elapsed() < Duration::from_secs(1), "no answer for {:?}", asked.elapsed());
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    // and the last of them counts, as does one it picks
    write((1024, 640));
    game.settles(&comp, "the last one written", true, screen.1, (0, 0, 1024, 640));
    game.pick("HEADLESS-1", (640, 400));
    game.covers(&comp, "640x400 picked", screen, (0, 0, 640, 400));
}

/// YGG-223: XWayland's list of who may connect, as the first X11 program finds it: this account, and root for programs started
/// as root with a password (pkexec), nobody else; and the list counts (access control is on).
#[test]
fn xwayland_lets_in_this_account_and_root_from_the_first_program_on() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::xproto::{AccessControl, Family};
    let _l = limit(60, "who may connect to XWayland");
    let (comp, display) = with_xwayland();
    let (conn, _) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let list = conn.list_hosts().unwrap().reply().unwrap();
    assert_eq!(list.mode, AccessControl::ENABLE);
    let mut hosts = vec![];
    for h in &list.hosts {
        assert_eq!(h.family, Family::SERVER_INTERPRETED);
        hosts.push(String::from_utf8_lossy(&h.address).trim_end_matches('\0').to_string());
    }
    hosts.sort();
    let me = std::process::Command::new("id").arg("-un").output().unwrap();
    let me = String::from_utf8(me.stdout).unwrap().trim().to_string();
    let mut wanted = [format!("localuser\0{me}"), "localuser\0root".into()];
    wanted.sort();
    assert_eq!(hosts, wanted, "{}", comp.log_tail(20));
}

/// A connection to the X display from another account: a process of that account connects the socket, which is what the X
/// server goes by, and it is used here. (The abstract socket, as programs try it first: the file one is this account's.)
fn connect_as(uid: u32, display: &str) -> Result<x11rb::rust_connection::RustConnection, x11rb::errors::ConnectError> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use x11rb::rust_connection::{DefaultStream, RustConnection};
    // SAFETY: a new socket, owned from here on
    let socket = unsafe { OwnedFd::from_raw_fd(libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0)) };
    // SAFETY: all zeros is an empty address
    let mut to: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    to.sun_family = libc::AF_UNIX as _;
    let name = format!("\0/tmp/.X11-unix/X{}", display.trim_start_matches(':'));
    for (to, from) in to.sun_path.iter_mut().zip(name.bytes()) {
        *to = from as _;
    }
    let (fd, len) = (socket.as_raw_fd(), std::mem::offset_of!(libc::sockaddr_un, sun_path) + name.len());
    let mut child = std::process::Command::new("true");
    // SAFETY: connect is async-signal-safe
    unsafe {
        child.uid(uid).pre_exec(move || match libc::connect(fd, (&raw const to).cast(), len as _) {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        })
    };
    assert!(child.status().unwrap_or_else(|e| panic!("connect as account {uid}: {e}")).success());
    RustConnection::connect_to_stream(DefaultStream::from_unix_stream(socket.into()).unwrap().0, 0)
}

/// YGG-223: a program of root's is let in and shows its window, also when it is the first X11 program, and another account's is
/// refused. The test runs itself again where it may be other accounts: as an account of its own when it is root (CI), else in a
/// user namespace with the accounts /etc/subuid gives this one. The compositor and XWayland run there too, not as root.
#[test]
fn a_program_of_roots_is_let_in_and_another_accounts_refused() {
    const INSIDE: &str = "YGGDRASIL_TEST_OTHER_ACCOUNTS";
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "root's programs and another account's");
    // SAFETY: getuid cannot fail
    let me = unsafe { libc::getuid() };
    if std::env::var_os(INSIDE).is_none() {
        let again = |args: &[&str]| {
            let (program, how) = match me {
                0 => {
                    ("setpriv", &["--reuid=nobody", "--regid=nobody", "--clear-groups", "--inh-caps=+setuid", "--ambient-caps=+setuid"][..])
                }
                _ => ("unshare", &["--map-current-user", "--map-auto", "--keep-caps"][..]),
            };
            let mut cmd = std::process::Command::new(program);
            cmd.args(how).arg(std::env::current_exe().unwrap()).args(args).env(INSIDE, "1").output()
        };
        if !again(&["--list"]).is_ok_and(|o| o.status.success()) {
            eprintln!("skipped: no other accounts to be (newuidmap and /etc/subuid, or root)");
            return;
        }
        let ran = again(&["--exact", "a_program_of_roots_is_let_in_and_another_accounts_refused", "--nocapture"]).unwrap();
        assert!(ran.status.success(), "{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
        return;
    }
    let (comp, display) = with_xwayland();
    let conn = connect_as(0, &display).unwrap_or_else(|e| panic!("root's program is refused: {e}\n{}", comp.log_tail(20)));
    match connect_as(1, &display) {
        Err(x11rb::errors::ConnectError::SetupFailed(_)) => {}
        Err(e) => panic!("another account's program: {e}"),
        Ok(_) => panic!("another account's program is let in"),
    }
    connect_as(me, &display).expect("this account's program is let in");
    let win = conn.generate_id().unwrap();
    let root = conn.setup().roots[0].root;
    conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"root\0test.root\0").unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window of root's program", |c| c.window("test.root").is_some_and(|w| w.size == (300, 200)));
}

/// The first X11 program is given the keyboard without being told before that it lost it (YGG-223's round): GLFW takes any lost
/// focus of a full screen window for one, and minimized it as it opened. The X server starts with the focus on what is under
/// the pointer, and told the first window the end of that.
#[test]
fn the_first_x11_program_is_given_the_keyboard_without_losing_it_first() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::{xproto::NotifyDetail, Event};
    let _l = limit(60, "the first X11 program's focus");
    let (comp, display) = with_xwayland();
    comp.must("pointer 320 240");
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let win = conn.generate_id().unwrap();
    let hears = CreateWindowAux::new().event_mask(EventMask::FOCUS_CHANGE);
    conn.create_window(0, win, root, 0, 0, 640, 480, 0, WindowClass::INPUT_OUTPUT, 0, &hears).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"first\0First\0").unwrap();
    let full = atom(b"_NET_WM_STATE_FULLSCREEN");
    conn.change_property32(PropMode::REPLACE, win, atom(b"_NET_WM_STATE"), AtomEnum::ATOM, &[full]).unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    comp.wait(10, "the window has the keyboard", |c| c.focus().contains("First"));
    let start = Instant::now();
    let mut told = vec![];
    while !told.contains(&"in") {
        assert!(start.elapsed() < Duration::from_secs(10), "the focus: {told:?}");
        match conn.poll_for_event().unwrap() {
            Some(Event::FocusIn(_)) => told.push("in"),
            Some(Event::FocusOut(e)) => told.push(if e.detail == NotifyDetail::POINTER { "out, of the pointer's window" } else { "out" }),
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    assert_eq!(told, ["in"]);
}

// ------------------------------------------------------------------ the X server's order of the windows (YGG-609)

/// The X server's side of the windows, asked on a connection of its own.
struct Stacked {
    conn: x11rb::rust_connection::RustConnection,
    root: u32,
}

impl Stacked {
    fn new(display: &str) -> Stacked {
        let (conn, screen) = x11rb::connect(Some(display)).expect("connect to XWayland");
        let root = conn.setup().roots[screen].root;
        Stacked { conn, root }
    }

    fn class(&self, win: u32) -> Option<String> {
        let class = self.conn.get_property(false, win, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64).unwrap().reply().ok()?.value;
        class.split(|c| *c == 0).nth(1).filter(|c| !c.is_empty()).map(|c| String::from_utf8_lossy(c).into_owned())
    }

    /// The program's window that this child of the root is, or has in it (its frame), and its class.
    fn program(&self, top: u32) -> Option<(u32, String)> {
        let children = self.conn.query_tree(top).unwrap().reply().ok()?.children;
        std::iter::once(top).chain(children).find_map(|w| Some((w, self.class(w)?)))
    }

    /// The windows on the X screen as the X server stacks them, from the back; those the pointer passes over in brackets. And
    /// whether the program places that one itself (override-redirect).
    fn windows(&self) -> Vec<(String, bool)> {
        use x11rb::protocol::{shape::ConnectionExt as _, shape::SK, xproto::MapState};
        let tops = self.conn.query_tree(self.root).unwrap().reply().unwrap().children;
        let there = tops.into_iter().filter_map(|top| {
            let (win, class) = self.program(top)?;
            let is = |w: u32| self.conn.get_window_attributes(w).unwrap().reply().ok();
            let (shown, itself) = (is(top)?.map_state == MapState::VIEWABLE, is(win)?.override_redirect);
            let input = self.conn.shape_get_rectangles(top, SK::INPUT).unwrap().reply().ok()?.rectangles;
            shown.then(|| (if input.is_empty() { format!("({class})") } else { class }, itself))
        });
        there.collect()
    }

    /// The windows a list on the root names (_NET_CLIENT_LIST).
    fn listed(&self, list: &str) -> Vec<String> {
        let list = self.conn.intern_atom(false, list.as_bytes()).unwrap().reply().unwrap().atom;
        let list = self.conn.get_property(false, self.root, list, AtomEnum::WINDOW, 0, 1024).unwrap().reply().unwrap();
        list.value32().unwrap().map(|w| self.class(w).unwrap_or_else(|| format!("window {w}"))).collect()
    }

    /// The program the X server finds at a place on its screen, as one looks for the window to drop something on.
    fn at(&self, x: i16, y: i16) -> Option<String> {
        let top = self.conn.translate_coordinates(self.root, self.root, x, y).unwrap().reply().unwrap().child;
        (top != x11rb::NONE).then(|| self.program(top)).flatten().map(|(_, class)| class)
    }

    /// Soon the X server has the windows stacked so: those on show as the compositor lists them too, which is as they are drawn,
    /// and `pop_ups`, which it does not list, in front. The lists of the window manager say the same of the windows it manages.
    fn is(&self, comp: &Compositor, what: &str, want: &[&str], pop_ups: &[&str]) {
        let start = Instant::now();
        loop {
            let (now, itself): (Vec<String>, Vec<bool>) = self.windows().into_iter().unzip();
            let managed: Vec<String> =
                now.iter().zip(itself).filter(|(_, itself)| !itself).map(|(w, _)| w.trim_matches(['(', ')']).to_string()).collect();
            let here: u32 = comp.must("workspace")[0].parse().unwrap();
            let shown = |w: &WinInfo| w.workspace == here && !w.has("minimized");
            let drawn: Vec<String> =
                comp.windows().into_iter().filter(shown).map(|w| w.app_id).chain(pop_ups.iter().map(|p| p.to_string())).collect();
            let on_show: Vec<&String> = now.iter().filter(|w| !w.starts_with('(')).collect();
            let (stacking, mut opened, mut all) =
                (self.listed("_NET_CLIENT_LIST_STACKING"), self.listed("_NET_CLIENT_LIST"), managed.clone());
            opened.sort();
            all.sort();
            if now == want && on_show == drawn.iter().collect::<Vec<_>>() && stacking == managed && opened == all {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{what}: the X server has {now:?}, wanted {want:?}; drawn {drawn:?}; _NET_CLIENT_LIST_STACKING {stacking:?}, _NET_CLIENT_LIST \
                 {opened:?}\n{}",
                comp.log_tail(20)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A window of its own class that is at a place (an X11 one that a program draws grey).
fn placed(comp: &Compositor, display: &str, class: &str, (x, y, w, h): Rect) -> Game {
    let g = Game::open(comp, display, class, (w as u16, h as u16));
    comp.must(&format!("place {} {x} {y} {w} {h}", client_of(comp, class)));
    g.settles(comp, "as it is placed", false, (x, y, w, h), (x, y, w, h));
    g
}

/// An X11 menu, tooltip or the like (`kind`: _NET_WM_WINDOW_TYPE) at a place: one that places itself (override-redirect), or one
/// that goes through the window manager.
fn pop_up(comp: &Compositor, display: &str, class: &str, kind: &str, itself: bool, (x, y, w, h): Rect) -> Game {
    let g = Game::new(display, class, (w as u16, h as u16));
    let (list, kind) = (g.atom("_NET_WM_WINDOW_TYPE"), g.atom(&format!("_NET_WM_WINDOW_TYPE_{kind}")));
    g.conn.change_property32(PropMode::REPLACE, g.win, list, AtomEnum::ATOM, &[kind]).unwrap();
    g.places_itself(itself);
    g.conn.configure_window(g.win, &ConfigureWindowAux::new().x(x).y(y)).unwrap();
    g.map();
    let grey = |c: &Compositor| c.screenshot("HEADLESS-1").count((x, y, w, h), (0x80, 0x80, 0x80)) == (w * h) as usize;
    comp.wait(10, "the pop-up drawn", grey);
    g
}

/// XWayland gives the pointer to the topmost X11 window of its own stacking order, whatever surface it was sent to, and programs
/// read that order and the window manager's lists. After every change that order is the one drawn, with what is out of sight below
/// the rest and passed over; a menu that places itself is in neither list.
#[test]
fn the_x_server_stacks_the_windows_as_they_are_drawn() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "the X server's order of the windows");
    let (comp, display) = with_xwayland_on(&["--output", "1000x700", "--output", "800x600"], |_| {});
    let x = Stacked::new(&display);
    let [a, _b, c] = ["Aa", "Bb", "Cc"].map(|class| Game::open(&comp, &display, class, (300, 200)));
    let [ida, idb, idc] = ["Aa", "Bb", "Cc"].map(|class| client_of(&comp, class));
    let after = |what: &str, cmd: String, want: &[&str]| {
        comp.must(&cmd);
        let pop_ups: Vec<&str> = want.iter().copied().filter(|w| ["Menu", "Note"].contains(w)).collect();
        x.is(&comp, what, want, &pop_ups);
    };
    x.is(&comp, "opened", &["Aa", "Bb", "Cc"], &[]);
    after("raised", format!("activate {ida}"), &["Bb", "Cc", "Aa"]);
    after("minimized", format!("minimize {idc}"), &["(Cc)", "Bb", "Aa"]);
    after("back from minimized", format!("activate {idc}"), &["Bb", "Aa", "Cc"]);
    after("sent to another workspace", format!("send {idb} 2"), &["(Bb)", "Aa", "Cc"]);
    after("on another workspace", "workspace 2".into(), &["(Aa)", "(Cc)", "Bb"]);
    after("minimized on another workspace", format!("minimize {idb}"), &["(Aa)", "(Cc)", "(Bb)"]);
    after("on the first workspace again", "workspace 1".into(), &["(Bb)", "Aa", "Cc"]);
    after("maximized", format!("maximize {ida} on"), &["(Bb)", "Aa", "Cc"]);
    after("no longer maximized", format!("maximize {ida} off"), &["(Bb)", "Aa", "Cc"]);
    after("on the other screen", format!("place {idc} 1200 100 300 200"), &["(Bb)", "Aa", "Cc"]);
    after("at another scale", "scale HEADLESS-1 1.5".into(), &["(Bb)", "Aa", "Cc"]);

    a.full_screen(true);
    comp.wait(10, "the window full screen", |c| c.window("Aa").is_some_and(|w| w.has("fullscreen")));
    x.is(&comp, "full screen behind another", &["(Bb)", "Aa", "Cc"], &[]);
    after("full screen in front", format!("activate {ida}"), &["(Bb)", "Cc", "Aa"]);
    a.full_screen(false);
    comp.wait(10, "the window no longer full screen", |c| c.window("Aa").is_some_and(|w| !w.has("fullscreen")));

    // a program asks for another place in the order: it is the compositor's to say (it is told its place again)
    c.told();
    for mode in [StackMode::ABOVE, StackMode::BELOW] {
        c.conn.configure_window(c.win, &ConfigureWindowAux::new().stack_mode(mode)).unwrap();
        c.conn.flush().unwrap();
        comp.wait(10, "the program answered", |_| !c.told().is_empty());
    }
    let above = [1, c.atom("_NET_WM_STATE_ABOVE"), 0, 1, 0];
    c.ask(x11rb::protocol::xproto::ClientMessageEvent::new(32, c.win, c.atom("_NET_WM_STATE"), above));
    x.is(&comp, "a program asked to be in front", &["(Bb)", "Cc", "Aa"], &[]);

    // a dialog comes with its window
    let _dialog = open_x11(
        &display,
        Ask {
            class: b"dlg\0Dd\0",
            rgb: 0xff,
            size: (100, 80),
            states: &[],
            kind: Some(b"_NET_WM_WINDOW_TYPE_DIALOG"),
            parent: Some(c.win),
            pid: None,
        },
    );
    x.is(&comp, "a dialog", &["(Bb)", "Cc", "Aa", "Dd"], &[]);
    after("a window over the dialog of another", format!("activate {ida}"), &["(Bb)", "Cc", "Dd", "Aa"]);
    after("a window raised with its dialog", format!("activate {idc}"), &["(Bb)", "Aa", "Cc", "Dd"]);

    // menus lie over all of them, whatever opens or is raised after they came
    comp.must("scale HEADLESS-1 1");
    let menu = pop_up(&comp, &display, "Menu", "MENU", true, (20, 500, 100, 80));
    let note = pop_up(&comp, &display, "Note", "NOTIFICATION", false, (200, 500, 100, 80));
    x.is(&comp, "two pop-ups", &["(Bb)", "Aa", "Cc", "Dd", "Menu", "Note"], &["Menu", "Note"]);
    after("raised under them", format!("activate {ida}"), &["(Bb)", "Cc", "Dd", "Aa", "Menu", "Note"]);
    let e = Game::open(&comp, &display, "Ee", (300, 200));
    x.is(&comp, "opened under them", &["(Bb)", "Cc", "Dd", "Aa", "Ee", "Menu", "Note"], &["Menu", "Note"]);
    drop(menu);
    x.is(&comp, "one of them gone", &["(Bb)", "Cc", "Dd", "Aa", "Ee", "Note"], &["Note"]);
    drop(note);

    // the lock shows none of them, and they are as they were
    let mut lock = Locker::ask(&comp);
    (0..2).for_each(|i| lock.draw(i, 0xffff0000));
    lock.until_told();
    x.is(&comp, "locked", &["(Bb)", "Cc", "Dd", "Aa", "Ee"], &[]);
    lock.unlock(&comp);
    drop(e);
    x.is(&comp, "unlocked, and one of them closed", &["(Bb)", "Cc", "Dd", "Aa"], &[]);
}

/// The same on a workspace that tiles: a window that opens among the others, one that is floated and one that is left.
#[test]
fn the_x_server_stacks_tiled_windows_as_they_are_drawn() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "the X server's order of tiled windows");
    let (comp, display) = with_xwayland_on(&["--size", "1000x700"], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/workspaces.conf"), "default = tiling\n").unwrap();
    });
    let x = Stacked::new(&display);
    let _windows = ["Aa", "Bb", "Cc"].map(|class| Game::open(&comp, &display, class, (300, 200)));
    comp.wait(10, "the windows tiled", |c| c.windows().iter().all(|w| w.has("tiled")));
    x.is(&comp, "tiled", &["Aa", "Bb", "Cc"], &[]);
    let [ida, idb] = ["Aa", "Bb"].map(|class| client_of(&comp, class));
    for (what, cmd, want) in [
        ("raised", format!("activate {ida}"), ["Bb", "Cc", "Aa"]),
        ("floated", format!("place {idb} 200 150 400 300"), ["Bb", "Cc", "Aa"]),
        ("the floating one raised", format!("activate {idb}"), ["Cc", "Aa", "Bb"]),
        ("a tiled one minimized", format!("minimize {ida}"), ["(Aa)", "Cc", "Bb"]),
    ] {
        comp.must(&cmd);
        x.is(&comp, what, &want, &[]);
    }
}

/// An X11 window that is out of sight (minimized, from the start too, on another workspace, or sent there) hears nothing of the
/// mouse or of a finger over the window under it, which is not the active one: before, it got every movement and every turn of the
/// wheel, and now and then a click. Nor does a program find it that looks for the window at a place, to drop something on it.
#[test]
fn a_window_out_of_sight_gets_nothing_meant_for_the_one_under_it() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "an X11 window out of sight");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = Stacked::new(&display);
    let under = placed(&comp, &display, "Under", (100, 100, 400, 300));
    let active = placed(&comp, &display, "Active", (600, 100, 300, 300));
    let over = placed(&comp, &display, "Over", (120, 120, 400, 300));
    let [id_active, id_over] = ["Active", "Over"].map(|class| client_of(&comp, class));
    let heard = |g: &Game| std::iter::from_fn(|| g.heard()).collect::<Vec<_>>();
    // what the window under it hears of one thing: this, once, and the one out of sight nothing
    let hears = |what: &str, out_of_sight: &Game, cmds: &[&str], want: Heard| {
        cmds.iter().for_each(|cmd| drop(comp.must(cmd)));
        under.will_hear(&comp, what, want);
        assert_eq!(heard(out_of_sight), [], "{what}: heard by the window out of sight");
    };
    let watch = |how: &str, over: &Game| {
        comp.must(&format!("activate {id_active}"));
        // (the first turn of the wheel right after the change)
        comp.must("pointer 300 200");
        comp.must("wheel 1");
        under.will_hear(&comp, &format!("{how}, the wheel"), Heard::Pressed(200, 100));
        // (the end of what it heard while it was in sight may still come, a movement; no more of them now)
        assert!(!heard(over).iter().any(|h| matches!(h, Heard::Pressed(..))), "{how}, the wheel heard by the window out of sight");
        for i in 1..10 {
            hears(&format!("{how}, moved"), over, &[&format!("pointer {} 210", 300 + i)], Heard::Moved(200 + i, 110));
            hears(&format!("{how}, the wheel"), over, &["wheel 1"], Heard::Pressed(200 + i, 110));
        }
        assert_eq!(x.at(300, 200).as_deref(), Some("Under"), "{how}: the program at that place");
        // dragged from the active window to there: that one hears the mouse as long as its button is down, and then
        comp.must("pointer 700 200");
        comp.must("press");
        comp.must("pointer 320 220");
        active.will_hear(&comp, &format!("{how}, dragged"), Heard::Moved(-280, 120));
        assert_eq!((heard(&under), heard(over)), (vec![], vec![]), "{how}, dragged: heard by another");
        hears(&format!("{how}, let go"), over, &["release"], Heard::Moved(220, 120));
        comp.must("touch-down 0 340 240");
        let (who, at) = presses(&comp, &format!("{how}, a finger"), &[&under, &active, over]);
        assert!(who == "Under" && by_a_finger(at, (240, 140)), "{how}, a finger heard by {who} at {at:?}");
        comp.must("touch-up 0");
        comp.must(&format!("activate {id_active}"));
        hears(&format!("{how}, clicked"), over, &["pointer 350 250", "click"], Heard::Pressed(250, 150));
    };
    comp.must(&format!("minimize {id_over}"));
    watch("minimized", &over);
    comp.must(&format!("activate {id_over}"));
    comp.must("pointer 300 200");
    over.will_hear(&comp, "back in sight", Heard::Moved(180, 80));
    comp.must(&format!("send {id_over} 2"));
    watch("sent to another workspace", &over);
    comp.must("workspace 2");
    comp.must("pointer 300 200");
    over.will_hear(&comp, "on its workspace", Heard::Moved(180, 80));
    comp.must("workspace 1");
    watch("on another workspace", &over);

    // one that starts minimized has never been in sight
    let iconic = Game::new(&display, "Iconic", (1000, 600));
    iconic.starts_minimized();
    iconic.map();
    comp.wait(10, "the window listed minimized", |c| c.window("Iconic").is_some_and(|w| w.has("minimized")));
    x.is(&comp, "minimized from the start", &["(Over)", "(Iconic)", "Active", "Under"], &[]);
    watch("minimized from the start", &iconic);
    x.is(&comp, "both out of sight", &["(Over)", "(Iconic)", "Active", "Under"], &[]);
}

/// Two windows that come into sight at once, on a workspace that is shown with the one raised that was behind: the other one, which is
/// behind it now, hears nothing of the mouse that rests where both are.
#[test]
fn a_window_that_comes_into_sight_behind_another_hears_nothing_of_the_mouse() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "two windows that come into sight");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = Stacked::new(&display);
    let [here, one, two] = ["Here", "One", "Two"].map(|class| placed(&comp, &display, class, (100, 100, 400, 300)));
    let [id_one, id_two] = ["One", "Two"].map(|class| client_of(&comp, class));
    [&id_one, &id_two].iter().for_each(|id| drop(comp.must(&format!("send {id} 2"))));
    comp.must("pointer 300 300");
    for (id, front, behind) in [(&id_one, &one, &two), (&id_two, &two, &one), (&id_one, &one, &two)] {
        comp.must("workspace 1");
        here.will_hear(&comp, "the window on the first workspace", Heard::Moved(200, 200));
        while front.heard().or(behind.heard()).is_some() {}
        comp.must(&format!("activate {id}"));
        x.is(&comp, "the second workspace", &["(Here)", &behind.class, &front.class], &[]);
        front.will_hear(&comp, "the window raised", Heard::Moved(200, 200));
        behind.conn.get_input_focus().unwrap().reply().unwrap();
        assert_eq!(behind.heard(), None, "heard by the window behind it");
    }
}

/// A window that opens takes the mouse from no other one than those it is drawn over. The X server has a new window at 0,0 first, or
/// wherever its program made it, and before it was in front there until it was drawn at its place: the window under the mouse heard
/// it leave and come back. Nor does one that starts minimized, which is never drawn.
#[test]
fn a_window_that_opens_elsewhere_leaves_the_mouse_where_it_is() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a window that opens beside the mouse");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let under = placed(&comp, &display, "Under", (0, 0, 300, 300));
    comp.must("pointer 50 50");
    comp.must("click");
    // (nothing of the mouse's coming in is still to be heard then)
    under.will_hear(&comp, "the click there", Heard::Pressed(50, 50));
    for i in 0..10 {
        let class = format!("Other{i}");
        let _other = Game::open(&comp, &display, &class, (200, 200));
        let at = comp.window(&class).unwrap().at;
        assert!(at.0 > 50 && at.1 > 50, "opened under the mouse: {at:?}");
        under.conn.get_input_focus().unwrap().reply().unwrap();
        assert_eq!(under.heard(), None, "as {class} opened");
    }
    // one over all of the screen that starts minimized
    let iconic = Game::new(&display, "Iconic", (1000, 600));
    iconic.starts_minimized();
    iconic.map();
    comp.wait(10, "the window listed minimized", |c| c.window("Iconic").is_some_and(|w| w.has("minimized")));
    Stacked::new(&display).is(&comp, "one opened minimized", &["(Iconic)", "Under"], &[]);
    under.conn.get_input_focus().unwrap().reply().unwrap();
    assert_eq!(under.heard(), None, "as one opened minimized");
}

/// An X11 pop-up lies over every window, one that is clicked after it came too, and one that opens after it: it hears the mouse and
/// a finger there. Before, the X server had such a window in front of it and gave it all of that.
#[test]
fn a_pop_up_over_a_window_raised_after_it_came_is_the_one_that_hears_the_mouse() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(180, "an X11 pop-up over a window raised after it");
    for (kind, itself) in ["NOTIFICATION", "MENU", "TOOLTIP", "SPLASH"].into_iter().flat_map(|kind| [(kind, false), (kind, true)]) {
        let what = format!("{kind}, {}", if itself { "which places itself" } else { "through the window manager" });
        let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
        let a = placed(&comp, &display, "Aa", (100, 100, 400, 300));
        let b = placed(&comp, &display, "Bb", (600, 100, 300, 300));
        let pop = pop_up(&comp, &display, "Pop", kind, itself, (300, 200, 150, 120));
        for (x, y) in [(700, 300), (150, 150)] {
            comp.must(&format!("pointer {x} {y}"));
            comp.must("click");
        }
        a.will_hear(&comp, "the window clicked", Heard::Pressed(50, 50));
        // (over nothing: the next one opens somewhere else than it is placed)
        comp.must("pointer 50 550");
        let c = placed(&comp, &display, "Cc", (320, 220, 300, 300));
        for (cmds, want) in [
            (&["pointer 350 250"][..], Heard::Moved(50, 50)),
            (&["wheel 1"], Heard::Pressed(50, 50)),
            (&["pointer 360 260", "click"], Heard::Pressed(60, 60)),
            (&["pointer 370 270", "click right"], Heard::Pressed(70, 70)),
        ] {
            [&a, &b, &c].into_iter().for_each(|g| while g.heard().is_some() {});
            cmds.iter().for_each(|cmd| drop(comp.must(cmd)));
            pop.will_hear(&comp, &format!("{what}: {cmds:?}"), want);
            for g in [&a, &b, &c] {
                assert_eq!(g.heard(), None, "{what}: {cmds:?} heard by {}", g.class);
            }
        }
        comp.must("touch-down 0 380 280");
        let (who, at) = presses(&comp, &format!("{what}: a finger"), &[&a, &b, &c, &pop]);
        assert!(who == "Pop" && by_a_finger(at, (80, 80)), "{what}: a finger heard by {who} at {at:?}");
    }
}

/// A window that its program makes a menu (override-redirect) only after the compositor has heard of it, then moves and shows, is
/// drawn where it was moved to: before, the move was taken for one of a window that the compositor places, and it was drawn at 0,0.
#[test]
fn a_window_made_a_menu_later_is_drawn_at_its_place() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a window made a menu later");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let menu = Game::new(&display, "Menu", (150, 120));
    // (the window manager listens to each window it hears of)
    comp.wait(10, "the compositor to hear of the window", |_| {
        let known = menu.conn.get_window_attributes(menu.win).unwrap().reply().unwrap().all_event_masks;
        known.contains(EventMask::PROPERTY_CHANGE)
    });
    menu.places_itself(true);
    menu.conn.configure_window(menu.win, &ConfigureWindowAux::new().x(300).y(200)).unwrap();
    menu.map();
    comp.wait(10, "the menu at its place", |c| c.screenshot("HEADLESS-1").count((300, 200, 150, 120), (0x80, 0x80, 0x80)) == 150 * 120);
}

/// A program makes a window that is already shown one that places itself (override-redirect, as Tk does) and gives it another size: it
/// stays where it is, managed, also when the program takes that back. Before, the place the X server names then, the one in our frame,
/// was taken for one on the screen, and the window heard the clicks at 0,0. Shown again, it is a menu, where it was moved to meanwhile.
#[test]
fn a_shown_window_made_a_menu_and_resized_stays_where_it_is() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a shown window made a menu");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let behind = placed(&comp, &display, "Behind", (20, 40, 260, 260));
    let window = placed(&comp, &display, "Window", (500, 200, 300, 200));
    let resize = |w: u32, h: u32, title: &str| {
        window.conn.configure_window(window.win, &ConfigureWindowAux::new().width(w).height(h)).unwrap();
        // (the compositor reads the new title after the size)
        window.conn.change_property8(PropMode::REPLACE, window.win, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes()).unwrap();
        window.conn.flush().unwrap();
        comp.wait(10, "the new title", |c| c.window("Window").is_some_and(|w| w.title == title));
    };
    let each_its_own = |what: &str| {
        for (g, at, want) in [(&window, "600 300", Heard::Pressed(100, 100)), (&behind, "120 160", Heard::Pressed(100, 120))] {
            while behind.heard().or(window.heard()).is_some() {}
            comp.must(&format!("pointer {at}"));
            comp.must("click");
            g.will_hear(&comp, what, want);
            let other = if g.class == "Window" { &behind } else { &window };
            assert!(!std::iter::from_fn(|| other.heard()).any(|h| matches!(h, Heard::Pressed(..))), "{what}: heard by {} too", other.class);
            comp.wait(10, "the keyboard with the window clicked", |c| c.focus().contains(&g.class));
        }
    };
    window.places_itself(true);
    resize(320, 220, "Resized");
    each_its_own("made one that places itself");
    window.places_itself(false);
    resize(340, 240, "Taken back");
    window.settles(&comp, "taken back", false, (500, 200, 340, 240), (500, 200, 340, 240));
    each_its_own("taken back");
    window.places_itself(true);
    window.conn.unmap_window(window.win).unwrap();
    window.conn.flush().unwrap();
    comp.wait(10, "the window gone", |c| c.window("Window").is_none());
    window.conn.configure_window(window.win, &ConfigureWindowAux::new().x(400).y(300).width(150).height(120)).unwrap();
    window.map();
    comp.wait(10, "the menu at its place", |c| c.screenshot("HEADLESS-1").count((400, 300, 150, 120), (0x80, 0x80, 0x80)) == 150 * 120);
    while window.heard().is_some() {}
    comp.must("pointer 450 350");
    comp.must("click");
    window.will_hear(&comp, "the menu", Heard::Pressed(50, 50));
    assert!(comp.focus().contains("Behind") && comp.window("Window").is_none(), "the menu taken for a window");
}

/// The same as the window is only being shown and the compositor has not looked yet: it is a window like any other. Before, it was one
/// and a menu as well, and a click on it left the keyboard where it was.
#[test]
fn a_window_made_a_menu_as_it_is_shown_is_drawn_once() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a window made a menu as it is shown");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let behind = placed(&comp, &display, "Behind", (20, 40, 260, 260));
    let window = Game::new(&display, "Window", (300, 200));
    comp.wait(10, "the compositor to hear of the window", |_| {
        let known = window.conn.get_window_attributes(window.win).unwrap().reply().unwrap().all_event_masks;
        known.contains(EventMask::PROPERTY_CHANGE)
    });
    while_stopped(comp.child.id(), || {
        window.map();
        window.places_itself(true);
        window.conn.configure_window(window.win, &ConfigureWindowAux::new().x(30).y(300).width(320).height(220)).unwrap();
        window.conn.get_input_focus().unwrap().reply().unwrap();
    });
    comp.wait(10, "the window", |c| in_front(c, "Window", (0x80, 0x80, 0x80)));
    comp.must(&format!("place {} 500 200 300 200", client_of(&comp, "Window")));
    window.settles(&comp, "placed", false, (500, 200, 300, 200), (500, 200, 300, 200));
    comp.must(&format!("activate {}", client_of(&comp, "Behind")));
    comp.must("pointer 600 300");
    comp.must("click");
    window.will_hear(&comp, "a click", Heard::Pressed(100, 100));
    comp.wait(10, "the keyboard with the window clicked", |c| c.focus().contains("Window"));
    while behind.heard().is_some() {}
    comp.must("pointer 120 160");
    comp.must("click");
    behind.will_hear(&comp, "a click beside it", Heard::Pressed(100, 120));
}

/// A program hides its window, makes it a menu and shows it again before the compositor has looked, as Tk's own way to do it does:
/// the menu is there, where it was or where the program has moved it, and hears the clicks. Before, the window manager hid it again
/// as it gave it back to its program, for good.
#[test]
fn a_window_shown_again_as_a_menu_at_once_is_there() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a window shown again as a menu at once");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = Stacked::new(&display);
    let _behind = placed(&comp, &display, "Behind", (100, 50, 300, 200));
    // (X11 programs count in the screen's pixels, the desktop in points: the window is at 200,100 of its 1000x600, 150x100 big)
    for (scale, moved) in [(1, None), (1, Some((40, 300))), (2, None), (2, Some((40, 300)))] {
        comp.must(&format!("scale HEADLESS-1 {scale}"));
        let class = format!("Window{scale}{}", moved.is_some());
        let window = Game::new(&display, &class, (150, 100));
        window.map();
        comp.wait(10, "the window", |c| c.window(&class).is_some());
        let place = format!("place {} {} {} {} {}", client_of(&comp, &class), 200 / scale, 100 / scale, 150 / scale, 100 / scale);
        // (it is listed a moment before XWayland has made its surface)
        comp.wait(10, "the window placed", |c| c.ctl(&place).is_ok());
        comp.wait(10, "the window at its place", |_| window.x_window() == (200, 100, 150, 100));
        while_stopped(comp.child.id(), || {
            window.conn.unmap_window(window.win).unwrap();
            window.places_itself(true);
            if let Some((x, y)) = moved {
                window.conn.configure_window(window.win, &ConfigureWindowAux::new().x(x).y(y)).unwrap();
            }
            window.map();
            window.conn.get_input_focus().unwrap().reply().unwrap();
        });
        let (left, top) = moved.unwrap_or((200, 100));
        x.is(&comp, "a menu now", &["Behind", &class], &[&class]);
        let drawn = |c: &Compositor| c.screenshot("HEADLESS-1").count((left, top, 150, 100), (0x80, 0x80, 0x80)) == 150 * 100;
        comp.wait(10, "the menu at its place", drawn);
        assert_eq!(window.x_window(), (left, top, 150, 100), "for the X server, at scale {scale}");
        while window.heard().is_some() {}
        comp.must(&format!("pointer {} {}", (left + 100) / scale, (top + 80) / scale));
        comp.must("click");
        window.will_hear(&comp, "the menu", Heard::Pressed(100, 80));
    }
}

/// Menus stack themselves: one that a program brings forward is drawn in front of the others, as the X server has it, which gives
/// it the mouse there; and one that was made before another is behind it, also when it is shown after it.
#[test]
fn an_x11_menu_that_brings_itself_forward_is_drawn_in_front() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 menu in front of another");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = Stacked::new(&display);
    let _window = placed(&comp, &display, "Window", (100, 100, 400, 300));
    let red = |m: &Game| {
        m.conn
            .change_window_attributes(m.win, &x11rb::protocol::xproto::ChangeWindowAttributesAux::new().background_pixel(0xff0000))
            .unwrap();
        m.conn.clear_area(false, m.win, 0, 0, 0, 0).unwrap();
        m.conn.flush().unwrap();
    };
    let one = pop_up(&comp, &display, "One", "MENU", true, (200, 200, 150, 120));
    red(&one);
    let two = pop_up(&comp, &display, "Two", "MENU", true, (250, 250, 150, 120));
    let both = |c: &Compositor| {
        let pic = c.screenshot("HEADLESS-1");
        [(0xff, 0, 0), (0x80, 0x80, 0x80)].map(|rgb| pic.count((250, 250, 100, 70), rgb) == 100 * 70)
    };
    comp.wait(10, "the second menu in front", |c| both(c) == [false, true]);
    for (menu, mode, drawn, stacked) in [
        (&one, StackMode::ABOVE, [true, false], ["Window", "Two", "One"]),
        (&one, StackMode::BELOW, [false, true], ["Window", "One", "Two"]),
        (&two, StackMode::BELOW, [true, false], ["Window", "Two", "One"]),
    ] {
        menu.conn.configure_window(menu.win, &ConfigureWindowAux::new().stack_mode(mode)).unwrap();
        menu.conn.flush().unwrap();
        comp.wait(10, "the menu that is in front now", |c| both(c) == drawn);
        x.is(&comp, "the menus", &stacked, &stacked[1..]);
        let (front, behind) = if drawn[0] { (&one, &two) } else { (&two, &one) };
        while behind.heard().is_some() {}
        comp.must("pointer 300 290");
        comp.must("click");
        front.will_hear(&comp, "the menu in front", if drawn[0] { Heard::Pressed(100, 90) } else { Heard::Pressed(50, 40) });
        assert_eq!(behind.heard(), None, "the menu behind it");
    }
    // the last one goes behind everything: it is drawn in front of the windows all the same
    drop(two);
    let _other = placed(&comp, &display, "Other", (600, 40, 200, 150));
    x.is(&comp, "one menu", &["Window", "Other", "One"], &["One"]);
    while one.heard().is_some() {}
    one.conn.configure_window(one.win, &ConfigureWindowAux::new().stack_mode(StackMode::BELOW)).unwrap();
    one.conn.get_input_focus().unwrap().reply().unwrap();
    x.is(&comp, "the menu behind everything", &["Window", "Other", "One"], &["One"]);
    // both windows are moved, though the menu alone would be less: its program hears of its own doing only
    let moved = std::iter::from_fn(|| one.conn.poll_for_event().unwrap());
    let moved = moved.filter(|e| matches!(e, x11rb::protocol::Event::ConfigureNotify(_))).count();
    assert_eq!(moved, 1, "how often the menu was moved in the order");
    // one that was made before another one and is shown after it stays behind it
    let early = Game::new(&display, "Early", (150, 120));
    early.places_itself(true);
    early.conn.configure_window(early.win, &ConfigureWindowAux::new().x(600).y(300)).unwrap();
    early.conn.get_input_focus().unwrap().reply().unwrap();
    let _late = pop_up(&comp, &display, "Late", "MENU", true, (550, 250, 150, 120));
    early.map();
    comp.wait(10, "the early menu drawn", |c| c.screenshot("HEADLESS-1").count((700, 370, 50, 50), (0x80, 0x80, 0x80)) == 50 * 50);
    x.is(&comp, "a menu shown late", &["Window", "Other", "One", "Early", "Late"], &["One", "Early", "Late"]);
    red(&early);
    comp.wait(10, "the early menu red", |c| c.screenshot("HEADLESS-1").count((700, 370, 50, 50), (0xff, 0, 0)) == 50 * 50);
    let grey = comp.screenshot("HEADLESS-1").count((600, 300, 100, 70), (0x80, 0x80, 0x80));
    assert_eq!(grey, 100 * 70, "the later menu's pixels where both are");
}

/// A click through an X11 pop-up that lets clicks through there (a notification over a game, the shadow of a menu) is one on the
/// window behind it, which comes to the front with the keyboard, and at once.
#[test]
fn a_click_through_an_x11_pop_up_raises_the_window_behind_it() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::{shape::ConnectionExt as _, shape::SK, shape::SO, xproto::ClipOrdering};
    let _l = limit(60, "a click through an X11 pop-up");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let a = placed(&comp, &display, "Aa", (100, 100, 400, 300));
    let _b = placed(&comp, &display, "Bb", (450, 150, 400, 300));
    let pop = pop_up(&comp, &display, "Pop", "NOTIFICATION", true, (200, 200, 200, 100));
    // its right half takes clicks
    let half = Rectangle { x: 100, y: 0, width: 100, height: 100 };
    pop.conn.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, pop.win, 0, 0, &[half]).unwrap();
    pop.conn.get_input_focus().unwrap().reply().unwrap();
    comp.must("pointer 350 250");
    comp.must("click");
    pop.will_hear(&comp, "on the pop-up", Heard::Pressed(150, 50));
    assert!(comp.focus().contains("Bb"), "the keyboard left where it was: {}", comp.focus());
    let from = comp.log_len();
    comp.must("pointer 250 250");
    comp.must("click");
    a.will_hear(&comp, "through the pop-up", Heard::Pressed(150, 150));
    assert_eq!(pop.heard(), None, "the pop-up hears it as well");
    // (the pop-up is there for good: to wait for it to go would be in vain each time)
    assert!(!waited_out(&comp, from), "the click waited\n{}", comp.log_tail(20));
    comp.wait(10, "the window behind in front, with the keyboard", |c| {
        c.focus().contains("Aa") && c.windows().last().is_some_and(|w| w.app_id == "Aa")
    });
}

/// The X server is told of the order only what changed: one move for a window that is raised, nothing for one that is in front, and
/// nothing while the mouse moves, clicks and turns its wheel. A window that goes out of sight is not told that anything happened to
/// it but that it is hidden: it stays where it is on the X screen, and what its program goes on drawing is in its preview.
#[test]
fn the_x_server_is_told_of_the_order_only_what_changed() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::{shape::ConnectionExt as _, xproto::ChangeWindowAttributesAux, Event};
    let _l = limit(60, "what the X server is told of the order");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let programs = ["Aa", "Bb", "Cc", "Dd", "Ee"].map(|class| Game::open(&comp, &display, class, (300, 200)));
    let x = Stacked::new(&display);
    x.is(&comp, "opened", &["Aa", "Bb", "Cc", "Dd", "Ee"], &[]);
    let hears = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE);
    x.conn.change_window_attributes(x.root, &hears).unwrap();
    for top in x.conn.query_tree(x.root).unwrap().reply().unwrap().children {
        x.conn.shape_select_input(top, true).unwrap();
    }
    x.conn.get_input_focus().unwrap().reply().unwrap();
    let stacking = x.conn.intern_atom(false, b"_NET_CLIENT_LIST_STACKING").unwrap().reply().unwrap().atom;
    // what it was told since the last call: windows moved, windows given another input shape, the list written
    let told = || {
        let (mut moved, mut shaped, mut listed) = (0, 0, 0);
        while let Some(e) = x.conn.poll_for_event().unwrap() {
            match e {
                Event::ConfigureNotify(_) => moved += 1,
                Event::ShapeNotify(_) => shaped += 1,
                Event::PropertyNotify(p) if p.atom == stacking => listed += 1,
                _ => {}
            }
        }
        (moved, shaped, listed)
    };
    let id = |class: &str| client_of(&comp, class);
    let use_it = || {
        for i in 0..20 {
            comp.must(&format!("pointer {} 300", 300 + i));
            comp.must("wheel 1");
            comp.must("click");
        }
        // (a request of our own to the X server comes after the compositor's of before it)
        std::thread::sleep(Duration::from_millis(200));
        x.conn.get_input_focus().unwrap().reply().unwrap();
    };
    comp.must(&format!("place {} 200 200 300 200", id("Ee")));
    use_it();
    told();
    use_it();
    assert_eq!(told(), (0, 0, 0), "in use, nothing changed");
    comp.must(&format!("activate {}", id("Ee")));
    use_it();
    assert_eq!(told(), (0, 0, 0), "the window in front raised");
    comp.must(&format!("activate {}", id("Bb")));
    x.is(&comp, "raised", &["Aa", "Cc", "Dd", "Ee", "Bb"], &[]);
    assert_eq!(told(), (1, 0, 1), "a window raised");

    // one that opens is there in front from its start, not by way of the bottom
    let another = Game::open(&comp, &display, "Ff", (300, 200));
    x.is(&comp, "one more opened", &["Aa", "Cc", "Dd", "Ee", "Bb", "Ff"], &[]);
    assert_eq!(told(), (1, 0, 1), "a window opened");
    drop(another);
    x.is(&comp, "closed again", &["Aa", "Cc", "Dd", "Ee", "Bb"], &[]);
    told();

    let bb = &programs[1];
    let every = EventMask::STRUCTURE_NOTIFY | EventMask::VISIBILITY_CHANGE | EventMask::EXPOSURE;
    bb.conn.change_window_attributes(bb.win, &ChangeWindowAttributesAux::new().event_mask(every)).unwrap();
    let at = bb.x_window();
    while bb.conn.poll_for_event().unwrap().is_some() {}
    comp.must(&format!("minimize {}", id("Bb")));
    x.is(&comp, "minimized", &["(Bb)", "Aa", "Cc", "Dd", "Ee"], &[]);
    assert_eq!(told(), (1, 1, 1), "a window minimized");
    assert_eq!(bb.x_window(), at, "where the X server has it");
    let heard = bb.conn.poll_for_event().unwrap();
    assert!(heard.is_none(), "the program of the window that was minimized hears {heard:?}");
    // it goes on drawing, for its preview in the dock
    bb.conn.change_window_attributes(bb.win, &ChangeWindowAttributesAux::new().background_pixel(0xff0000)).unwrap();
    bb.conn.clear_area(false, bb.win, 0, 0, 0, 0).unwrap();
    bb.conn.flush().unwrap();
    let mut p = comp.connect();
    let _list = p.toplevel_list();
    let listed = p.listed("Bb").expect("the minimized window is listed");
    let (i, session) = p.capture_window(&listed.handle);
    let start = Instant::now();
    loop {
        let f = p.begin_copy(i, &session, (300, 200), 0);
        let (pic, _) = p.end_copy(f, 5.0).expect("the minimized window's copy");
        if pic.count((0, 0, 300, 200), (0xff, 0, 0)) == 300 * 200 {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "what the minimized window's program draws is not in its copy");
    }
    comp.must(&format!("activate {}", id("Bb")));
    x.is(&comp, "back", &["Aa", "Cc", "Dd", "Ee", "Bb"], &[]);
    assert_eq!(told(), (1, 1, 1), "a window brought back");
}

/// A pop-up that goes behind everything each time its program sees another window moved in the X server's order, while the compositor
/// has the windows go behind it each time: they do not go round and round. It is answered once in a frame of the screen at most, a window
/// that is raised meanwhile comes forward, and in the end the pop-up is in front, as it is drawn.
#[test]
fn a_pop_up_that_answers_the_order_is_answered_once_a_frame() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    use x11rb::protocol::{xproto::ChangeWindowAttributesAux, Event};
    let _l = limit(60, "a pop-up that answers the X server's order");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = Stacked::new(&display);
    let _windows = ["Aa", "Bb", "Cc"].map(|class| Game::open(&comp, &display, class, (300, 200)));
    let pop = pop_up(&comp, &display, "Pop", "MENU", true, (700, 450, 100, 100));
    x.is(&comp, "before", &["Aa", "Bb", "Cc", "Pop"], &["Pop"]);
    pop.conn.change_window_attributes(pop.root, &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY)).unwrap();
    let goes_behind = || {
        pop.conn.configure_window(pop.win, &ConfigureWindowAux::new().stack_mode(StackMode::BELOW)).unwrap();
        pop.conn.flush().unwrap();
    };
    goes_behind();
    // how often each window was moved: once for an order at most
    let (start, mut moved, mut raised) = (Instant::now(), std::collections::HashMap::new(), false);
    let orders = |moved: &std::collections::HashMap<u32, u128>| moved.values().copied().max().unwrap_or(0);
    while start.elapsed() < Duration::from_secs(1) || !raised {
        let before = orders(&moved);
        while let Some(e) = pop.conn.poll_for_event().unwrap() {
            if let Event::ConfigureNotify(c) = e {
                *moved.entry(c.window).or_default() += u128::from(c.window != pop.win);
            }
        }
        if orders(&moved) > before {
            goes_behind();
        }
        if orders(&moved) > 3 && !raised {
            comp.must(&format!("activate {}", client_of(&comp, "Aa")));
            raised = true;
        }
        std::thread::sleep(Duration::from_micros(100));
    }
    // (and one for the window that was raised)
    let (orders, frames) = (orders(&moved), start.elapsed().as_millis() / 16 + 1);
    assert!(orders <= frames + 1, "{orders} orders in {frames} frames");
    x.is(&comp, "in the end", &["Bb", "Cc", "Aa", "Pop"], &["Pop"]);
}

/// Two menus brought forward one after the other within a frame: the screen shows the last one in front. Its order was held back for the
/// rest of that frame, and nothing drew it then: the screen kept the old one, and a click went to the menu that was not seen.
#[test]
fn an_x11_menu_brought_forward_right_after_another_is_drawn_so() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a menu brought forward right after another");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let x = Stacked::new(&display);
    let one = pop_up(&comp, &display, "One", "MENU", true, (200, 200, 150, 120));
    let two = pop_up(&comp, &display, "Two", "MENU", true, (250, 250, 150, 120));
    let forward = |menu: &Game| {
        menu.conn.configure_window(menu.win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE)).unwrap();
        menu.conn.get_input_focus().unwrap().reply().unwrap();
    };
    for round in 0..20 {
        // (a screenshot draws what waits to be drawn: a frame more, when the screen does not show it yet)
        comp.screenshot("HEADLESS-1");
        forward(&one);
        std::thread::sleep(Duration::from_millis(5));
        forward(&two);
        x.is(&comp, "the menus", &["One", "Two"], &["One", "Two"]);
        // (long after the frame)
        std::thread::sleep(Duration::from_millis(100));
        let drawn = || comp.must("frames")[0].clone();
        let before = drawn();
        comp.screenshot("HEADLESS-1");
        assert_eq!(drawn(), before, "round {round}: the screen did not show the last order");
    }
}

/// While XWayland stands still the desktop goes on: windows are raised, minimized and shown again, and a press that has to wait for
/// the new order goes out after a tenth of a second. One that needs none of it does not wait: the window was in front there before.
/// Then XWayland has the last order, without having been sent each of them.
#[test]
fn the_desktop_goes_on_while_the_x_server_does_not_take_the_order() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "the desktop while XWayland stands still");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let x = Stacked::new(&display);
    let a = placed(&comp, &display, "Aa", (100, 100, 400, 300));
    let b = placed(&comp, &display, "Bb", (200, 150, 400, 300));
    let [ida, idb] = ["Aa", "Bb"].map(|class| client_of(&comp, class));
    x.is(&comp, "as opened", &["Aa", "Bb"], &[]);
    let hears = x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
    x.conn.change_window_attributes(x.root, &hears).unwrap().check().unwrap();
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    let has = |class: &str| comp.focus().contains(class);
    while_stopped(xwayland, || {
        // beside the other window: in front of nothing there, so nothing to wait for, though it is raised with that click
        comp.must("pointer 150 300");
        comp.must("click");
        assert!(has("Aa"), "a click that raises its window waits");
        // (what gets a button let go is the window that got the press, wherever the mouse is by then)
        let from = comp.log_len();
        ["press", "pointer 300 300", "release", "pointer 150 300"].iter().for_each(|cmd| drop(comp.must(cmd)));
        comp.wait(5, "the button let go", |c| c.logged(from, "x: 300.0, y: 300.0 }, over"));
        assert!(!comp.logged(from, "input waited"), "the second click waited\n{}", comp.log_tail(5));
        // (a few changes: all that is told of a window as it is raised goes to the X server still, and its socket holds some dozen)
        for cmd in [format!("minimize {ida}"), format!("activate {ida}"), format!("activate {idb}"), format!("activate {ida}")] {
            comp.must(&cmd);
        }
        // where both are: the X server last had the other one in front there
        let from = comp.log_len();
        comp.must("pointer 300 300");
        let sent = Instant::now();
        comp.must("click");
        let out = |c: &Compositor| c.logged(from, "input waited 100ms ");
        comp.wait(5, "the click to go out", out);
        assert!(sent.elapsed() >= Duration::from_millis(100), "after {:?}", sent.elapsed());
    });
    x.is(&comp, "XWayland goes on", &["Bb", "Aa"], &[]);
    let moved = std::iter::from_fn(|| x.conn.poll_for_event().unwrap());
    let moved = moved.filter(|e| matches!(e, x11rb::protocol::Event::ConfigureNotify(_))).count();
    assert_eq!(moved, 1, "moves in the order for five changes");
    comp.must("pointer 310 310");
    a.will_hear(&comp, "the window in front", Heard::Moved(210, 210));
    while b.heard().is_some() {}
    comp.must("click");
    a.will_hear(&comp, "the window in front", Heard::Pressed(210, 210));
    assert_eq!(b.heard(), None, "the window behind");
    // the mouse moves on in the same window, to where the other one just was: it hears that a moment later, with no more movement
    comp.must(&format!("activate {idb}"));
    x.is(&comp, "the other in front", &["Aa", "Bb"], &[]);
    comp.must("pointer 150 300");
    a.will_hear(&comp, "beside the other window", Heard::Moved(50, 200));
    while_stopped(xwayland, || {
        comp.must(&format!("minimize {idb}"));
        comp.must("pointer 320 320");
    });
    a.will_hear(&comp, "where the other window was", Heard::Moved(220, 220));
}

/// XWayland stands still and the windows changed: a turn of the wheel over an X11 window waits for it, a tenth of a second, and what is
/// typed after it too, but only once. The turns that follow do not wait until XWayland has answered: each of them held up the keys, also
/// those for a Wayland program. A click does wait each time: one that goes to a window nobody sees is worse than a late one.
#[test]
fn the_wheel_waits_only_once_for_an_x_server_that_stands_still() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "the wheel while XWayland stands still");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let x = Stacked::new(&display);
    let a = placed(&comp, &display, "Aa", (100, 100, 400, 300));
    let _b = placed(&comp, &display, "Bb", (150, 150, 400, 300));
    let mut c = comp.connect();
    c.input();
    let typed = c.window("typed", "Typed");
    c.draw(&typed, (200, 150), 0xff0000ff);
    comp.wait(10, "the Wayland window", |c| c.window("typed").is_some());
    let [ida, idb, idt] = ["Aa", "Bb", "typed"].map(|class| client_of(&comp, class));
    comp.must(&format!("place {idt} 700 400 200 150"));
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    // the order changes, or the window under the mouse has moved
    for change in [format!("minimize {idb}"), format!("place {ida} 110 110 400 300")].iter().cycle().take(4) {
        let stopped = comp.log_len();
        let moved = change.starts_with("place");
        comp.must(&format!("place {ida} 100 100 400 300"));
        a.settles(&comp, "before the change", false, (100, 100, 400, 300), (100, 100, 400, 300));
        comp.must(&if moved { format!("minimize {idb}") } else { format!("activate {idb}") });
        comp.must(&format!("activate {idt}"));
        let order = if moved { ["(Bb)", "Aa"] } else { ["Aa", "Bb"] };
        comp.wait(10, "the order before the change", |_| x.windows().iter().map(|w| w.0.as_str()).eq(order));
        comp.must("pointer 300 300");
        c.until("the keyboard", |s| s.kb_focus.is_some());
        while_stopped(xwayland, || {
            comp.must(change);
            for turn in 0..4 {
                c.state.keys.clear();
                let from = comp.log_len();
                comp.must("wheel 1");
                comp.must("key a");
                c.until("the key", |s| !s.keys.is_empty());
                let waited = waited_out(&comp, from);
                assert_eq!(waited, turn == 0, "{change}, turn {turn} of the wheel waited\n{}", comp.log_tail(20));
            }
            let from = comp.log_len();
            comp.must("click");
            comp.wait(5, "the click to go out", |c| c.logged(from, "input waited 100ms "));
        });
        // (the compositor hears it a moment after the X server's other clients may have: until then no turn waits)
        comp.wait(10, "XWayland's answer", |c| c.logged(stopped, "the X server answers again"));
    }
}

/// A click right after the windows changed goes to the window that is seen there, on a computer that is too busy for XWayland too: one
/// that was raised, that came back from minimized, or that was behind another which is minimized, moved away, sent to another
/// workspace, or both moved and no longer in front. The click waits until XWayland has that (at most a tenth of a second: then the
/// round says nothing). So does a movement of the mouse to there just before: the other window hears nothing of it.
#[test]
fn a_click_right_after_the_order_changed_goes_to_the_window_that_is_seen() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(180, "a click right after the order changed");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let x = Stacked::new(&display);
    let a = placed(&comp, &display, "Aa", (100, 100, 400, 300));
    let b = placed(&comp, &display, "Bb", (150, 150, 400, 300));
    let [ida, idb] = ["Aa", "Bb"].map(|class| client_of(&comp, class));
    let (back, raise, away) = (format!("activate {idb}"), format!("activate {ida}"), format!("place {idb} 600 250 400 300"));
    // what is done right before the click, and where that is: where both were, or where only the window that is back is
    let (both, alone) = ((300, 300), (120, 120));
    let changes = [
        (vec![raise.clone()], both),
        (vec![format!("minimize {idb}")], both),
        (vec![raise.clone()], alone),
        (vec![away.clone()], both),
        (vec![away, raise.clone()], both),
        (vec![format!("send {idb} 2")], both),
    ];
    let mut told = [0; 6];
    while_xwayland_is_slow(xwayland_of(&comp).expect("an Xwayland"), &display, || {
        for round in 0..48 {
            let (finger, (change, at)) = (round % 12 > 5, &changes[round % 6]);
            if comp.window("Bb").is_some_and(|w| w.workspace == 2) {
                for cmd in ["workspace 2", &format!("send {idb} 1"), "workspace 1"] {
                    comp.must(cmd);
                }
            }
            for cmd in [&back, &format!("place {idb} 150 150 400 300"), &raise, &back] {
                comp.must(cmd);
            }
            if *at == alone {
                comp.must(&format!("minimize {ida}"));
            }
            x.is(&comp, "before the change", if *at == alone { &["(Aa)", "Bb"] } else { &["Aa", "Bb"] }, &[]);
            comp.wait(10, "the window at its place", |_| b.x_window() == (150, 150, 400, 300));
            comp.must(&format!("pointer {} {}", at.0, at.1));
            for g in [&a, &b] {
                while g.heard().is_some() {}
            }
            let from = comp.log_len();
            change.iter().for_each(|cmd| drop(comp.must(cmd)));
            let (x, y, start) = (at.0 + 1, at.1 + 1, Instant::now());
            if finger {
                comp.must(&format!("touch-down 0 {x} {y}"));
            } else {
                comp.must(&format!("pointer {x} {y}"));
                comp.must("click");
            }
            let (mut who, mut place) = ("", (0, 0));
            while who.is_empty() {
                assert!(start.elapsed() < Duration::from_secs(5), "round {round}, {change:?}: no press\n{}", comp.log_tail(20));
                std::thread::sleep(Duration::from_millis(1));
                // (the other one may still hear of the mouse's coming there, before the change)
                match b.heard() {
                    Some(Heard::Moved(x, y)) if (x, y) != (at.0 - 150, at.1 - 150) => (who, place) = ("Bb", (x, y)),
                    Some(Heard::Pressed(x, y)) => (who, place) = ("Bb", (x, y)),
                    _ => {}
                }
                if let Some(Heard::Pressed(x, y)) = a.heard().filter(|_| who.is_empty()) {
                    (who, place) = ("Aa", (x, y));
                }
            }
            let waited = start.elapsed();
            if finger {
                comp.must("touch-up 0");
            }
            if waited > Duration::from_millis(90) || waited_out(&comp, from) {
                continue;
            }
            told[round % 6] += 1;
            let want = (x - 100, y - 100);
            let right = who == "Aa" && if finger { by_a_finger(place, want) } else { place == want };
            assert!(right, "round {round}, {change:?}, a finger: {finger}, heard by {who} at {place:?}\n{}", comp.log_tail(20));
        }
    });
    assert!(told.iter().all(|n| *n > 0), "every click of a kind waited as long as it may: {told:?}");
}

/// How long the desktop leaves a Wayland program without an answer, over and over `for_` this time: a frame for its picture and a
/// typed key. The longest comes last. (`c` has the keyboard with `w`.)
fn waits(comp: &Compositor, c: &mut Client, w: &Window, for_: Duration) -> Vec<Duration> {
    let (start, mut waits) = (Instant::now(), vec![]);
    while start.elapsed() < for_ {
        let asked = Instant::now();
        c.state.keys.clear();
        let frames = c.frames(w);
        comp.must("key a");
        c.frame(w);
        while c.state.keys.is_empty() || c.frames(w) == frames {
            assert!(asked.elapsed() < Duration::from_secs(15), "no frame or no key for 15 s\n{}", comp.log_tail(20));
            c.roundtrip();
            std::thread::sleep(Duration::from_millis(1));
        }
        waits.push(asked.elapsed());
    }
    waits.sort();
    waits
}

/// Fails if the desktop left the program waiting: 9 of 10 times for longer than `usual` milliseconds, or once for ten times as long.
/// (Without the work on this, it had no answer for 15 s: these limits leave room for a computer that is busy with other things.)
fn goes_on(comp: &Compositor, waits: &[Duration], limit: u64, what: &str) {
    let (usual, longest) = (waits[waits.len() * 9 / 10], waits[waits.len() - 1]);
    let fine = usual < Duration::from_millis(limit) && longest < Duration::from_millis(10 * limit);
    assert!(fine, "{what}: 9 of 10 waits up to {usual:?}, the longest {longest:?}\n{}", comp.log_tail(20));
}

/// A Wayland program with the keyboard on a desktop with XWayland, for the tests that hold XWayland up.
fn a_wayland_program_beside_xwayland(screen: &str) -> (Compositor, String, Client, Window) {
    let (comp, display) = with_xwayland_env(&["--size", screen], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let mut c = comp.connect();
    c.input();
    let w = c.window("typed", "Typed");
    c.draw(&w, (200, 150), 0xff0000ff);
    comp.wait(10, "the Wayland window", |c| c.window("typed").is_some());
    (comp, display, c, w)
}

/// XWayland hangs while an X11 program changes its window's properties: its title, its size hints, its icon's name. What it changed
/// cannot be asked for then, and the desktop goes on without: a Wayland program gets its frames and what is typed. When XWayland goes
/// on, the window has the title it was given last.
#[test]
fn a_wayland_program_gets_its_frames_and_keys_while_xwayland_hangs() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "a Wayland program while XWayland hangs");
    let (comp, display, mut c, w) = a_wayland_program_beside_xwayland("1000x600");
    let prog = Game::open(&comp, &display, "Prog", (300, 200));
    let id = client_of(&comp, "typed");
    comp.must(&format!("activate {id}"));
    c.until("the keyboard", |s| s.kb_focus.is_some());
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    let hints = prog.atom("WM_NORMAL_HINTS");
    for round in 0..5 {
        let over = AtomicBool::new(false);
        let told = std::thread::scope(|threads| {
            let _end = Over(&over);
            threads.spawn(|| {
                for n in 0u32.. {
                    if over.load(Ordering::Relaxed) {
                        break;
                    }
                    let name = format!("title {n}");
                    let _ = prog.conn.change_property8(PropMode::REPLACE, prog.win, AtomEnum::WM_NAME, AtomEnum::STRING, name.as_bytes());
                    let sizes = [16u32, 0, 0, 0, 0, 100 + n % 50, 80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
                    let _ = prog.conn.change_property32(PropMode::REPLACE, prog.win, hints, AtomEnum::WM_SIZE_HINTS, &sizes);
                    let _ = prog.conn.flush();
                    std::thread::sleep(Duration::from_micros(200));
                }
            });
            std::thread::sleep(Duration::from_millis(200));
            let mut told = vec![];
            while_stopped(xwayland, || {
                over.store(true, Ordering::Relaxed);
                told = waits(&comp, &mut c, &w, Duration::from_secs(1));
            });
            told
        });
        goes_on(&comp, &told, 100, &format!("round {round}"));
        let last = format!("last of round {round}");
        prog.conn.change_property8(PropMode::REPLACE, prog.win, AtomEnum::WM_NAME, AtomEnum::STRING, last.as_bytes()).unwrap();
        prog.conn.flush().unwrap();
        comp.wait(10, "the last title", |c| c.window("Prog").is_some_and(|w| w.title == last));
    }
}

/// An X11 program that switches full screen on and off 500 times a second does not hold the desktop up,
/// on a large screen too: XWayland needs far longer for each of these sizes than the program takes to ask for the next. When it
/// stops, XWayland has soon done all of it.
#[test]
fn a_storm_of_full_screen_requests_does_not_hold_up_the_desktop() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "a storm of full screen requests");
    let (comp, display, mut c, w) = a_wayland_program_beside_xwayland("3840x2160");
    let prog = Game::open(&comp, &display, "Prog", (1280, 720));
    let id = client_of(&comp, "typed");
    comp.must(&format!("activate {id}"));
    c.until("the keyboard", |s| s.kb_focus.is_some());
    let (on, off) = (prog.wants_full_screen(true), prog.wants_full_screen(false));
    let over = AtomicBool::new(false);
    let told = std::thread::scope(|threads| {
        let _end = Over(&over);
        threads.spawn(|| {
            let start = Instant::now();
            for n in 0u32.. {
                if over.load(Ordering::Relaxed) {
                    break;
                }
                prog.ask(if n % 2 == 0 { on } else { off });
                std::thread::sleep((start + Duration::from_millis(2) * n).saturating_duration_since(Instant::now()));
            }
            prog.ask(off);
        });
        waits(&comp, &mut c, &w, Duration::from_secs(8))
    });
    // (a screen of this size is a lot to draw without a graphics card; on my computer the longest is some 20 ms)
    goes_on(&comp, &told, 500, "the storm");
    let settled = |c: &Compositor| c.window("Prog").is_some_and(|w| !w.has("fullscreen") && (w.size.0, w.size.1) == (1280, 720));
    comp.wait(20, "the window at its own size again", |c| settled(c) && prog.x_window().2 == 1280);
}

/// An X11 window is moved over and over while XWayland hangs: the desktop goes on, and XWayland has the window at its last place when
/// it goes on too.
#[test]
fn an_x11_window_can_be_moved_while_xwayland_hangs() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "moving a window while XWayland hangs");
    let (comp, display, mut c, w) = a_wayland_program_beside_xwayland("1000x600");
    let prog = Game::open(&comp, &display, "Prog", (300, 200));
    let [id, typed] = ["Prog", "typed"].map(|class| client_of(&comp, class));
    comp.must(&format!("activate {typed}"));
    c.until("the keyboard", |s| s.kb_focus.is_some());
    while_stopped(xwayland_of(&comp).expect("an Xwayland"), || {
        for n in 0..2000 {
            let asked = Instant::now();
            comp.must(&format!("place {id} {} {} 300 200", 100 + n % 50, 100 + n % 30));
            assert!(asked.elapsed() < Duration::from_secs(1), "place {n} took {:?}", asked.elapsed());
        }
        comp.must(&format!("place {id} 210 170 320 210"));
        goes_on(&comp, &waits(&comp, &mut c, &w, Duration::from_millis(500)), 100, "while XWayland hangs");
    });
    comp.wait(10, "the window's last place", |_| prog.x_window() == (210, 170, 320, 210));
}

/// XWayland hangs in the middle of an X11 program's changes and is then killed: its windows go, the desktop goes on, and the next X11
/// program gets a new XWayland.
#[test]
fn an_xwayland_that_hung_and_was_killed_is_started_again() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(90, "a killed XWayland");
    let (comp, mut display, mut c, w) = a_wayland_program_beside_xwayland("1000x600");
    for round in 0..3 {
        let prog = Game::open(&comp, &display, "Prog", (300, 200));
        let id = client_of(&comp, "typed");
        comp.must(&format!("activate {id}"));
        c.until("the keyboard", |s| s.kb_focus.is_some());
        let xwayland = xwayland_of(&comp).expect("an Xwayland");
        for n in 0..500 {
            let name = format!("title {n}");
            prog.conn.change_property8(PropMode::REPLACE, prog.win, AtomEnum::WM_NAME, AtomEnum::STRING, name.as_bytes()).unwrap();
        }
        prog.conn.flush().unwrap();
        // SAFETY: signals to the test's own XWayland
        unsafe { libc::kill(xwayland as i32, libc::SIGSTOP) };
        let prog_id = client_of(&comp, "Prog");
        for n in 0..100 {
            comp.must(&format!("place {prog_id} {} 100 300 200", 100 + n));
        }
        unsafe { libc::kill(xwayland as i32, libc::SIGKILL) };
        comp.wait(10, "its window to go", |c| c.window("Prog").is_none());
        goes_on(&comp, &waits(&comp, &mut c, &w, Duration::from_millis(300)), 100, &format!("round {round}"));
        comp.wait(10, "the old XWayland to go", |c| xwayland_of(c) != Some(xwayland));
        // the display that programs use from now on: the same, or another when a test beside this one has taken it since
        let told = |c: &Compositor| {
            let log = c.log.lock().unwrap();
            let mut said = log.iter().filter(|l| l.contains("XWayland went away; ")).filter_map(|l| l.split("DISPLAY=").nth(1));
            said.nth(round).map(|d| d.split([' ', ')']).next().unwrap_or(d).to_string())
        };
        comp.wait(10, "the display told", |c| told(c).is_some());
        display = told(&comp).unwrap();
    }
}

/// A full screen X11 program leaves full screen, hides its window and shows it again, all at once: the window is shown as it asked for
/// last, not full screen again. (The window manager has to look at the window's state after it has done what was asked before.)
#[test]
fn a_window_that_leaves_full_screen_and_is_shown_again_at_once_is_not_full_screen() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "full screen left and the window shown again");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let prog = Game::open(&comp, &display, "Prog", (300, 200));
    let (on, off, state) = (prog.wants_full_screen(true), prog.wants_full_screen(false), prog.atom("_NET_WM_STATE"));
    let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    for round in 0..20 {
        prog.ask(on);
        comp.wait(10, "full screen", |c| c.window("Prog").is_some_and(|w| w.has("fullscreen") && w.size == (1000, 600)));
        prog.conn.send_event(false, prog.root, to, off).unwrap();
        prog.conn.unmap_window(prog.win).unwrap();
        prog.map();
        // (the window manager took all three once it has answered what is asked after them)
        prog.conn
            .change_property8(PropMode::REPLACE, prog.win, AtomEnum::WM_NAME, AtomEnum::STRING, format!("{round}").as_bytes())
            .unwrap();
        prog.conn.flush().unwrap();
        comp.wait(10, "the window shown again", |c| c.window("Prog").is_some_and(|w| w.title == format!("{round}")));
        let shown = comp.window("Prog").unwrap();
        assert!(!shown.has("fullscreen"), "round {round}: {shown:?}");
        let says = prog.conn.get_property(false, prog.win, state, AtomEnum::ATOM, 0, 64).unwrap().reply().unwrap();
        let full = prog.atom("_NET_WM_STATE_FULLSCREEN");
        assert!(!says.value32().is_some_and(|mut s| s.any(|a| a == full)), "round {round}: its property says full screen");
    }
}

/// An X11 program names its sync counter and right after it says that it can be asked to close: the desktop takes both, and closing it
/// asks it. (The window manager reads both at the first change, and does not ask again for the second.)
#[test]
fn a_program_that_changes_two_things_at_once_is_understood() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "two changes at once");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let prog = Game::open(&comp, &display, "Prog", (300, 200));
    let [counter, protocols, delete] = ["_NET_WM_SYNC_REQUEST_COUNTER", "WM_PROTOCOLS", "WM_DELETE_WINDOW"].map(|a| prog.atom(a));
    // (the desktop takes changes in their order: once it has a new title, it has what came before)
    let taken = |title: String| {
        prog.conn.change_property8(PropMode::REPLACE, prog.win, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes()).unwrap();
        prog.conn.flush().unwrap();
        comp.wait(10, "the title", |c| c.window("Prog").is_some_and(|w| w.title == title));
    };
    for round in 0..20 {
        prog.conn.change_property32(PropMode::REPLACE, prog.win, protocols, AtomEnum::ATOM, &[]).unwrap();
        taken(format!("{round} before"));
        prog.conn.change_property32(PropMode::REPLACE, prog.win, counter, AtomEnum::CARDINAL, &[1]).unwrap();
        prog.conn.change_property32(PropMode::REPLACE, prog.win, protocols, AtomEnum::ATOM, &[delete]).unwrap();
        prog.conn.flush().unwrap();
        taken(format!("{round} after"));
        comp.must(&format!("close {}", client_of(&comp, "Prog")));
        let start = Instant::now();
        loop {
            // (a program that is not asked is ended: its connection breaks)
            match prog.conn.poll_for_event().expect("the program is asked to close, not ended") {
                Some(x11rb::protocol::Event::ClientMessage(m)) if m.type_ == protocols && m.data.as_data32()[0] == delete => break,
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(1)),
            }
            assert!(start.elapsed() < Duration::from_secs(10), "not asked to close");
        }
    }
}

/// An X11 program sends the window manager a made-up KeymapNotify. The X server leaves its bytes as the sender chose them, also where
/// every other event has the server's own count of the requests: who takes that for the count waits for answers that never come.
#[test]
fn a_made_up_keymap_event_does_not_stop_x11() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a made-up event");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    let prog = Game::open(&comp, &display, "Prog", (300, 200));
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    let check = prog.atom("_NET_SUPPORTING_WM_CHECK");
    let of_wm = prog.conn.get_property(false, prog.root, check, AtomEnum::WINDOW, 0, 1).unwrap().reply().unwrap();
    let of_wm = of_wm.value32().and_then(|mut w| w.next()).expect("the window manager's own window");
    for (round, count) in [0x7fffu16, 0, 0xffff, 1, 0x8000].into_iter().enumerate() {
        let mut made_up = [0xffu8; 32];
        made_up[0] = x11rb::protocol::xproto::KEYMAP_NOTIFY_EVENT;
        made_up[2..4].copy_from_slice(&count.to_ne_bytes());
        prog.conn.send_event(false, of_wm, EventMask::NO_EVENT, made_up).unwrap();
        let title = format!("after {round}");
        prog.conn.change_property8(PropMode::REPLACE, prog.win, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes()).unwrap();
        prog.conn.flush().unwrap();
        comp.wait(10, "the title", |c| c.window("Prog").is_some_and(|w| w.title == title));
    }
    assert_eq!(xwayland_of(&comp), Some(xwayland), "XWayland was not started again");
}

/// The magnifier over a full screen X11 window (YGG-163), which is drawn opaque whatever its alpha channel holds, by the GPU
/// renderer (Mesa's software device here): it grows about the pointer like every other window and fills the screen, what the
/// program draws meanwhile is seen where it belongs, and its alpha channel (0 everywhere here) is still ignored. It was moved
/// and not zoomed, so the wallpaper showed at the right and the bottom.
#[test]
fn the_magnifier_grows_a_full_screen_x11_window() {
    use x11rb::protocol::xproto::{ChangeGCAux, CreateGCAux};
    if !xwayland_installed() {
        return;
    }
    if !smithay::backend::egl::EGLDevice::enumerate().is_ok_and(|mut all| all.any(|d| d.is_software())) {
        eprintln!("SKIPPED: no software EGL device (Mesa)");
        return;
    }
    let _l = limit(90, "a full screen X11 window under the magnifier");
    let (comp, display) = with_xwayland_env(&["--size", "800x600"], &[("YGGDRASIL_COMPOSITOR_RENDERER", "gles")], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let s = &conn.setup().roots[screen];
    let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
    // a window with an alpha channel (32 bits), blue at alpha 0
    let visual = s.allowed_depths.iter().find(|d| d.depth == 32).expect("a 32 bit depth").visuals[0].visual_id;
    let (map, win, gc) = (conn.generate_id().unwrap(), conn.generate_id().unwrap(), conn.generate_id().unwrap());
    conn.create_colormap(ColormapAlloc::NONE, map, s.root, visual).unwrap();
    let aux = CreateWindowAux::new().background_pixel(0x0000ff).border_pixel(0).colormap(map);
    conn.create_window(32, win, s.root, 0, 0, 800, 600, 0, WindowClass::INPUT_OUTPUT, visual, &aux).unwrap();
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"game\0Game\0").unwrap();
    let full = [atom(b"_NET_WM_STATE_FULLSCREEN")];
    conn.change_property32(PropMode::REPLACE, win, atom(b"_NET_WM_STATE"), AtomEnum::ATOM, &full).unwrap();
    conn.create_gc(gc, win, &CreateGCAux::new()).unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    let draw = |rgb: u32, x: i16, y: i16| {
        conn.change_gc(gc, &ChangeGCAux::new().foreground(rgb)).unwrap();
        conn.poly_fill_rectangle(win, gc, &[Rectangle { x, y, width: 50, height: 50 }]).unwrap();
        conn.flush().unwrap();
    };
    let (blue, red, green) = ((0, 0, 255), (255, 0, 0), (0, 255, 0));
    let count = |c: &Compositor, rect: (i32, i32, i32, i32), rgb| c.screenshot("HEADLESS-1").count(rect, rgb);
    comp.wait(20, "the window full screen", |c| c.window("Game").is_some_and(|w| w.has("fullscreen")));
    comp.wait(20, "all of the screen blue", |c| count(c, (0, 0, 800, 600), blue) > 790 * 590);
    draw(0xff0000, 200, 200);
    comp.wait(10, "the red square as drawn", |c| count(c, (200, 200, 50, 50), red) == 2500);

    // twice as large about (100,100): the square of 200..250 is at 300..400
    comp.must("pointer 100 100");
    comp.must("zoom 2");
    comp.wait(10, "the red square twice as large", |c| count(c, (302, 302, 96, 96), red) == 96 * 96);
    // (what is not blue is the square and the pointer)
    let shot = comp.screenshot("HEADLESS-1");
    assert_eq!(shot.count((450, 0, 350, 600), blue), 350 * 600, "the window fills the screen to its right edge");
    assert_eq!(shot.count((200, 450, 600, 150), blue), 600 * 150, "and to its bottom");
    // drawn while zoomed: 300..350 is at 500..600
    draw(0x00ff00, 300, 300);
    comp.wait(10, "the green square where it belongs", |c| count(c, (502, 502, 96, 96), green) == 96 * 96);
    comp.must("zoom 1");
    comp.wait(10, "as drawn again", |c| count(c, (200, 200, 50, 50), red) == 2500 && count(c, (300, 300, 50, 50), green) == 2500);
}

/// An X11 menu that is open while the screen's scale changes stays where the X server has it, though nothing moves it: it is drawn
/// there and hears a click there. X11 programs count in the screen's pixels, so for them and on the screen that is the same place at
/// every scale. Before, it was drawn at the place its old numbers gave at the new scale, until it moved.
#[test]
fn an_x11_menu_open_while_the_scale_changes_is_drawn_where_the_x_server_has_it() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 menu while the scale changes");
    let (comp, display) = with_xwayland_on(&["--size", "1000x600"], |_| {});
    // (whole numbers at every scale: a menu is placed in points)
    let at = (300, 240, 180, 120);
    let menu = pop_up(&comp, &display, "Menu", "MENU", true, at);
    for scale in [1.25, 1.5, 2.0, 1.0] {
        comp.must(&format!("scale HEADLESS-1 {scale}"));
        let grey = |c: &Compositor| {
            let shot = c.screenshot("HEADLESS-1");
            (shot.count(at, (0x80, 0x80, 0x80)), shot.count((0, 0, 1000, 600), (0x80, 0x80, 0x80)))
        };
        let start = Instant::now();
        while grey(&comp) != (180 * 120, 180 * 120) {
            assert!(start.elapsed() < Duration::from_secs(5), "at {scale}: {:?} of it drawn there and anywhere", grey(&comp));
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(menu.x_window(), at, "for the X server, at {scale}");
        while menu.heard().is_some() {}
        comp.must(&format!("pointer {} {}", 420.0 / scale, 300.0 / scale));
        comp.must("click");
        let (_, heard) = presses(&comp, &format!("at {scale}"), &[&menu]);
        assert_eq!(heard, (120, 60), "at {scale}");
    }
}

/// The mouse comes into an X11 window and the window is moved right behind it: a click lands where the mouse is in the window.
/// The mouse's place and the window's reach XWayland over two connections. When the window's came first, the mouse's was taken for one
/// in its new place, and the click landed beside it by as much as the window had moved. XWayland finds both at once here, as on a busy
/// computer, and which it reads first is its own affair: so many times.
#[test]
fn a_click_lands_where_the_mouse_is_in_an_x11_window_moved_right_behind_it() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "clicks in an X11 window moved right behind the mouse");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let prog = placed(&comp, &display, "Prog", (100, 100, 300, 200));
    let id = client_of(&comp, "Prog");
    let xwayland = xwayland_of(&comp).expect("an Xwayland");
    for n in 0..40 {
        let from = comp.log_len();
        // (each time another place for the mouse, which stays in the window)
        let (x, y) = (200 + n, 180 + n % 7);
        let to = if n % 2 == 0 { (140, 130) } else { (100, 100) };
        while_stopped(xwayland, || {
            comp.must(&format!("pointer {x} {y}"));
            comp.must(&format!("place {id} {} {} 300 200", to.0, to.1));
        });
        comp.must("click");
        let heard = presses(&comp, "moved behind the mouse", &[&prog]);
        let want = ("Prog", (x - to.0, y - to.1));
        assert!(heard == want || waited_out(&comp, from), "{n}: {heard:?}, wanted {want:?}\n{}", comp.log_tail(20));
    }
}

/// The mouse rests in an X11 window and a finger taps somewhere else, in that window or in another one: a click without a movement
/// lands where the mouse is seen, not where the finger was. XWayland has one pointer for both, and the tap took it along.
#[test]
fn a_click_at_rest_after_a_fingers_tap_lands_where_the_mouse_is() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "a click at rest after a finger's tap");
    let (comp, display) = with_xwayland_env(&["--size", "1000x600"], &[("YGGDRASIL_COMPOSITOR_DEBUG", "1")], |_| {});
    let a = placed(&comp, &display, "Aa", (100, 100, 300, 300));
    let b = placed(&comp, &display, "Bb", (500, 100, 300, 300));
    for round in 0..3 {
        for (tap, on, want) in [("300 350", &a, (200, 250)), ("600 200", &b, (100, 100))] {
            let what = format!("round {round}, a tap at {tap}");
            comp.must("pointer 150 180");
            comp.must("click");
            assert_eq!(presses(&comp, &what, &[&a, &b]), ("Aa", (50, 80)), "{what}: the click before it");
            comp.must(&format!("touch-down 0 {tap}"));
            let (who, at) = presses(&comp, &what, &[&a, &b]);
            assert!(who == on.class && by_a_finger(at, want), "{what}: heard by {who} at {at:?}");
            comp.must(if round == 1 { "touch-cancel" } else { "touch-up 0" });
            comp.must("click");
            assert_eq!(presses(&comp, &what, &[&a, &b]), ("Aa", (50, 80)), "{what}: the click after it");
        }
    }
}

// ------------------------------------------------------------------ which screens an X11 program's pictures draw (YGG-465)

/// A screen's place in the space and its scale.
type On = (&'static str, i32, f64);

/// 20 pictures of an X11 window of this size in X's pixels, each all of one colour: how often each screen was drawn for them.
fn twenty(comp: &Compositor, g: &Game, (w, h): (i32, i32), screens: &[On; 2]) -> [u64; 2] {
    settle(comp);
    let passes = || screens.map(|(name, ..)| counts(comp, name).0);
    let before = passes();
    for i in 0..20 {
        fill(g, (w, h), if i % 2 == 0 { 0xff0000 } else { 0x0000ff });
        std::thread::sleep(Duration::from_millis(20));
    }
    settle(comp);
    let after = passes();
    [after[0] - before[0], after[1] - before[1]]
}

fn fill(g: &Game, (w, h): (i32, i32), rgb: u32) {
    g.conn.change_gc(g.gc, &x11rb::protocol::xproto::ChangeGCAux::new().foreground(rgb)).unwrap();
    g.conn.poly_fill_rectangle(g.win, g.gc, &[Rectangle { x: 0, y: 0, width: w as u16, height: h as u16 }]).unwrap();
    g.conn.flush().unwrap();
}

/// The compositor with two screens of 640x480 logical pixels side by side at these scales, and what X11 programs draw at.
fn two_screens(one: f64, two: f64) -> (Compositor, String, [On; 2], f64) {
    let size = |s: f64| format!("{}x{}@{s}", 640.0 * s, 480.0 * s);
    let (comp, display) = with_xwayland_on(&["--output", &size(one), "--output", &size(two)], |_| {});
    (comp, display, [("HEADLESS-1", 0, one), ("HEADLESS-2", 640, two)], one.max(two))
}

/// Is this colour at a place of the space?
fn is_at(comp: &Compositor, screens: &[On; 2], (x, y): (i32, i32), rgb: (u8, u8, u8)) -> bool {
    let (name, left, scale) = screens.iter().rev().find(|(_, left, _)| x >= *left).unwrap();
    comp.screenshot(name).at(((x - left) as f64 * scale) as usize, (y as f64 * scale) as usize) == rgb
}

const BLUE: (u8, u8, u8) = (0, 0, 255);

/// The window drawn green until the screen has that at `at`. (What a program draws before its window is shown is lost.)
fn green_at(comp: &Compositor, screens: &[On; 2], what: &str, g: &Game, size: (i32, i32), at: (i32, i32)) {
    comp.wait(10, what, |c| {
        fill(g, size, 0x00ff00);
        is_at(c, screens, at, (0, 255, 0))
    });
}

const SCALES: [(f64, f64); 4] = [(1.0, 1.0), (1.0, 2.0), (2.0, 1.0), (1.0, 1.25)];

/// An X11 window's pictures draw the screens it is on as the compositor draws it, and no other: with screens of one scale and of
/// two, on either of them, over the edge between them, and with a shadow named (_GTK_FRAME_EXTENTS) that no window has, which
/// Smithay's own count of its screens believes: it has the window on the wrong screen, or on none.
#[test]
fn an_x11_windows_pictures_draw_only_the_screens_it_is_on() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(180, "an X11 window's screens");
    for (one, two) in SCALES {
        let (comp, display, screens, x11) = two_screens(one, two);
        let px = |n: i32| (n as f64 * x11).round() as i32;
        let g = Game::new(&display, "Screens", (px(160) as u16, px(120) as u16));
        g.map();
        comp.wait(10, "the window", |c| c.window("Screens").is_some_and(|w| w.size == (160, 120)));
        let id = client_of(&comp, "Screens");
        let extents = g.atom("_GTK_FRAME_EXTENTS");
        for shadow in [0, 700] {
            // (on its left: the whole window is counted that much further left)
            g.conn.change_property32(PropMode::REPLACE, g.win, extents, AtomEnum::CARDINAL, &[px(shadow) as u32, 0, 0, 0]).unwrap();
            g.conn.flush().unwrap();
            for (at, drawn) in [(100, [true, false]), (900, [false, true]), (560, [true, true]), (480, [true, false]), (640, [false, true])]
            {
                let what = format!("scales {one} and {two}, a shadow of {shadow}, at {at}");
                comp.must(&format!("place {id} {at} 100 160 120"));
                comp.wait(10, &what, |c| c.window("Screens").is_some_and(|w| w.rect() == (at, 100, 160, 120)));
                let n = twenty(&comp, &g, (px(160), px(120)), &screens);
                assert_eq!(n.map(|n| n > 0), drawn, "{what}: 20 pictures drew {n:?}");
                nothing_is_old(&comp, &what);
                assert!(is_at(&comp, &screens, (at + 20, 160), BLUE), "{what}: the last picture");
            }
        }
        // sized by its program, over the edge and back: what it leaves is drawn without it
        comp.must(&format!("place {id} 500 100 120 120"));
        g.conn.change_property32(PropMode::REPLACE, g.win, extents, AtomEnum::CARDINAL, &[0; 4]).unwrap();
        for w in [300, 100, 300, 120] {
            g.conn.configure_window(g.win, &ConfigureWindowAux::new().width(px(w) as u32)).unwrap();
            g.conn.flush().unwrap();
            comp.wait(10, "its size", |c| c.window("Screens").is_some_and(|i| i.size == (w, 120)));
            fill(&g, (px(w), px(120)), 0x00ff00);
            std::thread::sleep(Duration::from_millis(50));
            nothing_is_old(&comp, &format!("scales {one} and {two}, sized to {w}"));
            green_at(&comp, &screens, "its picture", &g, (px(w), px(120)), (500 + w - 20, 160));
        }
    }
}

/// The same for a full screen X11 game, and for one that no screen shows: minimized, or on another workspace.
#[test]
fn a_full_screen_or_hidden_x11_games_pictures_draw_no_other_screen() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "a full screen X11 game's screen");
    for (one, two) in SCALES {
        let (comp, display, screens, x11) = two_screens(one, two);
        let px = |n: i32| (n as f64 * x11).round() as i32;
        let g = Game::new(&display, "Full", (px(160) as u16, px(120) as u16));
        g.map();
        comp.wait(10, "the window", |c| c.window("Full").is_some_and(|w| w.size == (160, 120)));
        let id = client_of(&comp, "Full");
        for (at, drawn) in [(100, [true, false]), (900, [false, true])] {
            let what = format!("scales {one} and {two}, full screen from {at}");
            comp.must(&format!("place {id} {at} 100 160 120"));
            comp.wait(10, &what, |c| c.window("Full").is_some_and(|w| w.rect() == (at, 100, 160, 120)));
            g.full_screen(true);
            comp.wait(10, &what, |c| c.window("Full").is_some_and(|w| w.has("fullscreen") && w.size == (640, 480)));
            green_at(&comp, &screens, &what, &g, (px(640), px(480)), (at, 300));
            let n = twenty(&comp, &g, (px(640), px(480)), &screens);
            assert_eq!(n.map(|n| n > 0), drawn, "{what}: 20 pictures drew {n:?}");
            nothing_is_old(&comp, &what);
            for (away, back) in [(format!("minimize {id}"), format!("activate {id}")), ("workspace 2".into(), "workspace 1".into())] {
                comp.must(&away);
                let n = twenty(&comp, &g, (px(640), px(480)), &screens);
                assert_eq!(n, [0, 0], "{what}, {away}: 20 pictures");
                comp.must(&back);
                comp.wait(10, &format!("{what}, {back}"), |c| is_at(c, &screens, (at, 300), BLUE));
                nothing_is_old(&comp, &format!("{what}, {back}"));
            }
            g.full_screen(false);
            comp.wait(10, &what, |c| c.window("Full").is_some_and(|w| !w.has("fullscreen")));
        }
    }
}

/// An X11 menu's and a tooltip's pictures draw the screens they are on, and no other; one over the edge both.
#[test]
fn an_x11_menus_pictures_draw_only_the_screens_it_is_on() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(120, "an X11 menu's screens");
    for (one, two) in SCALES {
        let (comp, display, screens, x11) = two_screens(one, two);
        let px = |n: i32| (n as f64 * x11).round() as i32;
        for (kind, itself) in [("POPUP_MENU", true), ("TOOLTIP", true), ("POPUP_MENU", false)] {
            let g = Game::new(&display, "Menu", (px(160) as u16, px(80) as u16));
            let (list, of) = (g.atom("_NET_WM_WINDOW_TYPE"), g.atom(&format!("_NET_WM_WINDOW_TYPE_{kind}")));
            g.conn.change_property32(PropMode::REPLACE, g.win, list, AtomEnum::ATOM, &[of]).unwrap();
            g.places_itself(itself);
            for (at, drawn) in [(100, [true, false]), (900, [false, true]), (560, [true, true]), (480, [true, false]), (640, [false, true])]
            {
                let what = format!("scales {one} and {two}, {kind} ({itself}) at {at}");
                // (moved while it is shown, but for the first)
                g.conn.configure_window(g.win, &ConfigureWindowAux::new().x(px(at)).y(px(100))).unwrap();
                g.map();
                green_at(&comp, &screens, &what, &g, (px(160), px(80)), (at + 20, 140));
                let n = twenty(&comp, &g, (px(160), px(80)), &screens);
                assert_eq!(n.map(|n| n > 0), drawn, "{what}: 20 pictures drew {n:?}");
                nothing_is_old(&comp, &what);
                assert!(is_at(&comp, &screens, (at + 20, 140), BLUE), "{what}: the last picture");
            }
            g.conn.destroy_window(g.win).unwrap();
            g.conn.flush().unwrap();
            nothing_is_old(&comp, "the menu gone");
        }
    }
}
