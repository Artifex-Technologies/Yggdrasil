//! Yggdrasil's own tools on this compositor through yggdrasil-wm (packages/wm):
//! it finds this compositor by its control socket and reads and acts on it as the panel (desktops, zones), yggdrasil-snap,
//! yggdrasil-close and yggdrasil-idle (the pointer) do. The programs themselves are run in tests/apps.rs.
//!
//! Every test starts a compositor of its own in a private folder and has a time limit; the layer is given that folder and the
//! compositor's Wayland socket, never the running desktop's.

mod common;

use std::ffi::OsString;
use std::time::{Duration, Instant};

use common::*;
use wayland_client::Proxy;
use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;
use yggdrasil_wm::{Desk, Desktops};

const BLUE: u32 = 0xff0000ff;
const GREEN: u32 = 0xff00ff00;
const RED: u32 = 0xffff0000;

// xdg_toplevel states
const MAXIMIZED: u32 = 1;

/// The layer as a program inside this compositor finds it.
fn desk(comp: &Compositor) -> Desk {
    let run = comp.dir.join("run").into_os_string();
    let display: OsString = comp.wayland.file_name().unwrap().into();
    let d = Desk::from_env(|k| match k {
        "XDG_RUNTIME_DIR" => Some(run.clone()),
        "WAYLAND_DISPLAY" => Some(display.clone()),
        _ => None,
    })
    .expect("the compositor is found");
    assert!(d.0.ctl.exists(), "{d:?}");
    d
}

/// A bar (32, reserved) and a dock (64, reserved) as the panel makes them.
fn bar_and_dock(c: &mut Client) -> (LayerSurf, LayerSurf) {
    let bar = c.layer_with(0, Layer::Top, "test-bar", Anchor::Top | Anchor::Left | Anchor::Right, (0, 32), 32, KeyboardInteractivity::None);
    c.draw_layer(&bar, RED);
    let dock = c.layer_with(0, Layer::Top, "test-dock", Anchor::Bottom, (600, 64), 64, KeyboardInteractivity::None);
    c.draw_layer(&dock, GREEN);
    (bar, dock)
}

/// Draw a window again at the size the compositor last gave it, until it is listed at that size.
fn settle(comp: &Compositor, c: &mut Client, w: &Window, app_id: &str, argb: u32) -> WinInfo {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        c.roundtrip();
        let given = c.state.wins[w.index].size;
        let info = comp.window(app_id).unwrap_or_else(|| panic!("{app_id} is listed"));
        if given.0 <= 0 || info.size == given {
            return info;
        }
        assert!(Instant::now() < deadline, "{app_id} did not settle at {given:?}: {info:?}");
        c.draw(w, given, argb);
    }
}

#[test]
fn the_tools_read_the_windows_screens_and_desktops() {
    let _l = limit(60, "reading through the layer");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let _layers = bar_and_dock(&mut c);
    let a = c.window("test.a", "A window");
    c.draw(&a, (400, 300), BLUE);
    let b = c.window("test.b", "B window");
    c.draw(&b, (500, 400), BLUE);
    let d = desk(&comp);

    let wins = d.windows();
    assert_eq!(
        wins.iter().map(|w| (w.class.as_str(), w.title.as_str())).collect::<Vec<_>>(),
        [("test.a", "A window"), ("test.b", "B window")]
    );
    let info = comp.window("test.a").unwrap();
    assert_eq!(wins[0].at, Some((info.at.0 as f64, info.at.1 as f64)));
    assert_eq!(wins[0].size, Some((400.0, 300.0)));
    assert_eq!((wins[0].workspace, wins[0].floating, wins[0].minimized), (Some(1), Some(true), false));
    assert_eq!(wins[0].monitor.as_deref(), Some("HEADLESS-1"));
    assert_ne!(wins[0].id, wins[1].id);
    assert_eq!(d.active_window().map(|w| w.class), Some("test.b".into()), "the newest window has the keyboard");
    assert_eq!(d.find("test.a", "renamed").map(|w| w.id), Some(wins[0].id.clone()), "the only window of its app");

    let screens = d.screens();
    assert_eq!(screens.len(), 1);
    let s = &screens[0];
    assert_eq!(
        (s.name.as_str(), s.x, s.y, s.width, s.height, s.scale, s.reserved),
        ("HEADLESS-1", 0, 0, 1600, 900, Some(1.0), [0, 32, 0, 64])
    );
    assert!(s.focused);
    let free: Vec<String> = comp.must("free");
    assert_eq!(free, ["HEADLESS-1\t0,32\t1600x804"]);
    assert_eq!(s.monitor().free_area(), (0, 32, 1600, 804), "the zones' free room is the compositor's");
    assert_eq!(d.focused_screen().map(|s| s.name), Some("HEADLESS-1".into()));

    comp.must("pointer 100 200");
    assert_eq!(d.cursor(), Some((100.0, 200.0)));
    assert_eq!(d.super_held(), Some(false));

    // the desktops: the one shown, and those holding a window
    assert_eq!(d.desktops(), Desktops { ids: vec![1], at: 0 });
    assert_eq!(d.max_desktops(), 9);
    d.show_desktop("2");
    assert_eq!(comp.must("workspace"), ["2"]);
    assert_eq!(d.desktops(), Desktops { ids: vec![1, 2], at: 1 }, "an empty desktop exists while it is shown");
    d.show_desktop("1");
    assert_eq!(comp.must("workspace"), ["1"]);
    d.send_to_desktop(&wins[0].id, "3");
    comp.wait(10, "A on desktop 3", |c| c.window("test.a").is_some_and(|w| w.workspace == 3));
    assert_eq!(d.desktops(), Desktops { ids: vec![1, 3], at: 0 });
    d.show_desktop("5");
    assert_eq!(comp.must("workspace"), ["5"], "a fifth desktop is made when it is shown");
    d.show_desktop("10");
    d.show_desktop("special:minimized");
    assert_eq!(comp.must("workspace"), ["5"], "nine desktops at most; nothing else is shown");
    d.show_desktop("1");
    assert_eq!(comp.must("workspace"), ["1"]);
    assert_eq!(comp.must("workspaces").len(), 4, "the empty fifth went when it was left");

    // the dock's own minimize and restore are wlr-foreign-toplevel's here: the layer leaves them to it
    assert!(comp.window("test.b").is_some_and(|w| !w.has("minimized")));
}

/// A screen that is turned is read as turned (Settings > Displays draws and offers it that way): the turn is the control
/// socket's `transform` answer, not part of a `screens` line.
#[test]
fn the_tools_read_a_screens_turn() {
    let _l = limit(60, "a turned screen through the layer");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let d = desk(&comp);
    assert_eq!(d.screens().iter().map(|s| s.transform).collect::<Vec<_>>(), [0]);
    comp.must("transform HEADLESS-1 1");
    assert_eq!(d.screens().iter().map(|s| s.transform).collect::<Vec<_>>(), [1]);
    let all = d.screens_all();
    assert_eq!((all[0].name.as_str(), all[0].transform), ("HEADLESS-1", 1), "the list with every screen too");
    // the mode's size stays the size before the turn, as the type says
    assert_eq!((all[0].width, all[0].height), (1600, 900));
}

/// How long a screen has shown the desktop, which the panel asks before a press answers a question (YGG-516): no time while it is
/// off, locked, covered by one of our own programs or another terminal's, or while the compositor shows something of its own over
/// it (the window switcher, its hint, the question of an empty desktop), and from the start once it shows again. Another program's
/// panel over all of it changes nothing, nor does what covers another screen.
#[test]
fn the_tools_know_how_long_a_screen_has_shown_the_desktop() {
    let _l = limit(60, "how long a screen shows the desktop");
    let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
    let mut c = comp.connect();
    let d = desk(&comp);
    let shown = |screen: &str| d.shown_for(screen).unwrap_or_else(|| panic!("{screen}: no answer"));
    let (one, two) = (|| shown("HEADLESS-1"), || shown("HEADLESS-2"));
    // it shows again since `at`
    let again = |at: Instant, what: &str| {
        assert!(one() <= at.elapsed(), "{what}: from the start");
        std::thread::sleep(Duration::from_millis(30));
        assert!(one() >= Duration::from_millis(20), "{what}: it counts");
    };
    std::thread::sleep(Duration::from_millis(300));
    let before = two();
    assert!(one() >= Duration::from_millis(300) && before >= Duration::from_millis(300));
    assert_eq!(d.shown_for("HEADLESS-9"), None, "no such screen");

    comp.must("power HEADLESS-1 off");
    assert_eq!(one(), Duration::ZERO, "off");
    let at = Instant::now();
    comp.must("power HEADLESS-1 on");
    again(at, "lit");

    let ours = ["dim", "splash", "shot", "colorpicker"].map(|n| (format!("yggdrasil-{n}"), true));
    for (namespace, covers) in ours.iter().chain(&[("test-over".to_string(), false)]) {
        let (all, still) = (Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right, one());
        let l = c.layer_with(0, Layer::Overlay, namespace, all, (0, 0), -1, KeyboardInteractivity::None);
        c.draw_layer(&l, BLUE);
        assert_eq!(one() == Duration::ZERO, *covers, "{namespace}");
        let at = Instant::now();
        l.layer.destroy();
        l.surface.destroy();
        c.roundtrip();
        match covers {
            true => again(at, namespace),
            false => assert!(one() > still, "{namespace}: it went on showing"),
        }
    }

    // the compositor's own pictures, over every panel: the hint, for a moment, the switcher, and an empty desktop's question
    comp.must("pointer 100 100");
    comp.must("key alt+Tab");
    assert_eq!(one(), Duration::ZERO, "no window to switch to: the hint");
    comp.wait(5, "the hint gone", |_| one() > Duration::ZERO);
    let w = c.window("test.a", "A");
    c.draw(&w, (400, 300), BLUE);
    comp.must("key-down alt");
    comp.must("key Tab");
    assert_eq!(one(), Duration::ZERO, "the switcher");
    let at = Instant::now();
    comp.must("key-up alt");
    again(at, "a window chosen");
    std::fs::write(comp.dir.join("home/.config/yggdrasil/workspaces.conf"), "default = ask\n").unwrap();
    comp.must("reload");
    comp.must("workspace 2");
    assert_eq!(one(), Duration::ZERO, "an empty desktop's question");
    let at = Instant::now();
    comp.must("key Return");
    again(at, "answered");
    assert!(two() > before + Duration::from_millis(60), "the other screen showed all the time");

    let mgr: ExtSessionLockManagerV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("ext-session-lock");
    let lock = mgr.lock(&c.qh, ());
    c.until("locked", |s| s.locked);
    assert_eq!((one(), two()), (Duration::ZERO, Duration::ZERO), "locked");
    let at = Instant::now();
    lock.unlock_and_destroy();
    c.roundtrip();
    again(at, "unlocked");

    comp.must("away on");
    assert_eq!((one(), two()), (Duration::ZERO, Duration::ZERO), "another terminal has the screens");
    let at = Instant::now();
    comp.must("away off");
    again(at, "back from it");
}

#[test]
fn the_tools_place_maximize_minimize_and_close_windows() {
    let _l = limit(60, "acting through the layer");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let _layers = bar_and_dock(&mut c);
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    let d = desk(&comp);
    let id = d.active_window().unwrap().id;

    // a zone (the panel's window zones), and a half (yggdrasil-snap)
    let answers = d.place(&id, (8, 40, 784, 788));
    assert_eq!(answers.iter().map(|(_, a)| a.as_deref()).collect::<Vec<_>>(), [Some("ok")]);
    assert_eq!(settle(&comp, &mut c, &a, "test.a", BLUE).rect(), (8, 40, 784, 788));
    assert!(d.snap_active((800, 32, 800, 804)));
    assert_eq!(settle(&comp, &mut c, &a, "test.a", BLUE).rect(), (800, 32, 800, 804));
    // a place far outside every screen is refused
    assert_eq!(d.place(&id, (0, 0, 0, 10))[0].1.as_deref().map(|a| a.contains("size")), Some(true));
    assert!(d.place("not-a-number", (0, 0, 10, 10)).is_empty());

    // Super+Up twice (yggdrasil-snap up): maximized to the free room (less the session's gap), then back
    assert!(d.maximize_active());
    let info = settle(&comp, &mut c, &a, "test.a", BLUE);
    assert!(info.has("maximized") && c.state.wins[a.index].states.contains(&MAXIMIZED), "{info:?}");
    assert_eq!(info.rect(), maximized_in((0, 32, 1600, 804)));
    assert!(d.maximize_active());
    let info = settle(&comp, &mut c, &a, "test.a", BLUE);
    assert!(!info.has("maximized"), "{info:?}");
    // a maximized window placed in a zone is a plain window there
    assert!(d.maximize_active());
    settle(&comp, &mut c, &a, "test.a", BLUE);
    assert!(d.snap_active((0, 32, 800, 804)));
    let info = settle(&comp, &mut c, &a, "test.a", BLUE);
    assert!(!info.has("maximized") && info.rect() == (0, 32, 800, 804), "{info:?}");

    // Super+Down (yggdrasil-snap down) and the keep-running programs' close: minimized
    assert!(d.minimize_active());
    comp.wait(10, "A minimized", |c| c.window("test.a").is_some_and(|w| w.has("minimized")));
    assert!(d.windows()[0].minimized);
    assert_eq!(d.active_window(), None, "a minimized window does not have the keyboard");
    assert!(!d.close_active(), "nothing in front to close");

    // yggdrasil-close: the window is asked to close (the program may still ask to save first)
    let b = c.window("test.b", "B");
    c.draw(&b, (300, 200), BLUE);
    assert!(d.close_active());
    c.until("B asked to close", |s| s.wins[b.index].close_asked);
    assert!(!c.state.wins[a.index].close_asked);

    // yggdrasil-idle hides the pointer while the screen is dimmed, and puts it back
    assert_eq!(d.pointer_timeout(), Some(0.0));
    d.set_pointer_timeout(0.25);
    assert_eq!(d.pointer_timeout(), Some(0.25));
    assert_eq!(comp.must("pointer-timeout"), ["0.25"]);
    d.set_pointer_timeout(0.0);
    assert_eq!(d.pointer_timeout(), Some(0.0));
    assert!(comp.ctl("pointer-timeout -1").is_err() && comp.ctl("pointer-timeout nan").is_err());

    // the magnifier (yggdrasil-zoom and Settings > Accessibility > Zoom): read and set, kept between 1 and 8
    assert_eq!(d.zoom(), Some(1.0));
    d.set_zoom(2.5);
    assert_eq!(d.zoom(), Some(2.5));
    assert_eq!(comp.must("zoom"), ["2.5"]);
    d.set_zoom(20.0);
    assert_eq!(d.zoom(), Some(8.0));
    d.set_zoom(1.0);
    assert_eq!(d.zoom(), Some(1.0));
}

#[test]
fn a_tiled_window_is_floated_where_it_is_put() {
    let _l = limit(60, "placing a tiled window");
    let comp = Compositor::start_with(&["--size", "1600x900"], |dir| {
        let conf = dir.join("home/.config/yggdrasil");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(conf.join("workspaces.conf"), "default = tiling\n").unwrap();
    });
    let mut c = comp.connect();
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    let info = settle(&comp, &mut c, &a, "test.a", BLUE);
    assert!(info.has("tiled"), "the workspace tiles: {info:?}");
    let d = desk(&comp);
    let w = d.active_window().unwrap();
    assert_eq!(w.floating, Some(false));
    d.place(&w.id, (100, 100, 600, 400));
    let info = settle(&comp, &mut c, &a, "test.a", BLUE);
    assert!(info.has("floating") && info.rect() == (100, 100, 600, 400), "{info:?}");
}

/// YGG-500: one of our programs, dragged by a finger, asks for its window to follow it (`finger-move`): as for a program's own
/// request, a maximized window goes back to its earlier size under the finger, and follows it until it lifts. Refused with no
/// finger down on the window, and for a full screen one.
#[test]
fn a_window_follows_the_finger_on_it_until_it_lifts() {
    let _l = limit(60, "finger-move");
    let comp = Compositor::start(&["--size", "1000x600"]);
    let mut c = comp.connect();
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    let d = desk(&comp);
    let id = d.active_window().unwrap().id;
    d.place(&id, (100, 100, 400, 300));
    let mut other = comp.connect();
    let b = other.window("test.b", "B");
    other.draw(&b, (100, 100), GREEN);
    let b_id = d.active_window().unwrap().id;
    d.place(&b_id, (850, 450, 100, 100));
    assert!(!d.move_with_finger(&id), "no finger is down");
    comp.must("touch-down 0 900 500");
    assert!(!d.move_with_finger(&id), "the finger is on another program's window");
    comp.must("touch-up 0");

    // floating: as far as the finger has gone since it touched
    comp.must("touch-down 0 200 110");
    comp.must("touch-move 0 210 115");
    assert!(d.move_with_finger("active"));
    comp.must("touch-move 0 250 150");
    assert_eq!(comp.window("test.a").unwrap().rect(), (150, 140, 400, 300));
    comp.must("touch-up 0");
    assert!(!d.move_with_finger(&id), "the finger has lifted");
    comp.must("touch-down 0 300 200");
    comp.must("touch-move 0 400 300");
    assert_eq!(comp.window("test.a").unwrap().rect(), (150, 140, 400, 300), "the next finger is the program's again");
    comp.must("touch-up 0");

    // maximized: its earlier size, the finger still 70 % along it and 12 pixels down
    comp.must("key super+Up");
    assert_eq!(settle(&comp, &mut c, &a, "test.a", BLUE).rect(), maximized_in((0, 0, 1000, 600)));
    comp.must("touch-down 0 696 21");
    assert!(d.move_with_finger("active"));
    comp.must("touch-move 0 750 200");
    let info = settle(&comp, &mut c, &a, "test.a", BLUE);
    assert_eq!(info.rect(), (470, 188, 400, 300));
    assert!(!info.has("maximized"), "{info:?}");
    comp.must("touch-up 0");

    c.roundtrip();
    a.toplevel.set_fullscreen(None);
    settle(&comp, &mut c, &a, "test.a", BLUE);
    comp.must("touch-down 0 500 300");
    assert!(!d.move_with_finger("active"), "a full screen window stays");
    comp.must("touch-up 0");
}

#[test]
fn a_window_title_cannot_add_lines_to_the_answers() {
    let _l = limit(30, "titles");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let a = c.window("test.a", "two\nlines\tand a tab");
    c.draw(&a, (200, 100), BLUE);
    let d = desk(&comp);
    let wins = d.windows();
    assert_eq!(wins.len(), 1);
    assert_eq!(wins[0].title, "two lines and a tab");
    assert_eq!(comp.windows().len(), 1);
}

#[test]
fn the_task_manager_the_clipboard_and_settings_through_the_layer() {
    let _l = limit(60, "task manager, clipboard, settings");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let _layers = bar_and_dock(&mut c);
    let a = c.window("test.editor", "Editor");
    c.draw(&a, (400, 300), BLUE);
    let t = c.window("org.example.terminal", "Terminal");
    c.draw(&t, (400, 300), BLUE);
    let d = desk(&comp);

    // the Task Manager: each window with its process (here the test's own), brought to the front, closed
    let wins = d.windows();
    assert!(wins.iter().all(|w| w.pid == Some(std::process::id())), "{wins:?}");
    let editor = wins.iter().find(|w| w.class == "test.editor").unwrap().id.clone();
    assert!(d.focus_window(&editor));
    comp.wait(10, "the editor in front", |c| c.focus() == "window\ttest.editor\tEditor");
    assert!(!d.focus_window("99999") && !d.close_window("x; quit"));

    // the clipboard's paste: Ctrl+V pressed in the window in front by the compositor, Ctrl+Shift+V for a terminal
    c.roundtrip();
    let before = c.state.keys.len();
    assert!(d.paste(false));
    c.roundtrip();
    let keys: Vec<(bool, u32)> = c.state.keys[before..].iter().map(|(s, k)| (*s == a.surface.id(), *k)).collect();
    assert_eq!(keys, [(true, 29), (true, 47)], "Ctrl, then V, in the editor");
    // Settings' "bring my window back": by its class
    assert!(d.focus_class("org.example.terminal"));
    comp.wait(10, "the terminal in front", |c| c.focus() == "window\torg.example.terminal\tTerminal");
    let before = c.state.keys.len();
    assert!(d.paste(true));
    c.roundtrip();
    let keys: Vec<u32> = c.state.keys[before..].iter().filter(|(s, _)| *s == t.surface.id()).map(|(_, k)| *k).collect();
    assert_eq!(keys, [29, 42, 47]);
    assert!(!d.focus_class("no.such.app"));

    // the shortcut lists: the compositor's own bindings with their modifier masks
    let binds = d.binds().unwrap();
    assert!(
        binds.iter().any(|b| b.modmask == 64 && b.key == "q" && b.desc == "Close the window (programs that keep running: hide it)"),
        "{binds:?}"
    );
    assert!(!yggdrasil_conf::shortcuts::list(&binds).is_empty());
    assert_eq!(d.reload(), Ok(()));

    // the screens for Settings > Displays; the pointer's theme (ygg-theme); the installer's keyboard try-out; the lock's splash
    let all = d.screens_all();
    assert_eq!((all.len(), all[0].width, all[0].height), (1, 1600, 900));
    assert!(d.set_cursor("Yggdrasil", 24) && !d.set_cursor("../x", 24));
    assert_eq!(comp.must("cursor-theme"), ["Yggdrasil 24"]);
    assert!(d.set_keyboard("de", "nodeadkeys"));
    assert_eq!(comp.must("keyboard"), ["de nodeadkeys"]);
    assert!(!d.set_keyboard("no-such-layout-here", ""), "a layout that cannot be loaded is refused");
    assert!(d.set_keyboard("us", ""));
    assert_eq!(d.has_layer("test-bar"), Some(true));
    assert_eq!(d.has_layer("yggdrasil-panel"), Some(false));

    // closing from the Task Manager: the window is asked
    assert!(d.close_window(&editor));
    c.until("the editor asked to close", |s| s.wins[a.index].close_asked);
}

#[test]
fn paste_is_refused_while_locked_and_exit_ends_the_compositor() {
    let _l = limit(60, "paste while locked, exit");
    let mut comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let a = c.window("test.a", "A");
    c.draw(&a, (200, 100), BLUE);
    let d = desk(&comp);
    let mut l = comp.connect();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).expect("ext-session-lock");
    let lock = mgr.lock(&l.qh, ());
    let s = l.compositor.create_surface(&l.qh, ());
    let _ls = lock.get_lock_surface(&s, &l.wl_outputs[0].clone(), &l.qh, 0);
    l.until("locked", |s| s.locked);
    assert!(!d.paste(false), "nothing is pressed into the lock screen");
    assert!(d.exit());
    let deadline = Instant::now() + Duration::from_secs(10);
    while comp.child.try_wait().ok().flatten().is_none() {
        assert!(Instant::now() < deadline, "the compositor ends");
        std::thread::sleep(Duration::from_millis(50));
    }
}
