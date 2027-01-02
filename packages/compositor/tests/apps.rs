//! Yggdrasil's own programs on the headless compositor: the panel (bar, dock, wallpaper, notifications, the start menu, its desktop
//! buttons and window zones), Settings (an egui window drawn in software), the lock screen (in its test-auth build) and the
//! session's window keys yggdrasil-snap and yggdrasil-close, with a terminal stand-in of the tests' own (tests/common's window,
//! which records the keys it gets).
//!
//! The programs are the ones built from this repository, named by variables (nothing is looked up in PATH):
//!   YGGDRASIL_TEST_PANEL     target/debug/yggdrasil-panel
//!   YGGDRASIL_TEST_SETTINGS  target/debug/yggdrasil-settings
//!   YGGDRASIL_TEST_LOCK      yggdrasil-lock built with `--features test-auth` (refused otherwise: a real build would check the
//!                            password with PAM)
//!   YGGDRASIL_TEST_SPLASH, YGGDRASIL_TEST_GREETER
//!                            yggdrasil-splash and yggdrasil-greeter (packages/lock)
//!   YGGDRASIL_TEST_SHOT_TOOL yggdrasil-shot (packages/lock), for text from the screen (apps/words.rs)
//!   YGGDRASIL_TEST_COLORPICKER
//!                            target/debug/yggdrasil-colorpicker, for Screen Ruler (apps/ruler.rs)
//!   YGGDRASIL_TEST_SNAP      target/debug/yggdrasil-snap (packages/wm)
//!   YGGDRASIL_TEST_CLOSE     target/debug/yggdrasil-close (packages/wm)
//!   YGGDRASIL_TEST_LOGOUT    target/debug/yggdrasil-logout (packages/wm); it runs with stand-ins for systemd-cat, notify-send,
//!                            loginctl and systemctl as its only PATH, so it never locks or stops anything of the real desktop
//!   YGGDRASIL_TEST_IDLE      target/debug/yggdrasil-idle
//!   YGGDRASIL_TEST_POLKIT    target/debug/yggdrasil-polkit, for its password box (hold.rs has its other one)
//!   YGGDRASIL_TEST_THEME     target/debug/ygg-theme (packages/theme), which the panel runs in apps/follows.rs
//!   YGGDRASIL_TEST_ARGUS_APP, YGGDRASIL_TEST_FLIPPER_FAKE
//!                            the Argus repository's argus-app and flipper-fake (argus-tools/target/debug); the smoke test of the
//!                            Argus app runs against the fake Flipper on a Unix socket only. Both are optional even in CI (they come
//!                            from another repository): Argus's argus-tools/crates/argus-app/smoke-yggdrasil.sh names them
//!                            (and YGGDRASIL_TEST_ARGUS_LIB, a folder with the SQLite library the test image lacks)
//! A test whose program is not named is skipped, unless YGGDRASIL_TEST_APPS_REQUIRED is set (CI's compositor-headless job).
//! tests/apps-podman.sh runs these in a container with no devices and no network.
//!
//! Each program runs with nothing of the running desktop: an empty environment but for PATH=/usr/bin, the compositor's private
//! runtime folder and home, its Wayland socket, a session bus of the test's own (no service activation), no system bus, and empty
//! folders in place of /dev/input (YGGDRASIL_PANEL_INPUT: the panel never reads the computer's mice), of /proc for the panel's
//! game-time check and its watch on nearly full drives (YGGDRASIL_PANEL_PROC: a game running on the computer does not hold a
//! test's slideshow, and its full drive brings no pop-up) and of the integration files (YGGDRASIL_PANEL_ADDONS: the computer's
//! add-ons are not run, and a warning of its security monitor brings no pop-up). It dies with the test.
//!
//! The tests of questions give the panel shorter times, which a debug build alone takes: YGGDRASIL_PANEL_TOAST_MS, how long a
//! pop-up stays (7 s), and YGGDRASIL_PANEL_SEEN_MS, how long a question is there before it takes a press (half a second). The
//! tests of a wallpaper that goes through the day (apps/day.rs) tell the panel and the lock screen what time it is in the same way:
//! YGGDRASIL_TEST_TIME names a file with it.
//! The dock's icons, its three parts and its cards on every edge: apps/dock.rs.

mod common;
#[path = "apps/day.rs"]
mod day;
#[path = "apps/dock.rs"]
mod dock;
#[path = "apps/follows.rs"]
mod follows;
#[path = "apps/ruler.rs"]
mod ruler;
#[path = "apps/silent.rs"]
mod silent;
#[path = "apps/words.rs"]
mod words;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use rustix::fs::inotify::WatchFlags;
use wayland_client::Proxy;
use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::Layer,
    zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity},
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

const BLUE: u32 = 0xff0000ff;
const RED: u32 = 0xffff0000;
const RGB_BLUE: (u8, u8, u8) = (0, 0, 255);
/// The panel's file for a wallpaper that is not there: a debug build takes seconds to draw a picture.
const NO_PICTURE: &str = "/no/picture.png\n";

/// What a line between two parts of the dock adds to its length: itself, and the gap on its other side.
const LINE: i32 = 11;

/// The room the compositor leaves free for windows on an output (its `free` list), checked against the bar and the dock: below
/// the bar, above the dock.
fn free_room(comp: &Compositor, output: &str) -> (i32, i32, i32, i32) {
    let line = comp.must("free").into_iter().find(|l| l.starts_with(&format!("{output}\t"))).expect("the output's free room");
    let p: Vec<&str> = line.split('\t').collect();
    let (at, size) = (pair(p[1], ','), pair(p[2], 'x'));
    let layers = comp.layers();
    let bar = layer(&layers, "yggdrasil-panel").expect("the bar");
    let dock = layer(&layers, "yggdrasil-dock").expect("the dock");
    assert_eq!(at.1, bar.at.1 + bar.size.1, "the free room starts under the bar");
    assert!(at.1 + size.1 <= dock.at.1, "the free room ends above the dock: {line} {dock:?}");
    (at.0, at.1, size.0, size.1)
}

/// Re-draw the stand-in window at whatever size it was last given, until it is listed at that size.
fn settle(comp: &Compositor, c: &mut Client, w: &Window, app_id: &str, argb: u32) -> WinInfo {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        c.roundtrip();
        let given = c.state.wins[w.index].size;
        let info = comp.window(app_id).expect("the stand-in is listed");
        if given.0 <= 0 || info.size == given {
            return info;
        }
        assert!(Instant::now() < deadline, "{app_id} did not settle at {given:?}: {info:?}");
        c.draw(w, given, argb);
    }
}

/// YGG-627: Super opens and closes the start menu with no program in between (there is none on the compositor's PATH), and locking
/// closes an open menu.
#[test]
fn super_reaches_the_panel_without_a_program_and_the_lock_closes_its_menu() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "Super and the panel");
    let comp = Compositor::start_env(&["--size", "1280x800"], &[("PATH", "/nowhere")], |_| {});
    let bus = Bus::start(&comp.dir);
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|x| x.size.0 > 0));
    let open = |c: &Compositor| c.focus().starts_with("layer\tyggdrasil-popup\t");
    let shut = |c: &Compositor| layer(&c.layers(), "yggdrasil-popup").is_none();
    for key in ["super", "rsuper"] {
        comp.must(&format!("key {key}"));
        wait_for(&comp, &mut p, 10, "the start menu", open);
        comp.must(&format!("key {key}"));
        wait_for(&comp, &mut p, 10, "the start menu closed", shut);
    }
    // three fingers on a touchpad: up opens it and leaves it open, down closes it and leaves it closed (YGG-644)
    for _ in 0..2 {
        comp.must("swipe 3 0 -200");
        wait_for(&comp, &mut p, 10, "the start menu from the touchpad", open);
        std::thread::sleep(Duration::from_millis(200));
        assert!(open(&comp));
    }
    for _ in 0..2 {
        comp.must("swipe 3 0 200");
        wait_for(&comp, &mut p, 10, "the start menu closed from the touchpad", shut);
        std::thread::sleep(Duration::from_millis(200));
        assert!(shut(&comp));
    }
    comp.must("key super");
    wait_for(&comp, &mut p, 10, "the start menu again", open);
    let mut l = Locker::ask(&comp);
    l.until_told();
    wait_for(&comp, &mut p, 10, "the menu closed by the lock", shut);
    l.unlock(&comp);
    std::thread::sleep(Duration::from_millis(300));
    assert!(shut(&comp), "it stays closed: {}", p.log());
}

#[test]
fn the_panel_draws_its_bar_dock_and_wallpaper_and_windows_keep_clear_of_them() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "panel");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bg = background(&comp.screenshot("HEADLESS-1"));
    let bus = Bus::start(&comp.dir);
    // a wallpaper of the test's own (the panel draws one in Yggdrasil's own session when one is chosen)
    let home = comp.dir.join("home");
    std::fs::create_dir_all(home.join(".config/yggdrasil")).unwrap();
    let wall = home.join("wallpaper.png");
    {
        let mut enc = png::Encoder::new(std::fs::File::create(&wall).unwrap(), 64, 64);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let px: Vec<u8> = (0..64 * 64).flat_map(|i| [40u8, 120, (i % 64 * 4) as u8]).collect();
        enc.write_header().unwrap().write_image_data(&px).unwrap();
    }
    std::fs::write(home.join(".config/yggdrasil/wallpaper"), format!("{}\n", wall.display())).unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar, the dock and the wallpaper", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock", "yggdrasil-wallpaper"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    let layers = comp.layers();
    let bar = layer(&layers, "yggdrasil-panel").unwrap();
    assert_eq!((bar.output.as_str(), bar.layer.as_str(), bar.at, bar.size.0), ("HEADLESS-1", "Top", (0, 0), 1600), "{bar:?}");
    let wall = layer(&layers, "yggdrasil-wallpaper").unwrap();
    assert_eq!((wall.layer.as_str(), wall.at, wall.size), ("Background", (0, 0), (1600, 900)));
    let dock = layer(&layers, "yggdrasil-dock").unwrap();
    assert_eq!(dock.layer, "Top");
    assert!(dock.at.1 + dock.size.1 <= 900 && dock.at.1 > 450, "the dock at the bottom: {dock:?}");
    let room = free_room(&comp, "HEADLESS-1");
    // the room ends where the dock's shelf begins (its surface is higher: room for the icons to grow): its distance from the edge
    // is counted once
    let conf = yggdrasil_conf::PanelConf::default();
    assert_eq!(room.1 + room.3, 900 - (conf.dock_icon + 24 + conf.dock_gap) as i32, "{dock:?}");

    // drawn: the bar, the dock and the wallpaper are pictures, not the compositor's empty background
    std::thread::sleep(Duration::from_millis(500));
    let pic = comp.screenshot("HEADLESS-1");
    assert!(pic.share_not((0, 0, 1600, bar.size.1), bg) > 0.5, "the bar is drawn");
    assert!(pic.share_not((dock.at.0, dock.at.1, dock.size.0, dock.size.1), bg) > 0.5, "the dock is drawn");
    assert!(pic.share_not(room, bg) > 0.9, "the wallpaper is drawn");

    // the panel serves notifications and its own name on the test's bus
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(bus.has("org.freedesktop.Notifications") && bus.has("org.yggdrasil.Panel")) {
        assert!(Instant::now() < deadline, "the panel's bus names: {}", p.log());
        std::thread::sleep(Duration::from_millis(100));
    }

    // a window (the terminal stand-in) opens centred in the room the bar and the dock leave, and maximizes to that room (less
    // the bar's gap over the dock)
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let t = c.window("test.terminal", "Terminal");
    c.draw(&t, (640, 400), BLUE);
    let info = comp.window("test.terminal").unwrap();
    let want = (room.0 + (room.2 - 640) / 2, room.1 + (room.3 - 400) / 2);
    assert!((info.at.0 - want.0).abs() <= 1 && (info.at.1 - want.1).abs() <= 1, "centred in {room:?}: {info:?}");
    comp.must("key super+Up");
    let info = settle(&comp, &mut c, &t, "test.terminal", BLUE);
    assert_eq!(info.rect(), maximized_over_dock(room), "maximized to the room the bar and dock leave");
    comp.must("key super+Up");
    settle(&comp, &mut c, &t, "test.terminal", BLUE);

    // a notification shows as a toast and leaves the keyboard where it was
    let id = bus
        .call(&[
            "call",
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            "susssasa{sv}i",
            "headless-test",
            "0",
            "",
            "Headless",
            "A notification on the test compositor",
            "0",
            "0",
            "5000",
        ])
        .expect("Notify");
    assert!(id.starts_with("u "), "a notification id: {id}");
    wait_for(&comp, &mut p, 10, "the toast", |c| layer(&c.layers(), "yggdrasil-toast").is_some());
    let toast = layer(&comp.layers(), "yggdrasil-toast").cloned().unwrap();
    assert_eq!(toast.layer, "Overlay");
    assert!(toast.at.0 + toast.size.0 <= 1600 && toast.at.1 + toast.size.1 <= 900, "on the screen: {toast:?}");
    assert_eq!(comp.focus(), "window\ttest.terminal\tTerminal", "a toast does not take the keyboard");

    // the start menu takes the keyboard at once (exclusive), and gives it back when it closes
    bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ToggleStart"]).expect("ToggleStart");
    comp.wait(10, "the start menu with the keyboard", |c| c.focus().starts_with("layer\tyggdrasil-popup\t"));
    // (modifier keys such as the Super of Super+Up reach the window too: only the others count here)
    let typed = |c: &Client| c.state.keys.iter().filter(|(_, k)| ![29, 42, 54, 56, 97, 100, 125, 126].contains(k)).count();
    let before = typed(&c);
    comp.must("type x");
    c.roundtrip();
    assert_eq!(typed(&c), before, "keys go to the menu, not the window");
    bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ToggleStart"]).expect("ToggleStart");
    comp.wait(10, "the keyboard back on the window", |c| c.focus() == "window\ttest.terminal\tTerminal");
    comp.must("type ls");
    c.roundtrip();
    let last: Vec<(bool, u32)> = c.state.keys.iter().rev().take(2).rev().map(|(s, k)| (s == &t.surface.id(), *k)).collect();
    assert_eq!(last, [(true, 38), (true, 31)], "typing reaches the window again");

    // a smaller screen: the bar and the wallpaper follow it
    comp.must("resize HEADLESS-1 1280x720");
    comp.wait(10, "the bar at the new width", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|b| b.size.0 == 1280));
    comp.wait(60, "the wallpaper at the new size", |c| layer(&c.layers(), "yggdrasil-wallpaper").is_some_and(|w| w.size == (1280, 720)));
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A notification that takes a typed reply (the `inline-reply` action chat apps send through libnotify and Electron): its pop-up shows
/// a reply field and takes no keyboard by itself; a click on the field gives the pop-up the keyboard, what is typed there goes to
/// the app as NotificationReplied when Enter is pressed, the notification closes as dismissed by the user, and the keyboard goes
/// back to the window that had it. Escape, or a click on a window, leaves the field the same way and sends nothing. Nothing ticks
/// while the field waits.
#[test]
fn a_reply_typed_into_a_notifications_pop_up_goes_to_its_app() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a reply typed into a pop-up");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|x| x.size.0 > 0));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !bus.has("org.freedesktop.Notifications") {
        assert!(Instant::now() < deadline, "the panel's notification service: {}", p.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    const N: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";
    let caps = bus.call(&["call", N, PATH, N, "GetCapabilities"]).expect("GetCapabilities");
    assert!(caps.contains("\"inline-reply\""), "the service says it takes replies: {caps}");
    // what the panel tells the apps, heard as an app hears it
    let heard = comp.dir.join("heard");
    let mut cmd = Command::new("/usr/bin/dbus-monitor");
    cmd.arg("--address")
        .arg(&bus.address)
        .arg(format!("type='signal',interface='{N}'"))
        .env_clear()
        .stdout(std::fs::File::create(&heard).unwrap())
        .stderr(Stdio::null());
    let monitor = App { child: dies_with_test(&mut cmd).spawn().expect("dbus-monitor (the dbus package) runs"), log: heard };
    let signal = |member: &str, id: u32| -> Option<String> {
        monitor
            .log()
            .split("\nsignal ")
            .find(|b| b.contains(&format!("member={member}\n")) && b.contains(&format!("uint32 {id}\n")))
            .map(str::to_string)
    };

    // a window with the keyboard (what the person works in while the chat's message comes)
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let t = c.window("test.terminal", "Terminal");
    c.draw(&t, (640, 400), BLUE);
    comp.wait(10, "the window with the keyboard", |c| c.focus() == "window\ttest.terminal\tTerminal");
    let window_keys = |c: &Client| c.state.keys.iter().filter(|(s, _)| s == &t.surface.id()).count();

    let notify = |summary: &str| -> u32 {
        let id = bus
            .call(&[
                "call",
                N,
                PATH,
                N,
                "Notify",
                "susssasa{sv}i",
                "Chat",
                "0",
                "",
                summary,
                "Lunch at noon?",
                "4",
                "default",
                "Open",
                "inline-reply",
                "Reply",
                "2",
                "x-kde-reply-placeholder-text",
                "s",
                "Reply to the chat",
                "suppress-sound",
                "b",
                "true",
                "0",
            ])
            .expect("Notify");
        id.trim().strip_prefix("u ").and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("a notification id: {id}"))
    };
    // clicks the reply field (along the bottom of the card, 100 px in: the panel's draws_the_list_and_toasts checks the same
    // place) until the pop-up has the keyboard; the first click can come before the pop-up is drawn
    let click_field = |p: &App, what: &str| {
        let toast = layer(&comp.layers(), "yggdrasil-toast").cloned().expect("the pop-up");
        comp.must(&format!("pointer {} {}", toast.at.0 + 100, toast.at.1 + toast.size.1 - 29));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            comp.must("click");
            let until = Instant::now() + Duration::from_millis(700);
            while Instant::now() < until {
                if comp.focus().starts_with("layer\tyggdrasil-toast\t") {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(Instant::now() < deadline, "{what}: the pop-up never took the keyboard; focus {}\n{}", comp.focus(), p.log());
        }
    };

    let id = notify("A message");
    wait_for(&comp, &mut p, 10, "the pop-up", |c| layer(&c.layers(), "yggdrasil-toast").is_some_and(|l| l.size.0 > 0));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(comp.focus(), "window\ttest.terminal\tTerminal", "a pop-up with a reply field takes no keyboard by itself");
    let waiting = at_rest(&p, 2000, 6);
    assert!(waiting <= 6, "a reply field waiting: {waiting} wake-ups in 2 s");

    // typed and sent with Enter: the app hears the reply, then that its notification closed (2: dismissed by the user)
    c.roundtrip();
    let before = window_keys(&c);
    click_field(&p, "the first reply");
    comp.must("type on my way");
    comp.must("key Return");
    comp.wait(10, "the reply heard", |_| signal("NotificationClosed", id).is_some());
    let replied = signal("NotificationReplied", id).unwrap_or_else(|| panic!("NotificationReplied for {id}:\n{}", monitor.log()));
    assert!(replied.contains("string \"on my way\""), "the text typed: {replied}");
    assert!(signal("NotificationClosed", id).unwrap().contains(&format!("uint32 {id}\n   uint32 2")), "{}", monitor.log());
    let log = monitor.log();
    assert!(log.find("member=NotificationReplied") < log.find("member=NotificationClosed"), "the reply first: {log}");
    // the keyboard back on the window, which heard none of the reply's keys
    comp.wait(10, "the keyboard back on the window", |c| c.focus() == "window\ttest.terminal\tTerminal");
    wait_for(&comp, &mut p, 10, "the pop-up gone", |c| layer(&c.layers(), "yggdrasil-toast").is_none());
    c.roundtrip();
    assert_eq!(window_keys(&c), before, "the reply's keys went to the pop-up, not the window");

    // Escape leaves the field: nothing is sent, the keyboard goes back, typing reaches the window again
    let id2 = notify("Another message");
    wait_for(&comp, &mut p, 10, "the second pop-up", |c| layer(&c.layers(), "yggdrasil-toast").is_some_and(|l| l.size.0 > 0));
    std::thread::sleep(Duration::from_millis(300));
    click_field(&p, "the second reply");
    comp.must("type later");
    comp.must("key Escape");
    comp.wait(10, "the keyboard back on the window after Escape", |c| c.focus() == "window\ttest.terminal\tTerminal");
    c.roundtrip();
    let before = window_keys(&c);
    comp.must("type ls");
    c.roundtrip();
    assert_eq!(window_keys(&c), before + 2, "typing reaches the window again");

    // back into the field (what was typed is kept), then a click on the window: the keyboard goes with the click, and the pop-up
    // drawn again under the pointer does not take it back
    click_field(&p, "the reply taken up again");
    let w = comp.window("test.terminal").expect("the window");
    comp.must(&format!("pointer {} {}", w.at.0 + w.size.0 / 2, w.at.1 + w.size.1 / 2));
    comp.must("click");
    comp.wait(10, "the keyboard on the clicked window", |c| c.focus() == "window\ttest.terminal\tTerminal");
    let toast = layer(&comp.layers(), "yggdrasil-toast").cloned().expect("the pop-up is still there");
    comp.must(&format!("pointer {} {}", toast.at.0 + 200, toast.at.1 + toast.size.1 - 70));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(comp.focus(), "window\ttest.terminal\tTerminal", "the pop-up drawn again keeps no keyboard");
    assert!(signal("NotificationReplied", id2).is_none(), "nothing sent on Escape or a click away: {}", monitor.log());
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A drive under 10 % free (YGG-510) brings one pop-up, and its button "Free up space" opens Settings on Storage. Signing in
/// again with the drive as full brings none. The drive is made up: its mount in the folder that stands for /proc, its numbers in
/// the panel's fixture; Settings is a stand-in that writes down what it was asked to open.
#[test]
fn a_nearly_full_drive_is_told_once_and_its_button_opens_storage() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a nearly full drive");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    std::fs::create_dir_all(comp.dir.join("proc/self")).unwrap();
    std::fs::write(comp.dir.join("proc/self/mountinfo"), "22 1 0:20 /@ / rw - btrfs /dev/made-up rw\n").unwrap();
    let fixture = comp.dir.join("fixture.json");
    std::fs::write(&fixture, r#"{"space": {"/": [31000000000, 500000000000]}}"#).unwrap();
    let icons = comp.dir.join("home/.local/share/icons/Liki/devices/scalable");
    std::fs::create_dir_all(&icons).unwrap();
    let blue = r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><rect width="48" height="48" fill="#0000ff"/></svg>"##;
    std::fs::write(icons.join("drive-harddisk.svg"), blue).unwrap();
    let (bin, opened) = (comp.dir.join("bin"), comp.dir.join("opened"));
    std::fs::create_dir_all(&bin).unwrap();
    let settings = bin.join("yggdrasil-settings");
    std::fs::write(&settings, format!("#!/bin/sh\necho \"$@\" >> {}\n", opened.display())).unwrap();
    std::fs::set_permissions(&settings, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin", bin.display());
    let env = [
        ("YGGDRASIL_A11Y", "off"),
        ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
        ("PATH", path.as_str()),
        ("YGGDRASIL_PANEL_FIXTURE", fixture.to_str().unwrap()),
    ];
    let bar = |c: &Compositor| layer(&c.layers(), "yggdrasil-panel").is_some_and(|x| x.size.0 > 0);
    let toast = |c: &Compositor| layer(&c.layers(), "yggdrasil-toast").filter(|l| l.size.0 > 0).cloned();
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the bar", bar);
    wait_for(&comp, &mut p, 10, "the pop-up", |c| toast(c).is_some());

    // the pointer on the button, along the bottom of the card (it holds the pop-up); the drive's icon at the card's left (it is
    // 114 px high, at the bottom of the pop-ups' surface)
    let t = toast(&comp).unwrap();
    comp.must(&format!("pointer {} {}", t.at.0 + 100, t.at.1 + t.size.1 - 29));
    let icon = ((t.at.0 + 32) as usize, (t.at.1 + t.size.1 - 114 + 32) as usize);
    comp.wait(10, "the drive's icon", |c| c.screenshot("HEADLESS-1").at(icon.0, icon.1) == RGB_BLUE);
    comp.must("click");
    let asked = || std::fs::read_to_string(&opened).unwrap_or_default();
    comp.wait(10, "Settings asked for a page", |_| asked().ends_with('\n'));
    assert_eq!(asked(), "storage:cleanup\n");
    wait_for(&comp, &mut p, 10, "the pop-up gone", |c| toast(c).is_none());

    // the next sign-in
    drop(p);
    comp.wait(10, "the first panel gone", |c| layer(&c.layers(), "yggdrasil-panel").is_none());
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the bar again", bar);
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        assert!(toast(&comp).is_none(), "the same drive is not told again: {}", p.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// What an update leaves to do (YGG-540). The question about the restart comes when the update is over, once, and its Restart brings the
/// countdown that the start menu's does, as Agora's button does on the panel's bus, but not over a countdown that runs already; Later
/// ends it, and Do not disturb keeps it in the list. The operating system's note is told as critical when it comes, but not over a game,
/// and at the next sign-in in the place of the one that is kept in the list; its button opens Agora's Updates page, and it goes when the
/// note does. Everything of the system is made up: the folder the marks are in, logind's list, the running programs, Agora and
/// yggdrasil-logout.
#[test]
fn what_an_update_left_to_do_is_said() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "what an update left to do");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    // (its power choices are reached with the keyboard)
    let conf = comp.dir.join("home/.config/yggdrasil/panel.conf");
    std::fs::write(&conf, "start_theme = folders\n").unwrap();
    let (bin, root) = (comp.dir.join("bin"), comp.dir.join("root"));
    let (run, pacman, proc) = (root.join("run"), root.join("var/lib/pacman"), comp.dir.join("proc"));
    for d in [&bin, &run, &pacman, &proc] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (called, asked, holds) = (comp.dir.join("called"), comp.dir.join("asked"), comp.dir.join("holds"));
    let stand_in = |name: &str, does: String| {
        std::fs::write(bin.join(name), format!("#!/bin/sh\n{does}\n")).unwrap();
        std::fs::set_permissions(bin.join(name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    };
    stand_in("busctl", format!("echo >> '{}'; exec cat '{}'", asked.display(), holds.display()));
    stand_in("agora", format!("echo \"agora $AGORA_PAGE\" >> '{}'", called.display()));
    stand_in("yggdrasil-logout", format!("echo \"logout $*\" >> '{}'", called.display()));
    let free = || std::fs::write(&holds, "a(ssssuu) 0\n").unwrap();
    free();
    let path = format!("{}:/usr/bin", bin.display());
    let note = run.join("labyrinth-update-problem.json");
    let env = [
        ("YGGDRASIL_A11Y", "off"),
        ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
        ("PATH", path.as_str()),
        ("YGGDRASIL_RESTART_ROOT", root.to_str().unwrap()),
        ("YGGDRASIL_HOLD_NOTE", note.to_str().unwrap()),
        ("YGGDRASIL_PANEL_PROC", proc.to_str().unwrap()),
    ];
    let bar = |c: &Compositor| layer(&c.layers(), "yggdrasil-panel").is_some_and(|x| x.size.0 > 0);
    let toast = |c: &Compositor| layer(&c.layers(), "yggdrasil-toast").filter(|l| l.size.0 > 0).cloned();
    let countdown = |c: &Compositor| layer(&c.layers(), "yggdrasil-confirm").is_some_and(|l| l.size.0 > 0);
    // presses the first or the second button of the pop-up, once a question has been there long enough to be read
    let press = |c: &Compositor, second: bool| {
        let t = toast(c).expect("the pop-up");
        c.must(&format!("pointer {} {}", t.at.0 + if second { 160 } else { 100 }, t.at.1 + t.size.1 - 29));
        std::thread::sleep(Duration::from_millis(1000));
        c.must("click");
    };
    let calls = || std::fs::read_to_string(&called).unwrap_or_default();
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the bar", bar);

    // the kernel's mark is there before the update is over: nothing yet
    std::fs::write(pacman.join("db.lck"), "").unwrap();
    std::fs::write(&holds, "a(ssssuu) 1 \"shutdown:sleep\" \"Software update\" \"Programs are being updated.\" \"block\" 0 7\n").unwrap();
    std::fs::write(run.join("labyrinth-kernel-replaced"), "7.3.8-1-made-up\n").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(toast(&comp).is_none() && !asked.exists(), "nothing is proposed while pacman works: {}", p.log());
    std::fs::remove_file(pacman.join("db.lck")).unwrap();
    wait_for(&comp, &mut p, 20, "logind asked", |_| asked.exists());
    std::thread::sleep(Duration::from_millis(700));
    assert!(toast(&comp).is_none(), "nor while the update still holds the computer: {}", p.log());
    // it ends, and pacman's lock goes: the question comes at once, not at the next look of its own (15 s)
    std::fs::write(pacman.join("db.lck"), "").unwrap();
    free();
    let ended = Instant::now();
    std::fs::remove_file(pacman.join("db.lck")).unwrap();
    wait_for(&comp, &mut p, 20, "the question", |c| toast(c).is_some());
    assert!(ended.elapsed() < Duration::from_secs(12), "it waited for a timer: {:?}", ended.elapsed());
    keep_shot(&comp.screenshot("HEADLESS-1"), "update-question");
    press(&comp, false);
    wait_for(&comp, &mut p, 10, "the countdown", countdown);
    assert!(toast(&comp).is_none(), "the question is answered");
    assert_eq!(calls(), "", "nothing restarts before the countdown ends");
    comp.must("key Return");
    wait_for(&comp, &mut p, 10, "the restart", |_| calls().ends_with('\n'));
    assert_eq!(calls(), "logout reboot\n");
    wait_for(&comp, &mut p, 10, "the countdown gone", |c| !countdown(c));

    // Agora's button asks the panel for the same countdown, which Escape ends
    let call = |method: &str| bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", method]).expect(method);
    call("Restart");
    wait_for(&comp, &mut p, 10, "the countdown that Agora asks for", countdown);
    comp.must("key Escape");
    wait_for(&comp, &mut p, 10, "the countdown gone at Escape", |c| !countdown(c));
    call("Restart");
    wait_for(&comp, &mut p, 10, "the countdown again", countdown);
    comp.must("key Return");
    wait_for(&comp, &mut p, 10, "the restart that Agora asks for", |_| calls().ends_with("reboot\nlogout reboot\n"));
    wait_for(&comp, &mut p, 10, "the countdown gone again", |c| !countdown(c));

    // the last of the start menu's power choices is Shut down, and its countdown stays that one
    call("ToggleStart");
    wait_for(&comp, &mut p, 10, "the start menu", |c| c.focus().starts_with("layer\tyggdrasil-popup\t"));
    ["Tab", "Tab", "Down", "Down", "Down", "Down", "Down", "Down", "Return"].iter().for_each(|k| drop(comp.must(&format!("key {k}"))));
    wait_for(&comp, &mut p, 10, "the countdown to shut down", countdown);
    call("Restart");
    // (the shortcuts come after it: the panel has heard both then)
    call("ToggleShortcuts");
    wait_for(&comp, &mut p, 10, "the shortcuts", |c| c.focus().starts_with("layer\tyggdrasil-shortcuts\t"));
    call("ToggleShortcuts");
    wait_for(&comp, &mut p, 10, "the countdown with the keyboard again", |c| c.focus().starts_with("layer\tyggdrasil-confirm\t"));
    comp.must("key Return");
    wait_for(&comp, &mut p, 10, "the shutdown", |_| calls().lines().count() == 3);
    assert_eq!(calls(), "logout reboot\nlogout reboot\nlogout poweroff\n");
    wait_for(&comp, &mut p, 10, "the last countdown gone", |c| !countdown(c));

    // another kernel than that was replaced: the question is a new one, and Later is an answer too
    std::fs::write(run.join("written"), "7.3.9-1-made-up\n").unwrap();
    std::fs::rename(run.join("written"), run.join("labyrinth-kernel-replaced")).unwrap();
    wait_for(&comp, &mut p, 20, "the second question", |c| toast(c).is_some());
    press(&comp, true);
    wait_for(&comp, &mut p, 10, "the second question gone", |c| toast(c).is_none());
    std::thread::sleep(Duration::from_millis(500));
    assert!(!countdown(&comp), "Later brings no countdown");
    assert_eq!(calls().lines().count(), 3);

    // the next update goes wrong, during a game
    std::fs::create_dir(proc.join("4242")).unwrap();
    std::fs::write(proc.join("4242/cmdline"), b"gamescope\0-f\0").unwrap();
    let half =
        r#"{"title": "This computer may not start again", "text": "The kernel is only half installed.", "command": "run0 made-up repair"}"#;
    std::fs::write(run.join("half-written"), half).unwrap();
    std::fs::rename(run.join("half-written"), &note).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(toast(&comp).is_none(), "nothing pops up over a game: {}", p.log());
    // (it looks again when anything comes there, not only every 5 minutes)
    std::fs::remove_dir_all(proc.join("4242")).unwrap();
    std::fs::write(run.join("anything"), "").unwrap();
    wait_for(&comp, &mut p, 20, "the critical pop-up", |c| toast(c).is_some());
    keep_shot(&comp.screenshot("HEADLESS-1"), "update-broken");
    assert!(!comp.focus().contains("yggdrasil-toast"), "it does not take the keyboard: {}", comp.focus());
    // its x puts the pop-up away, which is 146 px high with three lines of text, and the list keeps it
    let kept = |kind: &str| {
        let list = std::fs::read_to_string(comp.dir.join("home/.local/state/yggdrasil/notifications.json")).unwrap_or_default();
        list.matches(&format!("updates:{kind}")).count()
    };
    let t = toast(&comp).unwrap();
    comp.must(&format!("pointer {} {}", t.at.0 + 342, t.at.1 + t.size.1 - 146 + 15));
    std::thread::sleep(Duration::from_millis(1000));
    comp.must("click");
    wait_for(&comp, &mut p, 10, "the pop-up put away", |c| toast(c).is_none());
    assert_eq!((kept("broken"), kept("restart")), (1, 0));

    // the next sign-in tells it again, also with Do not disturb, and in the place of the one in the list
    drop(p);
    comp.wait(10, "the first panel gone", |c| layer(&c.layers(), "yggdrasil-panel").is_none());
    std::fs::write(&conf, "notify_dnd = yes\n").unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the bar again", bar);
    wait_for(&comp, &mut p, 10, "the critical pop-up again", |c| toast(c).is_some());
    assert_eq!(kept("broken"), 1);
    press(&comp, false);
    wait_for(&comp, &mut p, 10, "Agora", |_| calls().ends_with("updates\n"));
    assert_eq!(calls().lines().last(), Some("agora updates"));
    wait_for(&comp, &mut p, 10, "the pop-up gone", |c| toast(c).is_none());

    // another note, written in the place of that one; then it is repaired: now the restart can be proposed anew, which waits in the list
    std::fs::write(&note, half.replace("only half", "not at all")).unwrap();
    wait_for(&comp, &mut p, 20, "the next critical pop-up", |c| toast(c).is_some());
    std::fs::remove_file(&note).unwrap();
    wait_for(&comp, &mut p, 20, "the pop-up gone with the note", |c| toast(c).is_none());
    wait_for(&comp, &mut p, 20, "the question in the list", |_| kept("restart") == 1);
    std::thread::sleep(Duration::from_millis(700));
    assert!(toast(&comp).is_none(), "it pops up in spite of Do not disturb: {}", p.log());
    let idle = wakeups_of_all(&p, 4000);
    assert!(idle <= 4, "nothing changes: {idle} wake-ups in 4 s");
    std::fs::remove_file(run.join("labyrinth-kernel-replaced")).unwrap();
    wait_for(&comp, &mut p, 10, "the question gone with the mark", |_| kept("restart") == 0);
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A stand-in for the security monitor's API on loopback: its list of alerts (newest first), and a wait that is answered once one
/// more was raised.
struct Monitor {
    addr: String,
    alerts: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    raised: std::sync::atomic::AtomicU32,
}

impl Monitor {
    fn start() -> Monitor {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let m = Monitor {
            addr: l.local_addr().unwrap().to_string(),
            alerts: Default::default(),
            asked: Default::default(),
            raised: Default::default(),
        };
        let (alerts, asked) = (m.alerts.clone(), m.asked.clone());
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let (alerts, asked) = (alerts.clone(), asked.clone());
                std::thread::spawn(move || {
                    let mut line = String::new();
                    let _ = BufReader::new(&s).read_line(&mut line);
                    let path = line.split_whitespace().nth(1).unwrap_or_default().to_string();
                    asked.lock().unwrap().push(path.clone());
                    let count = || alerts.lock().unwrap().len();
                    let body = if let Some(q) = path.strip_prefix("/v1/alerts/wait") {
                        let after = q.strip_prefix("?after=").and_then(|q| q.split('&').next()?.parse().ok());
                        let until = Instant::now() + Duration::from_secs(55);
                        while Some(count()) == after && Instant::now() < until {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        format!("{{\"seq\":{}}}", count())
                    } else {
                        format!("[{}]", alerts.lock().unwrap().iter().rev().cloned().collect::<Vec<_>>().join(","))
                    };
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                });
            }
        });
        m
    }

    fn raise(&self, severity: &str, detector: &str, summary: &str) {
        self.raise_with(severity, detector, summary, "{}");
    }

    fn raise_with(&self, severity: &str, detector: &str, summary: &str, fields: &str) {
        let mut a = self.alerts.lock().unwrap();
        // its own moment, as every alert has
        let time = format!("2026-12-20T08:00:00.{:09}Z", self.raised.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        a.push(format!(
            r#"{{"time":"{time}","detector_id":"{detector}","severity":"{severity}","summary":"{summary}","event_kind":"x","event_text":"x","fields":{fields}}}"#
        ));
    }

    /// The monitor starts again: its list is empty.
    fn restart(&self) {
        self.alerts.lock().unwrap().clear();
    }

    /// How often the list was read.
    fn reads(&self) -> usize {
        self.asked.lock().unwrap().iter().filter(|p| p.starts_with("/v1/alerts?")).count()
    }
}

/// YGG-536: critical alerts raised while this account was not signed in pop up once at the sign-in, several as one that opens the
/// security page; what was there at the very first sign-in, a warning, and what popped up before stay silent. What still stands
/// when the monitor starts again is no new alert; the same words about a new event are.
#[test]
fn critical_alerts_from_before_the_sign_in_pop_up_once() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "alerts from before the sign-in");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let no_system_bus = format!("unix:path={}/no-system-bus", comp.dir.display());
    let monitor = Monitor::start();
    let fixture = comp.dir.join("fixture.json");
    std::fs::write(&fixture, format!(r#"{{"monitor": "{}"}}"#, monitor.addr)).unwrap();
    let (bin, opened) = (comp.dir.join("bin"), comp.dir.join("opened"));
    std::fs::create_dir_all(&bin).unwrap();
    let settings = bin.join("yggdrasil-settings");
    std::fs::write(&settings, format!("#!/bin/sh\necho \"$@\" >> {}\n", opened.display())).unwrap();
    std::fs::set_permissions(&settings, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin", bin.display());
    let env = [
        ("YGGDRASIL_A11Y", "off"),
        ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
        ("PATH", path.as_str()),
        ("YGGDRASIL_PANEL_FIXTURE", fixture.to_str().unwrap()),
        ("DBUS_SYSTEM_BUS_ADDRESS", no_system_bus.as_str()),
    ];
    let toast = |c: &Compositor| layer(&c.layers(), "yggdrasil-toast").filter(|l| l.size.0 > 0).cloned();
    let kept = || std::fs::read_to_string(comp.dir.join("home/.local/state/yggdrasil/notifications.json")).unwrap_or_default();
    let sign_in = || {
        let before = monitor.reads();
        let mut p = App::start(&comp, &panel, Some(&bus), &env);
        wait_for(&comp, &mut p, 60, "the bar", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|x| x.size.0 > 0));
        wait_for(&comp, &mut p, 20, "the list of alerts read", |_| monitor.reads() > before);
        p
    };
    let sign_out = |p: App| {
        drop(p);
        comp.wait(10, "the panel gone", |c| layer(&c.layers(), "yggdrasil-panel").is_none());
    };
    let silent = |p: &App, what: &str| {
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            assert!(toast(&comp).is_none(), "{what}: {} {}", kept(), p.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    };

    let stands = || {
        let since = r#"{"since":"2026-12-20T07:00:00.5Z"}"#;
        monitor.raise_with("critical", "remote-access", "there before this account's first sign-in", since);
    };
    stands();
    let p = sign_in();
    silent(&p, "the very first sign-in");
    sign_out(p);

    monitor.restart();
    stands();
    monitor.raise("critical", "file-watch", "a new file appeared in a watched folder: /etc/made-up");
    monitor.raise("warning", "connection-watch", "a warning");
    monitor.raise("critical", "limbo-guest", "guest made-up started with no firewall policy applied first");
    let mut p = sign_in();
    wait_for(&comp, &mut p, 10, "the pop-up", |c| toast(c).is_some());
    let t = toast(&comp).unwrap();
    // the pointer on the card holds it
    comp.must(&format!("pointer {} {}", t.at.0 + 100, t.at.1 + t.size.1 - 29));
    comp.wait(10, "one notification", |_| kept().matches("from earlier").count() == 1);
    assert!(kept().contains("2 critical alerts from earlier"), "{}", kept());
    std::thread::sleep(Duration::from_millis(500));
    keep_shot(&comp.screenshot("HEADLESS-1"), "alerts-from-before-several");
    comp.must("click");
    let asked = || std::fs::read_to_string(&opened).unwrap_or_default();
    comp.wait(10, "Settings asked for a page", |_| asked().ends_with('\n'));
    assert_eq!(asked(), "security:monitor\n");
    wait_for(&comp, &mut p, 10, "the pop-up gone", |c| toast(c).is_none());
    sign_out(p);

    // the panel starts again; then one is raised while it runs, and it is known at the next start too
    let mut p = sign_in();
    silent(&p, "announced twice");
    monitor.raise("critical", "crossview", "a process that hides itself");
    wait_for(&comp, &mut p, 10, "a pop-up while signed in", |c| toast(c).is_some());
    comp.wait(10, "kept", |_| kept().contains("Critical · crossview"));
    // known only once the list has kept it
    let state = |name: &str| comp.dir.join("home/.local/state/yggdrasil").join(name);
    let known = || std::fs::read_to_string(state("security-alerts.json")).unwrap_or_default().matches(',').count() + 1;
    comp.wait(10, "known", |_| known() == 4);
    let written = |name: &str| std::fs::metadata(state(name)).unwrap().modified().unwrap();
    assert!(written("notifications.json") < written("security-alerts.json"));
    wait_for(&comp, &mut p, 30, "the pop-up gone", |c| toast(c).is_none());
    // the monitor starts again while the panel runs
    monitor.restart();
    stands();
    silent(&p, "it still stands");
    monitor.raise("critical", "crossview", "a process that hides itself");
    wait_for(&comp, &mut p, 10, "the same words about a new event", |c| toast(c).is_some());
    comp.wait(10, "kept", |_| kept().matches("Critical · crossview").count() == 2);
    comp.wait(10, "known", |_| known() == 5);
    sign_out(p);
    let p = sign_in();
    silent(&p, "announced twice");
    sign_out(p);

    // a single one is itself
    monitor.raise("critical", "remote-access", "made-up is a remote-access tool the owner has not approved");
    let mut p = sign_in();
    wait_for(&comp, &mut p, 10, "the pop-up of one", |c| toast(c).is_some());
    comp.wait(10, "its words", |_| kept().contains("Critical · remote-access · from earlier"));
    std::thread::sleep(Duration::from_millis(500));
    keep_shot(&comp.screenshot("HEADLESS-1"), "alerts-from-before-one");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// What `pid` started that has ended and was not collected (/proc/PID/stat).
fn uncollected(pid: u32) -> Vec<String> {
    let all = std::fs::read_dir("/proc").unwrap().flatten().filter_map(|e| std::fs::read_to_string(e.path().join("stat")).ok());
    all.filter(|s| s.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with(&format!("Z {pid} ")))).collect()
}

/// YGG-320: while a full-screen window (a game's stand-in) has the focus, a notification is kept without a pop-up and without its
/// sound, and a pop-up on screen when it goes full screen is put away; a critical one and a question that waits for an answer
/// come all the same, with their sound. Leaving full screen shows nothing old and keeps a question that is still up. A game on
/// the other screen keeps the main one quiet too while it has the focus, and no longer once a window beside it is worked in. The
/// player is a stand-in.
#[test]
fn a_full_screen_window_keeps_notifications_quiet() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "notifications over a full-screen window");
    let comp = Compositor::start(&["--outputs", "2", "--size", "1280x720"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let bin = comp.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    if let Some(fc) = ["/usr/bin/fc-match", "/bin/fc-match"].iter().map(Path::new).find(|p| p.is_file()) {
        std::os::unix::fs::symlink(fc, bin.join("fc-match")).unwrap();
    }
    let played = comp.dir.join("played");
    write_script(&bin.join("pw-play"), &format!("#!/bin/sh\necho \"$1\" >> '{}'\n", played.display()));
    let sounds = || std::fs::read_to_string(&played).unwrap_or_default().lines().count();
    let sound = comp.dir.join("ding.oga");
    std::fs::write(&sound, "x").unwrap();
    let path = bin.display().to_string();
    let env = [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("PATH", path.as_str())];
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the bar", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|x| x.size.0 > 0));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !bus.has("org.freedesktop.Notifications") {
        assert!(Instant::now() < deadline, "the panel's notification service: {}", p.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    const N: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";
    let notify = |summary: &str, urgency: &str, actions: &[&str], expiry: &str| -> String {
        let count = actions.len().to_string();
        let mut args = vec!["call", "--", N, PATH, N, "Notify", "susssasa{sv}i", "Stand-in", "0", "", summary, "", count.as_str()];
        args.extend(actions);
        args.extend(["2", "urgency", "y", urgency, "sound-file", "s", sound.to_str().unwrap(), expiry]);
        bus.call(&args).expect("Notify").trim().strip_prefix("u ").expect("a notification id").to_string()
    };
    let close = |id: &str| bus.call(&["call", N, PATH, N, "CloseNotification", "u", id]).expect("CloseNotification");
    let toast = |c: &Compositor| layer(&c.layers(), "yggdrasil-toast").filter(|l| l.size.0 > 0).map(|l| l.output.clone());
    // the bar is there on both screens again: the panel has heard that no full screen window has the keyboard (the compositor says
    // so first, and a message in between still counts as one over the game)
    let bars = |c: &Compositor| c.layers().iter().filter(|l| l.namespace == "yggdrasil-panel" && l.size.0 > 0).count() == 2;
    let kept = |summary: &str| {
        let list = comp.dir.join("home/.local/state/yggdrasil/notifications.json");
        std::fs::read_to_string(list).is_ok_and(|t| t.contains(summary))
    };
    // pops up with its sound (then it is closed again), or is only kept
    let shows = |p: &mut App, what: &str, urgency: &str, actions: &[&str], expiry: &str| {
        let before = sounds();
        let id = notify(what, urgency, actions, expiry);
        wait_for(&comp, p, 10, &format!("{what}: its pop-up"), |c| toast(c).as_deref() == Some("HEADLESS-1"));
        wait_for(&comp, p, 5, &format!("{what}: its sound"), |_| sounds() == before + 1);
        close(&id);
        wait_for(&comp, p, 5, &format!("{what}: closed"), |c| toast(c).is_none());
    };
    let quiet = |p: &mut App, what: &str, actions: &[&str]| {
        let before = sounds();
        notify(what, "1", actions, "-1");
        wait_for(&comp, p, 10, &format!("{what}: kept"), |_| kept(what));
        let until = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < until {
            assert_eq!(toast(&comp), None, "{what}: no pop-up");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(sounds(), before, "{what}: no sound");
    };

    let mut c = comp.connect();
    let (_k, _p) = c.input();
    comp.must("pointer 640 360");
    let game = c.window("test.game", "Game");
    c.draw(&game, (640, 400), BLUE);
    comp.wait(10, "the game with the keyboard", |c| c.focus() == "window\ttest.game\tGame");
    shows(&mut p, "beside a window", "1", &[], "-1");

    // full screen: the pop-up that was up goes, and the next ones do not come
    notify("just before", "1", &[], "-1");
    wait_for(&comp, &mut p, 10, "the pop-up before full screen", |c| toast(c).is_some());
    game.toplevel.set_fullscreen(None);
    c.roundtrip();
    assert_eq!(settle(&comp, &mut c, &game, "test.game", BLUE).rect(), (0, 0, 1280, 720));
    wait_for(&comp, &mut p, 3, "the pop-up put away over the game", |c| toast(c).is_none());
    quiet(&mut p, "a message over the game", &[]);
    quiet(&mut p, "a message with a button", &["read", "Mark as read"]);
    // what would do harm unseen
    shows(&mut p, "battery nearly empty", "2", &[], "-1");
    shows(&mut p, "a question", "1", &["allow", "Allow", "all", "Allow all", "deny", "Deny"], "0");
    assert_eq!(comp.focus(), "window\ttest.game\tGame", "the game keeps the keyboard");

    // no longer full screen: a question that still waits stays, nothing old comes, new ones do
    let asked = notify("a question left waiting", "1", &["allow", "Allow", "deny", "Deny"], "0");
    wait_for(&comp, &mut p, 10, "the question over the game", |c| toast(c).is_some());
    game.toplevel.unset_fullscreen();
    c.roundtrip();
    let _ = settle(&comp, &mut c, &game, "test.game", BLUE);
    wait_for(&comp, &mut p, 5, "the dock back", |c| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0));
    wait_for(&comp, &mut p, 2, "the question still there", |c| toast(c).is_some());
    close(&asked);
    wait_for(&comp, &mut p, 5, "the question answered", |c| toast(c).is_none());
    let before = sounds();
    let until = Instant::now() + Duration::from_millis(1200);
    while Instant::now() < until {
        assert_eq!(toast(&comp), None, "nothing old");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(sounds(), before, "no old sound");
    shows(&mut p, "after the game", "1", &[], "-1");

    // the game on the second screen: quiet on the main one too while it has the focus
    comp.must("pointer 1920 360");
    let other = c.window("test.other", "Other game");
    c.draw(&other, (640, 400), RED);
    comp.wait(10, "the other game with the keyboard", |c| c.focus() == "window\ttest.other\tOther game");
    other.toplevel.set_fullscreen(None);
    c.roundtrip();
    assert_eq!(settle(&comp, &mut c, &other, "test.other", RED).rect(), (1280, 0, 1280, 720), "full screen on the second screen");
    wait_for(&comp, &mut p, 10, "the bar steps aside there", |c| !bars(c));
    quiet(&mut p, "beside the other game", &[]);
    // a click on the window on the main screen: that is what I work in now, and the game is still full screen
    let w = comp.window("test.game").expect("the window");
    comp.must(&format!("pointer {} {}", w.at.0 + w.size.0 / 2, w.at.1 + w.size.1 / 2));
    comp.must("click");
    comp.wait(10, "the window with the keyboard", |c| c.focus() == "window\ttest.game\tGame");
    assert!(comp.window("test.other").is_some_and(|w| w.has("fullscreen")));
    wait_for(&comp, &mut p, 10, "the bars back", bars);
    shows(&mut p, "while I work beside it", "1", &[], "-1");
    // none of the players keeps its place in the list of processes
    let pid = p.child.id();
    wait_for(&comp, &mut p, 5, "every player that ended collected", |_| uncollected(pid).is_empty());
    assert!(p.running(), "the panel is still running: {}", p.log());
}

#[test]
fn the_dock_moves_to_the_main_display_chosen_in_settings() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "the main display");
    let comp = Compositor::start(&["--outputs", "2", "--size", "1280x720"]);
    let bus = Bus::start(&comp.dir);
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::create_dir_all(&conf).unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off")]);
    let dock_on = |c: &Compositor| layer(&c.layers(), "yggdrasil-dock").filter(|d| d.size.0 > 0).map(|d| d.output.clone());
    wait_for(&comp, &mut p, 60, "the dock on the screen at the top left", |c| dock_on(c).as_deref() == Some("HEADLESS-1"));
    // Settings > Displays > Identify: each screen's number in the middle of it, for a few seconds, taking no clicks
    let wait_bus = Instant::now();
    while !bus.has("org.yggdrasil.Panel") && wait_bus.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(100));
    }
    bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "Identify", "s", "HEADLESS-1=1,HEADLESS-2=2"])
        .expect("Identify");
    let numbers = |c: &Compositor| {
        let mut o: Vec<String> =
            c.layers().into_iter().filter(|l| l.namespace == "yggdrasil-identify" && l.size.0 > 0).map(|l| l.output).collect();
        o.sort();
        o
    };
    wait_for(&comp, &mut p, 5, "a number on each screen", |c| numbers(c) == ["HEADLESS-1", "HEADLESS-2"]);
    let card = comp.layers().into_iter().find(|l| l.namespace == "yggdrasil-identify" && l.output == "HEADLESS-1").unwrap();
    assert_eq!((card.at, card.size), ((550, 270), (180, 180)), "in the middle of the 1280x720 screen");
    wait_for(&comp, &mut p, 6, "the numbers gone again", |c| numbers(c).is_empty());
    // Settings > Displays > Make main on the second screen (both headless screens are alike: the connector decides), saved as
    // Settings saves it (beside, then renamed); the panel watches the folder, so the dock moves without a timer to wait for
    std::fs::write(conf.join("display.conf.tmp"), "main_make = Yggdrasil\nmain_model = headless\nmain_connector = HEADLESS-2\n").unwrap();
    std::fs::rename(conf.join("display.conf.tmp"), conf.join("display.conf")).unwrap();
    wait_for(&comp, &mut p, 3, "the dock on the chosen screen", |c| dock_on(c).as_deref() == Some("HEADLESS-2"));
    let bars: Vec<String> = comp.layers().into_iter().filter(|l| l.namespace == "yggdrasil-panel").map(|l| l.output).collect();
    assert!(bars.contains(&"HEADLESS-1".into()) && bars.contains(&"HEADLESS-2".into()), "the bar stays on every screen: {bars:?}");
    // the chosen screen unplugged: the top-left one is the main one again
    comp.must("remove-output HEADLESS-2");
    wait_for(&comp, &mut p, 3, "the dock back on the top-left screen", |c| dock_on(c).as_deref() == Some("HEADLESS-1"));
    // the choice taken away: the top left, as before
    comp.must("add-output 1280x720");
    std::fs::remove_file(conf.join("display.conf")).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(dock_on(&comp).as_deref(), Some("HEADLESS-1"));
    assert!(p.running(), "the panel kept running: {}", p.log());
}

/// A graphics driver that opens no window (here: no Vulkan driver, and nothing else allowed) keeps no app from opening: it draws on the
/// processor. What the password box was asked before is not lost. With Settings > Displays > Drawing it does so at once.
#[test]
fn an_app_opens_without_a_working_graphics_driver() {
    let Some(polkit) = program("YGGDRASIL_TEST_POLKIT") else { return };
    let _l = limit(120, "no graphics driver");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let broken = [("WGPU_BACKEND", "vulkan"), ("VK_DRIVER_FILES", "/none"), ("GALLIUM_DRIVER", "zink")];
    for chosen in [false, true] {
        let conf = comp.dir.join("home/.config/yggdrasil");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(conf.join("appearance.conf"), if chosen { "drawing = software\n" } else { "" }).unwrap();
        let (mut cmd, log) = App::command(&comp, &polkit, None, &broken, &["--dialog"]);
        let child = dies_with_test(cmd.stdin(Stdio::piped()).stdout(Stdio::piped())).spawn().unwrap();
        let mut b = App { child, log };
        let mut ask = b.child.stdin.take().unwrap();
        writeln!(ask, r#"{{"t":"begin","kind":"admin","title":"A question","message":"m","user":"tester"}}"#).unwrap();
        writeln!(ask, r#"{{"t":"prompt","text":"Password:","echo":false}}"#).unwrap();
        wait_for(&comp, &mut b, 40, "the password box", |c| c.focus().starts_with("window\tyggdrasil-polkit\t"));
        // (the box takes nothing in its first moment)
        std::thread::sleep(Duration::from_secs(2));
        for key in ["s", "o", "Return"] {
            comp.must(&format!("key {key}"));
        }
        let mut line = String::new();
        BufReader::new(b.child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), r#"{"answer":"so"}"#);
        assert_eq!(b.log().contains("drawing on the processor"), !chosen, "{}", b.log());
        // (Minos finds its other windows by this name, and the Task Manager shows it)
        let called = std::fs::read_to_string(format!("/proc/{}/comm", b.child.id())).unwrap();
        assert_eq!(called.trim(), "yggdrasil-polki");
        drop(ask);
        b.wait_exit(20);
    }
}

/// The password box opens when a program asks, often while somebody types into another window. The rest of that word is no password
/// and no yes, and a few wrong ones would lock the account.
#[test]
fn the_password_box_takes_nothing_that_was_typed_as_it_opened() {
    let Some(polkit) = program("YGGDRASIL_TEST_POLKIT") else { return };
    let _l = limit(120, "the password box");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let mut c = comp.connect();
    let editor = c.window("test.editor", "a letter");
    c.draw(&editor, (400, 300), BLUE);
    let (mut cmd, log) = App::command(&comp, &polkit, None, &SOFT, &["--dialog"]);
    let child = dies_with_test(cmd.stdin(Stdio::piped()).stdout(Stdio::piped())).spawn().unwrap();
    let mut b = App { child, log };
    let (tell, answers) = std::sync::mpsc::channel();
    let out = BufReader::new(b.child.stdout.take().unwrap());
    std::thread::spawn(move || out.lines().map_while(Result::ok).try_for_each(|l| tell.send(l)));
    let mut ask = b.child.stdin.take().unwrap();
    let answer = |secs| answers.recv_timeout(Duration::from_secs(secs)).ok();
    let there = |c: &Compositor| c.focus().starts_with("window\tyggdrasil-polkit\t");
    // a key every 60 ms, until the box has had the keyboard for a second and a half: more than its pause
    let type_on = || {
        let mut since = None;
        while since.is_none_or(|t: Instant| t.elapsed() < Duration::from_millis(1500)) {
            comp.must("key a");
            std::thread::sleep(Duration::from_millis(60));
            since = since.or_else(|| there(&comp).then(Instant::now));
        }
        comp.must("key Return");
    };
    let say = |ask: &mut std::process::ChildStdin, text: &str| writeln!(ask, "{text}").unwrap();
    let begin = |kind: &str| format!(r#"{{"t":"begin","kind":"{kind}","title":"A question","message":"m","user":"tester"}}"#);
    let password = r#"{"t":"prompt","text":"Password:","echo":false}"#;

    say(&mut ask, &begin("admin"));
    say(&mut ask, password);
    type_on();
    assert_eq!(answer(2), None, "the end of a word is no password");
    for key in ["s", "e", "c", "r", "e", "t", "Return"] {
        comp.must(&format!("key {key}"));
    }
    assert_eq!(answer(20).as_deref(), Some(r#"{"answer":"secret"}"#), "and it is not in the one that was typed for it");

    // while the last one is checked no field is there: what is typed then is not for the next field either
    type_on();
    say(&mut ask, password);
    comp.must("key Return");
    assert_eq!(answer(1), None);
    // Escape counts at once, in the middle of a word too
    comp.must("key b");
    comp.must("key Escape");
    assert_eq!(answer(20).as_deref(), Some(r#"{"answer":null}"#));

    // no Enter says yes to something nobody has read
    type_on();
    say(&mut ask, &begin("bluetooth"));
    say(&mut ask, r#"{"t":"confirm","button":"Pair"}"#);
    comp.must("key Return");
    assert_eq!(answer(2), None);
    comp.must("key Return");
    assert_eq!(answer(20).as_deref(), Some(r#"{"answer":true}"#));
    assert!(b.child.try_wait().unwrap().is_none(), "{}", b.log());
}

/// Two questions at once: the upper one is taken back by its program while somebody types into it. The rest of that word, and its
/// Enter, are no answer to the one below.
#[test]
fn what_was_typed_for_a_question_that_closed_is_no_answer_to_the_one_below() {
    let Some(polkit) = program("YGGDRASIL_TEST_POLKIT") else { return };
    let _l = limit(120, "two questions");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let open = |kind: &str, then: &str| {
        let (mut cmd, log) = App::command(&comp, &polkit, None, &SOFT, &["--dialog"]);
        let child = dies_with_test(cmd.stdin(Stdio::piped()).stdout(Stdio::piped())).spawn().unwrap();
        let mut b = App { child, log };
        let mut ask = b.child.stdin.take().unwrap();
        writeln!(ask, r#"{{"t":"begin","kind":"{kind}","title":"A question","message":"m","user":"tester"}}"#).unwrap();
        writeln!(ask, "{then}").unwrap();
        (b, ask)
    };
    let boxes = || comp.windows().iter().filter(|w| w.app_id == "yggdrasil-polkit").count();
    let (mut lower, _lower_ask) = open("bluetooth", r#"{"t":"confirm","button":"Pair"}"#);
    wait_for(&comp, &mut lower, 40, "the lower question", |_| boxes() == 1);
    // (it has listened for a while)
    std::thread::sleep(Duration::from_secs(2));
    let (mut upper, upper_ask) = open("admin", r#"{"t":"prompt","text":"Password:","echo":false}"#);
    wait_for(&comp, &mut upper, 40, "the upper question", |_| boxes() == 2);
    std::thread::sleep(Duration::from_secs(2));
    let (tell, answers) = std::sync::mpsc::channel();
    let out = BufReader::new(lower.child.stdout.take().unwrap());
    std::thread::spawn(move || out.lines().map_while(Result::ok).try_for_each(|l| tell.send(l)));

    comp.must("key a");
    drop(upper_ask);
    let mut gone = None;
    while gone.is_none_or(|t: Instant| t.elapsed() < Duration::from_millis(1500)) {
        comp.must("key a");
        std::thread::sleep(Duration::from_millis(60));
        gone = gone.or_else(|| (boxes() == 1).then(Instant::now));
    }
    assert!(comp.focus().starts_with("window\tyggdrasil-polkit\t"), "{}", comp.focus());
    comp.must("key Return");
    assert_eq!(answers.recv_timeout(Duration::from_secs(2)).ok(), None, "nobody said yes to this");
    comp.must("key Return");
    assert_eq!(answers.recv_timeout(Duration::from_secs(20)).ok().as_deref(), Some(r#"{"answer":true}"#));
}

#[test]
fn settings_opens_centred_maximizes_and_closes() {
    let Some(settings) = program("YGGDRASIL_TEST_SETTINGS") else { return };
    let _l = limit(240, "settings");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    // a bar and a dock of the test's own (the panel test covers the real ones)
    let bar = c.layer_with(0, Layer::Top, "test-bar", Anchor::Top | Anchor::Left | Anchor::Right, (0, 32), 32, KeyboardInteractivity::None);
    c.draw_layer(&bar, RED);
    let dock = c.layer_with(0, Layer::Top, "test-dock", Anchor::Bottom, (600, 64), 64, KeyboardInteractivity::None);
    c.draw_layer(&dock, RED);
    let room = (0, 32, 1600, 804);
    let bus = Bus::start(&comp.dir);
    let mut s = App::start(&comp, &settings, Some(&bus), &SOFT);
    wait_for(&comp, &mut s, 120, "the Settings window, drawn", |c| c.window("yggdrasil-settings").is_some_and(|w| w.size.0 > 0));
    let info = comp.window("yggdrasil-settings").unwrap();
    assert_eq!(info.title, "Settings");
    assert_eq!(info.size, (1060, 720), "the size it asks for");
    assert_eq!(info.at, (270, 74), "centred in the free room {room:?}");
    assert!(info.has("floating") && info.has("active"), "{info:?}");
    assert_eq!(comp.focus(), "window\tyggdrasil-settings\tSettings");

    // its picture: drawn, not blank (many colours in its rectangle)
    std::thread::sleep(Duration::from_millis(1500));
    let pic = comp.screenshot("HEADLESS-1");
    let mut colours = std::collections::HashSet::new();
    for y in (info.at.1..info.at.1 + 720).step_by(7) {
        for x in (info.at.0..info.at.0 + 1060).step_by(7) {
            colours.insert(pic.at(x as usize, y as usize));
        }
    }
    assert!(colours.len() > 8, "Settings drew its page ({} colours)", colours.len());

    // Super+Up: maximized to the free room (less the gap over the dock); again: back at its size, centred
    comp.must("key super+Up");
    wait_for(&comp, &mut s, 30, "Settings maximized", |c| {
        c.window("yggdrasil-settings").is_some_and(|w| w.rect() == maximized_over_dock(room) && w.has("maximized"))
    });
    comp.must("key super+Up");
    wait_for(&comp, &mut s, 30, "Settings back at its size", |c| {
        c.window("yggdrasil-settings").is_some_and(|w| w.rect() == (270, 74, 1060, 720) && !w.has("maximized"))
    });

    // Super+Q closes it (the session's Super+Q / Alt+F4)
    comp.must("key super+q");
    assert_eq!(s.wait_exit(30), Some(0), "Settings ends when its window is closed: {}", s.log());
    assert!(comp.window("yggdrasil-settings").is_none());

    // SIGTERM (a shutdown or a log out): it closes as its window's button does, at once, and leaves no socket behind
    let mut s = App::start(&comp, &settings, Some(&bus), &SOFT);
    wait_for(&comp, &mut s, 120, "Settings again", |c| c.window("yggdrasil-settings").is_some_and(|w| w.size.0 > 0));
    let sock = comp.dir.join("run/yggdrasil-settings.sock");
    assert!(sock.exists(), "its single-instance socket");
    // SAFETY: a signal to our own child
    unsafe { libc::kill(s.child.id() as i32, libc::SIGTERM) };
    assert_eq!(s.wait_exit(10), Some(0), "Settings closes on SIGTERM: {}", s.log());
    assert!(!sock.exists(), "its socket removed");
    assert!(comp.window("yggdrasil-settings").is_none());
}

/// YGG-61: a shortcut gets new keys in Settings by pressing them. While Settings waits for them they do nothing else, not even
/// those that close the window in front.
#[test]
fn a_shortcut_gets_the_keys_pressed_in_settings() {
    let Some(settings) = program("YGGDRASIL_TEST_SETTINGS") else { return };
    let _l = limit(240, "a shortcut in settings");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let file = comp.dir.join("home/.config/yggdrasil/shortcuts.conf");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "# mine\n").unwrap();
    comp.must("reload");
    let bus = Bus::start(&comp.dir);
    let mut s = App::start_with(&comp, &settings, Some(&bus), &SOFT, &["shortcuts"]);
    wait_for(&comp, &mut s, 120, "the Settings window, drawn", |c| c.window("yggdrasil-settings").is_some_and(|w| w.size.0 > 0));
    let at = comp.window("yggdrasil-settings").unwrap().at;
    std::thread::sleep(Duration::from_millis(1500));
    // the keys of the second shortcut in the list, "Close the window"
    let ask = || {
        comp.must(&format!("pointer {} {}", at.0 + 974, at.1 + 213));
        comp.must("click");
        std::thread::sleep(Duration::from_millis(1000));
    };
    let listed = |c: &Compositor| c.must("shortcuts").into_iter().filter(|l| l.contains("\tclose\t")).collect::<Vec<_>>();
    let before = listed(&comp);
    assert!(before.iter().any(|l| l.starts_with("Super+q\t")), "{before:?}");

    // the keys it has already: nothing changes, and the window stays
    ask();
    comp.must("key super+q");
    std::thread::sleep(Duration::from_millis(1000));
    assert!(comp.window("yggdrasil-settings").is_some(), "the keys were taken by Settings: {}", s.log());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# mine\n");

    ask();
    comp.must("key super+alt+j");
    wait_for(&comp, &mut s, 10, "the new keys in the compositor", |c| listed(c).iter().any(|l| l.starts_with("Super+Alt+j\t")));
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text, "# mine\nSuper+q = none\nSuper+Alt+j = close\n");
    comp.must("key super+q");
    std::thread::sleep(Duration::from_millis(500));
    assert!(comp.window("yggdrasil-settings").is_some(), "the old keys do nothing any more");
    comp.must("key super+alt+j");
    assert_eq!(s.wait_exit(30), Some(0), "the new ones close the window: {}", s.log());
}

/// YGG-61: Caps Lock is pressed in Settings and acts as Esc from then on.
#[test]
fn a_key_is_changed_in_settings() {
    let Some(settings) = program("YGGDRASIL_TEST_SETTINGS") else { return };
    let _l = limit(240, "a key in settings");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    let mut s = App::start_with(&comp, &settings, Some(&bus), &SOFT, &["keyboard"]);
    wait_for(&comp, &mut s, 120, "the Settings window, drawn", |c| c.window("yggdrasil-settings").is_some_and(|w| w.size.0 > 0));
    let at = comp.window("yggdrasil-settings").unwrap().at;
    std::thread::sleep(Duration::from_millis(1500));
    let click = |x: i32, y: i32| {
        comp.must(&format!("pointer {} {}", at.0 + x, at.1 + y));
        comp.must("click");
        std::thread::sleep(Duration::from_millis(1000));
    };
    // "Choose…": the first key pressed is the one to change; "Press the other key": the next is what it acts as
    // (looked for where it is drawn, left of its words: a line above it wraps or not, as the computer's font is)
    let pic = comp.screenshot("HEADLESS-1");
    let ground = |x: i32, y: i32| pic.at((at.0 + x) as usize, (at.1 + y) as usize);
    let button = |y: &i32| (0..20).all(|d| ground(937, y + d) == ground(937, *y)) && ground(937, *y) != ground(925, *y);
    let top = (440..600).find(button).expect("the button \"Choose…\"");
    click(971, top + 10);
    comp.must("key capslock");
    std::thread::sleep(Duration::from_millis(1000));
    click(377, 460);
    comp.must("key Escape");
    std::thread::sleep(Duration::from_millis(1000));
    // "Change it", at the right end of the answers
    click(700, 463);
    let conf = comp.dir.join("home/.config/yggdrasil/input.conf");
    let kept = || std::fs::read_to_string(&conf).unwrap_or_default();
    wait_for(&comp, &mut s, 10, "the key in input.conf", |_| kept().contains("key.58 = 1\n"));
    // a window hears Esc for it now
    let mut c = comp.connect();
    let _input = c.input();
    let w = c.window("test.w", "W");
    c.draw(&w, (300, 200), BLUE);
    c.until("the keyboard", |s| s.kb_focus.is_some());
    comp.must("key capslock");
    c.until("the key", |s| !s.keys.is_empty());
    assert_eq!(c.state.keys[0].1, 1);
}

/// Settings dragged and resized by a finger on its own title area and edge (yggdrasil-ui's touchmove.rs). YGG-500: maximized, it
/// goes back to its earlier size under the finger once dragged, not by the touch nor by a few pixels, and follows the finger
/// until it lifts. A floating one follows the finger too, no further than the finger goes, and its left and top edges move with
/// the finger while the other side stays.
#[test]
fn settings_is_dragged_by_a_finger_and_leaves_maximize() {
    settings_under_a_finger(None);
}

/// The same with the mouse left at rest over the window all the while: it is the finger that moves the window, never the mouse.
#[test]
fn a_mouse_at_rest_over_settings_leaves_it_to_the_finger() {
    // (one place the dragged window leaves and comes back to, and one it is over all the while)
    settings_under_a_finger(Some((330, 430)));
    settings_under_a_finger(Some((800, 450)));
}

fn settings_under_a_finger(mouse: Option<(i32, i32)>) {
    let Some(settings) = program("YGGDRASIL_TEST_SETTINGS") else { return };
    let _l = limit(240, "settings with a finger");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    let mut s = App::start(&comp, &settings, Some(&bus), &SOFT);
    let rect = |c: &Compositor| c.window("yggdrasil-settings").map(|w| w.rect());
    wait_for(&comp, &mut s, 120, "the Settings window, drawn", |c| rect(c).is_some_and(|r| r.2 > 0));
    let (.., w, h) = rect(&comp).unwrap();
    assert_eq!((w, h), (1060, 720), "the size it asks for");
    // its first pictures are slow in software; a finger is taken by what is drawn
    std::thread::sleep(Duration::from_millis(1500));
    if let Some((x, y)) = mouse {
        comp.must(&format!("pointer {x} {y}"));
    }
    // the finger goes in steps, as a hand does: egui takes it for a drag once it has gone a few pixels
    let slide = |from: (i32, i32), to: (i32, i32)| {
        for n in 1..=20 {
            let at = (from.0 + (to.0 - from.0) * n / 20, from.1 + (to.1 - from.1) * n / 20);
            comp.must(&format!("touch-move 0 {} {}", at.0, at.1));
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let down = |at: (i32, i32)| {
        comp.must(&format!("touch-down 0 {} {}", at.0, at.1));
        std::thread::sleep(Duration::from_millis(100));
    };
    // a finger held at `at` is told again and again, as a touchscreen does: a slow machine may ask for the move only now
    let held = |c: &Compositor, at: (i32, i32)| {
        c.must(&format!("touch-move 0 {} {}", at.0, at.1));
        rect(c)
    };
    let still = || std::thread::sleep(Duration::from_millis(500));

    // maximized: a touch alone leaves it; dragged, it has the size it had, the finger still 70 % along it and as far below its top
    comp.must("key super+Up");
    let max = (0, 0, 1600, 900);
    wait_for(&comp, &mut s, 30, "Settings maximized", |c| rect(c) == Some(max));
    still();
    let at = (max.0 + max.2 * 7 / 10, max.1 + 20);
    down(at);
    still();
    assert_eq!(rect(&comp), Some(max), "a touch alone leaves it maximized");
    let to = (at.0 - 100, at.1 + 80);
    slide(at, to);
    let want = (to.0 - w * 7 / 10, to.1 - 20, w, h);
    let near = |r: (i32, i32, i32, i32)| (r.0 - want.0).abs() <= 1 && (r.1, r.2, r.3) == (want.1, want.2, want.3);
    wait_for(&comp, &mut s, 10, "Settings at its earlier size under the finger", |c| held(c, to).is_some_and(near));
    assert!(!comp.window("yggdrasil-settings").unwrap().has("maximized"));
    slide(to, (to.0 + 60, to.1 + 20));
    comp.must("touch-up 0");
    let (x, y, ..) = rect(&comp).unwrap();
    assert!((x - want.0 - 60).abs() <= 1 && y == want.1 + 20, "it follows until the finger lifts: {x},{y}");

    // floating: as far as the finger goes, and there it stays
    let at = (x + 700, y + 20);
    down(at);
    let to = (at.0 - 100, at.1 + 60);
    slide(at, to);
    wait_for(&comp, &mut s, 10, "Settings under the finger", |c| held(c, to) == Some((x - 100, y + 60, w, h)));
    still();
    assert_eq!(held(&comp, to), Some((x - 100, y + 60, w, h)), "the finger rests: so does the window");
    comp.must("touch-up 0");
    let (x, y) = (x - 100, y + 60);

    // its edges, on a machine so slow that one picture of it sees the finger touch and go: the edge it touched, from there on
    let pid = s.child.id();
    let slow = |at: (i32, i32), to: (i32, i32)| {
        while_stopped(pid, || {
            comp.must(&format!("touch-down 0 {} {}", at.0, at.1));
            slide(at, to);
        });
    };
    // the left one: 40 wider, the right edge where it was
    let at = (x + 5, y + 400);
    let to = (at.0 - 40, at.1);
    slow(at, to);
    wait_for(&comp, &mut s, 10, "Settings wider", |c| held(c, to) == Some((x - 40, y, w + 40, h)));
    still();
    assert_eq!(held(&comp, to), Some((x - 40, y, w + 40, h)), "the finger rests: so does the edge");
    comp.must("touch-up 0");
    let (x, w) = (x - 40, w + 40);

    // the top one, above the title area: 40 lower, not moved
    let at = (x + 700, y + 3);
    let to = (at.0, at.1 + 40);
    slow(at, to);
    wait_for(&comp, &mut s, 10, "Settings lower at the top", |c| held(c, to) == Some((x, y + 40, w, h - 40)));
    still();
    assert_eq!(held(&comp, to), Some((x, y + 40, w, h - 40)), "resized, not moved too");
    comp.must("touch-up 0");
}

/// The lock screen to test with, and never one that asks PAM: only the test-auth build compares with
/// YGGDRASIL_LOCK_TEST_PASSWORD.
fn test_lock() -> Option<PathBuf> {
    let lock = program("YGGDRASIL_TEST_LOCK")?;
    let bytes = std::fs::read(&lock).unwrap();
    assert!(
        bytes.windows(28).any(|w| w == b"YGGDRASIL_LOCK_TEST_PASSWORD"),
        "{} is not a test-auth build (cargo build --features test-auth): refused",
        lock.display()
    );
    Some(lock)
}

/// Each of these screens has a lock surface that was drawn, no other has one, and the lock screen was told that the session is locked:
/// it takes no key before.
fn lock_on(comp: &Compositor, screens: &[&str]) -> bool {
    let s = comp.must("lock");
    let on: Vec<&str> = s[1..].iter().filter(|l| !l.ends_with("\t0x0")).map(|l| l.split('\t').next().unwrap()).collect();
    s[0] == "locked" && s.len() == 1 + screens.len() && screens.iter().all(|x| on.contains(x)) && comp.must("locker") == ["locked"]
}

/// The lock screen's picture is on a screen.
fn lock_drawn(comp: &Compositor, screen: &str) -> bool {
    let pic = comp.screenshot(screen);
    pic.share_not((0, 0, pic.w as i32, pic.h as i32), (0, 0, 0)) > 0.9
}

/// A laptop taken from its dock while it is locked, or put on one: a screen that comes shows the lock screen, and the password
/// works on it when it is the only one left (before, it stayed black, nothing had the keyboard, and the session could not be
/// unlocked).
#[test]
fn a_screen_plugged_in_while_locked_shows_the_lock_screen_and_unlocks() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "a screen plugged in while locked");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let env = [("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse")];
    let mut l = App::start(&comp, &lock, None, &env);
    wait_for(&comp, &mut l, 30, "locked", |c| lock_on(c, &["HEADLESS-1"]));
    comp.must("add-output 1024x768 LAPTOP");
    wait_for(&comp, &mut l, 20, "the lock on both screens", |c| lock_on(c, &["HEADLESS-1", "LAPTOP"]));
    assert!(lock_drawn(&comp, "LAPTOP") && lock_drawn(&comp, "HEADLESS-1"));
    assert_eq!(comp.focus(), "lock\tHEADLESS-1", "the keyboard stays where it was");
    comp.must("remove-output HEADLESS-1");
    assert_eq!(comp.focus(), "lock\tLAPTOP", "its screen gone, the other one has it");
    wait_for(&comp, &mut l, 20, "the lock on the one left", |c| lock_on(c, &["LAPTOP"]));
    comp.must("type wrong");
    comp.must("key Return");
    std::thread::sleep(Duration::from_millis(500));
    assert!(l.running() && comp.must("lock")[0] == "locked", "a wrong password there: {}", l.log());
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "the right one unlocks: {}", l.log());
    assert_eq!(comp.must("lock"), ["unlocked"]);

    // the other order, and more than once: the first screen goes, comes back, the second goes
    let mut l = App::start(&comp, &lock, None, &env);
    wait_for(&comp, &mut l, 30, "locked again", |c| lock_on(c, &["LAPTOP"]));
    for (n, size) in ["1280x720", "800x600@1.25", "1920x1080@2"].iter().enumerate() {
        let (first, second) = (format!("DOCK-{n}"), format!("OTHER-{n}"));
        comp.must(&format!("add-output {size} {first}"));
        comp.must(&format!("add-output 640x480 {second}"));
        wait_for(&comp, &mut l, 20, "the lock on all three", |c| lock_on(c, &["LAPTOP", &first, &second]));
        assert!(lock_drawn(&comp, &first) && lock_drawn(&comp, &second));
        comp.must(&format!("remove-output {first}"));
        comp.must(&format!("remove-output {second}"));
        wait_for(&comp, &mut l, 20, "the lock on the first", |c| lock_on(c, &["LAPTOP"]));
    }
    assert_eq!(comp.focus(), "lock\tLAPTOP");
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "{}", l.log());
}

/// What was typed, the message and the lock's own keyboard are the lock's, not a screen's: they are on the next screen too, and
/// the password begun on one is ended on the other, by its keys there.
#[test]
fn what_was_typed_and_the_locks_keyboard_survive_a_change_of_screens() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "typing across a change of screens");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let map = comp.dir.join("keymap");
    let env = [("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"), ("YGGDRASIL_LOCK_TEST_KEYMAP", map.to_str().unwrap())];
    let mut l = App::start(&comp, &lock, None, &env);
    wait_for(&comp, &mut l, 30, "locked", |c| lock_on(c, &["HEADLESS-1"]));
    // where a key is drawn on the first screen there is
    let place = |name: &str| -> Option<(i32, i32)> {
        let text = std::fs::read_to_string(&map).unwrap_or_default();
        text.lines().find_map(|line| {
            let p: Vec<&str> = line.split('\t').collect();
            (p.len() == 3 && p[0] == name).then(|| (p[1].parse().unwrap(), p[2].parse().unwrap()))
        })
    };
    // the keyboard is shown, and a wrong password said (the first click brings the sign-in)
    assert_eq!(place("button"), None, "at rest there is no button");
    comp.must("pointer 640 360");
    comp.must("click");
    comp.wait(10, "the keyboard's button", |_| place("button").is_some());
    std::thread::sleep(Duration::from_millis(600));
    let empty = comp.screenshot("HEADLESS-1");
    let (x, y) = place("button").unwrap();
    comp.must(&format!("pointer {x} {y}"));
    comp.must("click");
    comp.wait(10, "the keyboard", |_| place("q").is_some());
    comp.must("type wrong");
    comp.must("key Return");
    comp.wait(10, "the message drawn", |c| c.screenshot("HEADLESS-1").rgb != empty.rgb);

    // another screen of the same size shows the same: the message, the keyboard (the minute may change in between)
    comp.must("add-output 1280x720 TWIN");
    wait_for(&comp, &mut l, 20, "the lock on both", |c| lock_on(c, &["HEADLESS-1", "TWIN"]));
    comp.wait(10, "the same on both", |c| c.screenshot("HEADLESS-1").rgb == c.screenshot("TWIN").rgb);
    // half the password on the first, which goes then
    comp.must("type correct");
    let was = place("q");
    comp.must("add-output 1024x768 LAPTOP");
    comp.must("remove-output HEADLESS-1");
    comp.must("remove-output TWIN");
    wait_for(&comp, &mut l, 20, "the lock on the one left", |c| lock_on(c, &["LAPTOP"]));
    // the other half with the keyboard drawn on the one left, the first screen now
    comp.wait(10, "its keys written down", |_| place("q").is_some_and(|p| Some(p) != was));
    assert_eq!(comp.must("outputs"), ["LAPTOP 1024x768 scale=1 at=0,0 logical=1024x768"]);
    // the mouse rests on a key as another monitor takes that one's place: the click counts without moving it
    let (x, y) = place("Space").expect("no Space");
    comp.must(&format!("pointer {x} {y}"));
    comp.must("unplug LAPTOP");
    comp.must("replug LAPTOP 1024x768");
    assert!(!lock_on(&comp, &["LAPTOP"]), "it is a new screen");
    wait_for(&comp, &mut l, 20, "the lock on the new one", |c| lock_on(c, &["LAPTOP"]));
    comp.must("click");
    for key in ["h", "o", "r", "s", "e", "Enter"] {
        let (x, y) = place(key).unwrap_or_else(|| panic!("no {key}"));
        comp.must(&format!("pointer {x} {y}"));
        comp.must("click");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(l.wait_exit(20), Some(0), "both halves are one password: {}", l.log());
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

/// The lock screen asks to unlock for nothing but the right password: with no screen to be seen on, from its start or later, it
/// stays and waits for one, also when it takes over a session whose earlier lock screen died (before, it unlocked the session
/// and ended).
#[test]
fn a_lock_screen_without_a_screen_waits_for_one_and_never_unlocks() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "a lock screen without a screen");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let env = [("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse")];
    let mut first = App::start(&comp, &lock, None, &env);
    wait_for(&comp, &mut first, 30, "locked", |c| lock_on(c, &["HEADLESS-1"]));
    drop(first); // killed
    comp.wait(5, "its lock surface gone", |c| c.must("lock") == ["locked"]);

    // the next one finds no screen
    comp.must("announce HEADLESS-1 off");
    let mut l = App::start(&comp, &lock, None, &env);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !l.log().contains("locked") && l.running() {
        assert!(Instant::now() < deadline, "the takeover is confirmed: {}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(1500));
    assert!(l.running(), "it stays: {}", l.log());
    assert_eq!(comp.must("lock"), ["locked"], "and so does the lock");
    // a screen comes
    comp.must("announce HEADLESS-1 on");
    wait_for(&comp, &mut l, 20, "the lock on it", |c| lock_on(c, &["HEADLESS-1"]));
    assert_eq!(comp.focus(), "lock\tHEADLESS-1");
    assert!(lock_drawn(&comp, "HEADLESS-1"));
    // it goes again halfway through the password, and comes back
    comp.must("type corr");
    std::thread::sleep(Duration::from_millis(300));
    comp.must("announce HEADLESS-1 off");
    comp.wait(5, "its lock surface gone", |c| c.must("lock") == ["locked"]);
    std::thread::sleep(Duration::from_millis(1200));
    assert!(l.running() && comp.must("lock") == ["locked"], "{}", l.log());
    comp.must("announce HEADLESS-1 on");
    wait_for(&comp, &mut l, 20, "the lock on it again", |c| lock_on(c, &["HEADLESS-1"]));
    comp.must("type ect horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "the password, and nothing else, unlocks: {}", l.log());
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

/// Screens that come and go while the lock screen starts: before, between and after its list of the screens and its lock. It
/// covers those that are there in the end.
#[test]
fn screens_that_change_as_the_lock_screen_starts_are_covered() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(120, "screens changing as the lock starts");
    let comp = Compositor::start(&["--size", "800x600"]);
    for (n, ms) in [0, 10, 20, 30, 45, 60, 80, 120].into_iter().enumerate() {
        comp.must(&format!("add-output 640x480 A-{n}"));
        let mut l = App::start(&comp, &lock, None, &[("YGGDRASIL_LOCK_TEST_PASSWORD", "pass")]);
        std::thread::sleep(Duration::from_millis(ms));
        comp.must(&format!("add-output 640x480 B-{n}"));
        comp.must(&format!("remove-output A-{n}"));
        wait_for(&comp, &mut l, 20, "the lock on the screens there are", |c| lock_on(c, &["HEADLESS-1", &format!("B-{n}")]));
        comp.must("type pass");
        comp.must("key Return");
        assert_eq!(l.wait_exit(20), Some(0), "changed after {ms} ms: {}", l.log());
        comp.must(&format!("remove-output B-{n}"));
    }
}

#[test]
fn the_lock_screen_covers_both_outputs_and_unlocks_with_the_password() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(120, "lock");
    let comp = Compositor::start(&["--output", "1280x720", "--output", "1024x768@1.5"]);
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let t = c.window("test.terminal", "Terminal");
    c.draw(&t, (500, 300), BLUE);
    c.roundtrip();
    assert_eq!(c.state.kb_focus, Some(t.surface.id()));

    let mut l = App::start(&comp, &lock, None, &[("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse")]);
    wait_for(&comp, &mut l, 60, "locked, both outputs drawn", |c| {
        let s = c.must("lock");
        s.len() == 3 && s[0] == "locked" && s[1..].iter().all(|x| !x.ends_with("\t0x0"))
    });
    assert_eq!(comp.must("lock"), ["locked", "HEADLESS-1\t1280x720", "HEADLESS-2\t683x512"]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !l.log().contains("locked") {
        assert!(Instant::now() < deadline, "the lock says \"locked\" once the compositor confirmed it");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(500));
    for (o, (w, h)) in [("HEADLESS-1", (1280, 720)), ("HEADLESS-2", (1024, 768))] {
        let pic = comp.screenshot(o);
        assert_eq!(pic.count((0, 0, w, h), RGB_BLUE), 0, "nothing of the session on {o}");
        assert!(pic.share_not((0, 0, w, h), (0, 0, 0)) > 0.9, "the lock screen is drawn on {o}");
    }
    assert_eq!(comp.focus(), "lock\tHEADLESS-1");

    // a wrong password keeps it locked; nothing typed reaches the window behind
    comp.must("type wrong");
    comp.must("key Return");
    std::thread::sleep(Duration::from_millis(800));
    assert!(l.running(), "still locked after a wrong password: {}", l.log());
    assert_eq!(comp.must("lock")[0], "locked");
    // the right one ends it (exit 0), and the keyboard goes back to the window
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "the lock ends after the right password: {}", l.log());
    assert_eq!(comp.must("lock"), ["unlocked"]);
    assert_eq!(comp.focus(), "window\ttest.terminal\tTerminal");
    c.roundtrip();
    assert!(c.state.keys.is_empty(), "no key typed while locked reached the window: {:?}", c.state.keys);
    comp.must("type ok");
    c.roundtrip();
    assert_eq!(c.state.keys.len(), 2, "typing reaches the window again");
    assert!(comp.screenshot("HEADLESS-1").count((0, 0, 1280, 720), RGB_BLUE) > 0);
}

/// What the lock screen says on the first screen and how many characters its field shows (the test build writes both down with
/// its keys, YGGDRASIL_LOCK_TEST_KEYMAP).
fn lock_says(map: &Path) -> (String, usize) {
    let text = std::fs::read_to_string(map).unwrap_or_default();
    let line = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('\t')).unwrap_or_default().to_string();
    (line("message"), line("dots").parse().unwrap_or(0))
}

/// A password that takes long to check (PAM takes two seconds over a wrong one) does not stop the lock screen. It goes on
/// reading what the compositor sends, also while it paints: with the mouse moved meanwhile the compositor threw it out after
/// some 500 events, as it does a program that reads nothing. It says that it is checking, covers a screen that comes, says that
/// the password was wrong, and shows what is typed during a check for the next try, which counts once the answer is there.
fn the_lock_screen_goes_on_while_a_password_is_checked(screens: usize) {
    let Some(lock) = test_lock() else { return };
    let _l = limit(180, "the lock screen while a password is checked");
    let comp = Compositor::start(&["--outputs", &screens.to_string(), "--size", "800x600"]);
    let (map, gate) = (comp.dir.join("keymap"), comp.dir.join("gate"));
    let env = [
        ("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"),
        ("YGGDRASIL_LOCK_TEST_KEYMAP", map.to_str().unwrap()),
        ("YGGDRASIL_LOCK_TEST_GATE", gate.to_str().unwrap()),
    ];
    let mut l = App::start(&comp, &lock, None, &env);
    let mut all: Vec<String> = (1..=screens).map(|n| format!("HEADLESS-{n}")).collect();
    fn on(all: &[String]) -> Vec<&str> {
        all.iter().map(String::as_str).collect()
    }
    let log = l.log.clone();
    let told = move || std::fs::read_to_string(&log).unwrap_or_default().contains("locked");
    wait_for(&comp, &mut l, 30, "locked, on every screen", |c| lock_on(c, &on(&all)) && told());

    comp.must("type wrong");
    comp.must("key Return");
    // the mouse, a thousand times a second for three seconds
    let start = Instant::now();
    for n in 0..3000u32 {
        comp.must(&format!("pointer {} {}", 100 + n % 600, 100 + n % 400));
        std::thread::sleep((start + Duration::from_millis(u64::from(n) + 1)).saturating_duration_since(Instant::now()));
    }
    assert!(l.running(), "thrown out while it checked: {}\n{}", l.log(), comp.log_tail(5));
    comp.wait(20, "it says what it does", |_| lock_says(&map) == ("Checking".into(), 0));
    comp.must("add-output 640x480 NEW");
    all.push("NEW".into());
    wait_for(&comp, &mut l, 20, "the lock on the new screen", |c| lock_on(c, &on(&all)));
    std::fs::write(&gate, "").unwrap();
    comp.wait(20, "the answer", |_| lock_says(&map) == ("Wrong password".into(), 0));
    assert!(l.running() && lock_on(&comp, &on(&all)), "the same lock screen is still there: {}", l.log());

    // typed during a check, for the next try
    std::fs::remove_file(&gate).unwrap();
    comp.must("type wrong again");
    comp.must("key Return");
    comp.must("type correct horsf");
    comp.must("key BackSpace");
    comp.must("type e");
    comp.wait(20, "it shows what is typed", |_| lock_says(&map) == ("Checking".into(), 13));
    std::fs::write(&gate, "").unwrap();
    comp.wait(20, "what was typed is there after the answer", |_| lock_says(&map) == (String::new(), 13));
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "what was typed meanwhile is the next try: {}", l.log());
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

#[test]
fn the_lock_screen_goes_on_while_a_password_is_checked_on_one_screen() {
    the_lock_screen_goes_on_while_a_password_is_checked(1);
}

#[test]
fn the_lock_screen_goes_on_while_a_password_is_checked_on_two_screens() {
    the_lock_screen_goes_on_while_a_password_is_checked(2);
}

/// Keys typed faster than the screens are painted are painted together: a picture as the first of them come, one with all the
/// others. Each had its own until three were under way, and then the field stood still until the clock's next picture.
#[test]
fn keys_typed_fast_are_painted_together() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(120, "keys typed fast");
    let comp = Compositor::start(&["--size", "800x600"]);
    let map = comp.dir.join("keymap");
    let env = [("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"), ("YGGDRASIL_LOCK_TEST_KEYMAP", map.to_str().unwrap())];
    let mut l = App::start(&comp, &lock, None, &env);
    wait_for(&comp, &mut l, 30, "locked", |c| lock_on(c, &["HEADLESS-1"]));
    comp.must(&format!("type {}", "a".repeat(200)));
    // the pictures it paints, by the characters in the field (this build paints one in a quarter of a second)
    let mut painted = vec![];
    let deadline = Instant::now() + Duration::from_secs(20);
    while painted.last() != Some(&200) {
        assert!(Instant::now() < deadline, "all of them in the field: {painted:?}\n{}", l.log());
        let dots = lock_says(&map).1;
        if dots > 0 && painted.last() != Some(&dots) {
            painted.push(dots);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(painted.len() <= 2, "{painted:?}");
}

/// Passwords typed one after the other while the first is checked are tried in turn, one at a time, and the wrong ones are told.
#[test]
fn passwords_typed_during_a_check_are_tried_in_turn() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "passwords typed during a check");
    let comp = Compositor::start(&["--size", "800x600"]);
    let (map, gate) = (comp.dir.join("keymap"), comp.dir.join("gate"));
    let env = [
        ("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"),
        ("YGGDRASIL_LOCK_TEST_KEYMAP", map.to_str().unwrap()),
        ("YGGDRASIL_LOCK_TEST_GATE", gate.to_str().unwrap()),
    ];
    let mut l = App::start(&comp, &lock, None, &env);
    wait_for(&comp, &mut l, 30, "locked", |c| lock_on(c, &["HEADLESS-1"]));
    let enter = |text: &str| {
        comp.must(&format!("type {text}"));
        comp.must("key Return");
    };
    enter("wrong");
    comp.wait(20, "it says what it does", |_| lock_says(&map).0 == "Checking");
    std::fs::write(&gate, "").unwrap();
    comp.wait(20, "it says that it was wrong", |_| lock_says(&map).0 == "Wrong password");
    std::fs::remove_file(&gate).unwrap();
    enter("also wrong");
    enter("correct hors");
    enter("correct horse");
    std::thread::sleep(Duration::from_millis(300));
    assert!(l.running() && comp.must("lock")[0] == "locked");
    std::fs::write(&gate, "").unwrap();
    assert_eq!(l.wait_exit(20), Some(0), "the third of them is the right one: {}", l.log());
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

/// The right password was typed and is being checked as the lock screen ends (thrown out, or asked to end): the session stays
/// locked, and it does not say that it was unlocked.
#[test]
fn a_lock_screen_that_ends_during_a_check_unlocks_nothing() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "a lock screen that ends during a check");
    let comp = Compositor::start(&["--size", "800x600"]);
    let (map, gate) = (comp.dir.join("keymap"), comp.dir.join("gate"));
    let env = [
        ("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"),
        ("YGGDRASIL_LOCK_TEST_KEYMAP", map.to_str().unwrap()),
        ("YGGDRASIL_LOCK_TEST_GATE", gate.to_str().unwrap()),
    ];
    for (how, code) in [("a protocol error", Some(1)), ("SIGTERM", None)] {
        let _ = std::fs::remove_file(&gate);
        let _ = std::fs::remove_file(&map);
        let mut l = App::start(&comp, &lock, None, &env);
        wait_for(&comp, &mut l, 30, "locked", |c| lock_on(c, &["HEADLESS-1"]));
        comp.must("type correct horse");
        comp.must("key Return");
        comp.wait(20, "it checks", |_| lock_says(&map).0 == "Checking");
        match how {
            "SIGTERM" => unsafe { libc::kill(l.child.id() as i32, libc::SIGTERM) },
            _ => comp.must("protocol-error lock").len() as i32,
        };
        // the answer comes as it goes, or after
        std::fs::write(&gate, "").unwrap();
        assert_eq!(l.wait_exit(10), code, "{how}: {}", l.log());
        comp.wait(20, "its lock surface gone", |c| c.must("lock").len() == 1);
        assert_eq!(comp.must("lock"), ["locked"], "{how}");
    }
}

/// However a lock screen ends (killed, asked to end, thrown out for a mistake in the protocol), on several screens and with the
/// keyboard on one of them, the compositor and the locked session outlive it, and the next one gets every screen. With a second
/// screen each end of it took the whole session along: libwayland takes a program's objects down one after another, and the
/// keyboard was handed on to its lock surface on the next screen meanwhile.
fn the_session_outlives_its_lock_screens(screens: usize) {
    let Some(lock) = test_lock() else { return };
    let _l = limit(300, "lock screens that end");
    let mut comp = Compositor::start(&["--outputs", &screens.to_string(), "--size", "640x480"]);
    let all: Vec<String> = (1..=screens).map(|n| format!("HEADLESS-{n}")).collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let start = |comp: &Compositor| {
        let mut l = App::start(comp, &lock, None, &[("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse")]);
        // it says "locked" when it is told so, and took its keyboard long before
        let log = l.log.clone();
        let told = move || std::fs::read_to_string(&log).unwrap_or_default().contains("locked");
        wait_for(comp, &mut l, 30, "locked, on every screen", |c| lock_on(c, &all) && told());
        assert!(comp.focus().starts_with("lock\t"), "the keyboard is the lock's: {}", comp.focus());
        l
    };
    for how in ["SIGKILL", "SIGTERM", "a protocol error"] {
        for n in 1..=10 {
            let mut l = start(&comp);
            match how {
                "SIGKILL" => unsafe { libc::kill(l.child.id() as i32, libc::SIGKILL) },
                "SIGTERM" => unsafe { libc::kill(l.child.id() as i32, libc::SIGTERM) },
                _ => comp.must("protocol-error lock").len() as i32,
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            while l.running() {
                assert!(Instant::now() < deadline, "{how}, time {n}: the lock screen lives on: {}", l.log());
                std::thread::sleep(Duration::from_millis(10));
            }
            // (the compositor hears of it within moments)
            std::thread::sleep(Duration::from_millis(50));
            let ended = comp.child.try_wait().unwrap();
            assert!(ended.is_none(), "{how}, time {n}: the compositor went with it, {ended:?}: {}", comp.log_tail(20));
            comp.wait(5, "its lock surfaces gone", |c| c.must("lock") == ["locked"]);
            assert_eq!(comp.focus(), "none", "{how}, time {n}");
        }
    }
    let mut l = start(&comp);
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "the last one unlocks: {}", l.log());
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

#[test]
fn the_session_outlives_its_lock_screens_on_two_screens() {
    the_session_outlives_its_lock_screens(2);
}

#[test]
fn the_session_outlives_its_lock_screens_on_three_screens() {
    the_session_outlives_its_lock_screens(3);
}

/// A program of ours whose connection the compositor ended (a mistake in the protocol) ends itself, so that whoever started it
/// can start it again. It went on for ever: nothing of it was on the screen, and it asked its dead connection for events as
/// fast as it could (the Wayland source it waits with tells the program nothing of such an end). The lock screen's own test is
/// `the_session_outlives_its_lock_screens`.
fn ends_after_a_protocol_error(var: &str, name: &str, args: &[&str], code: i32) {
    let Some(bin) = program(var) else { return };
    let _l = limit(90, "a program's protocol error");
    let mut comp = Compositor::start(&["--size", "1280x720"]);
    let bus = Bus::start(&comp.dir);
    // (no way to the computer's logind: the login screen asks it for the power buttons; and an account to sign in to, which a
    // build machine may not have)
    let nowhere = format!("unix:path={}/no-bus", comp.dir.display());
    let env = [
        ("YGGDRASIL_A11Y", "off"),
        ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
        ("DBUS_SYSTEM_BUS_ADDRESS", nowhere.as_str()),
        ("YGGDRASIL_GREETER_USERS", "robin:Robin Reed"),
    ];
    let mut p = App::start_with(&comp, &bin, Some(&bus), &env, args);
    let there = |c: &Compositor| layer(&c.layers(), name).is_some_and(|l| l.size.0 > 0) || c.window(name).is_some_and(|w| w.size.0 > 0);
    wait_for(&comp, &mut p, 60, "it shows", there);
    comp.must(&format!("protocol-error {name}"));
    assert_eq!(p.wait_exit(10), Some(code), "{name} lives on: {}", p.log());
    comp.wait(5, "nothing of it is left", |c| !there(c));
    assert!(comp.child.try_wait().unwrap().is_none(), "the compositor goes on");
}

/// The panel tells the two ends of its connection apart: thrown out, also while it writes and so sees no more than a broken
/// pipe, it fails and its unit starts it again; with the compositor gone it ends quietly.
#[test]
fn the_panel_fails_when_it_is_thrown_out_and_not_when_the_session_ends() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "the two ends of the panel's connection");
    let mut comp = Compositor::start(&["--size", "1280x720"]);
    let bus = Bus::start(&comp.dir);
    let nowhere = format!("unix:path={}/no-bus", comp.dir.display());
    let env = [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("DBUS_SYSTEM_BUS_ADDRESS", nowhere.as_str())];
    let start = |comp: &Compositor| {
        let mut p = App::start_with(comp, &panel, Some(&bus), &env, &[]);
        wait_for(comp, &mut p, 60, "the bar", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|l| l.size.0 > 0));
        p
    };
    // (the error that says why is read, or was lost behind a broken pipe)
    for how in ["protocol-error", "cut"] {
        let mut p = start(&comp);
        comp.must(&format!("{how} yggdrasil-panel"));
        assert_eq!(p.wait_exit(10), Some(1), "{how}: {}", p.log());
    }
    let mut p = start(&comp);
    comp.child.kill().unwrap();
    comp.child.wait().unwrap();
    assert_eq!(p.wait_exit(10), Some(0), "with the compositor gone: {}", p.log());
}

#[test]
fn the_screensaver_ends_after_a_protocol_error() {
    ends_after_a_protocol_error("YGGDRASIL_TEST_SPLASH", "yggdrasil-splash", &["--screensaver"], 0);
}

/// The screensaver shows the scene chosen in idle.conf, each in its own colours, and it moves; with Reduce motion it stands still.
#[test]
fn the_screensaver_shows_the_chosen_scene() {
    let Some(bin) = program("YGGDRASIL_TEST_SPLASH") else { return };
    let _l = limit(150, "the screensaver's scenes");
    let size = std::env::var("YGGDRASIL_TEST_SAVER_SIZE").unwrap_or("1280x720".into());
    let comp = Compositor::start(&["--size", &size]);
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::create_dir_all(&conf).unwrap();
    let there = |c: &Compositor| layer(&c.layers(), "yggdrasil-splash").is_some_and(|l| l.size.0 > 0);
    // how much of the picture is sand's colour, how much any other, and how much is grey: in thousandths
    let colours = |p: &Picture| {
        let mut sum = [0usize; 3];
        for (x, y) in (0..p.h).step_by(3).flat_map(|y| (0..p.w).step_by(3).map(move |x| (x, y))) {
            let (r, g, b) = p.at(x, y);
            let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
            sum[0] += usize::from(r > b + 10 && r > g);
            sum[1] += usize::from(r.max(g).max(b) > r.min(g).min(b) + 10 && !(r > b + 10 && r > g));
            sum[2] += usize::from(r > 60 && (r - g).abs() < 14 && (r - b).abs() < 24);
        }
        sum.map(|n| n * 9000 / (p.w * p.h))
    };
    let stills = ["reduce_motion = yes\n", "calm = saver\n"];
    for (scene, set) in [("characters", ""), ("shore", ""), ("moon", ""), ("aurora", ""), ("moon", stills[0]), ("moon", stills[1])] {
        let still = !set.is_empty();
        std::fs::write(conf.join("idle.conf"), format!("mode = act\nscreensaver = 60\nscene = {scene}\n")).unwrap();
        std::fs::write(conf.join("panel.conf"), set).unwrap();
        let mut p = App::start_with(&comp, &bin, None, &[("YGGDRASIL_SPLASH_STATS", "1")], &["--screensaver"]);
        wait_for(&comp, &mut p, 60, scene, there);
        std::thread::sleep(Duration::from_secs(3));
        let one = comp.screenshot("HEADLESS-1");
        std::thread::sleep(Duration::from_secs(2));
        let two = comp.screenshot("HEADLESS-1");
        keep_shot(&two, &format!("saver-{scene}-{still}"));
        let [sand, other, grey] = colours(&two);
        eprintln!("{scene}, still {still}: sand {sand} other {other} grey {grey}");
        let differs = (0..one.h).any(|y| (0..one.w).any(|x| one.at(x, y) != two.at(x, y)));
        assert_eq!(differs, !still, "{scene}: it moves, but for Reduce motion and calm mode");
        match scene {
            "shore" => assert!(sand > 5 && other > 5, "sand and sea: {sand} {other}"),
            "moon" => assert!(sand == 0 && grey > 15 && grey > 2 * other, "black and white: {sand} {other} {grey}"),
            "aurora" => assert!(other > 30 && other > grey, "lights: {other} {grey}"),
            _ => assert_eq!(sand, 0, "in the accent"),
        }
        comp.must("protocol-error yggdrasil-splash");
        p.wait_exit(10);
        eprintln!("{}", p.log());
        comp.wait(5, "it is gone", |c| !there(c));
    }
}

/// The login screen has the sticky and slow keys an account shared with it (YGG-689): a password typed one key at a time, and
/// which modifier is held is said under the field.
#[test]
fn a_password_is_typed_at_the_login_screen_one_key_at_a_time() {
    use std::io::{Read, Write};
    let Some(bin) = program("YGGDRASIL_TEST_GREETER") else { return };
    let _l = limit(120, "the login screen's keys");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let copy = comp.dir.join("accessibility.conf");
    std::fs::write(&copy, "sticky_keys = yes\nslow_keys = 200\n").unwrap();
    std::fs::set_permissions(&copy, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    // a stand-in for greetd: asks for the password, and hands on the answer
    let sock = comp.dir.join("greetd.sock");
    let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let (tx, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let Ok((mut s, _)) = listener.accept() else { return };
        let read = |s: &mut std::os::unix::net::UnixStream| {
            let mut len = [0u8; 4];
            s.read_exact(&mut len).ok()?;
            let mut body = vec![0u8; u32::from_ne_bytes(len) as usize];
            s.read_exact(&mut body).ok()?;
            String::from_utf8(body).ok()
        };
        let _ = read(&mut s);
        let ask = r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#;
        let _ = s.write_all(&(ask.len() as u32).to_ne_bytes()).and_then(|_| s.write_all(ask.as_bytes()));
        let _ = tx.send(read(&mut s).unwrap_or_default());
    });
    let nowhere = format!("unix:path={}/no-bus", comp.dir.display());
    let env = [
        ("YGGDRASIL_A11Y", "off"),
        ("DBUS_SYSTEM_BUS_ADDRESS", nowhere.as_str()),
        ("YGGDRASIL_GREETER_USERS", "robin:Robin Reed"),
        ("YGGDRASIL_GREETER_ACCESSIBILITY", copy.to_str().unwrap()),
        ("GREETD_SOCK", sock.to_str().unwrap()),
    ];
    let mut p = App::start_with(&comp, &bin, None, &env, &[]);
    wait_for(&comp, &mut p, 60, "it shows", |c| c.window("yggdrasil-greeter").is_some_and(|w| w.size.0 > 0));
    comp.wait(20, "the keyboard", |c| c.focus().contains("yggdrasil-greeter"));
    // each key held for longer than slow keys want, but for the brushed one
    let press = |key: &str| {
        comp.must(&format!("key-down {key}"));
        std::thread::sleep(Duration::from_millis(400));
        comp.must(&format!("key-up {key}"));
        std::thread::sleep(Duration::from_millis(100));
    };
    press("shift");
    keep_shot(&comp.screenshot("HEADLESS-1"), "greeter-held");
    comp.must("key x");
    for key in ["a", "b", "shift", "shift", "c", "d", "Return"] {
        press(key);
    }
    let got = answer.recv_timeout(Duration::from_secs(20)).expect("the password sent");
    assert!(got.contains(r#""response":"AbCD""#), "{got}");
}

#[test]
fn the_login_screen_ends_after_a_protocol_error() {
    ends_after_a_protocol_error("YGGDRASIL_TEST_GREETER", "yggdrasil-greeter", &[], 1);
}

/// yggdrasil-idle turns off every screen that is there after the idle time, also one plugged in after it started (a dock's), and
/// all of them on again at the first input. What a run that ended had turned off, the next one turns on.
#[test]
fn a_screen_plugged_in_later_goes_off_and_on_with_the_others() {
    let Some(bin) = program("YGGDRASIL_TEST_IDLE") else { return };
    let comp = Compositor::start(&[]);
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::create_dir_all(&conf).unwrap();
    // the screens after two seconds and nothing else (the lights would be the computer's own)
    std::fs::write(conf.join("idle.conf"), "mode = act\ndisplay_off = 2\nlights_off = no\n").unwrap();
    // no system bus: the program under test holds nothing and hears nothing of the computer's own sleep and lock
    let no_bus = format!("unix:path={}", comp.dir.join("no-system-bus").display());
    let start = || App::start(&comp, &bin, None, &[("DBUS_SYSTEM_BUS_ADDRESS", &no_bus)]);
    let off = |comp: &Compositor| comp.must("outputs").iter().filter(|l| l.contains(" power=off")).count();
    let mut idle = start();
    wait_for(&comp, &mut idle, 20, "the first screen to go off", |c| off(c) == 1);
    comp.must("add-output 1280x720");
    comp.must("pointer 100 100");
    wait_for(&comp, &mut idle, 10, "both screens to be on", |c| off(c) == 0);
    wait_for(&comp, &mut idle, 20, "both screens to go off", |c| off(c) == 2);
    comp.must("pointer 200 200");
    wait_for(&comp, &mut idle, 10, "both screens to come on again", |c| off(c) == 0);
    wait_for(&comp, &mut idle, 20, "both screens to go off once more", |c| off(c) == 2);
    drop(idle);
    let mut idle = start();
    wait_for(&comp, &mut idle, 10, "the next run to turn them on", |c| off(c) == 0);
}

/// Settings > Accessibility reaches the bar (YGG-29): at a text size of 150 % it is half as tall again and reserves that, high
/// contrast draws its pills opaque black whatever their opacity, and both follow panel.conf as it is written (no restart).
#[test]
fn the_bar_follows_the_text_size_and_high_contrast() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "the bar's text size and contrast");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::write(conf.join("dock"), NOTHING_PINNED).unwrap();
    std::fs::write(conf.join("panel.conf"), "text_scale = 150\nhigh_contrast = yes\nbar_opacity = 0\n").unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "a bar 42 high", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|b| b.size == (1600, 42)));
    // the date and time pill, right at the end of the bar: black, though the bar is set to be see-through (a few pixels in
    // from its right end, clear of the lettering)
    let pill = |c: &Compositor| c.screenshot("HEADLESS-1").at(1600 - 12 - 4, 21);
    comp.wait(10, "the clock's pill drawn black", |c| pill(c) == (0, 0, 0));
    // a window keeps clear of the taller bar
    let mut c = comp.connect();
    let w = c.window("test.viewer", "Viewer");
    w.toplevel.set_maximized();
    c.draw(&w, (400, 300), BLUE);
    let info = settle(&comp, &mut c, &w, "test.viewer", BLUE);
    assert!(info.rect().1 >= 42, "a maximized window starts under the bar: {info:?}");

    // back to the usual size and colours: taken up as the file is written
    std::fs::write(conf.join("panel.conf"), "text_scale = 100\nhigh_contrast = no\nbar_opacity = 0\n").unwrap();
    wait_for(&comp, &mut p, 10, "the bar back to 28 high", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|b| b.size == (1600, 28)));
    comp.wait(10, "the clock's pill see-through again", |c| c.screenshot("HEADLESS-1").at(1600 - 8 - 4, 14) != (0, 0, 0));
    assert!(p.running(), "the panel still runs: {}", p.log());
}

/// The lock screen draws with the signed-in account's own Settings > Accessibility (YGG-29): with high contrast it is black
/// and white (no wallpaper, no wash over it), and it still unlocks.
#[test]
fn the_lock_screen_follows_the_accounts_high_contrast() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(60, "the lock screen in high contrast");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::write(conf.join("panel.conf"), "text_scale = 150\nhigh_contrast = yes\n").unwrap();
    let mut l = App::start(&comp, &lock, None, &[("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse")]);
    wait_for(&comp, &mut l, 60, "locked and drawn", |c| lock_on(c, &["HEADLESS-1"]));
    std::thread::sleep(Duration::from_millis(500));
    let pic = comp.screenshot("HEADLESS-1");
    let all = (0, 0, 1280, 720);
    let black = 1.0 - pic.share_not(all, (0, 0, 0));
    assert!(black > 0.8, "the lock screen is black in high contrast: {:.0} % of it", black * 100.0);
    assert!(pic.count(all, (255, 255, 255)) > 500, "with white on it (the time, the name, the field's outline)");
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "the lock ends after the right password: {}", l.log());
}

/// The lock screen's own on-screen keyboard (YGG-32): its button beside the field shows it, and the password is typed with its
/// keys alone, by clicks and by taps (Shift, a digit, Space, the symbols page), a wrong one first. The test build writes down
/// where the button and the keys are drawn (YGGDRASIL_LOCK_TEST_KEYMAP).
#[test]
fn the_lock_screens_own_keyboard_types_the_password_with_clicks_and_taps() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "the lock screen's keyboard");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let map = comp.dir.join("keymap");
    let mut l = App::start(
        &comp,
        &lock,
        None,
        &[("YGGDRASIL_LOCK_TEST_PASSWORD", "Ex4 m!"), ("YGGDRASIL_LOCK_TEST_KEYMAP", map.to_str().unwrap())],
    );
    wait_for(&comp, &mut l, 60, "locked and drawn", |c| lock_on(c, &["HEADLESS-1"]));
    // where the button and the keys are now, by name
    let place = |name: &str, l: &mut App| -> (i32, i32) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = std::fs::read_to_string(&map).unwrap_or_default();
            let found = text.lines().find_map(|line| {
                let p: Vec<&str> = line.split('\t').collect();
                (p.len() == 3 && p[0] == name).then(|| (p[1].parse().unwrap(), p[2].parse().unwrap()))
            });
            if let Some(at) = found {
                return at;
            }
            assert!(Instant::now() < deadline, "no {name:?} drawn: {text}\n{}", l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let click = |name: &str, l: &mut App| {
        let (x, y) = place(name, l);
        comp.must(&format!("pointer {x} {y}"));
        comp.must("click");
        std::thread::sleep(Duration::from_millis(150));
    };
    let tap = |name: &str, l: &mut App| {
        let (x, y) = place(name, l);
        comp.must(&format!("touch-down 0 {x} {y}"));
        comp.must("touch-up 0");
        std::thread::sleep(Duration::from_millis(150));
    };
    // a click brings the sign-in, and presses nothing in it
    comp.must("pointer 640 360");
    comp.must("click");
    place("button", &mut l);
    std::thread::sleep(Duration::from_millis(600));
    let before = comp.screenshot("HEADLESS-1");
    assert!(!std::fs::read_to_string(&map).unwrap_or_default().contains("\nq\t"), "no keys before the button is pressed");
    click("button", &mut l);
    place("q", &mut l);
    std::thread::sleep(Duration::from_millis(300));
    // the keyboard is drawn along the bottom, where the picture was the design's before
    let after = comp.screenshot("HEADLESS-1");
    let strip = (300, 560, 680, 140);
    let changed = (strip.0..strip.0 + strip.2)
        .step_by(4)
        .flat_map(|x| (strip.1..strip.1 + strip.3).step_by(4).map(move |y| (x, y)))
        .filter(|&(x, y)| before.at(x, y) != after.at(x, y))
        .count();
    assert!(changed > 500, "the keyboard is drawn at the bottom ({changed} points changed)");

    // a wrong password, typed by clicks: still locked
    click("x", &mut l);
    click("Enter", &mut l);
    std::thread::sleep(Duration::from_millis(500));
    assert!(l.running(), "still locked after a wrong password: {}", l.log());
    // the first touch gives the seat its touchscreen (the lock then takes it): a tap away from the keys
    comp.must("touch-down 0 40 40");
    comp.must("touch-up 0");
    std::thread::sleep(Duration::from_millis(300));
    // at rest the keyboard is not there to be seen: a double tap where a key comes up types nothing, later one does
    let (x, y) = place("q", &mut l);
    let dots = || std::fs::read_to_string(&map).unwrap_or_default().lines().find_map(|l| l.strip_prefix("dots\t")?.parse::<usize>().ok());
    comp.must("key Escape");
    comp.wait(10, "at rest, without the keyboard's keys", |_| !std::fs::read_to_string(&map).unwrap_or_default().contains("\nq\t"));
    std::thread::sleep(Duration::from_millis(600));
    for wait in [120, 900, 300] {
        comp.must(&format!("touch-down 0 {x} {y}"));
        comp.must("touch-up 0");
        std::thread::sleep(Duration::from_millis(wait));
        assert_eq!(dots().unwrap_or(0), usize::from(wait == 300), "after the tap before {wait} ms");
    }
    comp.must("key BackSpace");
    // the right one: Shift, E (in capitals), then taps: x, 4, Space, m, the symbols page, !, Enter
    click("Shift", &mut l);
    click("E", &mut l);
    for k in ["x", "4", "Space", "m", "Symbols", "!", "Enter"] {
        tap(k, &mut l);
    }
    assert_eq!(l.wait_exit(20), Some(0), "typed on the lock's own keyboard, the password unlocks: {}", l.log());
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

/// A bar (32, reserved) and a dock (64, reserved) of the test's own, as the panel makes them.
fn bar_and_dock(c: &mut Client) -> (LayerSurf, LayerSurf) {
    let bar = c.layer_with(0, Layer::Top, "test-bar", Anchor::Top | Anchor::Left | Anchor::Right, (0, 32), 32, KeyboardInteractivity::None);
    c.draw_layer(&bar, RED);
    let dock = c.layer_with(0, Layer::Top, "test-dock", Anchor::Bottom, (600, 64), 64, KeyboardInteractivity::None);
    c.draw_layer(&dock, 0xff00ff00);
    (bar, dock)
}

/// One of the session's window keys, run once inside the compositor as its shortcut would. Its exit code.
fn session_key(comp: &Compositor, bin: &Path, arg: Option<&str>) -> i32 {
    let home = comp.dir.join("home");
    let mut cmd = Command::new(bin);
    cmd.env_clear()
        .env("PATH", "/usr/bin")
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", comp.dir.join("run"))
        .env("WAYLAND_DISPLAY", comp.wayland.file_name().unwrap())
        .args(arg)
        .stdin(Stdio::null());
    dies_with_test(&mut cmd).status().expect("the session key runs").code().unwrap_or(-1)
}

#[test]
fn the_session_keys_snap_and_close_windows_on_it() {
    let (Some(snap), Some(close)) = (program("YGGDRASIL_TEST_SNAP"), program("YGGDRASIL_TEST_CLOSE")) else { return };
    let _l = limit(90, "snap and close");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let _layers = bar_and_dock(&mut c);
    let t = c.window("test.terminal", "Terminal");
    c.draw(&t, (640, 400), BLUE);

    // Super+Left/Right and the top and bottom halves: the room the bar and the dock leave is 0,32 1600x804
    for (side, rect) in
        [("left", (0, 32, 800, 804)), ("right", (800, 32, 800, 804)), ("top", (0, 32, 1600, 402)), ("bottom", (0, 434, 1600, 402))]
    {
        assert_eq!(session_key(&comp, &snap, Some(side)), 0, "{side}");
        assert_eq!(settle(&comp, &mut c, &t, "test.terminal", BLUE).rect(), rect, "{side}");
    }
    // Super+Up: maximized into that room, again: back
    assert_eq!(session_key(&comp, &snap, Some("up")), 0);
    let info = settle(&comp, &mut c, &t, "test.terminal", BLUE);
    assert!(info.has("maximized") && info.rect() == maximized_over_dock((0, 32, 1600, 804)), "{info:?}");
    assert_eq!(session_key(&comp, &snap, Some("up")), 0);
    assert!(!settle(&comp, &mut c, &t, "test.terminal", BLUE).has("maximized"));
    // Super+Down: minimized
    assert_eq!(session_key(&comp, &snap, Some("down")), 0);
    comp.wait(10, "the terminal minimized", |c| c.window("test.terminal").is_some_and(|w| w.has("minimized")));
    assert_eq!(session_key(&comp, &snap, Some("sideways")), 2, "a wrong side is refused");

    // Super+Q: a program that keeps running (keep-running) is minimized; any other is asked to close
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("keep-running"), "# music keeps playing\ntest.player\n").unwrap();
    let p = c.window("test.player", "Player");
    c.draw(&p, (500, 300), BLUE);
    assert_eq!(session_key(&comp, &close, None), 0);
    comp.wait(10, "the player minimized", |c| c.window("test.player").is_some_and(|w| w.has("minimized")));
    c.roundtrip();
    assert!(!c.state.wins[p.index].close_asked, "the player keeps running");
    let o = c.window("test.other", "Other");
    c.draw(&o, (500, 300), BLUE);
    assert_eq!(session_key(&comp, &close, None), 0);
    c.until("the other window asked to close", |s| s.wins[o.index].close_asked);
    assert!(!c.state.wins[t.index].close_asked && !c.state.wins[p.index].close_asked);
}

#[test]
fn the_panels_desktop_buttons_and_window_zones_work_on_it() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "the panel's desktops and zones");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    // one layout on the zones sheet (halves), so where its zones are drawn is known
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("zones.conf"), "enabled = yes\nlayouts = halves\ngap = 8\n").unwrap();
    // the zones' trail (zones.log) is kept where the folder exists
    std::fs::create_dir_all(comp.dir.join("home/.local/state/yggdrasil")).unwrap();
    // a slow network and Bluetooth (each answer takes 4 s; nmcli's Wi-Fi list waited 5.4 s for a scan on the laptop): the
    // desktops must not wait for them, or the click on desktop 1 below finds none known and does nothing (YGG-129)
    let slow = comp.dir.join("slow");
    std::fs::create_dir_all(&slow).unwrap();
    for name in ["nmcli", "bluetoothctl"] {
        std::fs::write(slow.join(name), "#!/bin/sh\nexec sleep 4\n").unwrap();
        std::fs::set_permissions(slow.join(name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:/usr/bin", slow.display());
    let env = [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("PATH", path.as_str())];
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the bar and the dock", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while !bus.has("org.yggdrasil.Panel") {
        assert!(Instant::now() < deadline, "the panel's bus name: {}", p.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    let room = free_room(&comp, "HEADLESS-1");
    let bar_h = layer(&comp.layers(), "yggdrasil-panel").unwrap().size.1;
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let t = c.window("test.terminal", "Terminal");
    c.draw(&t, (640, 400), BLUE);

    // the bar's desktops (scale 1): the start button at 8 (30 wide), then the desktops' pill at 44, its slots 22 wide from 48,
    // and "+" after the last. One desktop: "+" is at 70..92. A click makes desktop 2 and shows it.
    let y = bar_h / 2;
    comp.must(&format!("pointer 81 {y}"));
    comp.must("click");
    comp.wait(10, "desktop 2 shown from the bar's +", |c| c.must("workspace") == ["2"]);
    // the bar reads the desktops again within two seconds: 1 and 2, the second shown; the first slot shows desktop 1
    std::thread::sleep(Duration::from_millis(2600));
    comp.must(&format!("pointer 59 {y}"));
    comp.must("click");
    wait_for(&comp, &mut p, 10, "desktop 1 shown from its button", |c| c.must("workspace") == ["1"]);
    comp.wait(10, "the terminal has the keyboard again", |c| c.focus() == "window\ttest.terminal\tTerminal");

    // Super+Shift+Z (the panel's ZonesPick): the sheet opens for the window in front on its screen
    bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ZonesPick"]).expect("ZonesPick");
    wait_for(&comp, &mut p, 10, "the zones sheet", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    let sheet = layer(&comp.layers(), "yggdrasil-popup").cloned().unwrap();
    let log = std::fs::read_to_string(comp.dir.join("home/.local/state/yggdrasil/zones.log")).unwrap_or_default();
    assert!(log.contains("sheet open (Pick) for ") && log.contains(" on HEADLESS-1"), "the zones' trail: {log}");
    // the card is centred at the top of the sheet: 160 wide for one layout, its thumbnail 14 in and 42 down, the left zone 3 in
    let left_zone = (sheet.at.0 + (sheet.size.0 - 160) / 2 + 14 + 3 + 20, sheet.at.1 + 42 + 3 + 20);
    std::thread::sleep(Duration::from_millis(300));
    comp.must(&format!("pointer {} {}", left_zone.0, left_zone.1));
    comp.must("click");
    let want = yggdrasil_conf::zones::place((0.0, 0.0, 0.5, 1.0), room, 8);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let info = settle(&comp, &mut c, &t, "test.terminal", BLUE);
        if info.rect() == want {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the terminal in the left zone {want:?}: {info:?}\nthe zones' trail: {}\npanel: {}",
            std::fs::read_to_string(comp.dir.join("home/.local/state/yggdrasil/zones.log")).unwrap_or_default(),
            p.log()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A mouse for the panel under test: a FIFO named event0 in its input folder (YGGDRASIL_PANEL_INPUT; the panel takes a FIFO there
/// as a mouse), held open by the test for reading and writing, so neither end waits for the other and the panel never sees its
/// writer gone.
struct FakeMouse {
    path: PathBuf,
    file: std::fs::File,
}

impl FakeMouse {
    fn new(comp: &Compositor) -> FakeMouse {
        use std::os::unix::ffi::OsStrExt;
        let input = comp.dir.join("input");
        std::fs::create_dir_all(&input).unwrap();
        let procs = comp.dir.join("proc");
        std::fs::create_dir_all(&procs).unwrap();
        let path = input.join("event0");
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: mkfifo reads a valid C string
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {}", path.display());
        let file = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        // as /proc names it
        FakeMouse { path: std::fs::canonicalize(&path).unwrap(), file }
    }

    /// The left button down or up, as the kernel reports it: the button's event, then the end of the report.
    fn button(&mut self, down: bool) {
        use std::io::Write;
        let ev = |type_: u16, code: u16, value: i32| {
            let e = libc::input_event { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, type_, code, value };
            // SAFETY: input_event is plain data, read as its own bytes
            unsafe { std::slice::from_raw_parts(&e as *const libc::input_event as *const u8, std::mem::size_of_val(&e)) }.to_vec()
        };
        self.file.write_all(&[ev(1, 0x110, down as i32), ev(0, 0, 0)].concat()).unwrap();
    }

    /// How many handles a process holds on it (/proc/PID/fd).
    fn opened_by(&self, pid: u32) -> usize {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { return 0 };
        fds.flatten().filter(|e| std::fs::read_link(e.path()).is_ok_and(|l| l == self.path)).count()
    }

    /// Wait until a process holds it `n` times.
    fn wait_opened(&self, pid: u32, n: usize, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.opened_by(pid) != n {
            assert!(Instant::now() < deadline, "{what}: the panel holds the mouse {} times", self.opened_by(pid));
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Window zones and the mouse's left button (a FIFO standing in for the mouse): while zones are on the panel holds the mouse open
/// once (the drag's sheet opened it a second time, to ask the button every 30 ms); a Super+drag to the notch opens the sheet, a
/// quick jump of the pointer onto a zone drops nothing, the pointer moving within that zone draws nothing, and the button's
/// release drops the window on the zone under the pointer. Turned off in Settings' file, the panel closes the mouse and a held
/// button wakes nothing (it ticked every 60 ms whatever the setting); on again, it opens the mouse again.
#[test]
fn window_zones_watch_the_mouse_only_while_on_and_a_drag_drops_on_its_release() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "window zones and the mouse");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    let conf = comp.dir.join("home/.config/yggdrasil");
    // one layout on the sheet (halves), so where its zones are drawn is known
    let zones_on = "enabled = yes\nlayouts = halves\ngap = 8\n";
    std::fs::write(conf.join("zones.conf"), zones_on).unwrap();
    std::fs::write(conf.join("dock"), NOTHING_PINNED).unwrap();
    // the zones' trail (zones.log) is kept where the folder exists
    let state = comp.dir.join("home/.local/state/yggdrasil");
    std::fs::create_dir_all(&state).unwrap();
    let trail = || std::fs::read_to_string(state.join("zones.log")).unwrap_or_default();
    let mut mouse = FakeMouse::new(&comp);
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar and the dock", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    let pid = p.child.id();
    mouse.wait_opened(pid, 1, "zones on");
    let room = free_room(&comp, "HEADLESS-1");
    let bar_h = layer(&comp.layers(), "yggdrasil-panel").unwrap().size.1;
    let mut c = comp.connect();
    let t = c.window("test.terminal", "Terminal");
    c.draw(&t, (640, 400), BLUE);
    let info = settle(&comp, &mut c, &t, "test.terminal", BLUE);

    // Super and the left button on the window, then up to the notch (the middle of the screen, just under the bar): while the
    // button is held the panel looks at the window in front, sees it dragged there with Super held, and opens the sheet
    let (x0, y0) = (info.at.0 + info.size.0 / 2, info.at.1 + info.size.1 / 2);
    comp.must(&format!("pointer {x0} {y0}"));
    comp.must("key-down super");
    comp.must("press");
    mouse.button(true);
    // the panel's first look (every 60 ms while held): the window and where it starts
    std::thread::sleep(Duration::from_millis(300));
    let (nx, ny) = (800, bar_h + 10);
    for i in 1..=5 {
        comp.must(&format!("pointer {} {}", x0 + (nx - x0) * i / 5, y0 + (ny - y0) * i / 5));
        std::thread::sleep(Duration::from_millis(100));
    }
    wait_for(&comp, &mut p, 10, "the sheet for the dragged window", |c| {
        layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0)
    });
    assert!(trail().contains("sheet open (Drag) for "), "the zones' trail: {}", trail());
    assert_eq!(mouse.opened_by(pid), 1, "the sheet does not open the mouse a second time");
    // over the left zone (the card centred at the top of the sheet: 160 wide for one layout, its thumbnail 14 in and 42 down, the
    // zone 3 in) in one jump, as a quick hand moves it, and a moment there: only the release drops the window, so the sheet stays
    // (it used to read the pointer and then the window, and a jump between the two looked like a window let go); then let go
    let sheet = layer(&comp.layers(), "yggdrasil-popup").cloned().unwrap();
    let (zx, zy) = (sheet.at.0 + (sheet.size.0 - 160) / 2 + 14 + 3 + 20, sheet.at.1 + 42 + 3 + 20);
    comp.must(&format!("pointer {zx} {zy}"));
    std::thread::sleep(Duration::from_millis(300));
    assert!(layer(&comp.layers(), "yggdrasil-popup").is_some(), "the sheet stays until the release: {}", trail());
    assert!(!trail().contains("dropped on"), "nothing but the release drops the window: {}", trail());
    // the pointer moving within that zone for a second, a pixel at a time as a hand never holds still: the sheet shows the zone,
    // not the pointer, so nothing is drawn (it drew the sheet, the bar and the dock again on each 30 ms look, a debug build busy
    // nearly the whole second)
    // (three tries: something that comes once, such as the clock's next minute, may fall into one; about 10 ms are usual)
    let mut tries = vec![];
    while tries.len() < 3 && tries.iter().all(|busy| *busy > 200) {
        let busy0 = busy_ms(&p);
        for i in 0..50 {
            comp.must(&format!("pointer {} {zy}", zx + (i % 10 - 5i32).abs() - 2));
            std::thread::sleep(Duration::from_millis(20));
        }
        tries.push(busy_ms(&p) - busy0);
    }
    eprintln!("the pointer moving within one zone: {tries:?} ms at work in 1 s");
    assert!(tries.iter().any(|busy| *busy <= 200), "the pointer moving within one zone: {tries:?} ms at work in 1 s");
    mouse.button(false);
    comp.must("release");
    comp.must("key-up super");
    let want = yggdrasil_conf::zones::place((0.0, 0.0, 0.5, 1.0), room, 8);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let info = settle(&comp, &mut c, &t, "test.terminal", BLUE);
        if info.rect() == want {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the terminal in the left zone {want:?}: {info:?}\nthe zones' trail: {}\npanel: {}",
            trail(),
            p.log()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(trail().contains("drop seen by the panel: the left button came up over Some((0, 0))"), "the zones' trail: {}", trail());
    wait_for(&comp, &mut p, 5, "the sheet gone after the drop", |c| layer(&c.layers(), "yggdrasil-popup").is_none());

    // window zones off (Settings' file): the panel closes the mouse, and a held button wakes nothing
    std::fs::write(conf.join("zones.conf"), zones_on.replace("yes", "no")).unwrap();
    mouse.wait_opened(pid, 0, "zones off");
    std::thread::sleep(Duration::from_millis(500));
    mouse.button(true);
    let held = at_rest(&p, 3000, 6);
    mouse.button(false);
    assert!(held <= 6, "zones off, the button held: {held} wake-ups in 3 s");
    // on again: the mouse is opened again
    std::fs::write(conf.join("zones.conf"), zones_on).unwrap();
    mouse.wait_opened(pid, 1, "zones on again");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A screenshot kept for looking at: written to the folder YGGDRASIL_TEST_SHOTS names (tests/apps-podman.sh mounts one when the
/// variable is set), else nowhere.
fn keep_shot(pic: &Picture, name: &str) {
    if let Some(dir) = std::env::var_os("YGGDRASIL_TEST_SHOTS") {
        pic.save(&Path::new(&dir).join(format!("{name}.png")));
    }
}

/// An app installed while the panel runs is in its dock at once (the app folders are watched; it used to look every 4 s), and
/// gone when removed. The user's apps folder is made only then, so the panel also has to wait for it to appear.
#[test]
fn an_app_installed_shows_in_the_dock_at_once() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "an app installed");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    // pinned before it is installed: the dock leaves it out until it is
    std::fs::write(home.join(".config/yggdrasil/dock"), "ygg-test-later\n").unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the dock", |c| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0));
    std::thread::sleep(Duration::from_millis(500));
    let before = layer(&comp.layers(), "yggdrasil-dock").unwrap().size.0;
    let apps = home.join(".local/share/applications");
    assert!(!apps.exists());
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(apps.join("ygg-test-later.desktop"), "[Desktop Entry]\nType=Application\nName=Later\nExec=true\n").unwrap();
    wait_for(&comp, &mut p, 3, "the app in the dock once installed, before a 4 s look", |c| {
        layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > before)
    });
    std::fs::remove_file(apps.join("ygg-test-later.desktop")).unwrap();
    wait_for(&comp, &mut p, 3, "the app gone from the dock once removed", |c| {
        layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 == before)
    });
    assert!(p.running(), "the panel is still running: {}", p.log());
}

#[test]
fn the_docks_window_list_shows_pictures_of_the_windows() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "the dock's window previews");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    // nothing pinned: the dock shows the running app, then the trash
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("dock"), NOTHING_PINNED).unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar and the dock", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    // a window of the test's own, red on the left and green on the right; the dock gets its icon
    let mut c = comp.connect();
    let w = c.window("test.viewer", "Viewer");
    let (pool, f) = c.pool(400 * 300 * 4);
    let data: Vec<u8> = (0..400 * 300).flat_map(|i| if i % 400 < 200 { RED.to_le_bytes() } else { 0xff00ff00u32.to_le_bytes() }).collect();
    std::io::Write::write_all(&mut &f, &data).unwrap();
    let buf = pool.create_buffer(0, 400, 300, 1600, wayland_client::protocol::wl_shm::Format::Argb8888, &c.qh, ());
    w.surface.attach(Some(&buf), 0, 0);
    w.surface.damage_buffer(0, 0, 400, 300);
    w.surface.commit();
    c.roundtrip();
    // two icons (the window's app and the trash): 14 on each side, 10 between, and the line
    wait_for(&comp, &mut p, 10, "the window's icon in the dock", |c| {
        layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 == 28 + 2 * (d.size.1 - 24) + 10 + LINE)
    });
    std::thread::sleep(Duration::from_millis(300));
    let dock = layer(&comp.layers(), "yggdrasil-dock").cloned().unwrap();
    // its first slot: 14 in, the icon as tall as the dock less 24; resting on it (400 ms) lists the app's windows
    let icon = dock.size.1 - 24;
    let (x, y) = (dock.at.0 + 14 + icon / 2, dock.at.1 + 9 + icon / 2);
    comp.must(&format!("pointer {} {}", x - 3, y));
    comp.must(&format!("pointer {x} {y}"));
    wait_for(&comp, &mut p, 10, "the window list over the dock", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    // its card shows the window's picture, shrunk (the window itself is higher up the screen, above the card)
    let info = comp.window("test.viewer").unwrap();
    let card = (dock.at.0 - 200, info.at.1 + 300 + 10, 800, dock.at.1 - (info.at.1 + 310));
    assert!(card.3 > 100, "room for the card below the window: {info:?} {dock:?}");
    let deadline = Instant::now() + Duration::from_secs(10);
    let pic = loop {
        let pic = comp.screenshot("HEADLESS-1");
        let (red, green) = (pic.count(card, (255, 0, 0)), pic.count(card, (0, 255, 0)));
        if red > 3000 && green > 3000 {
            break pic;
        }
        assert!(Instant::now() < deadline, "the window's picture in the card: {red} red, {green} green pixels\npanel: {}", p.log());
        std::thread::sleep(Duration::from_millis(200));
    };
    keep_shot(&pic, "dock-window-preview");
    // the picture: red on the left of green, as the window
    let (mut rx, mut gx, mut n) = (0i64, 0i64, 0i64);
    for yy in card.1..card.1 + card.3 {
        for xx in card.0..card.0 + card.2 {
            match pic.at(xx as usize, yy as usize) {
                (255, 0, 0) => rx += xx as i64,
                (0, 255, 0) => {
                    gx += xx as i64;
                    n += 1
                }
                _ => {}
            }
        }
    }
    let reds = pic.count(card, (255, 0, 0)) as i64;
    assert!(rx / reds < gx / n, "red left of green in the picture");

    // minimized, the list's next opening shows its last picture too, dimmed under its tag (until 2026-12-02 a minimized window
    // was not asked and its tile kept the app's icon): red still left of green, neither of them pure any more
    comp.must("pointer 800 120");
    wait_for(&comp, &mut p, 5, "the window list gone once the pointer left", |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    let clients = comp.must("clients");
    let id = clients.iter().find(|l| l.split('\t').nth(1) == Some("test.viewer")).and_then(|l| l.split('\t').next()).unwrap();
    comp.must(&format!("minimize {id}"));
    comp.wait(10, "the window minimized", |c| c.window("test.viewer").is_some_and(|i| i.has("minimized")));
    comp.must(&format!("pointer {} {}", x - 3, y));
    comp.must(&format!("pointer {x} {y}"));
    wait_for(&comp, &mut p, 10, "the window list again", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    // a pixel of the dimmed red (or green): that channel well above the other two; their number and the sum of their columns
    let tinted = |pic: &Picture, ch: usize| {
        let (mut n, mut sum) = (0i64, 0i64);
        for yy in card.1..card.1 + card.3 {
            for xx in card.0..card.0 + card.2 {
                let (r, g, b) = pic.at(xx as usize, yy as usize);
                let px = [r as i32, g as i32, b as i32];
                if (0..3).all(|o| o == ch || px[ch] >= px[o] + 60) {
                    n += 1;
                    sum += xx as i64;
                }
            }
        }
        (n, sum)
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let (pic, (rn, rs), (gn, gs)) = loop {
        let pic = comp.screenshot("HEADLESS-1");
        let (red, green) = (tinted(&pic, 0), tinted(&pic, 1));
        if red.0 > 3000 && green.0 > 3000 {
            break (pic, red, green);
        }
        assert!(Instant::now() < deadline, "the minimized window's picture in the card: {red:?} {green:?}\npanel: {}", p.log());
        std::thread::sleep(Duration::from_millis(200));
    };
    keep_shot(&pic, "dock-minimized-window-preview");
    assert_eq!(pic.count(card, (255, 0, 0)) + pic.count(card, (0, 255, 0)), 0, "dimmed: no pure red or green left");
    assert!(rs / rn < gs / gn, "red left of green in the minimized window's picture");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// The same for an X11 program (through XWayland): resting on its dock icon shows its window's picture in the card.
#[test]
fn the_docks_window_list_shows_an_x11_windows_picture() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    if !std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("Xwayland").is_file())) {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(150, "an X11 window's preview in the dock");
    let comp = Compositor::start_env(&["--size", "1600x900"], &[("YGGDRASIL_COMPOSITOR_XWAYLAND", "1")], |_| {});
    let bus = Bus::start(&comp.dir);
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::write(conf.join("dock"), NOTHING_PINNED).unwrap();
    let start = Instant::now();
    let display = loop {
        if let Some(d) = comp.log.lock().unwrap().iter().find_map(|l| l.strip_prefix("DISPLAY=").map(str::to_string)) {
            break d;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "XWayland did not start: {}", comp.log_tail(20));
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar and the dock", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    // a red X11 window (the X server paints its background)
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, PropMode, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;
    let (x, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = x.setup().roots[screen].root;
    let win = x.generate_id().unwrap();
    x.create_window(0, win, root, 0, 0, 400, 300, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new().background_pixel(0xff0000))
        .unwrap();
    x.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"x11view\0X11view\0").unwrap();
    x.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"X11 viewer").unwrap();
    x.map_window(win).unwrap();
    x.flush().unwrap();
    wait_for(&comp, &mut p, 10, "the X11 window's icon in the dock", |c| {
        layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 == 28 + 2 * (d.size.1 - 24) + 10 + LINE)
    });
    std::thread::sleep(Duration::from_millis(300));
    let dock = layer(&comp.layers(), "yggdrasil-dock").cloned().unwrap();
    let icon = dock.size.1 - 24;
    let (px, py) = (dock.at.0 + 14 + icon / 2, dock.at.1 + 9 + icon / 2);
    comp.must(&format!("pointer {} {}", px - 3, py));
    comp.must(&format!("pointer {px} {py}"));
    wait_for(&comp, &mut p, 10, "the window list over the dock", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    let info = comp.window("X11view").unwrap();
    let card = (dock.at.0 - 200, info.at.1 + 300 + 10, 800, dock.at.1 - (info.at.1 + 310));
    assert!(card.3 > 100, "room for the card below the window: {info:?} {dock:?}");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let pic = comp.screenshot("HEADLESS-1");
        let red = pic.count(card, (255, 0, 0));
        if red > 3000 {
            keep_shot(&pic, "dock-x11-window-preview");
            break;
        }
        assert!(Instant::now() < deadline, "the X11 window's picture in the card: {red} red pixels\npanel: {}", p.log());
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A game going full screen while the dock's window list is open: the list goes with the dock (it does not stay over the game).
#[test]
fn the_docks_window_list_goes_when_an_x11_game_goes_full_screen() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    if !std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("Xwayland").is_file())) {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(150, "the window list over a full-screen game");
    let comp = Compositor::start_env(&["--size", "1600x900"], &[("YGGDRASIL_COMPOSITOR_XWAYLAND", "1")], |_| {});
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let display = comp.log.lock().unwrap().iter().find_map(|l| l.strip_prefix("DISPLAY=").map(str::to_string)).expect("DISPLAY");
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar and the dock", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;
    let (x, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = x.setup().roots[screen].root;
    let win = x.generate_id().unwrap();
    x.create_window(0, win, root, 0, 0, 640, 400, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new().background_pixel(0x0000ff))
        .unwrap();
    x.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"steam_app_1\0steam_app_1\0").unwrap();
    x.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"A game").unwrap();
    x.map_window(win).unwrap();
    x.flush().unwrap();
    wait_for(&comp, &mut p, 10, "the game's icon in the dock", |c| {
        layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 == 28 + 2 * (d.size.1 - 24) + 10 + LINE)
    });
    std::thread::sleep(Duration::from_millis(300));
    let dock = layer(&comp.layers(), "yggdrasil-dock").cloned().unwrap();
    let icon = dock.size.1 - 24;
    let (px, py) = (dock.at.0 + 14 + icon / 2, dock.at.1 + 9 + icon / 2);
    comp.must(&format!("pointer {} {}", px - 3, py));
    comp.must(&format!("pointer {px} {py}"));
    wait_for(&comp, &mut p, 10, "the window list over the dock", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    // the pointer on the list itself (as it was when it stayed over a game)
    // (the list's layer covers the screen above the dock; the card itself is just above the icon)
    comp.must(&format!("pointer {px} {}", dock.at.1 - 40));
    std::thread::sleep(Duration::from_millis(500));
    assert!(layer(&comp.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0), "the list stays while the pointer is on it");
    // the game asks for full screen as games do (_NET_WM_STATE add _NET_WM_STATE_FULLSCREEN, to the root window)
    let atom = |n: &[u8]| x.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let (state, full) = (atom(b"_NET_WM_STATE"), atom(b"_NET_WM_STATE_FULLSCREEN"));
    let ev = ClientMessageEvent::new(32, win, state, [1, full, 0, 1, 0]);
    x.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev).unwrap();
    x.flush().unwrap();
    wait_for(&comp, &mut p, 10, "the game full screen", |c| c.window("steam_app_1").is_some_and(|w| w.has("fullscreen")));
    // the pointer is still on the list: it goes all the same, and the bar and the dock step aside
    wait_for(&comp, &mut p, 10, "the window list gone over the full-screen game", |c| {
        let l = c.layers();
        layer(&l, "yggdrasil-popup").is_none_or(|x| x.size.0 == 0) && layer(&l, "yggdrasil-panel").is_none_or(|x| x.size.0 == 0)
    });
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// An X11 program no desktop entry matches shows its own icon in the dock (_NET_WM_ICON, kept by the compositor a moment after
/// its window shows; the panel watches where it is kept).
#[test]
fn the_dock_shows_an_x11_programs_own_icon() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    if !std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("Xwayland").is_file())) {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(150, "an X11 program's own icon in the dock");
    let comp = Compositor::start_env(&["--size", "1600x900"], &[("YGGDRASIL_COMPOSITOR_XWAYLAND", "1")], |_| {});
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let display = comp.log.lock().unwrap().iter().find_map(|l| l.strip_prefix("DISPLAY=").map(str::to_string)).expect("DISPLAY");
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar and the dock", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, PropMode, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;
    let (x, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = x.setup().roots[screen].root;
    let icon_atom = x.intern_atom(false, b"_NET_WM_ICON").unwrap().reply().unwrap().atom;
    let mut icon = vec![64u32, 64];
    icon.extend(std::iter::repeat_n(0xffff00ffu32, 64 * 64));
    let win = x.generate_id().unwrap();
    x.create_window(0, win, root, 0, 0, 400, 300, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new().background_pixel(0x202020))
        .unwrap();
    x.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"ownicon\0Ownicon\0").unwrap();
    x.change_property32(PropMode::REPLACE, win, icon_atom, AtomEnum::CARDINAL, &icon).unwrap();
    x.map_window(win).unwrap();
    x.flush().unwrap();
    wait_for(&comp, &mut p, 10, "the program in the dock", |c| {
        layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 == 28 + 2 * (d.size.1 - 24) + 10 + LINE)
    });
    let dock = layer(&comp.layers(), "yggdrasil-dock").cloned().unwrap();
    let slot = (dock.at.0 + 14, dock.at.1 + 9, dock.size.1 - 24, dock.size.1 - 24);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let pic = comp.screenshot("HEADLESS-1");
        let magenta = pic.count(slot, (255, 0, 255));
        if magenta > (slot.2 * slot.3 / 2) as usize {
            keep_shot(&pic, "dock-x11-own-icon");
            break;
        }
        assert!(Instant::now() < deadline, "the program's own icon in its dock slot: {magenta} magenta pixels\npanel: {}", p.log());
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A reminder is told of once: one whose time passed before the panel started, one whose time comes, and none of them a second time.
/// One is typed in Fylgja with the keyboard, and with Do not disturb nothing pops up.
#[test]
fn a_reminder_is_told_of_once_and_typed_in_the_notch() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "the reminders");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    let (state, conf) = (home.join(".local/state/yggdrasil"), home.join(".config/yggdrasil/panel.conf"));
    std::fs::create_dir_all(&state).unwrap();
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let file = state.join("reminders.json");
    let started = now();
    std::fs::write(
        &file,
        format!(r#"[{{"id":1,"text":"made-up milk","at":{}}},{{"id":2,"text":"made-up tea","at":{}}}]"#, started - 7200, started + 12),
    )
    .unwrap();
    let env = [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")];
    let up = |c: &Compositor| layer(&c.layers(), "yggdrasil-panel").is_some_and(|x| x.size.0 > 0);
    let toast = |c: &Compositor| layer(&c.layers(), "yggdrasil-toast").filter(|l| l.size.0 > 0).cloned();
    let kept = |text: &str| std::fs::read_to_string(state.join("notifications.json")).unwrap_or_default().matches(text).count();
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the bar", up);
    wait_for(&comp, &mut p, 10, "the one from before", |_| kept("made-up milk") == 1);
    assert_eq!(kept("This was set for "), 1, "it says when it was for");
    wait_for(&comp, &mut p, 10, "its pop-up", |c| toast(c).is_some());
    wait_for(&comp, &mut p, 30, "the one whose time comes", |_| kept("made-up tea") == 1);
    assert!((started + 12..started + 17).contains(&now()), "{} s after the start", now() - started);
    assert_eq!(kept("This was set for "), 1, "on time");
    std::thread::sleep(Duration::from_millis(500));
    keep_shot(&comp.screenshot("HEADLESS-1"), "reminders-told");
    wait_for(&comp, &mut p, 5, "both out of the file", |_| std::fs::read_to_string(&file).unwrap() == "[]");

    // the next sign-in tells of neither again; one that comes with Do not disturb waits in the list
    drop(p);
    comp.wait(10, "the first panel gone", |c| layer(&c.layers(), "yggdrasil-panel").is_none());
    let before = std::fs::read_to_string(&conf).unwrap_or_default();
    std::fs::write(&conf, format!("{before}\nnotify_dnd = yes\n")).unwrap();
    std::fs::write(&file, format!(r#"[{{"id":3,"text":"made-up bread","at":{}}}]"#, now() + 6)).unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the bar again", up);
    wait_for(&comp, &mut p, 20, "the third", |_| kept("made-up bread") == 1);
    std::thread::sleep(Duration::from_millis(1000));
    assert!(toast(&comp).is_none(), "Do not disturb: {}", p.log());
    assert_eq!((kept("made-up milk"), kept("made-up tea")), (1, 1));

    // typed: a letter goes to the field at once, Enter keeps it, and the notch stays open for the next one
    let deadline = Instant::now() + Duration::from_secs(10);
    while !bus.has("org.yggdrasil.Panel") {
        assert!(Instant::now() < deadline, "the panel's bus name: {}", p.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ShowFylgja", "u", "1"]).expect("ShowFylgja");
    wait_for(&comp, &mut p, 10, "the notch with the keyboard", |c| c.focus().starts_with("layer\tyggdrasil-popup\t"));
    comp.must("type walk in 5 hours");
    std::thread::sleep(Duration::from_millis(700));
    keep_shot(&comp.screenshot("HEADLESS-1"), "reminders-typed");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "[]", "shown before it is kept");
    comp.must("key Return");
    wait_for(&comp, &mut p, 5, "the typed one kept", |_| std::fs::read_to_string(&file).unwrap().contains(r#""text":"walk""#));
    comp.must("type dentist on friday 15:00");
    comp.must("key Return");
    wait_for(&comp, &mut p, 5, "another one", |_| std::fs::read_to_string(&file).unwrap().contains(r#""text":"dentist""#));
    comp.must("type call mom");
    std::thread::sleep(Duration::from_millis(700));
    keep_shot(&comp.screenshot("HEADLESS-1"), "reminders-listed");
    // Escape: the line, the field, the notch
    comp.must("key Escape");
    comp.must("key Escape");
    comp.must("key Escape");
    wait_for(&comp, &mut p, 10, "the notch closed", |c| !c.focus().contains("yggdrasil-popup"));
    assert_eq!(std::fs::read_to_string(&file).unwrap().matches("\"id\"").count(), 2);
}

/// Fylgja by the keyboard alone (YGG-215). Opened by its shortcut (`yggdrasil-panelctl fylgja N`, here on the bus) it takes the
/// keyboard; the arrows ring a section title in the accent without opening it, Enter (and Space) opens the ringed one, Left
/// wraps round from the first title to the last, a click hides the ring, and Escape closes the notch. What opened is told by
/// the card's height: Today hangs 222 px, Wallpaper 192, Notifications 372.
#[test]
fn the_notch_is_used_with_the_keyboard_alone() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "the notch by keyboard");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    std::fs::write(home.join(".config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    // a wallpaper of one colour, so the black card's edge shows against it
    let wall = home.join("wallpaper.png");
    {
        let mut enc = png::Encoder::new(std::fs::File::create(&wall).unwrap(), 16, 16);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[40u8, 120, 200].repeat(16 * 16)).unwrap();
    }
    std::fs::write(home.join(".config/yggdrasil/wallpaper"), format!("{}\n", wall.display())).unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar, the dock and the wallpaper", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock", "yggdrasil-wallpaper"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !bus.has("org.yggdrasil.Panel") {
        assert!(Instant::now() < deadline, "the panel's bus name: {}", p.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let bar = layer(&comp.layers(), "yggdrasil-panel").cloned().unwrap();

    // Today, as its shortcut opens it: the notch has the keyboard
    bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ShowFylgja", "u", "1"]).expect("ShowFylgja");
    wait_for(&comp, &mut p, 10, "the notch with the keyboard", |c| c.focus().starts_with("layer\tyggdrasil-popup\t"));
    let top = layer(&comp.layers(), "yggdrasil-popup").map(|l| l.at.1).unwrap() as usize;
    // how far down the black card hangs, 10 px in from its left edge (these sections' cards are 440 wide, in the middle)
    let card_h = |pic: &Picture| (top..pic.h).take_while(|&y| pic.at(800 - 220 + 10, y) == (0, 0, 0)).count();
    // where the focus ring is: the x of every coloured pixel in the notch's band of the bar (its titles are white and grey on
    // black, the ring is in the accent)
    let ring = |pic: &Picture| {
        let mut xs = vec![];
        for y in 2..bar.size.1 as usize - 2 {
            for x in 800 - 216..800 + 216 {
                let (r, g, b) = pic.at(x, y);
                if r.max(g).max(b) - r.min(g).min(b) > 40 {
                    xs.push(x);
                }
            }
        }
        xs
    };
    let mid = |xs: &[usize]| xs.iter().sum::<usize>() / xs.len().max(1);
    // a screenshot once `ok` holds for it (the panel redraws after the key), and one more a moment later to judge
    let shot_when = |what: &str, ok: &dyn Fn(&Picture) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let pic = comp.screenshot("HEADLESS-1");
            if ok(&pic) {
                std::thread::sleep(Duration::from_millis(300));
                return comp.screenshot("HEADLESS-1");
            }
            if Instant::now() > deadline {
                keep_shot(&pic, "notch-keyboard");
                panic!("{what}: card {} px, ring at {:?}\nthe panel's log:\n{}", card_h(&pic), mid(&ring(&pic)), p.log());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let today = shot_when("Today open", &|pic: &Picture| (150..250).contains(&card_h(pic)));
    assert!(ring(&today).is_empty(), "no focus ring before a key is pressed");
    let today_h = card_h(&today);

    // Right: the ring on Stats, nothing opens; Right again: on Notifications
    comp.must("key Right");
    let stats = shot_when("the ring after Right", &|pic: &Picture| ring(pic).len() >= 20);
    assert_eq!(card_h(&stats), today_h, "an arrow does not open the section");
    let at_stats = mid(&ring(&stats));
    comp.must("key Right");
    let notifs = shot_when("the ring moved on", &|pic: &Picture| mid(&ring(pic)) > at_stats + 20);
    assert_eq!(card_h(&notifs), today_h, "still Today");
    let at_notifs = mid(&ring(&notifs));

    // Enter opens the ringed section; the ring stays on its title
    comp.must("key Return");
    let open = shot_when("Notifications open after Enter", &|pic: &Picture| card_h(pic) > today_h + 100);
    assert!(mid(&ring(&open)).abs_diff(at_notifs) <= 3, "the ring stays on Notifications");
    assert!(comp.focus().starts_with("layer\tyggdrasil-popup\t"), "the notch keeps the keyboard");

    // the mouse used: the ring goes (the click lands on the card where nothing is, so nothing else happens)
    comp.must(&format!("pointer 590 {}", top + 100));
    comp.must("click");
    let clicked = shot_when("the ring gone after a click", &|pic: &Picture| ring(pic).is_empty());
    assert!(card_h(&clicked) > today_h + 100, "the click changed nothing else");

    // a key brings it back, from the open section: Right rings Wallpaper, Space opens it
    comp.must("key Right");
    let ringed = shot_when("the ring on Wallpaper", &|pic: &Picture| mid(&ring(pic)) > at_notifs + 20);
    assert!(card_h(&ringed) > today_h + 100, "still Notifications");
    let at_wall = mid(&ring(&ringed));
    comp.must("key space");
    let wall = shot_when("Wallpaper open after Space", &|pic: &Picture| (150..today_h - 20).contains(&card_h(pic)));

    // Left from the first title wraps round to the last (Power, right of Wallpaper)
    comp.must("key Home");
    let first = shot_when("the ring on Controls", &|pic: &Picture| (1..at_stats.saturating_sub(20)).contains(&mid(&ring(pic))));
    assert_eq!(card_h(&first), card_h(&wall), "Home opens nothing");
    comp.must("key Left");
    shot_when("the ring wrapped round to Power", &|pic: &Picture| mid(&ring(pic)) > at_wall + 20);

    // Escape closes the notch and gives the keyboard back
    comp.must("key Escape");
    wait_for(&comp, &mut p, 5, "the notch closed", |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    assert!(!comp.focus().starts_with("layer\tyggdrasil-popup"), "the keyboard is given back: {}", comp.focus());
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A value of a player as D-Bus writes it: a text, a number, or several values by name.
enum Value<'a> {
    Text(&'a str),
    Number(i64),
    Named(&'a [(&'a str, Value<'a>)]),
}

fn put_named(m: &mut Vec<u8>, all: &[(&str, Value)]) {
    put_num(m, 0);
    let len_at = m.len() - 4;
    m.resize(m.len().next_multiple_of(8), 0);
    let start = m.len();
    for (name, value) in all {
        m.resize(m.len().next_multiple_of(8), 0);
        put_text(m, name);
        let kind = match value {
            Value::Text(_) => "s",
            Value::Number(_) => "x",
            Value::Named(_) => "a{sv}",
        };
        m.extend([&[kind.len() as u8], kind.as_bytes(), &[0]].concat());
        match value {
            Value::Text(t) => put_text(m, t),
            Value::Number(n) => {
                m.resize(m.len().next_multiple_of(8), 0);
                m.extend(n.to_le_bytes());
            }
            Value::Named(all) => put_named(m, all),
        }
    }
    let len = (m.len() - start) as u32;
    m[len_at..len_at + 4].copy_from_slice(&len.to_le_bytes());
}

/// A music player on the test's bus: it answers what it plays, tells when that changes, and writes down what it is asked to do.
struct Player {
    bus: UnixStream,
    /// its status, and the address of its cover
    now: Arc<Mutex<(&'static str, String)>>,
    told: Arc<Mutex<Vec<String>>>,
}

impl Player {
    fn start(bus: &Bus, name: &str, status: &'static str, cover: &str) -> Player {
        let mut c = Caller::new(bus);
        let mut ask = vec![];
        put_text(&mut ask, &format!("org.mpris.MediaPlayer2.{name}"));
        put_num(&mut ask, 0);
        c.on_bus("RequestName", "su", ask);
        c.bus.get_ref().set_read_timeout(None).unwrap();
        let p = Player {
            bus: c.bus.get_ref().try_clone().unwrap(),
            now: Arc::new(Mutex::new((status, cover.to_string()))),
            told: Default::default(),
        };
        let (now, told) = (p.now.clone(), p.told.clone());
        std::thread::spawn(move || {
            while let Ok((kind, serial, fields, _)) = next_message(&mut c.bus) {
                if kind != 1 {
                    continue;
                }
                let (mut body, mut signature) = (vec![], "");
                // (held until it is said, so that an answer does not come after a later word of its own)
                let now = now.lock().unwrap();
                if fields[3] == "GetAll" {
                    signature = "a{sv}";
                    Player::state(&mut body, &now);
                } else {
                    told.lock().unwrap().push(fields[3].clone());
                }
                c.serial += 1;
                let head = [(5, b'u', &serial.to_string()[..]), (6, b's', &fields[7]), (8, b'g', signature)];
                if c.bus.get_mut().write_all(&message(2, c.serial, &head, &body)).is_err() {
                    return;
                }
            }
        });
        p
    }

    fn state(m: &mut Vec<u8>, (status, cover): &(&str, String)) {
        let song = [
            ("xesam:title", Value::Text("Northern Lights")),
            ("mpris:artUrl", Value::Text(cover)),
            ("mpris:length", Value::Number(200_000_000)),
        ];
        put_named(
            m,
            &[("PlaybackStatus", Value::Text(status)), ("Metadata", Value::Named(&song)), ("Position", Value::Number(60_000_000))],
        );
    }

    /// From now on it plays or is paused in this song, and says so to everyone, as players do.
    fn is(&self, status: &'static str, cover: &str) {
        const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
        let mut now = self.now.lock().unwrap();
        *now = (status, cover.to_string());
        let mut m = vec![];
        put_text(&mut m, PLAYER);
        Player::state(&mut m, &now);
        put_num(&mut m, 0);
        let head = [
            (1, b'o', "/org/mpris/MediaPlayer2"),
            (2, b's', "org.freedesktop.DBus.Properties"),
            (3, b's', "PropertiesChanged"),
            (8, b'g', "sa{sv}as"),
        ];
        (&self.bus).write_all(&message(4, u32::MAX, &head, &m)).unwrap();
    }

    /// What it was asked to do since the last look.
    fn told(&self) -> Vec<String> {
        std::mem::take(&mut self.told.lock().unwrap())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.bus.shutdown(std::net::Shutdown::Both);
    }
}

/// What plays reaches the notch by itself (YGG-587). A player that played before the panel started is in the small card when the
/// pointer rests on the notch; the card follows it, shows of several the one that counts, and the media keys' program moves that
/// same one, whichever comes first on the bus. No program is started for any of it but for a cover on the web, and that one only
/// while somebody looks. Once nobody does, nothing wakes although the song goes on; whoever looks again sees what plays by then.
#[test]
fn a_player_from_before_the_panel_is_in_the_notch() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "a player in the notch");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    let cover = |name: &str, colour: (u8, u8, u8)| {
        let path = comp.dir.join(name);
        solid_png(&path, (64, 64), colour);
        (format!("file://{}", path.display()), colour)
    };
    let (red, blue) = (cover("red.png", (220, 40, 40)), cover("blue.png", (40, 60, 220)));
    // one that never comes, and the card's colour where none is
    let web = ("https://stand-in.invalid/cover".to_string(), (30, 30, 38));
    // the one that plays is the last on the bus, by name and by when it came
    let abba = Player::start(&bus, "abba", "Paused", &blue.0);
    let zither = Player::start(&bus, "zither", "Playing", &red.0);
    // the programs the panel once used for this would still work, and each start of one is written down; the web never answers
    let (bin, started) = (comp.dir.join("bin"), comp.dir.join("started"));
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["busctl", "curl", "playerctl", "dbus-send", "gdbus"] {
        let goes_on = if name == "curl" { "sleep 100".to_string() } else { format!("/usr/bin/{name} \"$@\"") };
        write_script(&bin.join(name), &format!("#!/bin/sh\necho {name} >> '{}'\nexec {goes_on}\n", started.display()));
    }
    let programs = || std::fs::read_to_string(&started).unwrap_or_default();
    let path = format!("{}:/usr/bin", bin.display());
    let own = [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("PATH", path.as_str())];
    let mut p = App::start(&comp, &panel, Some(&bus), &own);
    wait_for(&comp, &mut p, 60, "the bar", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|l| l.size.0 > 0));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !bus.has("org.yggdrasil.Panel") {
        assert!(Instant::now() < deadline, "the panel's bus name: {}", p.log());
        std::thread::sleep(Duration::from_millis(50));
    }

    // the pointer rests on the notch (again, until the panel has heard of the player)
    let card = |c: &Compositor| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0);
    let rests = |c: &Compositor| {
        c.must("pointer 800 300");
        c.must("pointer 797 12");
        c.must("pointer 800 12");
        std::thread::sleep(Duration::from_millis(400));
        card(c)
    };
    wait_for(&comp, &mut p, 15, "the small card, the pointer at rest on the notch", rests);
    let top = layer(&comp.layers(), "yggdrasil-popup").unwrap().at.1 as usize;
    // the middle of the cover (the card is 380 wide, in the middle)
    let shows = |c: &Compositor, (_, colour): &(String, (u8, u8, u8))| {
        let (r, g, b) = c.screenshot("HEADLESS-1").at(800 - 190 + 20 + 29, top + 14 + 29);
        r.abs_diff(colour.0).max(g.abs_diff(colour.1)).max(b.abs_diff(colour.2)) < 8
    };
    wait_for(&comp, &mut p, 10, "the cover of the one that plays", |c| shows(c, &red));

    // the key moves the one that is shown, and so does the card's own button (a panel that does not answer within half a second is
    // not waited for, and a busy computer can stand still for that long: so three tries)
    let key = |what: &str, wanted: [&str; 2]| {
        for left in (0..3).rev() {
            let mut k = App::start_with(&comp, &panel.with_file_name("yggdrasil-mediakey"), Some(&bus), &own, &[what]);
            assert_eq!(k.wait_exit(10), Some(0), "{what}: {}", k.log());
            let told = [&abba, &zither].map(|p| p.told().join(" "));
            if told == wanted {
                return;
            }
            assert!(left > 0, "{what}: {told:?}, and not {wanted:?}");
        }
    };
    key("play-pause", ["", "PlayPause"]);
    comp.must(&format!("pointer {} {}", 800 + 190 - 20 - 108 + 72 + 17, top + 26 + 17));
    comp.must("click");
    comp.wait(10, "the card's button", |_| zither.told() == ["Next"]);
    assert!(abba.told().is_empty());

    // its next song; then the other one plays too: of several the one that began last; when neither plays, the one that played last
    zither.is("Playing", &blue.0);
    wait_for(&comp, &mut p, 10, "the next song's cover", |c| shows(c, &blue));
    abba.is("Playing", &red.0);
    wait_for(&comp, &mut p, 10, "the one that began last", |c| shows(c, &red));
    key("next", ["Next", ""]);
    zither.is("Paused", &blue.0);
    abba.is("Paused", &red.0);
    key("previous", ["Previous", ""]);
    assert!(shows(&comp, &red), "the one that played last");
    // it goes, and the other takes its place
    drop(abba);
    wait_for(&comp, &mut p, 10, "the one that is left", |c| shows(c, &blue));
    zither.is("Playing", &blue.0);

    // nobody looks: nothing wakes while it plays, and its next cover, which is on the web, is not fetched, not for another card either
    comp.must("pointer 800 300");
    wait_for(&comp, &mut p, 5, "the card gone with the pointer", |c| !card(c));
    zither.is("Playing", &web.0);
    let before = comp.screenshot("HEADLESS-1").rgb;
    for open in [true, false] {
        bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ToggleCalendar"]).expect("ToggleCalendar");
        wait_for(&comp, &mut p, 10, "the calendar", |c| card(c) == open && (c.screenshot("HEADLESS-1").rgb != before || !open));
    }
    std::thread::sleep(Duration::from_secs(1));
    let still = wakeups_of_all(&p, 4000);
    assert!(still <= 6, "a song nobody looks at: {still} wake-ups in 4 s");
    assert_eq!(programs(), "", "started for what plays");
    // somebody looks: now it is, and the cover of the song before is not shown for it
    wait_for(&comp, &mut p, 15, "the small card again", rests);
    assert!(!shows(&comp, &blue), "the cover of the song before");
    wait_for(&comp, &mut p, 10, "the web asked for the cover", |c| programs() == "curl\n" && shows(c, &web));

    // it is at another song by now and did not say so: it is asked when somebody looks again
    comp.must("pointer 800 300");
    wait_for(&comp, &mut p, 5, "the card gone once more", |c| !card(c));
    zither.now.lock().unwrap().1.clone_from(&red.0);
    wait_for(&comp, &mut p, 15, "the small card once more", rests);
    wait_for(&comp, &mut p, 10, "the cover it has by now", |c| shows(c, &red));
    // the next song's takes long: this one goes all the same
    zither.is("Playing", &web.0);
    wait_for(&comp, &mut p, 10, "the last cover gone", |c| shows(c, &web));
    // with the last player the card goes, although the pointer rests there still
    drop(zither);
    wait_for(&comp, &mut p, 10, "the card gone with the player", |c| !card(c));
    assert_eq!(programs(), "curl\n", "started for what plays");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// The song in the open notch and in quick settings (YGG-587): the place in it goes on, and a cover is drawn once it is read. Under
/// a slider that is held nothing moves; a notch that is put away in the middle of that knows all the same what began meanwhile.
#[test]
fn an_open_card_follows_the_song_but_not_under_a_slider_that_is_held() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "a song in an open card");
    let comp = Compositor::start_with(&["--size", "1600x900"], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), "reduce_motion = yes\n").unwrap();
    });
    let bus = Bus::start(&comp.dir);
    let [red, blue, web] = ["red.png", "blue.png", "web.png"].map(|name| comp.dir.join(name));
    let colours = [(220, 40, 40), (40, 60, 220)];
    solid_png(&red, (64, 64), colours[0]);
    solid_png(&blue, (64, 64), colours[1]);
    let fixture = comp.dir.join("fixture.json");
    std::fs::write(&fixture, r#"{"volume": [50, false]}"#).unwrap();
    // a PATH of fc-match alone, so no volume of this computer is set, and a web that answers once the cover is there
    let bin = comp.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("/usr/bin/fc-match", bin.join("fc-match")).unwrap();
    let web_answers = format!("[ -e '{0}' ] && exec /usr/bin/cat '{0}'", web.display());
    write_script(&bin.join("curl"), &format!("#!/bin/sh\nfor _ in $(/usr/bin/seq 600); do {web_answers}; /usr/bin/sleep 0.1; done\n"));
    let env = [
        ("YGGDRASIL_A11Y", "off"),
        ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
        ("PATH", bin.to_str().unwrap()),
        ("YGGDRASIL_PANEL_FIXTURE", fixture.to_str().unwrap()),
    ];
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the bar", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|l| l.size.0 > 0));
    wait_for(&comp, &mut p, 10, "the panel's bus name", |_| bus.has("org.yggdrasil.Panel"));
    let call = |args: &[&str]| bus.call(&[&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel"], args].concat()).unwrap();
    let card = |c: &Compositor| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0);
    let shows = |c: &Compositor, colour| c.screenshot("HEADLESS-1").count((0, 0, 1600, 900), colour) > 2000;

    // the notch's Controls (440 wide, in the middle): how far the volume is, of 400, and the place in the song, of 292
    call(&["ShowFylgja", "u", "0"]);
    wait_for(&comp, &mut p, 10, "the notch", card);
    let top = layer(&comp.layers(), "yggdrasil-popup").unwrap().at.1;
    let volume = |c: &Compositor| 400 - c.screenshot("HEADLESS-1").count((600, top + 134, 400, 1), (30, 30, 38));
    let place = |c: &Compositor| 292 - c.screenshot("HEADLESS-1").count((654, top + 264, 292, 1), (60, 60, 72));
    wait_for(&comp, &mut p, 10, "the volume", |c| (180..220).contains(&volume(c)));
    // the volume is held; one begins to play, which the panel knows; and the volume goes on
    comp.must(&format!("pointer 700 {}", top + 145));
    comp.must("press");
    wait_for(&comp, &mut p, 10, "the volume set", |c| volume(c) < 120);
    let player = Player::start(&bus, "one", "Playing", &format!("file://{}", red.display()));
    comp.wait(10, "the player known", |_| call(&["MediaPlayer"]).contains(".one"));
    comp.must(&format!("pointer 900 {}", top + 145));
    wait_for(&comp, &mut p, 10, "the volume further up", |c| volume(c) > 280);
    assert_eq!(place(&comp), 292, "no song came under the slider");

    // put away like that, and let go: the song is in the small card when the pointer rests on the notch, and in the full one
    call(&["ShowFylgja", "u", "0"]);
    wait_for(&comp, &mut p, 10, "the notch closed", |c| !card(c));
    comp.must("release");
    wait_for(&comp, &mut p, 15, "the small card", |c| {
        c.must("pointer 800 300");
        c.must("pointer 797 12");
        c.must("pointer 800 12");
        std::thread::sleep(Duration::from_millis(400));
        card(c)
    });
    wait_for(&comp, &mut p, 10, "its cover", |c| shows(c, colours[0]));
    comp.must(&format!("pointer 800 {}", top + 80));
    comp.must("click");
    wait_for(&comp, &mut p, 10, "the place in the song", |c| (50..250).contains(&place(c)));
    let was = place(&comp);
    wait_for(&comp, &mut p, 10, "the place goes on", |c| place(c) > was);

    // while a slider of quick settings is held nothing draws it again and again: a cover from the web shows once it is there
    call(&["ShowFylgja", "u", "0"]);
    player.is("Paused", "https://stand-in.invalid/cover");
    std::fs::write(comp.dir.join("home/.config/yggdrasil/panel.conf"), "reduce_motion = yes\nlayout = windows\n").unwrap();
    wait_for(&comp, &mut p, 10, "the taskbar", |c| taskbar(c).is_some() && !card(c));
    call(&["ToggleQuickSettings"]);
    let volume = |c: &Compositor| c.screenshot("HEADLESS-1").at(1380, 763);
    wait_for(&comp, &mut p, 10, "quick settings", |c| card(c) && volume(c).2 > volume(c).1 + 60);
    comp.must("pointer 1320 763");
    comp.must("press");
    wait_for(&comp, &mut p, 10, "the volume set there", |c| volume(c).2 < volume(c).1 + 60);
    std::fs::rename(&blue, &web).unwrap();
    wait_for(&comp, &mut p, 10, "the cover from the web", |c| shows(c, colours[1]));
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A picture of one colour.
fn solid_png(path: &Path, (w, h): (u32, u32), (r, g, b): (u8, u8, u8)) {
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&[r, g, b].repeat((w * h) as usize)).unwrap();
}

/// The notch's Wallpaper section and the slideshow (YGG-214). A folder of my own named in wallpapers.conf is offered with the
/// built-in pictures; the section opens on the page of the wallpaper in use, and that thumbnail is outlined in the accent (the
/// others are not). With the slideshow on, a picture that came due while the panel was not running is put up as it starts,
/// from my folder, but not while a game runs; and the panel then sits still (its one timer is minutes away).
#[test]
fn the_notch_marks_the_wallpaper_in_use_and_the_slideshow_changes_it() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "the notch's wallpapers and the slideshow");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    let conf = home.join(".config/yggdrasil");
    std::fs::write(conf.join("dock"), NOTHING_PINNED).unwrap();
    let walls = home.join("Walls");
    std::fs::create_dir_all(&walls).unwrap();
    const COLOURS: [(&str, (u8, u8, u8)); 3] =
        [("a-red.png", (200, 40, 40)), ("b-green.png", (40, 200, 40)), ("c-blue.png", (40, 40, 200))];
    for (name, c) in COLOURS {
        solid_png(&walls.join(name), (32, 18), c);
    }
    let green = walls.join("b-green.png").display().to_string();
    std::fs::write(conf.join("wallpaper"), format!("{green}\n")).unwrap();
    std::fs::write(conf.join("wallpapers.conf"), format!("folder = {}\n", walls.display())).unwrap();
    let start = || {
        let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
        wait_for(&comp, &mut p, 60, "the bar, the dock and the wallpaper", |c| {
            let l = c.layers();
            ["yggdrasil-panel", "yggdrasil-dock", "yggdrasil-wallpaper"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !bus.has("org.yggdrasil.Panel") {
            assert!(Instant::now() < deadline, "the panel's bus name: {}", p.log());
            std::thread::sleep(Duration::from_millis(50));
        }
        p
    };
    let near = |a: (u8, u8, u8), b: (u8, u8, u8)| a.0.abs_diff(b.0) <= 3 && a.1.abs_diff(b.1) <= 3 && a.2.abs_diff(b.2) <= 3;
    let mut p = start();

    // the Wallpaper section, as its shortcut opens it
    bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ShowFylgja", "u", "4"]).expect("ShowFylgja");
    wait_for(&comp, &mut p, 10, "the notch open", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    let top = layer(&comp.layers(), "yggdrasil-popup").map(|l| l.at.1).unwrap() as usize;
    // each thumbnail by its colour, inside the black card (the wallpaper round it is green too, also past its round bottom
    // corners): its left, top, right, bottom
    let thumb = |pic: &Picture, c: (u8, u8, u8)| {
        let card_h = (top..pic.h).take_while(|&y| pic.at(800 - 220 + 10, y) == (0, 0, 0)).count();
        let mut b: Option<(usize, usize, usize, usize)> = None;
        for y in top..top + card_h.saturating_sub(30) {
            for x in 800 - 215..800 + 215 {
                if near(pic.at(x, y), c) {
                    b = Some(b.map_or((x, y, x, y), |b| (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y))));
                }
            }
        }
        b
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let pic = loop {
        let pic = comp.screenshot("HEADLESS-1");
        if COLOURS.iter().all(|(_, c)| thumb(&pic, *c).is_some_and(|b| b.2 - b.0 > 60)) {
            break pic;
        }
        if Instant::now() > deadline {
            keep_shot(&pic, "notch-wallpapers");
            panic!("the thumbnails of my folder on the page shown: {}", p.log());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    keep_shot(&pic, "notch-wallpapers");
    // 3 px outside the middle of its top edge and of its left edge: the accent round the green one, the black card round the others
    let coloured = |c: (u8, u8, u8)| c.0.max(c.1).max(c.2) - c.0.min(c.1).min(c.2) > 40;
    for (name, c) in COLOURS {
        let b = thumb(&pic, c).unwrap();
        let ring = [pic.at((b.0 + b.2) / 2, b.1 - 3), pic.at(b.0 - 3, (b.1 + b.3) / 2)];
        if name == "b-green.png" {
            assert!(ring.iter().all(|r| coloured(*r) && !near(*r, c)), "the wallpaper in use is outlined in the accent: {ring:?}");
        } else {
            assert!(ring.iter().all(|r| *r == (0, 0, 0)), "{name} is not outlined: {ring:?}");
        }
    }
    comp.must("key Escape");
    wait_for(&comp, &mut p, 5, "the notch closed", |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    drop(p);

    // the slideshow on, every 5 minutes, from my folder only; the last picture was put up long ago, so the next is due
    std::fs::write(conf.join("wallpapers.conf"), format!("folder = {}\nslideshow = on\nevery = 5\nskip_built_in = yes\n", walls.display()))
        .unwrap();
    let state = home.join(".local/state/yggdrasil");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("wallpaper-slideshow"), "last = 1000\n").unwrap();
    let chosen = || std::fs::read_to_string(conf.join("wallpaper")).unwrap_or_default().trim().to_string();
    let centre = || comp.screenshot("HEADLESS-1").at(800, 450);

    // a game runs (gamescope, in the panel's stand-in for /proc): the picture waits
    let game = comp.dir.join("proc/4242");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::write(game.join("cmdline"), b"gamescope\0-f\0").unwrap();
    let p = start();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(chosen(), green, "no change while a game runs");
    assert!(near(centre(), (40, 200, 40)), "still the green wallpaper");
    drop(p);
    std::fs::remove_dir_all(&game).unwrap();

    // no game: the picture that was due comes as the panel starts, another one from my folder
    let mut p = start();
    wait_for(&comp, &mut p, 10, "the slideshow's change", |_| chosen() != green);
    let now = chosen();
    let (_, colour) = COLOURS.iter().find(|(n, _)| now.ends_with(n)).unwrap_or_else(|| panic!("a picture of my folder: {now}"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !near(centre(), *colour) {
        assert!(Instant::now() < deadline, "the new wallpaper shows: {:?}, {}", centre(), p.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    let place = std::fs::read_to_string(state.join("wallpaper-slideshow")).unwrap();
    assert!(place.contains(&format!("shown = {green}")) && place.contains(&format!("shown = {now}")), "the round so far: {place}");
    assert!(!place.contains("last = 1000"), "counted from the change: {place}");

    // on, the panel sits still until the next picture is due
    std::thread::sleep(Duration::from_secs(2));
    let idle = at_rest(&p, 3000, 6);
    assert!(idle <= 6, "the slideshow on: {idle} wake-ups in 3 s");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A picture of one colour that takes a while to make, and a small file: one bit for each point.
fn large_png(path: &Path, (r, g, b): (u8, u8, u8)) {
    let side = 8000;
    let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), side, side);
    enc.set_color(png::ColorType::Indexed);
    enc.set_depth(png::BitDepth::One);
    enc.set_palette(vec![r, g, b]);
    enc.write_header().unwrap().write_image_data(&vec![0; side.div_ceil(8) as usize * side as usize]).unwrap();
}

/// Chooses a wallpaper as Settings does.
fn choose_wallpaper(comp: &Compositor, picture: &Path) {
    let file = comp.dir.join("home/.config/yggdrasil/wallpaper");
    std::fs::write(file.with_extension("tmp"), format!("{}\n", picture.display())).unwrap();
    std::fs::rename(file.with_extension("tmp"), file).unwrap();
}

/// Counts how often something is done with a file.
struct Watched(std::os::fd::OwnedFd);

impl Watched {
    fn of(file: &Path, what: WatchFlags) -> Watched {
        use rustix::fs::inotify::{add_watch, init, CreateFlags};
        let watch = init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).unwrap();
        add_watch(&watch, file, what).unwrap();
        Watched(watch)
    }

    /// Since it was asked last. (What happens again before anybody looks is one event for the kernel: openings are only counted
    /// if the closings between them are watched too.)
    fn times(&self) -> usize {
        use rustix::fs::inotify::{ReadFlags, Reader};
        let mut room = [std::mem::MaybeUninit::uninit(); 4096];
        let mut events = Reader::new(&self.0, &mut room);
        std::iter::from_fn(|| events.next().ok().map(|e| e.events())).filter(|e| !e.contains(ReadFlags::CLOSE_NOWRITE)).count()
    }
}

/// The threads of the panel (its process) that are at work on a wallpaper.
fn at_a_wallpaper(panel: u32) -> Vec<i32> {
    let Ok(threads) = std::fs::read_dir(format!("/proc/{panel}/task")) else { return vec![] };
    let is_one = |t: &std::fs::DirEntry| std::fs::read_to_string(t.path().join("comm")).is_ok_and(|name| name.trim() == "wallpaper");
    threads.flatten().filter(is_one).filter_map(|t| t.file_name().to_str()?.parse().ok()).collect()
}

/// The panel's thread that makes a wallpaper, held in the middle of its work until this goes, as a debugger holds one (the panel
/// is the test's own child, so it may). The picture is unfinished for as long as the test looks at the rest.
struct Held(i32);

impl Held {
    /// Once it has read the file (`read` watches it): out of a [`large_png`], a small file, it then makes the picture without a
    /// look at anything else.
    fn at_work(panel: &mut App, read: &Watched) -> Held {
        let deadline = Instant::now() + Duration::from_secs(60);
        while read.times() == 0 {
            assert!(panel.running() && Instant::now() < deadline, "the picture is read: {}", panel.log());
        }
        let thread = *at_a_wallpaper(panel.child.id()).first().expect("a thread of its own makes the wallpaper");
        let mut status = 0;
        // SAFETY: a thread of the program that this test started; nothing of it is read or changed, and drop lets it go
        let held = unsafe {
            libc::ptrace(libc::PTRACE_SEIZE, thread, 0usize, 0usize) == 0
                && libc::ptrace(libc::PTRACE_INTERRUPT, thread, 0usize, 0usize) == 0
                && libc::waitpid(thread, &mut status, libc::__WALL) == thread
        };
        assert!(held && libc::WIFSTOPPED(status), "the thread is held: {}", std::io::Error::last_os_error());
        Held(thread)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: as above
        unsafe { libc::ptrace(libc::PTRACE_DETACH, self.0, 0usize, 0usize) };
    }
}

/// How many finished wallpapers a process has in its hands: as files that are open, and mapped into its memory. They have the
/// name of all the panel's pictures, and are larger than any other (3.4 MB on the smallest screen here).
fn wallpapers_held(pid: u32) -> (usize, usize) {
    const LARGE: u64 = 3 << 20;
    let is_one = |name: &str| name.contains("memfd:yggdrasil-panel");
    let files = std::fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten().map(|f| f.path());
    let files = files.filter(|f| std::fs::read_link(f).is_ok_and(|to| is_one(&to.to_string_lossy())));
    let files = files.filter(|f| f.metadata().is_ok_and(|m| m.len() >= LARGE)).count();
    let size = |line: &str| {
        let (from, to) = line.split_once(' ')?.0.split_once('-')?;
        Some(u64::from_str_radix(to, 16).ok()? - u64::from_str_radix(from, 16).ok()?)
    };
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps")).unwrap();
    (files, maps.lines().filter(|l| is_one(l) && size(l).is_some_and(|s| s >= LARGE)).count())
}

/// The panel makes a wallpaper beside everything else (YGG-586; it stood still for half a second to a second and a half before).
/// The test holds the thread that makes it, so the picture takes as long as the test wants. At the start the bar and the dock are
/// there before it, over the compositor's own ground and no other colour. When another one is chosen the old one stays, and the
/// dock answers the pointer, on its app and off it, again and again.
#[test]
fn the_bar_and_the_dock_do_not_wait_for_a_wallpaper() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "a wallpaper that takes long");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let shot = || comp.screenshot("HEADLESS-1");
    let ground = background(&shot());
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    let apps = home.join(".local/share/applications");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(apps.join("ygg-test-app.desktop"), "[Desktop Entry]\nType=Application\nName=App\nExec=true\n").unwrap();
    std::fs::write(home.join(".config/yggdrasil/dock"), "ygg-test-app\n").unwrap();
    let (first, second) = (home.join("first.png"), home.join("second.png"));
    let (green, red) = ((40, 200, 40), (200, 40, 40));
    large_png(&first, green);
    large_png(&second, red);
    choose_wallpaper(&comp, &first);
    let read = Watched::of(&first, WatchFlags::ACCESS);
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    let held = Held::at_work(&mut p, &read);
    // (most of the bar is see-through)
    let drawn = |c: &Compositor, ns: &str| {
        let layers = c.layers();
        layer(&layers, ns).is_some_and(|l| shot().share_not((l.at.0, l.at.1, l.size.0, l.size.1), ground) > 0.1)
    };
    wait_for(&comp, &mut p, LONG, "the bar and the dock, before the wallpaper", |c| {
        drawn(c, "yggdrasil-panel") && drawn(c, "yggdrasil-dock")
    });
    // (nothing of the panel's lies here)
    let free = |pic: &Picture| pic.at(640, 360);
    let becomes = |p: &mut App, old, new| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let now = free(&shot());
            if now == new {
                break;
            }
            assert_eq!(now, old, "nothing else is seen in between");
            assert!(p.running() && Instant::now() < deadline, "the wallpaper: {}", p.log());
        }
    };
    assert_eq!(free(&shot()), ground);
    drop(held);
    becomes(&mut p, ground, green);

    // the dock as it looks at rest and with the pointer on its app, over this wallpaper
    let dock = layer(&comp.layers(), "yggdrasil-dock").cloned().unwrap();
    let look = || -> Vec<(u8, u8, u8)> {
        let (pic, x, y) = (shot(), dock.at.0 as usize, dock.at.1 as usize);
        (y..y + dock.size.1 as usize).flat_map(|y| (x..x + dock.size.0 as usize).map(move |x| (x, y))).map(|(x, y)| pic.at(x, y)).collect()
    };
    let half = (dock.size.1 - 24) / 2;
    let (on, off) = (format!("pointer {} {}", dock.at.0 + 14 + half, dock.at.1 + 9 + half), "pointer 640 200");
    comp.must(off);
    let at_rest = look();
    comp.must(&on);
    wait_for(&comp, &mut p, LONG, "the app lights up under the pointer", |_| look() != at_rest);
    let lit = look();
    comp.must(off);
    wait_for(&comp, &mut p, LONG, "the dock at rest", |_| look() == at_rest);

    let read = Watched::of(&second, WatchFlags::ACCESS);
    choose_wallpaper(&comp, &second);
    let held = Held::at_work(&mut p, &read);
    for _ in 0..3 {
        comp.must(&on);
        wait_for(&comp, &mut p, LONG, "the app lights up while the wallpaper is made", |_| look() == lit);
        comp.must(off);
        wait_for(&comp, &mut p, LONG, "the dock at rest while the wallpaper is made", |_| look() == at_rest);
    }
    assert_eq!(free(&shot()), green, "the old wallpaper stays until the new one is there");
    drop(held);
    becomes(&mut p, green, red);
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// Each screen's wallpaper is made in that screen's own points (YGG-586): on a screen at 1.5 a picture as large as the screen is
/// there point by point, on another it fills the screen and is cut evenly above and below; and the file is opened once for both.
/// A screen that gets another scale but keeps its points has its picture at once, and one that gets another size a new one; what
/// no screen shows is let go, here and in the compositor.
#[test]
fn each_screen_has_the_wallpaper_in_its_own_points_from_one_reading() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "a wallpaper on two screens");
    let comp = Compositor::start(&["--output", "1600x900", "--output", "1200x750@1.5"]);
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    std::fs::write(home.join(".config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    // lines one point wide, upright ones above and level ones below, and a red block in the middle
    let points = |x: usize, y: usize| match (x, y) {
        (300..900, 225..525) => (200, 30, 30),
        (_, 0..375) => [(0, 0, 0), (255, 255, 255)][x % 2],
        _ => [(0, 0, 0), (255, 255, 255)][y % 2],
    };
    let wall = home.join("wall.png");
    let all: Vec<u8> = (0..1200 * 750).map(|i| points(i % 1200, i / 1200)).flat_map(|(r, g, b)| [r, g, b]).collect();
    Picture { w: 1200, h: 750, rgb: all }.save(&wall);
    choose_wallpaper(&comp, &wall);
    let opened = Watched::of(&wall, WatchFlags::OPEN | WatchFlags::CLOSE_NOWRITE);
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    let shown = |size: [(i32, i32); 2]| {
        move |c: &Compositor| {
            let layers = c.layers();
            let of = |name: &str| layers.iter().find(|l| l.namespace == "yggdrasil-wallpaper" && l.output == name).map(|l| l.size);
            [of("HEADLESS-1"), of("HEADLESS-2")] == size.map(Some)
        }
    };
    wait_for(&comp, &mut p, 60, "both wallpapers", shown([(1600, 900), (800, 500)]));
    // the free room of the second screen, between its bar and the dock's place, in its own points
    let as_it_is = |what: &str| {
        let pic = comp.screenshot("HEADLESS-2");
        for y in 120..600 {
            for x in 0..1200 {
                assert_eq!(pic.at(x, y), points(x, y), "{what}: {x},{y}");
            }
        }
    };
    as_it_is("at 1.5");
    // the first screen's is a third larger, 1600x1000, and 50 rows are cut at each side: the block's four edges
    let pic = comp.screenshot("HEADLESS-1");
    for (x, y, inside) in [(400, 450, (4, 0)), (1199, 450, (-4, 0)), (800, 250, (0, 4)), (800, 649, (0, -4))] {
        let at = |k: i32| pic.at((x + inside.0 * k) as usize, (y + inside.1 * k) as usize);
        assert_eq!(at(1), (200, 30, 30), "inside the block at {x},{y}");
        let (r, g, b) = at(-1);
        assert!(r == g && g == b, "outside the block at {x},{y}: {:?}", at(-1));
    }
    assert_eq!(opened.times(), 1, "one reading for both screens");
    let held = || (wallpapers_held(p.child.id()).0, wallpapers_held(comp.child.id()).1);
    assert_eq!(held(), (2, 2), "one finished picture for each screen");

    // another scale, the same points: the same picture, on a surface of another size
    comp.must("scale HEADLESS-2 1.25");
    comp.wait(LONG, "the wallpaper at the new scale", shown([(1600, 900), (960, 600)]));
    as_it_is("at 1.25");
    assert_eq!(opened.times(), 0, "nothing is read again");
    // another size: a new picture for that screen, and the old one goes
    comp.must("resize HEADLESS-1 1280x720");
    comp.wait(LONG, "the wallpaper at the new size", shown([(1280, 720), (960, 600)]));
    let deadline = Instant::now() + Duration::from_secs(LONG);
    // (the block is 640 wide on it, from 320)
    while comp.screenshot("HEADLESS-1").at(324, 360) != (200, 30, 30) || !at_a_wallpaper(p.child.id()).is_empty() || held() != (2, 2) {
        assert!(Instant::now() < deadline, "the picture for the new size, and it alone: {:?}, {}", held(), p.log());
    }
    assert_eq!(opened.times(), 1);
    as_it_is("beside the other screen's change");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A picture of painter's points with a text file beside it (YGG-597): a wide screen and an upright one, at a scale of 1.25, both
/// show it around the column the text file names, each of its points enlarged by a whole number and copied as it is.
#[test]
fn a_picture_of_points_is_cut_around_its_middle_on_every_screen() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "a picture of points on two screens");
    let comp = Compositor::start(&["--output", "1920x1080", "--output", "1080x1920@1.25"]);
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    std::fs::write(home.join(".config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    // no two of its points are alike
    let point = |x: usize, y: usize| (x as u8, y as u8, (x / 256 * 16 + y / 256) as u8);
    let wall = home.join("wall.png");
    let all: Vec<u8> = (0..860 * 360).map(|i| point(i % 860, i / 860)).flat_map(|(r, g, b)| [r, g, b]).collect();
    Picture { w: 860, h: 360, rgb: all }.save(&wall);
    std::fs::write(wall.with_extension("txt"), "title = Points\nenlarge = whole\nmiddle = 500\nmiddle_down = 190\n").unwrap();
    choose_wallpaper(&comp, &wall);
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "both wallpapers", |c| {
        let layers = c.layers();
        let of = |name: &str| layers.iter().find(|l| l.namespace == "yggdrasil-wallpaper" && l.output == name).map(|l| l.size);
        [of("HEADLESS-1"), of("HEADLESS-2")] == [Some((1920, 1080)), Some((864, 1536))]
    });
    // three times as large, 640 of its columns; and six times, 180 of them and 320 rows. Between the bar and the dock's place
    for (screen, w, rows, k, left, top) in [("HEADLESS-1", 1920, 120..860, 3, 181, 0), ("HEADLESS-2", 1080, 150..1650, 6, 411, 31)] {
        let pic = comp.screenshot(screen);
        for y in rows {
            for x in 0..w {
                assert_eq!(pic.at(x, y), point(left + x / k, top + y / k), "{screen}: {x},{y}");
            }
        }
        assert_eq!(left + (w / 2 - 1) / k, 500, "{screen}: the middle");
    }
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// The lock screen shows the part of the picture that the desktop shows, at a scale too: a picture of two halves has its edge at
/// the same place on both.
#[test]
fn the_lock_screen_cuts_a_picture_of_points_as_the_desktop_does() {
    let (Some(panel), Some(lock)) = (program("YGGDRASIL_TEST_PANEL"), test_lock()) else { return };
    let _l = limit(240, "a picture of points on the desktop and the lock screen");
    let sizes = ["1920x1080", "1920x1200@1.25", "2560x1440@1.5", "2560x1600@2", "1440x2560@1.5"];
    let comp = Compositor::start(&sizes.iter().flat_map(|s| ["--output", s]).collect::<Vec<_>>());
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    std::fs::write(home.join(".config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let wall = home.join("wall.png");
    let all: Vec<u8> = (0..860 * 360).flat_map(|i| if i % 860 < 480 { [20u8, 30, 40] } else { [250, 240, 230] }).collect();
    Picture { w: 860, h: 360, rgb: all }.save(&wall);
    std::fs::write(wall.with_extension("txt"), "enlarge = whole\nmiddle = 540\nmiddle_down = 180\n").unwrap();
    choose_wallpaper(&comp, &wall);
    let edges = || -> Vec<i32> {
        let edge = |i: usize| {
            let pic = comp.screenshot(&format!("HEADLESS-{}", i + 1));
            let y = pic.h / 3;
            let red = |x: usize| pic.at(x, y).0 as i32;
            (4..pic.w * 2 / 3).max_by_key(|x| red(*x) - red(*x - 4)).unwrap() as i32
        };
        (0..sizes.len()).map(edge).collect()
    };
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the wallpapers", |c| {
        c.layers().iter().filter(|l| l.namespace == "yggdrasil-wallpaper" && l.size.0 > 0).count() == sizes.len()
    });
    std::thread::sleep(Duration::from_millis(500));
    let desktop = edges();
    let mut l = App::start(&comp, &lock, None, &[("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse")]);
    let names: Vec<String> = (1..=sizes.len()).map(|i| format!("HEADLESS-{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    wait_for(&comp, &mut l, 60, "every screen locked", |c| lock_on(c, &names) && names.iter().all(|n| lock_drawn(c, n)));
    let locked = edges();
    eprintln!("{sizes:?}\nthe picture's edge on the desktop {desktop:?}\non the lock screen {locked:?}");
    assert!(desktop.iter().zip(&locked).all(|(d, l)| d.abs_diff(*l) <= 8), "desktop {desktop:?}, lock screen {locked:?}");
}

/// The memory a process has written for itself alone, in kB.
fn own_memory(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    status.lines().find_map(|l| l.strip_prefix("RssAnon:")?.split_whitespace().next()?.parse().ok()).unwrap()
}

/// The newest choice counts (YGG-586): a wallpaper chosen while an older one is still being made is the one that shows, and the
/// older one never does, not afterwards either. A file that is no picture leaves the wallpaper as it is and is told to the log
/// once; it is tried again when it is chosen again, and when the screens change. Then nothing goes on: no thread is left, one
/// finished picture is kept and no other memory, and the panel sits still. When the panel is to draw no wallpaper any more,
/// nothing at all is kept.
#[test]
fn a_newer_wallpaper_overtakes_an_older_one_and_a_broken_one_changes_nothing() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "wallpapers chosen fast");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    std::fs::write(home.join(".config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    // (not a session of Yggdrasil's own, in which the panel always draws the wallpaper)
    let own_wallpaper = |on: &str| std::fs::write(home.join(".config/yggdrasil/panel.conf"), format!("own_wallpaper = {on}\n")).unwrap();
    own_wallpaper("yes");
    let (red, green, blue, grey) = ((200, 40, 40), (40, 200, 40), (40, 40, 200), (120, 120, 120));
    let file = |name: &str| home.join(name);
    solid_png(&file("red.png"), (32, 18), red);
    large_png(&file("green.png"), green);
    solid_png(&file("blue.png"), (32, 18), blue);
    let free = || comp.screenshot("HEADLESS-1").at(640, 360);
    let ground = free();
    choose_wallpaper(&comp, &file("red.png"));
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off")]);
    wait_for(&comp, &mut p, 60, "the first wallpaper", |_| free() == red);

    // both at once; and the second in the middle of the work on the first, which then takes until the second one is up
    let pid = p.child.id();
    let before = own_memory(pid);
    for in_the_middle in [false, true] {
        let read = Watched::of(&file("green.png"), WatchFlags::ACCESS);
        choose_wallpaper(&comp, &file("green.png"));
        let held = in_the_middle.then(|| Held::at_work(&mut p, &read));
        choose_wallpaper(&comp, &file("blue.png"));
        let never_green = |what: &str, p: &mut App, done: &dyn Fn((u8, u8, u8)) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                let now = free();
                assert!(now != green, "the older one shows");
                if done(now) {
                    break;
                }
                assert!(p.running() && Instant::now() < deadline, "{what}: {}", p.log());
            }
        };
        never_green("the newer one shows", &mut p, &|now| now == blue);
        drop(held);
        never_green("the older one is given up", &mut p, &|now| now == blue && at_a_wallpaper(pid).is_empty());
        choose_wallpaper(&comp, &file("red.png"));
        wait_for(&comp, &mut p, LONG, "the first wallpaper again", |_| free() == red);
    }

    // no picture: what is up stays, and the panel, drawn again and again, does not try it again
    let log = p.log.clone();
    let told = || std::fs::read_to_string(&log).unwrap().matches("broken.png cannot be shown as the wallpaper").count();
    let again = ["chosen again", "chosen again after the one that is up", "the screens change"];
    for (round, tried_again) in again.into_iter().enumerate() {
        std::fs::write(file("broken.png"), "not a picture").unwrap();
        choose_wallpaper(&comp, &file("broken.png"));
        wait_for(&comp, &mut p, LONG, "the log is told", |_| told() > round);
        if round == 1 {
            choose_wallpaper(&comp, &file("red.png")); // (taken in by the time the calendar is there)
        }
        for open in [true, false, true, false] {
            bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", "ToggleCalendar"]).expect("ToggleCalendar");
            wait_for(&comp, &mut p, LONG, "the calendar", |c| layer(&c.layers(), "yggdrasil-popup").is_some() == open);
        }
        assert_eq!((free(), told()), (red, round + 1));
        // it is one by now
        solid_png(&file("broken.png"), (32, 18), grey);
        if round < 2 {
            choose_wallpaper(&comp, &file("broken.png"));
        } else {
            comp.must("resize HEADLESS-1 1200x700");
        }
        wait_for(&comp, &mut p, LONG, &format!("the picture, {tried_again}"), |_| free() == grey);
        choose_wallpaper(&comp, &file("red.png"));
        wait_for(&comp, &mut p, LONG, "the first wallpaper again", |_| free() == red);
    }

    // and nothing is left of all this
    choose_wallpaper(&comp, &file("blue.png"));
    let held = || (wallpapers_held(pid).0, wallpapers_held(comp.child.id()).1);
    wait_for(&comp, &mut p, LONG, "the last wallpaper, one finished picture and no work", |_| {
        free() == blue && held() == (1, 1) && at_a_wallpaper(pid).is_empty()
    });
    // (the large picture is 190 MB while it is made)
    let after = own_memory(pid);
    assert!(after < before + (16 << 10), "what the pictures took is given back: {before} kB before, {after} kB after");
    let idle = at_rest(&p, 3000, 6);
    assert!(idle <= 6, "after the wallpapers: {idle} wake-ups in 3 s");
    own_wallpaper("no");
    wait_for(&comp, &mut p, LONG, "no wallpaper and no picture", |_| free() == ground && held() == (0, 0));
    own_wallpaper("yes");
    wait_for(&comp, &mut p, LONG, "the wallpaper again", |_| free() == blue);
    // none is chosen any more: it goes (for the operating system's own, on a computer that has one)
    choose_wallpaper(&comp, Path::new(""));
    wait_for(&comp, &mut p, 60, "the wallpaper gone", |_| free() != blue);
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// A game gets the graphics card (YGG-539): the assistant's `rest` command runs when a game's first window appears, once for each
/// game, and when a conversation during one is over, whether it was answered or given up, but not between its questions. Without
/// a game, and at the game's other windows, it does not run; and nothing looks on a timer, so a game's process alone changes
/// nothing. The assistant, the microphone and /proc are stand-ins; animations are off, so the voice island goes at once and not
/// half a second later.
#[test]
fn the_assistant_leaves_the_graphics_card_to_a_game() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "the assistant and a game");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    std::fs::write(comp.dir.join("home/.config/yggdrasil/panel.conf"), "reduce_motion = yes\n").unwrap();
    std::fs::write(comp.dir.join("home/.config/yggdrasil/wallpaper"), NO_PICTURE).unwrap();
    let (bin, addons) = (comp.dir.join("bin"), comp.dir.join("addons"));
    let (rested, listened) = (comp.dir.join("rested"), comp.dir.join("listened"));
    let talks = comp.dir.join("run/stand-in");
    for d in [&bin, &addons, &talks] {
        std::fs::create_dir_all(d).unwrap();
    }
    write_script(&bin.join("rest"), &format!("#!/bin/sh\necho rest >> '{}'\n", rested.display()));
    write_script(&bin.join("pw-record"), &format!("#!/bin/sh\necho listens >> '{}'\nexec sleep 100\n", listened.display()));
    write_script(&bin.join("ask"), "#!/bin/sh\necho 'Heard: \"is it done?\"'\necho It is done.\n");
    // it speaks for as long as the test wants
    let (talking, speaks) = (talks.join("speaking.pid"), comp.dir.join("speaks"));
    std::fs::write(&speaks, "").unwrap();
    let until_told = format!("while [ -e '{}' ]; do sleep 0.1; done", speaks.display());
    write_script(&bin.join("speak"), &format!("#!/bin/sh\necho $$ > '{0}'\ncat > /dev/null\n{until_told}\nrm '{0}'\n", talking.display()));
    let file: String = ["ask", "speak", "rest"].iter().map(|p| format!("{p} = {}\n", bin.join(p).display())).collect();
    std::fs::write(addons.join("stand-in.conf"), format!("kind = assistant\nname = Stand-in\nruntime = stand-in\n{file}")).unwrap();
    let path = format!("{}:/usr/bin", bin.display());
    let env = [
        ("YGGDRASIL_A11Y", "off"),
        ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
        ("PATH", path.as_str()),
        ("YGGDRASIL_PANEL_ADDONS", addons.to_str().unwrap()),
    ];
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 2 * LONG, "the bar", |c| layer(&c.layers(), "yggdrasil-panel").is_some_and(|x| x.size.0 > 0));
    let deadline = Instant::now() + Duration::from_secs(LONG);
    while !bus.has("org.yggdrasil.Panel") {
        assert!(Instant::now() < deadline, "the panel's bus name: {}", p.log());
        std::thread::sleep(Duration::from_millis(50));
    }

    let lines = |f: &Path| std::fs::read_to_string(f).unwrap_or_default().lines().count();
    let times = || lines(&rested);
    let still = |n: usize, what: &str| {
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(times(), n, "{what}");
    };
    let runs = |pid: u32| {
        let dir = comp.dir.join("proc").join(pid.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cmdline"), b"gamescope\0-f\0").unwrap();
    };
    let ends = |pid: u32| std::fs::remove_dir_all(comp.dir.join("proc").join(pid.to_string())).unwrap();
    // the talk key starts a conversation, and again ends it: the voice island comes and goes
    let tell = |method: &str| bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", method]).expect(method);
    let talk_key = |p: &mut App, shows: bool| {
        tell("AskPress");
        let what = if shows { "it listens" } else { "the conversation is over" };
        wait_for(&comp, p, LONG, what, |c| layer(&c.layers(), "yggdrasil-voice").is_some() == shows);
    };
    let mut c = comp.connect();
    let mut kept = vec![];
    let mut window = |name: &str| {
        let w = c.window(name, name);
        c.draw(&w, (300, 200), BLUE);
        kept.push(w);
    };

    window("test.editor");
    talk_key(&mut p, true);
    // a screen that comes or goes meanwhile: the panel makes its surfaces anew, the island too
    for (word, bars) in [("add HEADLESS-2 800x600", 2), ("remove HEADLESS-2", 1)] {
        comp.must(&format!("virtual-output {word}"));
        wait_for(&comp, &mut p, LONG, word, |c| c.layers().iter().filter(|l| l.namespace == "yggdrasil-panel").count() == bars);
        wait_for(&comp, &mut p, LONG, "the island is still there", |c| layer(&c.layers(), "yggdrasil-voice").is_some());
    }
    talk_key(&mut p, false);
    still(0, "no game: neither a window nor a conversation");
    runs(4242);
    still(0, "a game's process alone, before it has a window");
    window("test.game");
    wait_for(&comp, &mut p, LONG, "the game begins", |_| times() == 1);
    window("test.launcher");
    still(1, "another window during the game");
    // a question given up
    talk_key(&mut p, true);
    talk_key(&mut p, false);
    wait_for(&comp, &mut p, LONG, "a conversation during the game is over", |_| times() == 2);
    // one that is answered aloud, after which it listens again by itself
    let before = lines(&listened);
    talk_key(&mut p, true);
    tell("Ask");
    wait_for(&comp, &mut p, LONG, "the answer is said", |_| talking.exists());
    // (a panel that did not come to look while it spoke gives it 45 s to begin)
    std::thread::sleep(Duration::from_secs(1));
    std::fs::remove_file(&speaks).unwrap();
    wait_for(&comp, &mut p, 2 * LONG, "it listens again", |_| lines(&listened) == before + 2);
    still(2, "between two questions of a conversation");
    talk_key(&mut p, false);
    wait_for(&comp, &mut p, LONG, "the longer conversation is over", |_| times() == 3);
    ends(4242);
    runs(4300);
    window("test.next");
    wait_for(&comp, &mut p, LONG, "the next game begins", |_| times() == 4);
    ends(4300);
    window("test.after");
    talk_key(&mut p, true);
    talk_key(&mut p, false);
    still(4, "the games are over");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// How long a test waits, in seconds, for what a crowded computer may take long for. How quick it was is compared with something else.
const LONG: u64 = 30;

/// How often this thread (its folder in /proc) woke so far: its voluntary context switches.
fn switches(thread: &Path) -> u64 {
    let st = std::fs::read_to_string(thread.join("status")).unwrap_or_default();
    st.lines().find_map(|l| l.strip_prefix("voluntary_ctxt_switches:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

/// How often the panel's event loop, its main thread, woke over `ms`.
fn wakeups(p: &App, ms: u64) -> u64 {
    let main = format!("/proc/{0}/task/{0}", p.child.id());
    let read = || switches(Path::new(&main));
    let before = read();
    std::thread::sleep(Duration::from_millis(ms));
    read() - before
}

/// `wakeups` of a panel that has little or nothing to do. On a busy computer something from before (the wallpaper of its start, made on another
/// thread) can still come in while it is counted, so more than `most` is counted again, twice; one that ticks has too many each time.
fn at_rest(p: &App, ms: u64, most: u64) -> u64 {
    (0..2).map(|_| wakeups(p, ms)).find(|n| *n <= most).unwrap_or_else(|| wakeups(p, ms))
}

/// The time the panel's event loop has been at work (its main thread's user and system time), in milliseconds.
fn busy_ms(p: &App) -> u64 {
    let pid = p.child.id();
    let st = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/stat")).unwrap_or_default();
    // after the name: state, ppid, ... utime is the 12th field and stime the 13th (clock ticks, 100 a second)
    let f: Vec<&str> = st.rsplit_once(')').map(|(_, r)| r.split_whitespace().collect()).unwrap_or_default();
    let tick = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    (tick(11) + tick(12)) * 10
}

/// The panel's short timers run only while what they are for goes on: idle it does not tick; the clock ticks every second only
/// while the calendar shows seconds; a held key repeats in the start menu and stops when let go; resting on a dock app lists its
/// windows and the list goes when the pointer leaves; over a full-screen window the dock comes back when the pointer is pushed
/// against the edge (the pointer is looked at every 100 ms then, and not once the window is no longer full screen).
#[test]
fn the_panel_ticks_only_while_something_goes_on() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "the panel's timers");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let bus = Bus::start(&comp.dir);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    wait_for(&comp, &mut p, 60, "the bar and the dock", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !bus.has("org.yggdrasil.Panel") {
        assert!(Instant::now() < deadline, "the panel's bus name: {}", p.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let call = |m: &str| bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel", m]).expect(m);
    // a quiet panel: the clock's minute at most, nothing that ticks (it was ~36 a second)
    std::thread::sleep(Duration::from_secs(2));
    let idle = at_rest(&p, 3000, 6);
    assert!(idle <= 6, "idle: {idle} wake-ups in 3 s");

    // the calendar shows seconds: the clock ticks every second while it is open, and back to the minute once it closes
    call("ToggleCalendar");
    comp.wait(10, "the calendar", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    let open = wakeups(&p, 3000);
    assert!((3..=40).contains(&open), "the calendar open: {open} wake-ups in 3 s");
    call("ToggleCalendar");
    comp.wait(10, "the calendar closed", |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    std::thread::sleep(Duration::from_millis(300));
    let closed = at_rest(&p, 3000, 6);
    assert!(closed <= 6, "the calendar closed: {closed} wake-ups in 3 s");

    // resting on a dock app lists its windows; leaving the list closes it, and nothing ticks after
    let before = layer(&comp.layers(), "yggdrasil-dock").unwrap().size.0;
    let mut c = comp.connect();
    let w = c.window("test.viewer", "Viewer");
    c.draw(&w, (400, 300), BLUE);
    wait_for(&comp, &mut p, 10, "the window's icon in the dock", |c| {
        layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 == before + (d.size.1 - 24) + 10 + LINE)
    });
    std::thread::sleep(Duration::from_millis(300));
    let dock = layer(&comp.layers(), "yggdrasil-dock").cloned().unwrap();
    // its slot (the dock may hold apps of the computer's own besides): the one whose resting opens a list
    let icon = dock.size.1 - 24;
    let slots = (dock.size.0 - 28 + 10) / (icon + 10);
    let y = dock.at.1 + 9 + icon / 2;
    let found = (0..slots).rev().any(|i| {
        let x = dock.at.0 + 14 + i * (icon + 10) + icon / 2;
        comp.must(&format!("pointer {} {y}", x - 3));
        comp.must(&format!("pointer {x} {y}"));
        let deadline = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < deadline {
            if layer(&comp.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    });
    assert!(found, "a window list after resting on the window's icon: {}", p.log());
    comp.must("pointer 800 120");
    wait_for(&comp, &mut p, 3, "the window list gone once the pointer left", |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    std::thread::sleep(Duration::from_millis(300));
    let left = at_rest(&p, 2000, 6);
    assert!(left <= 6, "after the window list: {left} wake-ups in 2 s");

    // full screen: the dock steps aside, and the pointer is followed (every 100 ms) for the edge that brings it back
    w.toplevel.set_fullscreen(None);
    c.roundtrip();
    let _ = settle(&comp, &mut c, &w, "test.viewer", BLUE);
    wait_for(&comp, &mut p, 5, "the dock away over the full-screen window", |c| {
        layer(&c.layers(), "yggdrasil-dock").is_none_or(|d| d.size.0 == 0)
    });
    let peeking = wakeups(&p, 2000);
    assert!(peeking >= 10, "full screen: {peeking} wake-ups in 2 s");
    comp.must("pointer 800 899");
    wait_for(&comp, &mut p, 3, "the dock back at the edge", |c| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0));
    comp.must("pointer 800 300");
    wait_for(&comp, &mut p, 3, "the dock away again", |c| layer(&c.layers(), "yggdrasil-dock").is_none_or(|d| d.size.0 == 0));
    w.toplevel.unset_fullscreen();
    c.roundtrip();
    let _ = settle(&comp, &mut c, &w, "test.viewer", BLUE);
    wait_for(&comp, &mut p, 5, "the dock back", |c| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0));
    std::thread::sleep(Duration::from_millis(300));
    let after = at_rest(&p, 2000, 6);
    assert!(after <= 6, "no longer full screen: {after} wake-ups in 2 s");
    // a key held in the start menu repeats, and the repeat stops when it is let go
    call("ToggleStart");
    comp.wait(10, "the start menu with the keyboard", |c| c.focus().starts_with("layer\tyggdrasil-popup\t"));
    std::thread::sleep(Duration::from_millis(300));
    comp.must("key-down a");
    // (a debug build may be at work the whole time, and so never wait: its time at work counts too)
    let busy0 = busy_ms(&p);
    let held = wakeups(&p, 1500);
    let busy = busy_ms(&p) - busy0;
    comp.must("key-up a");
    assert!(held >= 10 || busy >= 300, "a held key: {held} wake-ups, {busy} ms busy in 1.5 s");
    std::thread::sleep(Duration::from_millis(300));
    let let_go = at_rest(&p, 2000, 6);
    assert!(let_go <= 6, "the key let go: {let_go} wake-ups in 2 s");
    call("ToggleStart");
    comp.wait(10, "the start menu closed", |c| layer(&c.layers(), "yggdrasil-popup").is_none());

    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// The stand-in tile once it has been given a size other than `old` (the compositor lays the tiles out again after a change of
/// the free room), drawn at it.
fn retiled(comp: &Compositor, c: &mut Client, w: &Window, old: (i32, i32)) -> WinInfo {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        c.roundtrip();
        if c.state.wins[w.index].size != old {
            return settle(comp, c, w, "test.viewer", BLUE);
        }
        assert!(Instant::now() < deadline, "the tile kept its size {old:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The macOS-style layout's dock with Auto-hide (`dock_autohide` in panel.conf): it reserves no room, so a tiled window grows to
/// the screen's bottom edge, and only a strip along the edge is left; the pointer at the edge brings the dock out over the
/// windows (the tile stays), and away it goes again once the pointer has left; nothing ticks while it is away. Switched off again,
/// the dock reserves its room and the tile shrinks back above it.
#[test]
fn the_dock_auto_hides_and_the_tiles_follow() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "the dock's auto-hide");
    let comp = Compositor::start_with(&["--size", "1600x900"], |dir| {
        let conf = dir.join("home/.config/yggdrasil");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(conf.join("panel.conf"), "reduce_motion = yes\n").unwrap();
        std::fs::write(conf.join("dock"), NOTHING_PINNED).unwrap();
        std::fs::write(conf.join("workspaces.conf"), "default = tiling\n").unwrap();
    });
    let bus = Bus::start(&comp.dir);
    let mut p = App::start(&comp, &panel, Some(&bus), &[("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    let conf = comp.dir.join("home/.config/yggdrasil/panel.conf");
    let dock = |c: &Compositor| layer(&c.layers(), "yggdrasil-dock").filter(|d| d.size.0 > 0).cloned();
    wait_for(&comp, &mut p, 60, "the bar and the dock", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
    });
    let mut c = comp.connect();
    let w = c.window("test.viewer", "Viewer");
    c.draw(&w, (400, 300), BLUE);
    let shown = settle(&comp, &mut c, &w, "test.viewer", BLUE);
    assert!(shown.has("tiled"), "the workspace tiles: {shown:?}");
    let room = free_of(&comp);
    assert!(room.1 + room.3 < 900, "the dock reserves its room: {room:?}");
    assert!(shown.at.1 + shown.size.1 <= room.1 + room.3, "the tile stops above the dock: {shown:?} {room:?}");
    let top = room.1;

    // auto-hide on: the room reaches the screen's bottom edge, the dock is away and a strip along the edge waits for the pointer
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, format!("{text}dock_autohide = yes\n")).unwrap();
    wait_for(&comp, &mut p, 5, "the dock hidden", |c| {
        dock(c).is_none() && layer(&c.layers(), "yggdrasil-dock-edge").is_some_and(|l| (l.at, l.size) == ((0, 899), (1600, 1)))
    });
    assert_eq!(free_of(&comp), (0, top, 1600, 900 - top), "an auto-hidden dock reserves nothing");
    let grown = retiled(&comp, &mut c, &w, shown.size);
    assert!(grown.size.1 > shown.size.1 && grown.at.1 + grown.size.1 > shown.at.1 + shown.size.1, "the tile grew: {shown:?} {grown:?}");
    assert!(grown.at.1 + grown.size.1 <= 900, "and stays on the screen: {grown:?}");
    std::thread::sleep(Duration::from_millis(500));
    let hidden = at_rest(&p, 3000, 6);
    assert!(hidden <= 6, "the dock hidden: {hidden} wake-ups in 3 s");

    // the pointer at the bottom edge brings the dock out over the windows; the tile stays; it goes once the pointer has left
    comp.must("pointer 800 300");
    comp.must("pointer 800 899");
    wait_for(&comp, &mut p, 3, "the dock out at the edge", |c| dock(c).is_some());
    assert_eq!(free_of(&comp), (0, top, 1600, 900 - top), "out, over the windows");
    assert_eq!(comp.window("test.viewer").map(|i| i.size), Some(grown.size), "the tile stays as it is");
    comp.must("pointer 800 850");
    std::thread::sleep(Duration::from_millis(700));
    assert!(dock(&comp).is_some(), "it stays while the pointer is on it");
    comp.must("pointer 800 300");
    wait_for(&comp, &mut p, 3, "the dock away again", |c| dock(c).is_none() && layer(&c.layers(), "yggdrasil-dock-edge").is_some());

    // auto-hide off: the dock keeps its room again and the tile shrinks back above it
    std::fs::write(&conf, &text).unwrap();
    wait_for(&comp, &mut p, 5, "the dock shown again", |c| dock(c).is_some() && layer(&c.layers(), "yggdrasil-dock-edge").is_none());
    assert_eq!(free_of(&comp), room, "the dock reserves its room again");
    let back = retiled(&comp, &mut c, &w, grown.size);
    assert_eq!(back.size, shown.size, "the tile is back above the dock");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// Stand-ins for the programs yggdrasil-logout runs, the only ones on its PATH: each writes down how it was called.
fn logout_stand_ins(comp: &Compositor) -> (PathBuf, PathBuf) {
    let bin = comp.dir.join("stand-ins");
    std::fs::create_dir_all(&bin).unwrap();
    let log = comp.dir.join("calls");
    for t in ["systemd-cat", "notify-send", "loginctl", "systemctl"] {
        let p = bin.join(t);
        let l = log.display();
        write_script(
            &p,
            &format!("#!/bin/sh\nprintf '%s' '{t}' >> '{l}'\nfor a in \"$@\"; do printf ' [%s]' \"$a\" >> '{l}'; done\necho >> '{l}'\n"),
        );
    }
    (bin, log)
}

fn start_logout(comp: &Compositor, bin: &Path, path: &Path, arg: &str) -> Child {
    let mut cmd = Command::new(bin);
    cmd.env_clear()
        .env("PATH", path)
        .env("HOME", comp.dir.join("home"))
        .env("XDG_RUNTIME_DIR", comp.dir.join("run"))
        .env("WAYLAND_DISPLAY", comp.wayland.file_name().unwrap())
        // (none: what the last update left on this computer is no matter of a test's)
        .env("YGGDRASIL_HOLD_NOTE", comp.dir.join("no-note"))
        .arg(arg)
        .stdin(Stdio::null());
    dies_with_test(&mut cmd).spawn().expect("yggdrasil-logout starts")
}

#[test]
fn logout_closes_every_window_then_ends_the_session() {
    let Some(logout) = program("YGGDRASIL_TEST_LOGOUT") else { return };
    let _l = limit(60, "logout");
    let mut comp = Compositor::start(&["--size", "1280x720"]);
    let (path, calls) = logout_stand_ins(&comp);
    let mut c = comp.connect();
    let a = c.window("test.editor", "notes.txt - Editor");
    c.draw(&a, (400, 300), BLUE);
    let b = c.window("test.player", "Player");
    c.draw(&b, (400, 300), BLUE);
    let mut child = start_logout(&comp, &logout, &path, "poweroff");
    // each program closes when asked (as one with nothing to save does)
    let mut open = vec![a, b];
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        // (the compositor ends with the session: a closed connection is no failure here)
        let _ = c.queue.roundtrip(&mut c.state);
        open.retain(|w| {
            let asked = c.state.wins[w.index].close_asked;
            if asked {
                w.toplevel.destroy();
                w.xdg.destroy();
                w.surface.destroy();
            }
            !asked
        });
        let _ = c.conn.flush();
        if let Ok(Some(st)) = child.try_wait() {
            break st;
        }
        assert!(Instant::now() < deadline, "yggdrasil-logout ends");
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(status.code(), Some(0));
    assert!(open.is_empty(), "every window was asked to close");
    assert_eq!(
        std::fs::read_to_string(&calls).unwrap(),
        "systemd-cat [-t] [yggdrasil-session] [echo] [poweroff: every window closed]\n",
        "nothing else is run"
    );
    assert_eq!(std::fs::read_to_string(comp.dir.join("run/yggdrasil-after-session")).unwrap(), "poweroff\n");
    let deadline = Instant::now() + Duration::from_secs(10);
    while comp.child.try_wait().ok().flatten().is_none() {
        assert!(Instant::now() < deadline, "the compositor ends with the session");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn logout_with_a_window_that_stays_locks_instead() {
    let Some(logout) = program("YGGDRASIL_TEST_LOGOUT") else { return };
    let _l = limit(60, "logout, a window stays");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let (path, calls) = logout_stand_ins(&comp);
    let mut c = comp.connect();
    let a = c.window("test.editor", "notes.txt - Editor");
    c.draw(&a, (400, 300), BLUE);
    let mut child = start_logout(&comp, &logout, &path, "logout");
    let st = child.wait().unwrap();
    assert_eq!(st.code(), Some(1));
    c.roundtrip();
    assert!(c.state.wins[a.index].close_asked, "it was asked");
    let log = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(
        log,
        "systemd-cat [-t] [yggdrasil-session] [echo] [logout stopped: still open: notes.txt - Editor]\n\
         notify-send [-a] [Desktop] [-u] [critical] [-i] [dialog-warning] [--] [Couldn't log out] [Still open: notes.txt - Editor. Check for unsaved work, close any open windows, and try again. Your screen was locked in the meantime.]\n\
         loginctl [lock-session]\n"
    );
    assert!(comp.window("test.editor").is_some(), "the session goes on");
}

/// A program of another repository: skipped when not named, even where every program of this one is required.
fn other_program(var: &str) -> Option<PathBuf> {
    match std::env::var_os(var).map(PathBuf::from) {
        Some(p) if p.is_file() => Some(p),
        Some(p) => panic!("{var}={}: no such program", p.display()),
        None => {
            eprintln!("skipped: {var} is not set");
            None
        }
    }
}

#[test]
fn the_argus_app_opens_reaches_the_fake_flipper_and_closes() {
    let (Some(argus), Some(fake)) = (other_program("YGGDRASIL_TEST_ARGUS_APP"), other_program("YGGDRASIL_TEST_FLIPPER_FAKE")) else {
        return;
    };
    let _l = limit(240, "argus-app");
    let comp = Compositor::start(&["--size", "1600x900"]);
    // the only Flipper is the fake on a socket of the test's own; it serves one session and writes what it was asked
    let sock = comp.dir.join("flipper.sock");
    let requests = comp.dir.join("flipper-requests.txt");
    let mut f = Command::new(&fake);
    f.arg("--socket")
        .arg(&sock)
        .arg("--sessions")
        .arg("1")
        .arg("--requests")
        .arg(&requests)
        .env_clear()
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut fake_child = dies_with_test(&mut f).spawn().expect("flipper-fake starts");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "the fake Flipper listens");
        std::thread::sleep(Duration::from_millis(20));
    }
    // its settings: no update check (there is no network here anyway), nothing else of the user's
    let config = comp.dir.join("argus-config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("argus-app.conf"), "check_updates = false\n").unwrap();
    // drawn in software as Settings; a library the image lacks (SQLite) may come from YGGDRASIL_TEST_ARGUS_LIB
    let lib = std::env::var("YGGDRASIL_TEST_ARGUS_LIB").unwrap_or_default();
    let mut soft = vec![
        ("LIBGL_ALWAYS_SOFTWARE", "1"),
        ("__EGL_VENDOR_LIBRARY_FILENAMES", "/usr/share/glvnd/egl_vendor.d/50_mesa.json"),
        ("WGPU_BACKEND", "gl"),
    ];
    if !lib.is_empty() {
        soft.push(("LD_LIBRARY_PATH", lib.as_str()));
    }
    let args = ["--socket", sock.to_str().unwrap(), "--config-dir", config.to_str().unwrap(), "--update-server", "https://127.0.0.1:9"];
    let mut app = App::start_with(&comp, &argus, None, &soft, &args);
    wait_for(&comp, &mut app, 120, "the Argus window, drawn", |c| c.window("argus-app").is_some_and(|w| w.size.0 > 0));
    let info = comp.window("argus-app").unwrap();
    assert_eq!(info.title, "Argus");
    assert_eq!(info.size, (860, 500), "qFlipper's window size");
    // connected to the fake, drawn (many colours), then closed with the session's Super+Q
    std::thread::sleep(Duration::from_millis(2500));
    let pic = comp.screenshot("HEADLESS-1");
    let mut colours = std::collections::HashSet::new();
    for y in (info.at.1..info.at.1 + 500).step_by(5) {
        for x in (info.at.0..info.at.0 + 860).step_by(5) {
            colours.insert(pic.at(x as usize, y as usize));
        }
    }
    assert!(colours.len() > 8, "Argus drew its window ({} colours)", colours.len());
    comp.must("key super+q");
    assert_eq!(app.wait_exit(30), Some(0), "argus-app ends when its window is closed: {}", app.log());
    // the fake's session ended with the app: what the app asked for, read only
    let deadline = Instant::now() + Duration::from_secs(10);
    while fake_child.try_wait().ok().flatten().is_none() {
        assert!(Instant::now() < deadline, "the fake Flipper's session ends with the app");
        std::thread::sleep(Duration::from_millis(50));
    }
    let asked = std::fs::read_to_string(&requests).unwrap();
    for r in ["SystemProtobufVersionRequest", "PropertyGetRequest", "GuiStartScreenStreamRequest"] {
        assert!(asked.contains(r), "the app asked for {r}: {asked}");
    }
    for w in ["StorageWriteRequest", "StorageDeleteRequest", "SystemRebootRequest", "SystemUpdateRequest", "SystemFactoryResetRequest"] {
        assert!(!asked.contains(w), "nothing changed the fake: {asked}");
    }
}

/// Writes an executable script with `install -m 755`, a program of its own, so that no thread of this test process ever holds
/// it open for writing: another test's program started meanwhile would inherit that handle until its exec, and running the
/// script then fails with "Text file busy" (ETXTBSY).
fn write_script(path: &std::path::Path, text: &str) {
    let src = path.with_extension("script-text");
    std::fs::write(&src, text).unwrap();
    let ok = std::process::Command::new("install").args(["-m", "755"]).arg(&src).arg(path).status().is_ok_and(|s| s.success());
    let _ = std::fs::remove_file(&src);
    assert!(ok, "install could not write {}", path.display());
}

// ------------------------------------------------------------------ the Windows-style layout (YGG-20)

/// The panel's taskbar, once drawn.
fn taskbar(comp: &Compositor) -> Option<LayerInfo> {
    layer(&comp.layers(), "yggdrasil-taskbar").filter(|l| l.size.0 > 0).cloned()
}

/// The compositor's free room on HEADLESS-1: (x, y, width, height).
fn free_of(comp: &Compositor) -> (i32, i32, i32, i32) {
    let line = comp.must("free").into_iter().find(|l| l.starts_with("HEADLESS-1\t")).expect("the output's free room");
    let p: Vec<&str> = line.split('\t').collect();
    let (at, size) = (pair(p[1], ','), pair(p[2], 'x'));
    (at.0, at.1, size.0, size.1)
}

/// The last app is taken off the dock with its menu: only the Trash stays there, also when the panel is started again, on a
/// computer with a default list too (YGG-618: the default apps came back).
#[test]
fn a_dock_emptied_by_hand_stays_empty() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "the last app off the dock");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let bus = Bus::start(&comp.dir);
    let home = comp.dir.join("home");
    let apps = home.join(".local/share/applications");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(apps.join("ygg-test-app.desktop"), "[Desktop Entry]\nType=Application\nName=App\nExec=true\n").unwrap();
    let list = home.join(".config/yggdrasil/dock");
    std::fs::write(&list, "ygg-test-app\n").unwrap();
    let env = [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil")];
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    // this many icons, the Trash among them
    let holds = |c: &Compositor, n: i32| {
        layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 == 28 + n * (d.size.1 - 24) + (n - 1) * (10 + LINE))
    };
    wait_for(&comp, &mut p, LONG, "the dock with the app", |c| holds(c, 2));
    let dock = layer(&comp.layers(), "yggdrasil-dock").cloned().unwrap();
    let half = (dock.size.1 - 24) / 2;
    let x = dock.at.0 + 14 + half;
    comp.must(&format!("pointer {x} {}", dock.at.1 + 9 + half));
    comp.must("click right");
    let menu = |c: &Compositor| layer(&c.layers(), "yggdrasil-popup").filter(|l| l.size.0 > 0).cloned();
    wait_for(&comp, &mut p, LONG, "the app's menu", |c| menu(c).is_some());
    // its last entry, Remove from dock: the rows are 30 px high, 6 px inside the card, which hangs 4 px above the surface's end
    let m = menu(&comp).unwrap();
    comp.must(&format!("pointer {x} {}", m.at.1 + m.size.1 - 25));
    comp.must("click left");
    wait_for(&comp, &mut p, LONG, "the dock without the app", |c| holds(c, 1));
    // stopped the moment it is to be seen: the panel writes the list before it goes
    unsafe { libc::kill(p.child.id() as i32, libc::SIGTERM) };
    p.wait_exit(LONG);
    assert!(!p.running(), "the panel stops: {}", p.log());
    assert_eq!(std::fs::read_to_string(&list).unwrap(), "# empty on purpose: no app is pinned\n", "{}", p.log());
    comp.wait(LONG, "the panel gone", |c| layer(&c.layers(), "yggdrasil-dock").is_none());
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, LONG, "the dock at the next start", |c| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0));
    assert!(holds(&comp, 1), "{:?}", comp.layers());
}

/// Settings > Appearance > Layout, Windows-style: no top bar and no dock, one taskbar along the main display's bottom that
/// reserves its height. Unlocked, a drag from its empty part to another edge shows the drop preview there and moves it there on
/// release, and the edge is remembered; its menu (a right click on its empty part) moves it too and locks it; locked, a drag
/// does nothing. Over a full-screen window it steps aside without the dock's look at the pointer, and idle it does not tick.
/// Auto-hidden it reserves nothing and is away until the pointer reaches its edge, nothing ticking meanwhile, and goes again once
/// the pointer has left. Back to the macOS-style layout the bar and the dock come back, and the taskbar comes back on its edge
/// after.
#[test]
fn the_windows_layout_has_one_taskbar_that_moves_to_any_edge() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "the taskbar");
    let comp = Compositor::start_with(&["--size", "1600x900"], |dir| {
        let conf = dir.join("home/.config/yggdrasil/panel.conf");
        std::fs::write(conf, "reduce_motion = yes\nlayout = windows\ntaskbar_locked = no\n").unwrap();
        std::fs::write(dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    });
    let bus = Bus::start(&comp.dir);
    // no Task Manager on its PATH: the taskbar's menu has the same entries on every computer
    let bin = comp.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    if let Some(fc) = ["/usr/bin/fc-match", "/bin/fc-match"].iter().map(Path::new).find(|p| p.is_file()) {
        std::os::unix::fs::symlink(fc, bin.join("fc-match")).unwrap();
    }
    let path = bin.display().to_string();
    let env = [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("PATH", path.as_str())];
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    let conf = comp.dir.join("home/.config/yggdrasil/panel.conf");
    let saved = |key: &str| std::fs::read_to_string(&conf).unwrap_or_default().lines().any(|l| l.replace(' ', "") == key);
    // (written beside everything else: a moment after it is to be seen)
    let remembered = |c: &Compositor, key: &str| c.wait(LONG, key, |_| saved(key));

    wait_for(&comp, &mut p, 60, "the taskbar", |c| taskbar(c).is_some());
    let bar = taskbar(&comp).unwrap();
    assert_eq!((bar.at, bar.size), ((0, 852), (1600, 48)), "along the bottom: {bar:?}");
    let layers = comp.layers();
    assert!(layer(&layers, "yggdrasil-panel").is_none() && layer(&layers, "yggdrasil-dock").is_none(), "no bar, no dock: {layers:?}");
    assert_eq!(free_of(&comp), (0, 0, 1600, 852), "windows stop at the taskbar");
    std::thread::sleep(Duration::from_secs(2));
    let idle = at_rest(&p, 3000, 6);
    assert!(idle <= 6, "the taskbar idle: {idle} wake-ups in 3 s");

    // dragged from its empty part toward the left edge: the preview there, and the taskbar there once let go
    comp.must("pointer 300 876");
    comp.must("press left");
    for (x, y) in [(300, 860), (250, 700), (120, 500), (30, 450)] {
        comp.must(&format!("pointer {x} {y}"));
        std::thread::sleep(Duration::from_millis(30));
    }
    wait_for(&comp, &mut p, 5, "the drop preview on the left edge", |c| {
        layer(&c.layers(), "yggdrasil-taskbar-drop").is_some_and(|l| (l.at, l.size) == ((0, 0), (64, 900)))
    });
    comp.must("release left");
    wait_for(&comp, &mut p, 5, "the taskbar on the left edge", |c| taskbar(c).is_some_and(|b| (b.at, b.size) == ((0, 0), (64, 900))));
    assert!(layer(&comp.layers(), "yggdrasil-taskbar-drop").is_none(), "the preview goes with the drop");
    assert_eq!(free_of(&comp), (64, 0, 1536, 900));
    remembered(&comp, "taskbar_edge=left");

    // its menu, from its empty part above the start button: Taskbar settings, Left, Top, Right, Bottom, Lock the taskbar (30 px
    // rows from 6 px into the card, the card 10 px beside the taskbar and centred on the click); "Top" moves it to the top
    comp.must("pointer 32 150");
    comp.must("click right");
    wait_for(&comp, &mut p, 5, "the taskbar's menu", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    let card_y = 150 - (6 * 30 + 12) / 2;
    comp.must(&format!("pointer 174 {}", card_y + 6 + 2 * 30 + 15));
    comp.must("click left");
    wait_for(&comp, &mut p, 5, "the taskbar at the top", |c| taskbar(c).is_some_and(|b| (b.at, b.size) == ((0, 0), (1600, 48))));
    assert_eq!(free_of(&comp), (0, 48, 1600, 852));
    remembered(&comp, "taskbar_edge=top");

    // locked from its menu (the last entry, 10 px under the taskbar): a drag no longer moves it
    comp.must("pointer 300 24");
    comp.must("click right");
    wait_for(&comp, &mut p, 5, "the taskbar's menu again", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    comp.must(&format!("pointer 300 {}", 48 + 10 + 6 + 5 * 30 + 15));
    comp.must("click left");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !saved("taskbar_locked=yes") {
        assert!(Instant::now() < deadline, "locked: {}", std::fs::read_to_string(&conf).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(50));
    }
    // the panel saves the setting before its menu's surface goes (with its next frame)
    wait_for(&comp, &mut p, 5, "the menu closed", |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    comp.must("pointer 300 24");
    comp.must("press left");
    for (x, y) in [(300, 60), (300, 400), (300, 880)] {
        comp.must(&format!("pointer {x} {y}"));
        std::thread::sleep(Duration::from_millis(30));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(layer(&comp.layers(), "yggdrasil-taskbar-drop").is_none(), "no preview while locked");
    comp.must("release left");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(taskbar(&comp).map(|b| b.at), Some((0, 0)), "still at the top");

    // an app's button, and resting on it lists its windows (beside the taskbar); leaving closes the list, and nothing ticks after
    let mut c = comp.connect();
    let w = c.window("test.viewer", "Viewer");
    c.draw(&w, (400, 300), BLUE);
    let _ = settle(&comp, &mut c, &w, "test.viewer", BLUE);
    std::thread::sleep(Duration::from_millis(500));
    // centred: the start button and the app's button (40 px each, 4 apart) in the middle
    let app_x = (1600 - 84) / 2 + 44 + 20;
    comp.must(&format!("pointer {} 24", app_x - 3));
    comp.must(&format!("pointer {app_x} 24"));
    wait_for(&comp, &mut p, 3, "the window list under the app's button", |c| {
        layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0 && l.at.1 == 48)
    });
    comp.must("pointer 800 600");
    wait_for(&comp, &mut p, 3, "the window list gone", |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    std::thread::sleep(Duration::from_millis(300));
    let after = at_rest(&p, 2000, 6);
    assert!(after <= 6, "after the window list: {after} wake-ups in 2 s");

    // another window comes, and the buttons in the middle make room for its own: under the pointer, which has not moved, is that
    // one now, and the press is for it (the window with the keyboard is minimized)
    comp.must(&format!("pointer {} 24", app_x + 13));
    let beside_start = || {
        let pic = comp.screenshot("HEADLESS-1");
        (738..756).map(|x| pic.at(x, 24)).collect::<Vec<_>>()
    };
    let empty = beside_start();
    let other = c.window("test.other", "Other");
    c.draw(&other, (400, 300), RED);
    let _ = settle(&comp, &mut c, &other, "test.other", RED);
    wait_for(&comp, &mut p, 5, "the start button further left", |_| beside_start() != empty);
    comp.must("click");
    wait_for(&comp, &mut p, 5, "the other one minimized", |c| c.window("test.other").is_some_and(|w| w.has("minimized")));
    comp.must("pointer 800 600");
    other.toplevel.destroy();
    other.xdg.destroy();
    other.surface.destroy();
    c.roundtrip();

    // full screen: the taskbar steps aside and nothing looks at the pointer meanwhile (the dock's peek is not the taskbar's)
    w.toplevel.set_fullscreen(None);
    c.roundtrip();
    let _ = settle(&comp, &mut c, &w, "test.viewer", BLUE);
    wait_for(&comp, &mut p, 5, "the taskbar away over the full-screen window", |c| taskbar(c).is_none());
    std::thread::sleep(Duration::from_millis(300));
    let covered = at_rest(&p, 2000, 6);
    assert!(covered <= 6, "full screen: {covered} wake-ups in 2 s");
    w.toplevel.unset_fullscreen();
    c.roundtrip();
    let _ = settle(&comp, &mut c, &w, "test.viewer", BLUE);
    wait_for(&comp, &mut p, 5, "the taskbar back", |c| taskbar(c).is_some());

    // auto-hidden: no room reserved and nothing on the screen but a strip along the edge; the pointer there brings the taskbar
    // out (over the windows), and it goes again once the pointer has left
    let text = std::fs::read_to_string(&conf).unwrap();
    std::fs::write(&conf, format!("{text}taskbar_autohide = yes\n")).unwrap();
    wait_for(&comp, &mut p, 5, "the taskbar hidden", |c| {
        taskbar(c).is_none() && layer(&c.layers(), "yggdrasil-taskbar-edge").is_some_and(|l| (l.at, l.size) == ((0, 0), (1600, 1)))
    });
    assert_eq!(free_of(&comp), (0, 0, 1600, 900), "an auto-hidden taskbar reserves nothing");
    std::thread::sleep(Duration::from_millis(500));
    let hidden = at_rest(&p, 3000, 6);
    assert!(hidden <= 6, "the taskbar hidden: {hidden} wake-ups in 3 s");
    comp.must("pointer 800 300");
    comp.must("pointer 800 0");
    wait_for(&comp, &mut p, 3, "the taskbar out at the edge", |c| taskbar(c).is_some_and(|b| b.at == (0, 0)));
    assert_eq!(free_of(&comp), (0, 0, 1600, 900), "out, over the windows");
    comp.must("pointer 800 30");
    std::thread::sleep(Duration::from_millis(700));
    assert!(taskbar(&comp).is_some(), "it stays while the pointer is on it");
    comp.must("pointer 800 500");
    wait_for(&comp, &mut p, 3, "the taskbar away again", |c| {
        taskbar(c).is_none() && layer(&c.layers(), "yggdrasil-taskbar-edge").is_some()
    });
    std::fs::write(&conf, &text).unwrap();
    wait_for(&comp, &mut p, 5, "the taskbar shown again", |c| taskbar(c).is_some());

    // the macOS-style layout: the bar and the dock again, no taskbar; and back, the taskbar on the edge it had
    std::fs::write(&conf, text.replace("layout = windows", "layout = macos")).unwrap();
    wait_for(&comp, &mut p, 10, "the bar and the dock back", |c| {
        let l = c.layers();
        ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
            && layer(&l, "yggdrasil-taskbar").is_none()
    });
    std::fs::write(&conf, text).unwrap();
    wait_for(&comp, &mut p, 10, "the taskbar back at the top", |c| {
        taskbar(c).is_some_and(|b| b.at == (0, 0) && b.size.0 == 1600) && layer(&c.layers(), "yggdrasil-panel").is_none()
    });
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// Quick settings (the Windows-style layout): the taskbar's status button opens it beside the taskbar with the made-up readings
/// of tests/screenshots/panel-fixture.json (what plays, Wi-Fi, Bluetooth, the brightness, the volume); the Wi-Fi tile's arrow
/// opens the Wi-Fi page (its switch on, in the accent), the back arrow the main page again, and Escape closes it. Its readings
/// tick only while it is open. The panel has a PATH of fc-match alone: nothing it runs reaches this computer.
#[test]
fn quick_settings_opens_beside_the_taskbar_with_its_pages() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "quick settings");
    let comp = Compositor::start_with(&["--size", "1600x900"], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), "calm = on\nlayout = windows\n").unwrap();
        std::fs::write(dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    });
    let bus = Bus::start(&comp.dir);
    let bin = comp.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    if let Some(fc) = ["/usr/bin/fc-match", "/bin/fc-match"].iter().map(Path::new).find(|p| p.is_file()) {
        std::os::unix::fs::symlink(fc, bin.join("fc-match")).unwrap();
    }
    let path = bin.display().to_string();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/screenshots/panel-fixture.json");
    let fixture = fixture.display().to_string();
    let env = [
        ("YGGDRASIL_A11Y", "off"),
        ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
        ("PATH", path.as_str()),
        ("YGGDRASIL_PANEL_FIXTURE", fixture.as_str()),
    ];
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the taskbar", |c| taskbar(c).is_some());
    std::thread::sleep(Duration::from_secs(1));
    let quick_open = |c: &Compositor| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0 && l.keyboard == "exclusive");

    // the status button, left of the clock at the right end. The clock is as wide as its longer line, the time or the date,
    // so the button moves with them. From the narrowest clock to the widest ("Wed May 12", in the CI's DejaVu Sans), 12 or 24
    // hours, the button always covers x 1452 to 1483; 1467 is the middle. 1490 missed on dates as wide as "Sat Dec 12".
    comp.must("pointer 1467 876");
    comp.must("click left");
    wait_for(&comp, &mut p, 5, "quick settings, with the keyboard", quick_open);
    // beside the right end of the taskbar: the card of what plays, then the flyout (tiles from 16 px in, the Wi-Fi tile first).
    // A busy computer takes seconds to draw a page, so each one is waited for, and the next click comes once it is there.
    let (tile, switch) = ((1262, 552), (1540, 584));
    let seen = |at: (usize, usize)| comp.screenshot("HEADLESS-1").at(at.0, at.1);
    let before = Cell::new(None);
    wait_for(&comp, &mut p, 20, "the Wi-Fi tile is on, in the accent", |_| {
        let now = seen(tile);
        now.2 > now.1.saturating_add(60) && before.replace(Some(now)) == Some(now)
    });
    let accent = before.get().unwrap();
    assert_ne!(seen(switch), accent, "no switch there on the main page");
    // (counted up to three times: a busy computer runs a tick late)
    assert!((0..3).any(|_| wakeups(&p, 3000) >= 3), "its readings while open: three times fewer than 3 wake-ups in 3 s");

    // the Wi-Fi tile's arrow: the Wi-Fi page, its switch on at the top right
    comp.must("pointer 1329 570");
    comp.must("click left");
    wait_for(&comp, &mut p, 20, "the Wi-Fi page's switch, on", |_| seen(switch) == accent);
    // back
    comp.must("pointer 1254 584");
    comp.must("click left");
    // off the tile (the pointer on it lights it)
    comp.must("pointer 900 300");
    wait_for(&comp, &mut p, 20, "the main page again", |_| seen(tile) == accent && seen(switch) != accent);

    comp.must("key Escape");
    wait_for(&comp, &mut p, 3, "quick settings closed", |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    std::thread::sleep(Duration::from_millis(1500));
    let closed = at_rest(&p, 3000, 6);
    assert!(closed <= 6, "closed: {closed} wake-ups in 3 s");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

/// The notification centre (the Windows-style layout): the taskbar's date and time button opens it beside the taskbar with the
/// keyboard, the calendar card at its foot with Focus (its button in the accent); it wakes nothing while open, as nothing on it
/// counts seconds. Focus turns Do not disturb on with its end in panel.conf (30 minutes, the length offered first); Escape
/// closes it, and a Focus running with it closed wakes nothing either. A Focus whose end comes while it is closed turns Do not
/// disturb off by itself at that moment (the clock's timer, not a poll), and the panel is idle after. A PATH of fc-match alone.
#[test]
fn the_notification_centre_opens_beside_the_taskbar_and_focus_ends_by_itself() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "the notification centre");
    // with a remark, a word and a key that the panel does not know: its saves leave them (YGG-625)
    let base = "# mine\nstart_theme = tiles-2\ndock_shape = round\nreduce_motion = yes\nlayout = windows\n";
    let comp = Compositor::start_with(&["--size", "1600x900"], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), base).unwrap();
        std::fs::write(dir.join("home/.config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
    });
    let bus = Bus::start(&comp.dir);
    let bin = comp.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    if let Some(fc) = ["/usr/bin/fc-match", "/bin/fc-match"].iter().map(Path::new).find(|p| p.is_file()) {
        std::os::unix::fs::symlink(fc, bin.join("fc-match")).unwrap();
    }
    let path = bin.display().to_string();
    let env = [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("PATH", path.as_str())];
    let mut p = App::start(&comp, &panel, Some(&bus), &env);
    wait_for(&comp, &mut p, 60, "the taskbar", |c| taskbar(c).is_some());
    std::thread::sleep(Duration::from_secs(1));
    let conf = comp.dir.join("home/.config/yggdrasil/panel.conf");
    let value = |key: &str| {
        std::fs::read_to_string(&conf)
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_string()))
    };
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let open = |c: &Compositor| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0 && l.keyboard == "exclusive");

    // the date and time button, at the right end
    comp.must("pointer 1560 876");
    comp.must("click left");
    wait_for(&comp, &mut p, 5, "the notification centre, with the keyboard", open);
    comp.must("pointer 900 300");
    std::thread::sleep(Duration::from_millis(1500));
    // above the taskbar at its right end: the calendar card's foot 10 px over it, the Focus button at its right
    let shot = comp.screenshot("HEADLESS-1");
    let focus = shot.at(1570, 813);
    assert!(focus.2 > focus.1 + 60, "the Focus button, in the accent: {focus:?}");
    let still = at_rest(&p, 3000, 6);
    assert!(still <= 6, "open, nothing counting: {still} wake-ups in 3 s");

    comp.must("pointer 1570 813");
    comp.must("click left");
    let deadline = Instant::now() + Duration::from_secs(5);
    while value("notify_dnd").as_deref() != Some("yes") {
        assert!(Instant::now() < deadline, "Focus turned Do not disturb on: {:?}", std::fs::read_to_string(&conf));
        std::thread::sleep(Duration::from_millis(100));
    }
    let until: u64 = value("notify_dnd_until").and_then(|v| v.parse().ok()).unwrap_or(0);
    let left = until.saturating_sub(now());
    assert!((29 * 60..=30 * 60).contains(&left), "its end 30 minutes on: {left} s");
    assert_eq!(std::fs::read_to_string(&conf).unwrap(), format!("{base}notify_dnd = yes\nnotify_dnd_until = {until}\n"));
    comp.must("key Escape");
    wait_for(&comp, &mut p, 3, "the notification centre closed", |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    std::thread::sleep(Duration::from_millis(1500));
    let running = at_rest(&p, 3000, 6);
    assert!(running <= 6, "closed with a Focus running: {running} wake-ups in 3 s");

    // a Focus ending in 3 s (as one started earlier, read back from panel.conf): off by itself then, idle after
    std::fs::write(&conf, format!("{base}notify_dnd = yes\nnotify_dnd_until = {}\n", now() + 3)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while value("notify_dnd").as_deref() != Some("no") {
        assert!(Instant::now() < deadline, "Do not disturb off at Focus's end: {:?}", std::fs::read_to_string(&conf));
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(value("notify_dnd_until").as_deref(), Some("0"), "the end forgotten");
    std::thread::sleep(Duration::from_millis(1500));
    let after = at_rest(&p, 3000, 6);
    assert!(after <= 6, "after Focus: {after} wake-ups in 3 s");
    assert!(p.running(), "the panel is still running: {}", p.log());
}

// ------------------------------------------------------------------ questions that wait for an answer (YGG-516)

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const ONE_SCREEN: &[&str] = &["--size", "1600x900"];
const SMALL_SCREEN: &[&str] = &["--size", "800x600"];
/// The panel grows no further with the text size than this, in percent (`ZOOM_MAX` in packages/panel/src/paint.rs).
const LARGEST: i32 = 175;
/// How long a pop-up stays by itself in the panel under test, and how long a question has to be in its place before a press
/// counts. A person has 7 s and half a second (the panel's own tests look at those): the tests need not wait that long.
const STAYS: Duration = Duration::from_millis(2500);
const SEEN: Duration = Duration::from_millis(100);

/// A pop-up: its card's top and height on the screen (some px are its round corners: 74 without buttons, 110 with), and the middle of
/// each of its buttons.
type Card = ((i32, i32), Vec<(i32, i32)>);

/// The panel with the settings `conf` (panel.conf). Of the computer it can run fc-match alone; the player of its sounds is a
/// stand-in that writes down what it plays.
struct Asked {
    p: App,
    eye: Eye,
    bus: Bus,
    comp: Compositor,
}

/// Looks at parts of the main screen, over and over: a copy of a part takes a moment, a whole screenshot, written and read again as
/// a PNG, most of a second on a busy computer. It lays a ground of one light colour over the wallpaper, which the panel's dark cards
/// show against (the panel draws no picture: that takes a debug build seconds).
struct Eye {
    client: RefCell<Client>,
    copier: ZwlrScreencopyManagerV1,
    ground: LayerSurf,
}

impl Eye {
    fn new(comp: &Compositor) -> Eye {
        let mut c = comp.connect();
        let copier = c.globals.bind(&c.qh, 1..=3, ()).expect("wlr-screencopy");
        let all = Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right;
        let ground = c.layer_with(0, Layer::Bottom, "test-ground", all, (0, 0), -1, KeyboardInteractivity::None);
        c.draw_layer(&ground, 0xff28_78c8);
        Eye { client: RefCell::new(c), copier, ground }
    }

    /// The screen has another size now.
    fn resized(&self, (w, h): (i32, i32)) {
        let mut c = self.client.borrow_mut();
        c.until("the ground's new size", |s| s.layer_configures[&self.ground.index].last() == Some(&(w as u32, h as u32)));
        c.draw_layer(&self.ground, 0xff28_78c8);
    }

    /// `area` (x, y, width, height) as it is now.
    fn look(&self, area: (i32, i32, i32, i32)) -> Picture {
        copy(&mut self.client.borrow_mut(), &self.copier, 0, Some(area), false).0
    }
}

impl Asked {
    fn start(panel: &Path, conf: &str) -> Asked {
        Asked::start_on(ONE_SCREEN, panel, conf, &[], |_| {})
    }

    /// [`Asked::start`] on other screens, with more variables for the panel and `setup` run on the compositor's folder first.
    fn start_on(screens: &[&str], panel: &Path, conf: &str, env: &[(&str, &str)], setup: impl FnOnce(&Path)) -> Asked {
        let comp = Compositor::start_with(screens, |dir| {
            setup(dir);
            let home = dir.join("home");
            // "reduce motion", as in every other test, for the settings that say nothing of it: the edge of a window that is still
            // opening would show through the pop-ups over it
            let motion = if conf.contains("reduce_motion") { "" } else { "reduce_motion = yes\n" };
            std::fs::write(home.join(".config/yggdrasil/panel.conf"), format!("{motion}{conf}")).unwrap();
            std::fs::write(home.join(".config/yggdrasil/dock"), NOTHING_PINNED).unwrap();
            std::fs::write(home.join(".config/yggdrasil/wallpaper"), NO_PICTURE).unwrap();
            std::fs::write(dir.join("ding.oga"), "x").unwrap();
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            if let Some(fc) = ["/usr/bin/fc-match", "/bin/fc-match"].iter().map(Path::new).find(|p| p.is_file()) {
                std::os::unix::fs::symlink(fc, bin.join("fc-match")).unwrap();
            }
            write_script(&bin.join("pw-play"), &format!("#!/bin/sh\necho \"$1\" >> '{}'\n", dir.join("played").display()));
        });
        let (bus, eye) = (Bus::start(&comp.dir), Eye::new(&comp));
        let p = Asked::panel(&comp, &bus, panel, env);
        Asked { p, eye, bus, comp }
    }

    /// The panel, once it draws and takes notifications.
    fn panel(comp: &Compositor, bus: &Bus, panel: &Path, env: &[(&str, &str)]) -> App {
        let path = comp.dir.join("bin").display().to_string();
        let (stays, seen) = (STAYS.as_millis().to_string(), SEEN.as_millis().to_string());
        let own = [
            ("YGGDRASIL_A11Y", "off"),
            ("XDG_CURRENT_DESKTOP", "Yggdrasil"),
            ("PATH", path.as_str()),
            ("YGGDRASIL_PANEL_TOAST_MS", stays.as_str()),
            ("YGGDRASIL_PANEL_SEEN_MS", seen.as_str()),
            // (the list's file is how these tests look into the list: written at once)
            ("YGGDRASIL_PANEL_SAVE_MS", "0"),
        ];
        let mut p = App::start(comp, panel, Some(bus), &[&own, env].concat());
        wait_for(comp, &mut p, 60, "the panel and its notifications", |c| {
            c.layers().iter().any(|l| l.namespace.starts_with("yggdrasil-") && l.size.0 > 0)
                && bus.has(NOTIFICATIONS)
                && bus.has("org.yggdrasil.Panel")
        });
        p
    }

    /// A question as the firewall asks it, by notify-send: buttons and no expiry. It is on the bus until it is answered, closed or
    /// ended, and its log is the notification's id, then the key of the button chosen.
    fn ask(&self, app: &str, title: &str, buttons: &[&str]) -> App {
        self.send(&["-t", "0"], app, title, buttons)
    }

    /// notify-send with these options of its own.
    fn send(&self, options: &[&str], app: &str, title: &str, buttons: &[&str]) -> App {
        let log = self.comp.dir.join(format!("{title}.log"));
        let mut cmd = Command::new("/usr/bin/notify-send");
        cmd.args(["--print-id", "-a", app])
            .args(options)
            .arg("-h")
            .arg(format!("string:sound-file:{}", self.comp.dir.join("ding.oga").display()))
            .args(buttons.iter().flat_map(|b| ["-A", b]))
            .args([title, "What it asks"])
            .env_clear()
            .env("HOME", self.comp.dir.join("home"))
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus.address)
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&log).unwrap())
            .stderr(Stdio::null());
        let asker = App { child: dies_with_test(&mut cmd).spawn().expect("notify-send (the libnotify package) runs"), log };
        self.comp.wait(10, &format!("{title}: asked"), |_| asker.log().ends_with('\n') && self.kept(title));
        asker
    }

    /// An ordinary notification of a program that sends it and ends, with the actions `actions` (key, label, ...).
    fn tell(&self, title: &str, actions: &[&str]) {
        let count = actions.len().to_string();
        let mut args = vec!["call", "--", NOTIFICATIONS, "/org/freedesktop/Notifications", NOTIFICATIONS];
        args.extend(["Notify", "susssasa{sv}i", "Stand-in", "0", "", title, "", count.as_str()]);
        args.extend(actions);
        args.extend(["1", "suppress-sound", "b", "true", "-1"]);
        self.bus.call(&args).expect("Notify");
        self.comp.wait(10, &format!("{title}: told"), |_| self.kept(title));
    }

    /// The panel's settings file `name` holds this from now on.
    fn set(&self, name: &str, text: &str) {
        std::fs::write(self.comp.dir.join("home/.config/yggdrasil").join(name), text).unwrap();
    }

    /// The main screen has this size from now on, and the panel the style of this list and this text size.
    fn on_screen(&mut self, size: &str, text: i32, l: List) -> (i32, i32) {
        self.comp.must(&format!("resize HEADLESS-1 {size}"));
        let (w, h) = pair(size, 'x');
        self.eye.resized((w, h));
        self.set("panel.conf", &format!("{}text_scale = {text}\n", l.conf));
        let (bar, high) = if l.conf == CENTRE.conf { ("yggdrasil-taskbar", 48) } else { ("yggdrasil-panel", 28) };
        self.wait(20, size, |t| layer(&t.comp.layers(), bar).is_some_and(|b| b.size == (w, high * text.min(LARGEST) / 100)));
        (w, h)
    }

    /// A call to the panel's own bus name (the shortcuts' calls).
    fn panel_call(&self, args: &[&str]) {
        let call = ["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel"];
        self.bus.call(&[&call, args].concat()).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    }

    /// What the panel's settings file has for this key.
    fn conf(&self, key: &str) -> Option<String> {
        let text = std::fs::read_to_string(self.comp.dir.join("home/.config/yggdrasil/panel.conf")).ok()?;
        text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_string()))
    }

    /// The notification is in the kept list (the panel's file of it).
    fn kept(&self, title: &str) -> bool {
        let list = self.comp.dir.join("home/.local/state/yggdrasil/notifications.json");
        std::fs::read_to_string(list).is_ok_and(|t| t.contains(title))
    }

    fn sounds(&self) -> usize {
        std::fs::read_to_string(self.comp.dir.join("played")).unwrap_or_default().lines().count()
    }

    /// The main screen as it is now, for looking at (`keep_shot`).
    fn shot(&self, name: &str) {
        if std::env::var_os("YGGDRASIL_TEST_SHOTS").is_some() {
            keep_shot(&self.comp.screenshot("HEADLESS-1"), name);
        }
    }

    /// Waits for it, four times as long as it may take on a computer with nothing else to do: a busy one is no fault of the panel.
    fn wait(&mut self, secs: u64, what: &str, done: impl Fn(&Asked) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(4 * secs);
        while !done(self) {
            if !self.p.running() || Instant::now() > deadline {
                self.shot(std::thread::current().name().unwrap_or("question"));
                let (cards, sounds) = (self.cards(), self.sounds());
                panic!("{what}: cards {cards:?}, {sounds} sounds, layers {:?}\nthe panel's log:\n{}", self.comp.layers(), self.p.log());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Whether a pop-up is on screen (`cards` cannot tell them from a card of the panel's own that is open under them).
    fn pops_up(&self) -> bool {
        layer(&self.comp.layers(), "yggdrasil-toast").is_some_and(|l| l.size.0 > 0)
    }

    /// The pop-ups on screen, the oldest first.
    fn toasts(&self) -> Vec<Card> {
        let Some(toast) = layer(&self.comp.layers(), "yggdrasil-toast").filter(|l| l.size.0 > 0).cloned() else { return vec![] };
        let ((x, y), (w, h)) = (toast.at, toast.size);
        // (right after the screen has become smaller the surface can still reach beyond it: the picture ends where the screen does)
        let pic = self.eye.look((x, y, w, h));
        let (w, h) = (pic.w as i32, pic.h as i32);
        let all: Vec<_> = buttons_in(&pic, (50, 0, w - 60, h)).into_iter().map(|b| (b.0 + x, b.1 + y)).collect();
        let of = |(top, h): (i32, i32)| all.iter().copied().filter(|b| (top..top + h).contains(&b.1)).collect();
        cards_in(&pic).into_iter().map(|(top, h)| ((top + y, h), of((top + y, h)))).collect()
    }

    /// Each pop-up's top and height.
    fn cards(&self) -> Vec<(i32, i32)> {
        self.toasts().into_iter().map(|t| t.0).collect()
    }

    /// Whether the pop-ups are these, the oldest first: with buttons or without.
    fn shows(&self, buttons: &[bool]) -> bool {
        self.cards().iter().map(|c| c.1 > 90).eq(buttons.iter().copied())
    }

    /// The app buttons drawn in this part of the screen (`buttons_in`).
    fn buttons(&self, (x, y, w, h): (i32, i32, i32, i32)) -> Vec<(i32, i32)> {
        buttons_in(&self.eye.look((x, y, w, h)), (0, 0, w, h)).into_iter().map(|b| (b.0 + x, b.1 + y)).collect()
    }

    /// The open list shows this many buttons (the pop-ups away first: theirs are in the same corner as two of the lists).
    fn lists(&self, l: List, buttons: usize) -> bool {
        (l.area.0 < 1000 || !self.pops_up()) && self.buttons(l.area).len() == buttons
    }

    /// The carets of the open list's rows, from the top: the middle of each, and whether its row shows the whole text.
    fn carets(&self, l: List) -> Vec<((i32, i32), bool)> {
        let (x, y, w) = (l.carets - 9 * l.text / 100, l.area.1, 18 * l.text / 100);
        let found = carets_in(&self.eye.look((x, y, w, l.area.3)), l.text as f32 / 100.0);
        found.into_iter().map(|(at, whole)| ((at.0 + x, at.1 + y), whole)).collect()
    }

    /// Whether the open list has these carets, from the top (`true`: its row shows the whole text), and no pop-up lies over them.
    fn opened(&self, l: List, whole: &[bool]) -> bool {
        (l.area.0 < 1000 || !self.pops_up()) && self.carets(l).iter().map(|c| c.1).eq(whole.iter().copied())
    }

    /// How many lines are written in the open list, with clear rows of pixels between them (one row alone may be a faint part of a letter).
    fn lines(&self, l: List) -> usize {
        let left = l.area.0 + l.text / 2;
        let pic = self.eye.look((left, l.area.1, l.carets - l.text / 5 - left, l.area.3));
        let written: Vec<bool> = (0..pic.h).map(|y| (0..pic.w).any(|x| pic.at(x, y).1 > 110)).collect();
        written.windows(4).filter(|rows| *rows == [false, false, false, true]).count()
    }

    /// The buttons on each pop-up, the oldest first.
    fn card_buttons(&self) -> Vec<Vec<(i32, i32)>> {
        self.toasts().into_iter().map(|t| t.1).collect()
    }

    /// How many buttons each pop-up has: which question it is.
    fn has_buttons(&self, buttons: &[usize]) -> bool {
        self.card_buttons().iter().map(Vec::len).eq(buttons.iter().copied())
    }

    /// A click there, a moment after the pointer came, and the pointer off to where nothing is (a button under it is lit).
    fn click(&self, (x, y): (i32, i32)) {
        self.comp.must(&format!("pointer {x} {y}"));
        std::thread::sleep(2 * SEEN);
        self.comp.must("click");
        self.comp.must("pointer 100 300");
    }

    /// [`Asked::click`] on the x near the right end of a row of the list, which is there while the pointer is on the row.
    fn click_x(&mut self, (x, y): (i32, i32)) {
        self.comp.must(&format!("pointer {x} {y}"));
        self.wait(5, "the row's x", |t| {
            let pic = t.eye.look((x - 7, y - 6, 14, 12));
            (0..14).any(|i| (0..12).any(|j| pic.at(i, j).0 > 90))
        });
        self.click((x, y));
    }

    /// The pointer moves there, which holds a pop-up (one that comes under it is not meant).
    fn moved_onto(&self, (x, y): (i32, i32)) {
        self.comp.must(&format!("pointer {} {y}", x - 1));
        self.comp.must(&format!("pointer {x} {y}"));
    }

    fn tap(&self, (x, y): (i32, i32)) {
        std::thread::sleep(2 * SEEN);
        self.comp.must(&format!("touch-down 0 {x} {y}"));
        self.comp.must("touch-up 0");
    }

    /// The first finger brings the touchscreen, which the panel has to hear of.
    fn touchscreen(&self) {
        self.tap((100, 300));
    }

    fn keys(&self, keys: &[&str]) {
        std::thread::sleep(2 * SEEN);
        keys.iter().for_each(|k| drop(self.comp.must(&format!("key {k}"))));
    }

    /// The question's program was told which button was chosen, and ended.
    fn answer(&mut self, q: &mut App, key: &str) {
        let code = q.wait_exit(5);
        assert_eq!((code, q.log().lines().nth(1)), (Some(0), Some(key)), "the answer; the panel's log:\n{}", self.p.log());
    }

    /// The question `title` pressed again and again until it is answered, not sooner than `least` after `came`: when that was.
    fn pressed(&mut self, (q, title): (&mut App, &str), came: Instant, least: Duration, what: &str, press: &dyn Fn(&Asked)) -> Instant {
        while self.kept(title) {
            assert!(came.elapsed() < Duration::from_secs(20), "{what}: never answered\n{}", self.p.log());
            press(self);
            std::thread::sleep(Duration::from_millis(60));
        }
        let at = Instant::now();
        assert!(at - came >= least, "{what}: answered after {:?}", at - came);
        self.answer(q, "allow");
        at
    }

    /// The question still waits: nobody answered it and it was not put away.
    fn waits(&self, q: &mut App) -> bool {
        q.running() && q.log().lines().count() == 1
    }
}

/// A program with a connection of its own to the test's bus, which it keeps: busctl and notify-send come with a new one at each call,
/// and a question that waits is its asker's alone. It speaks as much D-Bus as that takes, by hand.
struct Caller {
    bus: BufReader<UnixStream>,
    serial: u32,
    /// the panel's signals to it: which, about which notification, and what it says
    heard: Vec<(String, u32, String)>,
    /// what its questions sound like: a file of the test's (the panel's own sound is not installed everywhere)
    sound: String,
}

/// A number and a text as D-Bus writes them: from the next multiple of 4, the text after its length and before a zero.
fn put_num(m: &mut Vec<u8>, n: u32) {
    m.resize(m.len().next_multiple_of(4), 0);
    m.extend(n.to_le_bytes());
}
fn put_text(m: &mut Vec<u8>, s: &str) {
    put_num(m, s.len() as u32);
    m.extend(s.as_bytes());
    m.push(0);
}

/// A message of this kind (1 a call, 2 an answer, 4 a signal): its number, its fields (code, type and value) and its body.
fn message(kind: u8, serial: u32, fields: &[(u8, u8, &str)], body: &[u8]) -> Vec<u8> {
    let mut head = vec![];
    for (code, kind, value) in fields {
        head.resize(head.len().next_multiple_of(8), 0);
        head.extend([*code, 1, *kind, 0]);
        match kind {
            b'g' => head.extend([&[value.len() as u8], value.as_bytes(), &[0]].concat()),
            b'u' => put_num(&mut head, value.parse().unwrap()),
            _ => put_text(&mut head, value),
        }
    }
    let mut m = vec![b'l', kind, 0, 1];
    [body.len() as u32, serial, head.len() as u32].into_iter().for_each(|n| put_num(&mut m, n));
    m.extend(head);
    m.resize(m.len().next_multiple_of(8), 0);
    m.extend(body);
    m
}

/// The next message on this connection: its kind, its number, its fields as text (each at its code) and its body.
fn next_message(bus: &mut impl Read) -> std::io::Result<(u8, u32, [String; 10], Vec<u8>)> {
    let num = |m: &[u8], at: usize| u32::from_le_bytes(m[at..at + 4].try_into().unwrap());
    let mut head = [0; 16];
    bus.read_exact(&mut head)?;
    let len = num(&head, 12) as usize;
    let mut m = vec![0; len.next_multiple_of(8) + num(&head, 4) as usize];
    bus.read_exact(&mut m)?;
    let body = m.split_off(len.next_multiple_of(8));
    let (mut at, mut fields) = (0_usize, <[String; 10]>::default());
    while at < len {
        at = at.next_multiple_of(8);
        let (code, kind) = (m[at] as usize, m[at + 2]);
        at += 4;
        (fields[code], at) = match kind {
            b'u' => (num(&m, at).to_string(), at + 4),
            b'g' => (String::new(), at + m[at] as usize + 2),
            _ => {
                let end = at + 4 + num(&m, at) as usize;
                (String::from_utf8(m[at + 4..end].to_vec()).unwrap(), end + 1)
            }
        };
    }
    Ok((head[1], num(&head, 8), fields, body))
}

/// Ended for the bus at once: a program another test is starting just now holds a copy of the socket for a moment.
impl Drop for Caller {
    fn drop(&mut self) {
        let _ = self.bus.get_ref().shutdown(std::net::Shutdown::Both);
    }
}

impl Caller {
    fn new(bus: &Bus) -> Caller {
        let socket = Path::new(bus.address.strip_prefix("unix:path=").unwrap());
        let sound = socket.with_file_name("ding.oga").display().to_string();
        let mut s = UnixStream::connect(socket).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let uid: String = unsafe { libc::getuid() }.to_string().bytes().map(|b| format!("{b:02x}")).collect();
        s.write_all(format!("\0AUTH EXTERNAL {uid}\r\n").as_bytes()).unwrap();
        let (mut bus, mut answer) = (BufReader::new(s), String::new());
        bus.read_line(&mut answer).unwrap();
        assert!(answer.starts_with("OK "), "{answer}");
        bus.get_mut().write_all(b"BEGIN\r\n").unwrap();
        let mut c = Caller { bus, serial: 0, heard: vec![], sound };
        c.on_bus("Hello", "", vec![]);
        c
    }

    /// One that also hears what is told to everyone.
    fn listening(bus: &Bus) -> Caller {
        let (mut c, mut rule) = (Caller::new(bus), vec![]);
        put_text(&mut rule, &format!("type='signal',interface='{NOTIFICATIONS}'"));
        c.on_bus("AddMatch", "s", rule);
        c
    }

    fn on_bus(&mut self, method: &str, signature: &str, body: Vec<u8>) -> Vec<u8> {
        self.call(["org.freedesktop.DBus", "/org/freedesktop/DBus"], method, signature, body)
    }

    /// Calls a method of the object (its bus name and path; its interface has that name too): the body of the answer.
    fn call(&mut self, [name, path]: [&str; 2], method: &str, signature: &str, body: Vec<u8>) -> Vec<u8> {
        self.serial += 1;
        // the fields: where to, which method and of what, and the body's types
        let fields = [(1, b'o', path), (2, b's', name), (3, b's', method), (6, b's', name), (8, b'g', signature)];
        self.bus.get_mut().write_all(&message(1, self.serial, &fields, &body)).unwrap();
        loop {
            if let Some(answer) = self.read(method) {
                return answer;
            }
        }
    }

    /// The next message: the answer to the last call, or a signal, which is written down.
    fn read(&mut self, method: &str) -> Option<Vec<u8>> {
        let num = |m: &[u8], at: usize| u32::from_le_bytes(m[at..at + 4].try_into().unwrap());
        let (kind, _, fields, body) = next_message(&mut self.bus).unwrap();
        // the fields: the signal's name, and which call it answers
        let (name, answers) = (fields[3].clone(), fields[5].parse() == Ok(self.serial));
        match kind {
            2 if answers => return Some(body),
            3 if answers => panic!("{method}: {name} {}", String::from_utf8_lossy(&body)),
            4 if name == "NotificationClosed" => self.heard.push((name, num(&body, 0), num(&body, 4).to_string())),
            4 if ["ActionInvoked", "NotificationReplied"].contains(&&name[..]) => {
                let text = String::from_utf8(body[8..8 + num(&body, 4) as usize].to_vec()).unwrap();
                self.heard.push((name, num(&body, 0), text));
            }
            _ => {}
        }
        None
    }

    /// Everything it was told so far.
    fn heard(&mut self) -> Vec<(String, u32, String)> {
        // (its own answer comes after what was sent before)
        self.on_bus("GetId", "", vec![]);
        std::mem::take(&mut self.heard)
    }

    fn notify(&mut self, replaces: u32, [app, title, body]: [&str; 3], buttons: &[&str], waits: bool) -> u32 {
        let mut m = vec![];
        put_text(&mut m, app);
        put_num(&mut m, replaces);
        ["", title, body].iter().for_each(|t| put_text(&mut m, t));
        let mut actions = vec![];
        buttons.iter().flat_map(|b| b.split('=')).for_each(|t| put_text(&mut actions, t));
        put_num(&mut m, actions.len() as u32);
        m.extend(actions);
        let mut hints = vec![];
        if waits {
            put_text(&mut hints, "sound-file");
            hints.extend([1, b's', 0]);
            put_text(&mut hints, &self.sound);
        } else {
            // no question is a quiet one (its urgency: 0)
            put_text(&mut hints, "urgency");
            hints.extend([1, b'y', 0, 0]);
        }
        put_num(&mut m, hints.len() as u32);
        m.resize(m.len().next_multiple_of(8), 0);
        m.extend(hints);
        put_num(&mut m, if waits { 0 } else { u32::MAX });
        let answer = self.call([NOTIFICATIONS, "/org/freedesktop/Notifications"], "Notify", "susssasa{sv}i", m);
        u32::from_le_bytes(answer.try_into().unwrap())
    }

    /// It asks this (`replaces`: in the place of the notification with that number) and waits for the answer: the number of it.
    fn asks(&mut self, replaces: u32, app: &str, title: &str, buttons: &[&str]) -> u32 {
        self.notify(replaces, [app, title, "What it asks"], buttons, true)
    }

    /// It says this, which nobody needs to see at once.
    fn tells(&mut self, replaces: u32, app: &str, title: &str) -> u32 {
        self.notify(replaces, [app, title, ""], &[], false)
    }

    fn closes(&mut self, id: u32) {
        let mut m = vec![];
        put_num(&mut m, id);
        self.call([NOTIFICATIONS, "/org/freedesktop/Notifications"], "CloseNotification", "u", m);
    }

    /// The next `n` things it is told (what there is of them after 5 s).
    fn told(&mut self, n: usize) -> Vec<(String, u32, String)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut told = self.heard();
        while told.len() < n && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            told.extend(self.heard());
        }
        told
    }

    /// It was told of this answer to question `id`, and that it is closed with it; of nothing else.
    fn answered(&mut self, id: u32, key: &str) {
        assert_eq!(self.told(2), [("ActionInvoked".into(), id, key.to_string()), ("NotificationClosed".into(), id, "2".into())]);
    }
}

/// The pop-ups' cards in a picture of their surface: the top and height of each.
fn cards_in(pic: &Picture) -> Vec<(i32, i32)> {
    let mut cards: Vec<(i32, i32)> = vec![];
    for y in 0..pic.h as i32 {
        let (r, g, b) = pic.at(8, y as usize);
        if r.max(g).max(b) >= 60 {
            continue;
        }
        match cards.last_mut() {
            Some((top, h)) if *top + *h == y => *h += 1,
            _ => cards.push((y, 1)),
        }
    }
    cards
}

/// The app buttons drawn in `area` (x, y, width, height) of this picture, from the top: the middle of each. A button is a flat
/// pill, lighter than the card it is on (and no thin line, as the edge of a minus sign is).
fn buttons_in(pic: &Picture, (ax, ay, aw, ah): (i32, i32, i32, i32)) -> Vec<(i32, i32)> {
    let at = |x: i32, y: i32| pic.at(x as usize, y as usize);
    let lighter = |a: (u8, u8, u8), b: (u8, u8, u8)| {
        [(a.0, b.0), (a.1, b.1), (a.2, b.2)].iter().all(|(a, b)| (20..70).contains(&(*a as i32 - *b as i32)))
    };
    let mut found: Vec<(i32, i32)> = vec![];
    for y in ay..ay + ah - 3 {
        let mut x = ax + 4;
        while x < ax + aw - 4 {
            let run = (x..ax + aw - 4).take_while(|&i| at(i, y) == at(x, y)).count() as i32;
            let mid = x + run / 2;
            let pill = (20..120).contains(&run) && lighter(at(x, y), at(x - 4, y)) && lighter(at(x, y), at(x + run + 3, y));
            let flat = pill && at(mid, y + 3) == at(mid, y);
            if flat && !found.iter().any(|f| (f.0 - mid).abs() < 14 && y - f.1 < 36) {
                found.push((mid, y + 11));
            }
            x += run;
        }
    }
    found
}

/// The carets drawn in this picture, from the top: the middle of each, and whether it points up. `s`: how large the text is.
fn carets_in(pic: &Picture, s: f32) -> Vec<((i32, i32), bool)> {
    let mut found: Vec<((i32, i32), bool)> = vec![];
    let (w, h) = (pic.w as i32, pic.h as i32);
    let (across, down) = ((5.0 * s) as i32 + 1, (5.0 * s) as i32 + 1);
    for (y, x) in (down..h - down).flat_map(|y| (across..w - across).map(move |x| (y, x))) {
        let light = |dx: f32, dy: f32| i32::from(pic.at((x as f32 + dx * s) as usize, (y as f32 + dy * s) as usize).1);
        let ground = light(0.0, 0.0);
        // its two arms, from the point outward; nothing where they would be if it pointed the other way, and nothing beyond the point (an x)
        let points = |up: f32| {
            let arm = |u: f32, d: f32| [-u, u].map(|dx| light(dx, d * (2.5 - u)) > ground + 40);
            let nothing = [(0.0, up), (4.0, up), (-2.0, -up)];
            [0.0, 1.0, 2.0, 3.0, 4.0].iter().all(|u| arm(*u, -up) == [true; 2]) && nothing.iter().all(|(u, d)| arm(*u, *d) == [false; 2])
        };
        let known = found.last().is_some_and(|((_, last), _)| y - last <= 9);
        if let Some(up) = [1.0, -1.0].into_iter().find(|up| !known && points(*up)) {
            found.push(((x, y), up > 0.0));
        }
    }
    found
}

/// How often the panel woke over `ms`, all its threads together.
fn wakeups_of_all(p: &App, ms: u64) -> u64 {
    let read = || -> u64 {
        let tasks = std::fs::read_dir(format!("/proc/{}/task", p.child.id())).unwrap();
        tasks.flatten().map(|t| switches(&t.path())).sum()
    };
    let before = read();
    std::thread::sleep(Duration::from_millis(ms));
    read().saturating_sub(before)
}

/// What the panel kept from before it starts: these, as JSON (`said`).
fn kept_before(dir: &Path, all: &[String]) {
    let state = dir.join("home/.local/state/yggdrasil");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("notifications.json"), format!("[{}]", all.join(","))).unwrap();
}

/// A kept notification, dated later than anything the test sends, the one with the highest number last: that comes first in the lists.
fn said(id: u32, app: &str, title: &str, text: &str) -> String {
    let time = 4_000_000_000_u32 + id;
    format!(r#"{{"id":{id},"app":{app:?},"summary":{title:?},"body":{text:?},"time":{time}}}"#)
}

const ALLOW_OR_DENY: [&str; 3] = ["allow=Allow", "all=Allow all", "deny=Deny"];
const YES_OR_NO: [&str; 2] = ["yes=Yes", "no=No"];

/// One of the three lists of kept notifications on a screen of 1600x900: its panel.conf, the call that opens it, where its rows
/// are, how many questions they have room for, how far right the carets of its rows are, and how large its text is (in percent).
#[derive(Clone, Copy)]
struct List {
    what: &'static str,
    conf: &'static str,
    open: &'static [&'static str],
    area: (i32, i32, i32, i32),
    room: usize,
    carets: i32,
    text: i32,
}

impl List {
    /// This list on a screen of that size with larger text: its area is all there is below the first row's top.
    fn on(self, (w, h): (i32, i32), text: i32) -> List {
        let text = text.min(LARGEST);
        let units = |n: i32| n * text / 100;
        let (left, carets) = match self.what {
            "the notch" => (w / 2 - units(200), w / 2 + units(self.carets - 800)),
            _ => (w - units(1600 - self.area.0), w - units(1600 - self.carets)),
        };
        List { area: (left, units(42), units(self.area.2), h - units(42)), carets, text, ..self }
    }
}

/// Under the notch, above the list's foot.
const NOTCH: List = List {
    what: "the notch",
    conf: "reduce_motion = yes\n",
    open: &["ShowFylgja", "u", "3"],
    area: (600, 42, 400, 315),
    room: 3,
    carets: 983,
    text: 100,
};
/// The notification centre of the Windows-style layout.
const CENTRE: List = List {
    what: "the centre",
    conf: "reduce_motion = yes\nlayout = windows\n",
    open: &["ShowFylgja", "u", "3"],
    area: (1240, 80, 340, 370),
    room: 2,
    carets: 1561,
    text: 100,
};
/// The macOS-style layout's pane under the calendar.
const PANE: List = List {
    what: "the pane",
    conf: "reduce_motion = yes\nnotify_pane = yes\n",
    open: &["ToggleCalendar"],
    area: (1220, 361, 372, 410),
    room: 4,
    carets: 1575,
    text: 100,
};

/// The part of that screen that any of the lists is in when no bar or dock keeps it off the edges.
const OVER_FILM: (i32, i32, i32, i32) = (590, 40, 1010, 850);

/// YGG-247: the notification centre by the keyboard alone, opened by the call that Super+N makes. Tab and the arrows go through its buttons and its list, and
/// Enter presses what they are on: "+2 notifications" and "Show fewer", Do not disturb, Clear all, Focus. Delete puts one notification
/// away. Escape closes it.
#[test]
fn the_notification_centre_is_gone_through_with_the_keyboard() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "the notification centre's keys");
    let mut t = Asked::start(&panel, CENTRE.conf);
    let conf = |t: &Asked, line: &str| t.conf(line.split_once(" = ").unwrap().0).as_deref() == Some(line.split_once(" = ").unwrap().1);
    ["First", "Second", "Third"].iter().for_each(|title| t.tell(title, &[]));
    t.wait(10, "the pop-ups away", |t| !t.pops_up());
    let keys = |t: &Asked, keys: &[&str]| keys.iter().for_each(|k| _ = t.comp.must(&format!("key {k}")));
    let open = |t: &Asked| layer(&t.comp.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0 && l.keyboard == "exclusive");
    t.panel_call(CENTRE.open);
    t.wait(5, "the notification centre, with the keyboard", open);
    // where the card begins, over the light ground: higher up with more in it
    let top = |t: &Asked| {
        let pic = t.eye.look((1400, 0, 1, 850));
        (0..850).find(|y| pic.at(0, *y).2 < 100).unwrap_or(850)
    };
    let folded = top(&t);
    // the newest notification, then what opens its group out
    keys(&t, &["Tab", "Down", "Return"]);
    t.wait(5, "all three", |t| top(t) < folded - 100);
    t.shot("centre-keys");
    keys(&t, &["space"]);
    t.wait(5, "the newest alone", |t| top(t) == folded);
    // back over the notification to the button over the list
    keys(&t, &["Up", "Up", "Return"]);
    t.wait(5, "Do not disturb on", |t| conf(t, "notify_dnd = yes") && top(t) < folded);
    keys(&t, &["Return"]);
    // (and its note, with a button of its own, away)
    t.wait(5, "and off", |t| conf(t, "notify_dnd = no") && top(t) == folded);
    keys(&t, &["Down", "Delete"]);
    t.wait(5, "the newest away", |t| !t.kept("Third"));
    assert!(t.kept("First") && t.kept("Second"), "the others stay");
    // (the keyboard is on the next one now)
    keys(&t, &["shift+Tab", "Left", "Return"]);
    t.wait(5, "all cleared", |t| !t.kept("First") && !t.kept("Second"));
    assert!(open(&t));
    // from Clear all, which is gone, back round to the last one
    keys(&t, &["shift+Tab", "Return"]);
    // (drawn too: the settings file is written before that, and Enter would press the Focus button once more; it is in the accent)
    let offered = |t: &Asked| Some(t.eye.look((1570, 813, 1, 1)).at(0, 0)).is_some_and(|c| c.2 > c.1 + 60);
    t.wait(5, "a Focus", |t| conf(t, "notify_dnd = yes") && !conf(t, "notify_dnd_until = 0") && !offered(t));
    keys(&t, &["Return"]);
    t.wait(5, "its end", |t| conf(t, "notify_dnd = no") && offered(t));
    // more minutes, and the month folded away: both kept for the next start (YGG-249)
    keys(&t, &["Left", "Return"]);
    t.wait(5, "more minutes", |t| conf(t, "focus_minutes = 45"));
    let month = top(&t);
    keys(&t, &["shift+Tab", "shift+Tab", "shift+Tab", "shift+Tab", "Return"]);
    t.wait(5, "the month away", |t| conf(t, "centre_month = no") && top(t) > month + 100);
    keys(&t, &["Escape"]);
    t.wait(5, "the centre closed", |t| layer(&t.comp.layers(), "yggdrasil-popup").is_none());
}

/// YGG-249: a Focus from the foot of the macOS-style layout's lists, Fylgja's and the pane's: started, made longer, ended. The next one is
/// as long as this one was made.
#[test]
fn a_focus_starts_in_the_lists_foot() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "Focus in the lists");
    // where Focus is, and the plus beside Clear all while one runs
    for (list, name, (y, focus, plus)) in [(NOTCH, "foot-notch", (375, 899, 923)), (PANE, "foot-pane", (801, 1491, 1515))] {
        let mut t = Asked::start(&panel, list.conf);
        t.tell("First", &[]);
        t.wait(10, "the pop-up away", |t| !t.pops_up());
        t.panel_call(list.open);
        std::thread::sleep(Duration::from_secs(1));
        t.shot(name);
        let click = |t: &Asked, x: i32| {
            t.comp.must(&format!("pointer {x} {y}"));
            t.comp.must("click left");
        };
        let left = |t: &Asked| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
            let until: u64 = t.conf("notify_dnd_until")?.parse().ok()?;
            until.checked_sub(now).map(|s| s.div_ceil(60))
        };
        click(&t, focus);
        t.wait(5, "half an hour", |t| t.conf("notify_dnd").as_deref() == Some("yes") && left(t) == Some(30));
        t.comp.must("pointer 300 600");
        std::thread::sleep(Duration::from_millis(500));
        t.shot(&format!("{name}-on"));
        click(&t, plus);
        t.wait(5, "a quarter more", |t| left(t) == Some(45) && t.conf("focus_minutes").as_deref() == Some("45"));
        // (the words that say until when are beside the plus)
        click(&t, plus - 40);
        t.wait(5, "its end", |t| t.conf("notify_dnd").as_deref() == Some("no") && t.conf("notify_dnd_until").as_deref() == Some("0"));
        std::thread::sleep(Duration::from_millis(500));
        click(&t, focus);
        t.wait(5, "as long as the last one", |t| left(t) == Some(45));
    }
}

/// A question's pop-up stays until it is answered, withdrawn by its app or closed by the person, and nothing ticks in any of the
/// panel's threads while it only waits; one beside it with buttons and an expiry goes after its time, as ever. Once the program
/// that asked is gone (the firewall's stops waiting after five minutes and says nothing) a pop-up past its ordinary time goes too,
/// and what it told stays in the list; so does one that its app changes into something that asks nothing.
#[test]
fn a_question_stays_on_screen_until_it_is_answered() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "a question that waits");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[], |_| {});
    let since = Instant::now();
    let mut q = t.ask("Firewall", "A program wants out", &ALLOW_OR_DENY);
    t.tell("A message", &["read", "Mark as read", "mute", "Mute"]);
    t.wait(10, "both pop-ups", |t| t.shows(&[true, true]));
    t.wait(10, "the message's pop-up gone after its time", |t| t.shows(&[true]));
    assert!(since.elapsed() >= STAYS, "not before its time: {:?}", since.elapsed());

    // more programs ask, and nothing wakes
    let others = [1, 2, 3].map(|i| t.ask(&format!("Asks {i}"), &format!("Question {i}"), &YES_OR_NO));
    std::thread::sleep(STAYS);
    let waiting = wakeups_of_all(&t.p, 4000);
    assert!(waiting <= 4, "questions that wait: {waiting} wake-ups in 4 s");
    t.wait(10, "two pop-ups, long after their ordinary time", |t| t.shows(&[true, true]));
    // those programs end, and their pop-ups had their time
    drop(others);
    t.wait(10, "the pop-ups nobody waits for gone", |t| t.shows(&[true]));
    assert!((1..=3).all(|i| t.kept(&format!("Question {i}"))), "they stay in the list");
    let buttons = t.card_buttons();
    assert_eq!(buttons.concat().len(), 3, "the first one's buttons");
    t.click(buttons[0][0]);
    t.answer(&mut q, "allow");
    t.wait(10, "its pop-up gone with the answer", |t| t.cards().is_empty() && !t.kept("A program wants out"));

    // withdrawn by its app
    let mut firewall = Caller::new(&t.bus);
    let q = firewall.asks(0, "Firewall", "Asked and withdrawn", &ALLOW_OR_DENY);
    t.wait(10, "its pop-up", |t| t.shows(&[true]));
    firewall.closes(q);
    t.wait(10, "its pop-up gone, and it from the list", |t| t.cards().is_empty() && !t.kept("Asked and withdrawn"));
    assert_eq!(firewall.heard(), [("NotificationClosed".into(), q, "3".into())], "told that it closed, not of an answer");

    // closed by the person; and one that its app turns into a quiet notification
    let mut closed = t.ask("Stand-in", "Closed by hand", &YES_OR_NO);
    let turned = firewall.asks(0, "Firewall", "Still asked", &ALLOW_OR_DENY);
    t.wait(10, "both pop-ups", |t| t.shows(&[true, true]));
    let x = layer(&t.comp.layers(), "yggdrasil-toast").unwrap().at.0;
    t.click((x + 342, t.cards()[0].0 + 15));
    t.wait(10, "the closed one gone", |t| t.shows(&[true]));
    assert_eq!(firewall.tells(turned, "Firewall", "Blocked after all"), turned);
    t.wait(10, "no longer a question: gone after its time", |t| t.cards().is_empty());
    // ended at once, as a program that sends its question and does not wait: a pop-up has its ordinary time all the same
    let since = Instant::now();
    drop(t.ask("Stand-in", "Asked in passing", &YES_OR_NO));
    t.wait(10, "its pop-up", |t| t.shows(&[true]));
    t.wait(10, "gone after its time", |t| t.cards().is_empty());
    assert!(since.elapsed() >= STAYS, "not before it: {:?}", since.elapsed());
    assert!(["Closed by hand", "Blocked after all", "Asked in passing"].iter().all(|q| t.kept(q)), "all in the list");
    assert!(t.waits(&mut closed), "the one closed by hand still waits: {}", closed.log());
    let idle = wakeups_of_all(&t.p, 4000);
    assert!(idle <= 4, "a question waiting in the list alone: {idle} wake-ups in 4 s");
}

/// A question is answered with the keyboard alone (YGG-28): Win + B goes to it, the keys along its buttons, and it does not go while they
/// are there. A key pressed before it could be read answers nothing.
#[test]
fn a_question_is_answered_with_the_keyboard_alone() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "a question by keyboard");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[], |_| {});
    let on_it = |t: &Asked| t.comp.focus().contains("yggdrasil-toast");
    let ask = |t: &mut Asked, keys: &[&str], answer: &str| {
        let mut q = t.ask("Firewall", "A program wants out", &ALLOW_OR_DENY);
        t.wait(10, "its pop-up", |t| t.shows(&[true]));
        t.panel_call(&["Keyboard"]);
        t.wait(10, "the keyboard on it", on_it);
        std::thread::sleep(3 * SEEN);
        t.shot("question-keys");
        for key in keys {
            t.comp.must(&format!("key {key}"));
            std::thread::sleep(SEEN);
        }
        t.answer(&mut q, answer);
        t.wait(10, "its pop-up gone with the answer", |t| t.cards().is_empty());
        t.wait(10, "the keyboard not on it any more", |t| !on_it(t));
    };
    ask(&mut t, &["Return"], "allow");
    ask(&mut t, &["Right", "Right", "space"], "deny");

    // an ordinary one stays for as long as the keyboard is on it, and Escape lets it go
    t.tell("A message", &["read", "Mark as read"]);
    t.wait(10, "its pop-up", |t| t.shows(&[true]));
    t.panel_call(&["Keyboard"]);
    t.wait(10, "the keyboard on it", on_it);
    std::thread::sleep(STAYS + Duration::from_secs(2));
    assert!(t.shows(&[true]), "it stays: {:?}", t.cards());
    t.comp.must("key Escape");
    t.wait(10, "gone", |t| t.cards().is_empty() && !on_it(t));
}

/// A question belongs to the program that asked it, while that one is there and its question waits: another program's message with the
/// question's number is one of its own, with another number, it cannot close the question, and it does not hear the answer. An
/// ordinary notification, and a question whose program is gone, can be replaced and closed by anybody, and everybody hears of it.
#[test]
fn a_question_is_its_askers_alone() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a question and another program");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[], |_| {});
    let (mut firewall, mut other) = (Caller::new(&t.bus), Caller::listening(&t.bus));
    // (a number it made up, which is given to nobody later)
    let q = firewall.asks(3, "Firewall", "Let it out?", &ALLOW_OR_DENY);
    assert_eq!(q, 3);
    t.wait(5, "its pop-up", |t| t.has_buttons(&[3]));
    let its_own = other.asks(q, "Firewall", "Let this harmless one out?", &YES_OR_NO);
    let more = [1, 2].map(|i| other.tells(0, "Stand-in", &format!("Message {i}")));
    assert!(![its_own, more[0], more[1]].contains(&q), "{q} {its_own} {more:?}");
    other.closes(q);
    t.wait(5, "both questions", |t| t.has_buttons(&[3, 2]));
    assert!(t.kept("Let it out?") && t.kept("harmless"), "in the list too");
    t.click(t.card_buttons()[0][0]);
    firewall.answered(q, "allow");
    assert_eq!(other.heard(), [], "the firewall's own answer");
    t.wait(5, "the other one's question left", |t| t.has_buttons(&[2]));

    // it changes its own into an ordinary message, which anybody can replace, and asks again
    let q = firewall.asks(0, "Firewall", "And this one?", &ALLOW_OR_DENY);
    assert_eq!((firewall.tells(q, "Firewall", "Blocked"), other.tells(q, "Stand-in", "Read by all")), (q, q));
    assert_eq!(firewall.asks(q, "Firewall", "And once more?", &ALLOW_OR_DENY), q);
    assert_ne!(other.tells(q, "Stand-in", "Not in its place"), q);
    t.wait(5, "asked again", |t| t.kept("And once more?") && !t.kept("Read by all"));
    assert_eq!((firewall.heard(), other.heard()), (vec![], vec![]));

    // it ends, starts again and asks again at once, with its old number: each time in the place of the question nobody waits for
    for n in 1..=10 {
        firewall = Caller::new(&t.bus);
        assert_eq!(firewall.asks(q, "Firewall", &format!("Started again {n}"), &ALLOW_OR_DENY), q, "time {n}");
    }
    t.wait(5, "its last question alone", |t| t.has_buttons(&[2, 3]) && !t.kept("And once more?") && t.kept("Started again 10"));

    // its program ends: anybody's again, and everybody hears of it
    drop(firewall);
    t.wait(5, "its pop-up gone with its time", |t| t.has_buttons(&[2]));
    assert_eq!(other.tells(q, "Stand-in", "In its place"), q);
    t.wait(5, "in its place", |t| t.kept("In its place") && !t.kept("Started again 10"));
    other.closes(q);
    Caller::new(&t.bus).closes(more[0]);
    t.wait(5, "both closed", |t| !t.kept("In its place") && !t.kept("Message 1"));
    let closed = |id| ("NotificationClosed".to_string(), id, "3".to_string());
    assert_eq!(other.told(2), [closed(q), closed(more[0])]);
}

/// What the person does with a question beside its buttons is its asker's alone too: the reply typed into it, and that it was put
/// away, by the x of its group or by "Clear all" in the list. A program that listens to what is told to everyone hears none of it.
#[test]
fn a_reply_to_a_question_and_its_clearing_are_its_askers_alone() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a reply to a question");
    let mut t = Asked::start(&panel, NOTCH.conf);
    let (mut asker, mut other) = (Caller::new(&t.bus), Caller::listening(&t.bus));
    let q = asker.asks(0, "Chat", "Lunch at noon?", &["yes=Yes", "no=No", "inline-reply=Reply"]);
    t.wait(5, "its pop-up", |t| t.pops_up());
    let toast = layer(&t.comp.layers(), "yggdrasil-toast").cloned().unwrap();
    t.click((toast.at.0 + 100, toast.at.1 + toast.size.1 - 29));
    t.wait(5, "the keyboard in its reply field", |t| t.comp.focus().starts_with("layer\tyggdrasil-toast\t"));
    t.comp.must("type sure");
    t.keys(&["Return"]);
    let closed = |id| ("NotificationClosed".to_string(), id, "2".to_string());
    assert_eq!(asker.told(2), [("NotificationReplied".into(), q, "sure".into()), closed(q)]);

    // two of one app, away with the x of their group; then one with everything else
    let two = ["One", "Two"].map(|q| asker.asks(0, "Firewall", q, &YES_OR_NO));
    t.panel_call(NOTCH.open);
    t.wait(5, "both under their app's heading", |t| t.lists(NOTCH, 4));
    t.click_x((937, t.buttons(NOTCH.area)[0].1 - 97));
    let mut told = asker.told(2);
    told.sort();
    assert_eq!(told, two.map(closed));
    let last = asker.asks(0, "Firewall", "Three", &YES_OR_NO);
    t.wait(5, "the last one's buttons", |t| t.lists(NOTCH, 2));
    t.click((969, 375));
    assert_eq!((asker.told(1), other.heard()), (vec![closed(last)], vec![]));
}

/// A reply is sent as a press on a button counts: Enter and "Send" send none within the moment after the question got another title.
/// What was typed stays in the field, and the next one sends it.
#[test]
fn a_reply_is_not_sent_to_a_title_that_only_just_came() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a reply to a title that just came");
    const MOMENT: Duration = Duration::from_millis(1000);
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[("YGGDRASIL_PANEL_SEEN_MS", "1000")], |_| {});
    let mut asker = Caller::new(&t.bus);
    let buttons = ["yes=Yes", "no=No", "inline-reply=Reply"];
    for press in ["click", "key Return"] {
        let q = asker.asks(0, "Chat", "Lunch at noon?", &buttons);
        t.wait(5, "its pop-up", |t| t.pops_up());
        let toast = layer(&t.comp.layers(), "yggdrasil-toast").cloned().unwrap();
        let foot = toast.at.1 + toast.size.1 - 29;
        t.click((toast.at.0 + 100, foot));
        t.wait(5, "the keyboard in its reply field", |t| t.comp.focus().starts_with("layer\tyggdrasil-toast\t"));
        t.comp.must("type sure");
        t.comp.must(&format!("pointer {} {foot}", toast.at.0 + 320));
        std::thread::sleep(MOMENT + SEEN);
        let came = Instant::now();
        assert_eq!(asker.asks(q, "Chat", "Shall I delete it all?", &buttons), q);
        let mut told = vec![];
        while told.is_empty() {
            assert!(came.elapsed() < Duration::from_secs(20), "{press}: never sent\n{}", t.p.log());
            t.comp.must(press);
            std::thread::sleep(Duration::from_millis(60));
            told = asker.heard();
        }
        assert!(came.elapsed() >= MOMENT, "{press}: sent after {:?}", came.elapsed());
        told.extend(asker.told(2 - told.len()));
        assert_eq!(told, [("NotificationReplied".into(), q, "sure".into()), ("NotificationClosed".into(), q, "2".into())]);
        t.wait(5, "its pop-up gone", |t| !t.pops_up());
        t.comp.must("pointer 100 300");
    }
}

/// There is room for three pop-ups, and questions that wait hold two of the places at most: ordinary notifications do not push
/// them out, however many come, and still have the third place while more questions wait. A further question waits its turn unheard
/// and slides in with its sound when a place is free.
#[test]
fn waiting_questions_leave_a_place_for_everything_else() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a question among others");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[], |_| {});
    let mut first = t.ask("Firewall", "First question", &ALLOW_OR_DENY);
    for i in 1..=4 {
        t.tell(&format!("Message {i}"), &[]);
    }
    t.wait(5, "the question and the two newest messages", |t| t.shows(&[true, false, false]));
    t.wait(10, "the question alone once the messages had their time", |t| t.shows(&[true]));

    // which ones are up is told by their buttons: three on the first and the third, two on the second, none on a message
    let _second = t.ask("Stand-in", "Second question", &YES_OR_NO);
    t.wait(5, "two questions, each heard", |t| t.has_buttons(&[3, 2]) && t.sounds() == 2);
    let _third = t.ask("Stand-in", "Third question", &ALLOW_OR_DENY);
    t.tell("Message 5", &[]);
    t.wait(5, "a message beside the two", |t| t.has_buttons(&[3, 2, 0]));
    t.wait(10, "gone after its time", |t| t.has_buttons(&[3, 2]));
    assert_eq!(t.sounds(), 2, "the third question waits its turn");
    t.click(t.card_buttons()[0][2]);
    t.answer(&mut first, "deny");
    t.wait(5, "the third question in the free place", |t| t.has_buttons(&[2, 3]) && t.sounds() == 3);
}

/// The pointer on a pop-up holds that one, and those below it, or it would slide from under the pointer: one above it goes when its
/// time is up, and nothing ticks while the pointer rests. When the pointer leaves, the rest goes. One that came up under a mouse at
/// rest was not meant and goes after its time. A finger holds them the same way until it is lifted, and so does typing into one's
/// reply field until it ends.
#[test]
fn a_pointer_at_rest_holds_the_pop_up_it_is_on() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a pointer on a pop-up");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[("YGGDRASIL_PANEL_TOAST_MS", "1500")], |_| {});
    t.tell("Above it", &[]);
    let mut q = t.ask("Firewall", "Under the pointer", &ALLOW_OR_DENY);
    t.tell("Below it", &["read", "Mark as read", "mute", "Mute"]);
    t.wait(5, "all three", |t| t.has_buttons(&[0, 3, 2]));
    let title = |t: &Asked, i: usize| (layer(&t.comp.layers(), "yggdrasil-toast").unwrap().at.0 + 200, t.cards()[i].0 + 40);
    let place = title(&t, 1);
    t.moved_onto(place);
    t.wait(5, "the one above gone after its time", |t| t.has_buttons(&[3, 2]));
    assert!((title(&t, 0).1 - place.1).abs() < 5, "the question is still under the pointer: {:?}, {place:?}", title(&t, 0));
    std::thread::sleep(Duration::from_millis(1700));
    let still = wakeups_of_all(&t.p, 2500);
    assert!(still <= 3, "the pointer rests on it: {still} wake-ups in 2.5 s");
    assert!(t.has_buttons(&[3, 2]), "the one below stays");
    t.comp.must("pointer 100 300");
    t.wait(3, "the pointer gone: the message goes too", |t| t.has_buttons(&[3]));

    // the pointer is where the next one comes up
    t.comp.must(&format!("pointer {} {}", place.0, t.cards()[0].0 + 40));
    t.tell("Under a mouse at rest", &[]);
    t.wait(5, "it is there", |t| t.has_buttons(&[3, 0]));
    t.wait(4, "it went after its time", |t| t.has_buttons(&[3]));
    // one that the pointer was moved onto stays until it leaves
    t.comp.must("pointer 100 300");
    t.tell("Held", &[]);
    t.wait(5, "it is there", |t| t.has_buttons(&[3, 0]));
    t.moved_onto(title(&t, 1));
    std::thread::sleep(Duration::from_millis(2000));
    assert!(t.has_buttons(&[3, 0]), "held: {:?}", t.cards());
    t.comp.must("pointer 100 300");
    t.wait(3, "let go", |t| t.has_buttons(&[3]));

    t.touchscreen();
    t.tell("Under a finger", &[]);
    t.wait(5, "it is there", |t| t.has_buttons(&[3, 0]));
    // (on the question's title, where a tap does nothing)
    let (x, y) = title(&t, 0);
    t.comp.must(&format!("touch-down 0 {} {y}", x - 5));
    t.comp.must(&format!("touch-move 0 {x} {y}"));
    std::thread::sleep(Duration::from_millis(2000));
    assert!(t.has_buttons(&[3, 0]), "held by the finger: {:?}", t.cards());
    t.comp.must("touch-up 0");
    t.wait(3, "the finger lifted", |t| t.has_buttons(&[3]));

    t.tell("Typed into", &["inline-reply", "Reply"]);
    t.wait(5, "it is there", |t| t.cards().len() == 2);
    let toast = layer(&t.comp.layers(), "yggdrasil-toast").cloned().unwrap();
    t.click((toast.at.0 + 100, toast.at.1 + toast.size.1 - 29));
    t.wait(5, "the keyboard in its reply field", |t| t.comp.focus().starts_with("layer\tyggdrasil-toast\t"));
    t.comp.must("type later");
    std::thread::sleep(Duration::from_millis(3000));
    assert_eq!(t.cards().len(), 2, "held while somebody types into it");
    t.comp.must("key Escape");
    t.wait(3, "no longer typed into", |t| t.has_buttons(&[3]));
    assert!(t.waits(&mut q));
}

/// Over a full-screen window on their own screen (a film's stand-in) a question pops up with its sound but has only the time of any
/// other pop-up, and one that was up longer goes at once; both wait in the list. They are back without a sound once nothing on that
/// screen is full screen: the film is minimized, on another desktop, or ends. The film's screen decides, not the one with the
/// keyboard; and one whose app withdrew it meanwhile is not back.
#[test]
fn a_question_over_a_full_screen_window_goes_and_comes_back_after_it() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "a question over a full-screen window");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[], |_| {});
    let mut c = t.comp.connect();
    let (_k, _p) = c.input();
    t.comp.must("pointer 200 300");
    let film = c.window("test.film", "Film");
    c.draw(&film, (400, 300), BLUE);
    t.comp.wait(10, "the film with the keyboard", |c| c.focus() == "window\ttest.film\tFilm");
    let mut early = t.ask("Firewall", "Asked before the film", &ALLOW_OR_DENY);
    t.wait(5, "its pop-up", |t| t.shows(&[true]));
    std::thread::sleep(STAYS);
    film.toplevel.set_fullscreen(None);
    c.until("the film full screen", |s| s.wins[film.index].size == (800, 600));
    assert_eq!(settle(&t.comp, &mut c, &film, "test.film", BLUE).rect(), (0, 0, 800, 600));
    t.wait(3, "it had its time: away from the film at once", |t| !t.pops_up());

    // asked over it
    let (sounds, since) = (t.sounds(), Instant::now());
    let _late = t.ask("Stand-in", "Asked over the film", &YES_OR_NO);
    let mut app = Caller::new(&t.bus);
    let withdrawn = app.asks(0, "Stand-in", "Withdrawn over the film", &YES_OR_NO);
    t.wait(5, "their pop-ups over the film, with their sounds", |t| t.shows(&[true, true]) && t.sounds() == sounds + 2);
    t.wait(10, "gone after their ordinary time", |t| !t.pops_up());
    assert!(since.elapsed() >= STAYS, "not before it: {:?}", since.elapsed());
    app.closes(withdrawn);
    assert_eq!(t.comp.focus(), "window\ttest.film\tFilm", "the film keeps the keyboard");

    // work on a second screen: the film is still full screen on its own
    t.comp.must("add-output 800x600");
    t.comp.must("pointer 1200 300");
    let work = c.window("test.work", "Work");
    c.draw(&work, (400, 300), RED);
    t.comp.wait(10, "work with the keyboard", |c| c.focus() == "window\ttest.work\tWork");
    std::thread::sleep(Duration::from_millis(700));
    assert!(!t.pops_up(), "not back over the film: {:?}", t.cards());
    let _third = t.ask("Stand-in", "Asked at work", &YES_OR_NO);
    t.wait(5, "its pop-up over the film", |t| t.shows(&[true]) && t.sounds() == sounds + 3);
    t.wait(10, "gone after its ordinary time", |t| !t.pops_up());

    // the film away and back in each way there is; the questions that wait come and go with it
    let clients = t.comp.must("clients");
    let id_of = |app: &str| clients.iter().find(|l| l.contains(app)).and_then(|l| l.split('\t').next()).expect(app);
    let (id, work_id) = (id_of("test.film"), id_of("test.work"));
    for (what, away, back) in [
        ("minimized", format!("minimize {id}"), format!("activate {id}")),
        ("on a desktop that is not shown", "workspace 2".to_string(), "workspace 1".to_string()),
        ("sent to another desktop", format!("send {id} 2"), "workspace 2".to_string()),
    ] {
        // (the keyboard is at work again, so that a film sent away changes nothing else the panel hears of)
        t.comp.must(&format!("activate {work_id}"));
        t.wait(5, "work with the keyboard", |t| t.comp.focus() == "window\ttest.work\tWork");
        std::thread::sleep(Duration::from_millis(300));
        t.comp.must(&away);
        t.wait(5, &format!("the film {what}: the two oldest questions back"), |t| t.has_buttons(&[3, 2]));
        t.comp.must(&back);
        // the bar goes with it, and the pop-ups are made anew at once
        std::thread::sleep(STAYS);
        t.wait(5, &format!("the film no longer {what}: away after their time"), |t| !t.pops_up());
    }

    // it ends while a window on the other screen is full screen, and has the keyboard: that one is not in the pop-ups' way
    t.comp.must("pointer 1200 300");
    let game = c.window("test.game", "Game");
    c.draw(&game, (400, 300), RED);
    t.comp.wait(10, "the game with the keyboard", |c| c.focus() == "window\ttest.game\tGame");
    t.wait(5, "the film's screen with its bar", |t| {
        t.comp.layers().iter().any(|l| (l.namespace.as_str(), l.output.as_str()) == ("yggdrasil-panel", "HEADLESS-1") && l.size.0 > 0)
    });
    game.toplevel.set_fullscreen(None);
    c.until("the game full screen", |s| s.wins[game.index].size == (800, 600));
    assert_eq!(settle(&t.comp, &mut c, &game, "test.game", RED).rect(), (800, 0, 800, 600));
    assert!(!t.pops_up(), "nothing over the film: {:?}", t.cards());
    film.toplevel.destroy();
    film.xdg.destroy();
    film.surface.destroy();
    c.roundtrip();
    t.wait(5, "the film ended: back", |t| t.has_buttons(&[3, 2]));
    std::thread::sleep(STAYS + Duration::from_millis(700));
    assert!(t.has_buttons(&[3, 2]), "and there to stay");
    assert_eq!(t.sounds(), sounds + 3, "without a sound");
    t.click(t.card_buttons()[0][2]);
    t.answer(&mut early, "deny");
    t.wait(3, "the next one in its place", |t| t.has_buttons(&[2, 2]));
}

/// Over a full-screen window every list of kept notifications opens and stays, with the keyboard, until it is closed: that is where
/// a question whose pop-up had its time there is answered. The bar and the dock stay away meanwhile and after it, and come back when
/// the film ended behind the list.
#[test]
fn a_question_is_answered_in_a_list_over_a_full_screen_window() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "a list over a full-screen window");
    for l in [NOTCH, CENTRE, PANE] {
        let what = l.what;
        let mut t = Asked::start_on(ONE_SCREEN, &panel, l.conf, &[("YGGDRASIL_PANEL_TOAST_MS", "300")], |_| {});
        let bars = |t: &Asked| {
            let bar = |n: &str| ["yggdrasil-panel", "yggdrasil-dock", "yggdrasil-taskbar"].contains(&n);
            t.comp.layers().iter().filter(|l| bar(&l.namespace)).count()
        };
        let had = bars(&t);
        let mut c = t.comp.connect();
        let (_k, _p) = c.input();
        t.comp.must("pointer 200 500");
        let film = c.window("test.film", "Film");
        c.draw(&film, (400, 300), BLUE);
        t.wait(10, "the film with the keyboard", |t| t.comp.focus() == "window\ttest.film\tFilm");
        film.toplevel.set_fullscreen(None);
        c.until("the film full screen", |s| s.wins[film.index].size == (1600, 900));
        settle(&t.comp, &mut c, &film, "test.film", BLUE);
        t.wait(10, &format!("{what}: the film without the bar"), |t| bars(t) == 0 && t.comp.focus() == "window\ttest.film\tFilm");
        let mut q = t.ask("Firewall", "Asked over the film", &ALLOW_OR_DENY);
        t.wait(5, &format!("{what}: its pop-up gone after its time"), |t| t.sounds() == 1 && !t.pops_up());
        t.panel_call(l.open);
        let its_buttons = |t: &Asked| {
            let all = t.buttons(OVER_FILM);
            all.iter().any(|b| all.iter().filter(|o| (o.1 - b.1).abs() < 6).count() == 3)
        };
        t.wait(5, &format!("{what}: its buttons in the list"), its_buttons);
        // (the pointer at the edge that the dock comes out at)
        t.comp.must("pointer 800 899");
        std::thread::sleep(Duration::from_millis(600));
        t.shot(&format!("over-film-{}", what.replace("the ", "")));
        let open = |t: &Asked| t.comp.focus().starts_with("layer\tyggdrasil-popup\t");
        assert!(open(&t) && its_buttons(&t) && bars(&t) == 0, "{what}: {} {:?}", t.comp.focus(), t.comp.layers());
        t.comp.must("pointer 200 500");
        t.keys(if l.conf == NOTCH.conf { &["Down", "Return"] } else { &["Tab", "Return"] });
        t.answer(&mut q, "allow");
        // closed: the film as before, the bar not even for a moment
        let aside = |t: &Asked| t.p.log().matches("step aside there").count();
        let before = aside(&t);
        t.comp.must("key Escape");
        t.wait(5, &format!("{what}: the film has the keyboard again"), |t| t.comp.focus() == "window\ttest.film\tFilm");
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!((bars(&t), aside(&t)), (0, before), "{what}: the bar stays away\n{}", t.p.log());
        // it ends behind the open list
        t.panel_call(l.open);
        t.wait(5, &format!("{what}: open again"), open);
        film.toplevel.destroy();
        film.xdg.destroy();
        film.surface.destroy();
        c.roundtrip();
        std::thread::sleep(Duration::from_millis(400));
        assert!(open(&t), "{what}: still open: {:?}", t.comp.layers());
        t.comp.must("key Escape");
        t.wait(5, &format!("{what}: closed, and the bar back"), |t| !open(t) && bars(t) == had);
    }
}

/// Quick settings open in the pop-ups' corner: a question that was up longer than its ordinary time makes way for them, one that
/// comes meanwhile has that time, and both are back without a sound when they close; not one of an app muted meanwhile. The
/// shortcuts card, which covers the screen, counts the same; the start menu does not reach there and changes nothing.
#[test]
fn a_question_makes_way_for_what_the_panel_opens_in_its_corner() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "a question and quick settings");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/screenshots/panel-fixture.json").display().to_string();
    let env = [("YGGDRASIL_PANEL_FIXTURE", fixture.as_str())];
    let mut t = Asked::start_on(ONE_SCREEN, &panel, CENTRE.conf, &env, |_| {});
    let open = |t: &Asked| layer(&t.comp.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0);
    let _before = t.ask("Firewall", "Asked before", &ALLOW_OR_DENY);
    t.wait(LONG, "its pop-up", |t| t.has_buttons(&[3]));
    t.panel_call(&["ToggleStart"]);
    t.wait(LONG, "the start menu", open);
    std::thread::sleep(STAYS);
    assert!(t.has_buttons(&[3]), "it stays beside the start menu");
    t.panel_call(&["ToggleStart"]);
    t.wait(LONG, "the start menu closed", |t| !open(t));

    let called = Instant::now();
    t.panel_call(&["ToggleQuickSettings"]);
    t.wait(LONG, "quick settings", open);
    let opened = Instant::now();
    t.wait(LONG, "it had its time: away from them", |t| !t.pops_up());
    // (a computer on which they took long to open may take as long again)
    let at_once = STAYS.max(2 * (opened - called));
    assert!(opened.elapsed() < at_once, "not only after its time once more: {:?}, {at_once:?}", opened.elapsed());
    let (sounds, since) = (t.sounds(), Instant::now());
    let _muted = t.ask("Muted", "Asked by a muted app", &ALLOW_OR_DENY);
    let _meanwhile = t.ask("Stand-in", "Asked meanwhile", &YES_OR_NO);
    // (a player may only have started when its pop-up is gone again)
    let seen = std::cell::Cell::new(false);
    t.wait(LONG, "over quick settings, with their sounds", |t| {
        seen.set(seen.get() || t.pops_up());
        seen.get() && t.sounds() == sounds + 2
    });
    t.wait(LONG, "gone after their ordinary time", |t| !t.pops_up());
    assert!(since.elapsed() >= STAYS && open(&t), "not before it: {:?}", since.elapsed());
    t.set("notifications.conf", "muted = muted\n");
    t.comp.must("key Escape");
    t.wait(LONG, "quick settings closed: back, but for the muted app's", |t| !open(t) && t.has_buttons(&[3, 2]));
    assert!(t.kept("Asked by a muted app"), "that one is in the list");

    std::thread::sleep(STAYS);
    t.panel_call(&["ToggleShortcuts"]);
    t.wait(LONG, "away from the shortcuts", |t| !t.pops_up());
    t.panel_call(&["ToggleShortcuts"]);
    t.wait(LONG, "back after them", |t| t.has_buttons(&[3, 2]));
    assert_eq!(t.sounds(), sounds + 2, "without a sound");
}

/// However small the screen and large the text, every list shows a question that waits, with its buttons, below however many newer
/// notifications: it scrolls to it, and the month makes way. The keyboard answers what is there to be seen: Enter on a button that
/// was scrolled out of sight shows it again and does not press it.
#[test]
fn a_waiting_question_has_room_in_every_list() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "a question on a small screen");
    let newer: Vec<String> = (1..=12).map(|i| said(i, &format!("App {i}"), "Something newer", "")).collect();
    // the pop-ups, which are not looked at, are soon out of the lists' way
    let env = [("YGGDRASIL_PANEL_TOAST_MS", "200")];
    let mut t = Asked::start_on(ONE_SCREEN, &panel, "", &env, |dir| kept_before(dir, &newer));
    for (size, text) in [("1366x768", 150), ("1920x1080", 175)] {
        for l in [NOTCH, CENTRE, PANE] {
            let what = format!("{} at {size} with text at {text} %", l.what);
            let (w, h) = t.on_screen(size, text, l);
            let mut q = t.ask("Firewall", "Asked on a small screen", &YES_OR_NO);
            t.panel_call(l.open);
            // in the notch's card under its titles, or at the right edge, there under the pane's calendar
            let (wide, titles) = (440 * text / 100, 40 * text / 100);
            let list = match l.what {
                "the notch" => ((w - wide) / 2, titles, wide, h - titles),
                "the pane" => (w - wide, h * 6 / 10, wide, h * 4 / 10),
                _ => (w - wide, 0, wide, h),
            };
            let drawn = |t: &Asked| t.buttons(list).len();
            t.wait(10, &format!("{what}: its buttons"), |t| drawn(t) == 2 && !t.pops_up());
            t.shot(&format!("room-{}-{size}-{text}", l.what.replace("the ", "")));
            // the wheel takes them out of sight, from under the keyboard, which brings them back
            t.keys(&["Down"]);
            t.comp.must(&format!("pointer {} {}", list.0 + list.2 / 2, list.1 + list.3 / 2));
            t.comp.must("wheel -1");
            t.wait(3, &format!("{what}: scrolled away"), |t| drawn(t) == 0);
            t.keys(&["Return", "Down"]);
            t.wait(3, &format!("{what}: shown again"), |t| drawn(t) == 2);
            assert!(t.waits(&mut q), "{what}: Enter pressed a button out of sight");
            t.keys(&["Return"]);
            t.answer(&mut q, "yes");
            t.comp.must("key Escape");
            t.wait(5, &format!("{what}: closed"), |t| layer(&t.comp.layers(), "yggdrasil-popup").is_none());
        }
    }
    // a screen too low even for that: its words are there, its buttons are not, and Enter presses none that nobody can see
    t.on_screen("800x300", 150, NOTCH);
    let mut q = t.ask("Firewall", "Asked on a very low screen", &YES_OR_NO);
    t.panel_call(NOTCH.open);
    let words = |t: &Asked| t.eye.look((170, 78, 120, 16)).rgb.iter().any(|c| *c > 200);
    t.wait(10, "the question on a very low screen", |t| words(t) && !t.pops_up());
    t.shot("room-too-low");
    t.keys(&["Down", "Return"]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(t.waits(&mut q), "Enter pressed a button that is not drawn: {}", q.log());
}

/// The kept list in the notch: a question that waits has its buttons there, also in a folded group and after its pop-up was
/// closed; they answer it by a click and by the keyboard alone (Down from the section's title, the arrows, Enter), which then is on
/// no button: Enter once more answers nothing. The keyboard leaves a question that gets other buttons, and the buttons altogether
/// when the list closes. They go when its program ends, and after a restart of the panel, which nobody waits for, there are none.
#[test]
fn a_question_is_answered_in_the_notchs_list() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "a question in the notch's list");
    let mut t = Asked::start(&panel, NOTCH.conf);
    let mut mouse = t.ask("Firewall", "By the mouse", &ALLOW_OR_DENY);
    t.wait(5, "its pop-up", |t| t.shows(&[true]));
    let x = layer(&t.comp.layers(), "yggdrasil-toast").unwrap().at.0;
    t.click((x + 342, t.cards()[0].0 + 15));
    t.wait(3, "its pop-up closed", |t| t.cards().is_empty());
    let mut keys = t.ask("Stand-in", "By the keyboard", &YES_OR_NO);
    t.tell("Something newer", &["read", "Mark as read", "mute", "Mute"]);
    t.panel_call(NOTCH.open);
    t.wait(10, "the list, with the buttons of the two that wait", |t| t.lists(NOTCH, 5));

    // the newest group first: the stand-in's question, then the firewall's
    t.click(t.buttons(NOTCH.area)[3]);
    t.answer(&mut mouse, "all");
    t.wait(3, "its buttons gone with it", |t| t.lists(NOTCH, 2) && !t.kept("By the mouse"));
    assert!(t.comp.focus().starts_with("layer\tyggdrasil-popup\t"), "the notch is still open: {}", t.comp.focus());
    let mut firewall = Caller::new(&t.bus);
    let next = firewall.asks(0, "Firewall", "Not meant", &ALLOW_OR_DENY);
    t.wait(5, "another one's buttons", |t| t.lists(NOTCH, 5));
    // the last button of the second: the arrows go down, back up from the first to the title, and along
    t.keys(&["Down", "Up", "Down", "Down", "Right", "Return"]);
    t.answer(&mut keys, "no");
    t.wait(3, "the ordinary one has no buttons", |t| t.lists(NOTCH, 3) && t.kept("Something newer"));
    t.keys(&["Return"]);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(firewall.heard(), [], "Enter once more");

    // its app asks something else in its place, once the last button has the keyboard's ring
    let deny = t.buttons(NOTCH.area)[2];
    let button = |t: &Asked| t.eye.look((deny.0 - 30, deny.1 - 15, 60, 30)).rgb;
    let plain = button(&t);
    t.keys(&["Down", "Right", "Right"]);
    t.wait(5, "the keyboard on the last button", |t| button(t) != plain);
    assert_eq!(firewall.asks(next, "Firewall", "Asks something else", &["keep=Keep", "erase=Erase all"]), next);
    // (a button with the ring is none for `lists`)
    t.wait(5, "its two buttons", |t| t.kept("Asks something else") && t.lists(NOTCH, 2));
    t.keys(&["Return"]);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(firewall.heard(), [], "the keyboard was on a button that is gone");
    // closed with the keyboard on a button, and opened again
    t.keys(&["Down", "Escape"]);
    t.wait(5, "the list closed", |t| layer(&t.comp.layers(), "yggdrasil-popup").is_none());
    t.panel_call(NOTCH.open);
    t.wait(5, "the list again", |t| t.lists(NOTCH, 2));
    t.keys(&["Return"]);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(firewall.heard(), [], "the keyboard starts at the title");
    t.keys(&["Down", "Return"]);
    firewall.answered(next, "keep");

    // a click, Down and Enter that the panel, busy, comes to all at once: the question that takes the answered one's place then was
    // not there to be read
    let [below, above] = ["Below", "Above"].map(|q| firewall.asks(0, q, q, &YES_OR_NO));
    t.wait(5, "both", |t| t.lists(NOTCH, 4));
    let yes = t.buttons(NOTCH.area)[0];
    t.comp.must(&format!("pointer {} {}", yes.0, yes.1));
    std::thread::sleep(2 * SEEN);
    while_stopped(t.p.child.id(), || drop(["click", "key Down", "key Return"].map(|c| t.comp.must(c))));
    firewall.answered(above, "yes");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(firewall.heard(), [], "Enter was not for the one that slid up");
    t.comp.must("pointer 100 300");
    t.wait(5, "the one that slid up, the ring on its first button", |t| t.lists(NOTCH, 1));
    t.keys(&["Return"]);
    firewall.answered(below, "yes");
    // the same while the list's last picture, another button lit in it, is still on its way to the screen
    let [below, above] = ["Below again", "Above again"].map(|q| firewall.asks(0, q, q, &YES_OR_NO));
    t.wait(5, "both again", |t| t.lists(NOTCH, 4));
    let [yes, no] = [t.buttons(NOTCH.area)[0], t.buttons(NOTCH.area)[1]];
    t.comp.must(&format!("pointer {} {}", yes.0, yes.1));
    std::thread::sleep(2 * SEEN);
    t.comp.must("flips HEADLESS-1 stop");
    t.comp.must(&format!("pointer {} {}", no.0, no.1));
    std::thread::sleep(Duration::from_millis(30));
    while_stopped(t.p.child.id(), || drop(["click", "key Down", "key Return"].map(|c| t.comp.must(c))));
    firewall.answered(above, "no");
    std::thread::sleep(Duration::from_millis(300));
    t.comp.must("flips HEADLESS-1 run");
    assert_eq!(firewall.heard(), [], "Enter was not for the one that slid up, whose new place is not drawn yet");
    t.comp.must("pointer 100 300");
    t.wait(5, "the one that slid up again, the ring on its first button", |t| t.lists(NOTCH, 1));
    t.keys(&["Return"]);
    firewall.answered(below, "yes");

    // its program ends while the list is open
    let ended = t.ask("Stand-in", "Not answered in time", &YES_OR_NO);
    t.wait(5, "its buttons", |t| t.lists(NOTCH, 2));
    drop(ended);
    t.wait(3, "its buttons gone", |t| t.lists(NOTCH, 0));
    assert!(t.kept("Not answered in time"), "it stays in the list");

    // the panel starts anew while one waits
    let mut old = t.ask("Firewall", "Asked before the restart", &ALLOW_OR_DENY);
    t.wait(5, "its buttons", |t| t.lists(NOTCH, 3));
    t.p.child.kill().unwrap();
    t.p.child.wait().unwrap();
    t.p = Asked::panel(&t.comp, &t.bus, &panel, &[]);
    t.panel_call(NOTCH.open);
    let row = |t: &Asked| t.eye.look((800, 46, 1, 1)).at(0, 0) == (16, 16, 16);
    t.wait(10, "the list after the restart", row);
    assert_eq!(t.buttons(NOTCH.area), [], "no dead buttons");
    assert!(t.kept("Asked before the restart"), "it is in the list");
    assert!(t.cards().is_empty(), "no pop-up of it: {:?}", t.cards());
    assert!(t.waits(&mut old), "not answered: {}", old.log());
}

/// An ordinary notification's buttons and its reply field are in the kept lists too, for as long as its app is there: a click on a
/// button tells the app, and so does a reply typed there, begun with the mouse or with the keys.
#[test]
fn a_chat_is_answered_in_every_list() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "a chat answered in the lists");
    const CHAT: [&str; 4] = ["default=Open", "read=Mark as read", "mute=Mute", "inline-reply=Reply"];
    for l in [NOTCH, CENTRE, PANE] {
        let mut t = Asked::start(&panel, l.conf);
        let mut chat = Caller::new(&t.bus);
        // (what is said of an ordinary notification goes to all who listen, as apps do)
        let mut rule = vec![];
        put_text(&mut rule, &format!("type='signal',interface='{NOTIFICATIONS}'"));
        chat.on_bus("AddMatch", "s", rule);
        let first = chat.notify(0, ["Chat", "Lunch at noon?", ""], &CHAT, false);
        t.panel_call(l.open);
        // (Send is a button to `lists`)
        t.wait(10, &format!("{}: two buttons and a reply field", l.what), |t| t.lists(l, 3));
        t.click(t.buttons(l.area)[1]);
        chat.answered(first, "mute");

        let replied = |chat: &mut Caller, id: u32, text: &str| {
            assert_eq!(chat.told(2), [("NotificationReplied".into(), id, text.into()), ("NotificationClosed".into(), id, "2".into())]);
        };
        let second = chat.notify(0, ["Chat", "And tomorrow?", ""], &CHAT, false);
        t.wait(5, "its reply field", |t| t.lists(l, 3));
        let send = t.buttons(l.area)[2];
        t.click((send.0 - 100, send.1));
        t.keys(&["n", "o", "x", "BackSpace"]);
        t.keys(&["Return"]);
        replied(&mut chat, second, "no");

        let third = chat.notify(0, ["Chat", "Friday?", ""], &CHAT, false);
        t.wait(5, "its reply field", |t| t.lists(l, 3));
        // left with Escape: the text stays, and the list open
        // (in the notification centre the notification itself is a place for the keyboard too, before its buttons)
        if l.conf == CENTRE.conf {
            t.keys(&["Down"]);
        }
        t.keys(&["Down", "Down", "Return", "o", "Escape", "Return", "k", "Return"]);
        replied(&mut chat, third, "ok");

        chat.notify(0, ["Chat", "Bye", ""], &CHAT, false);
        t.wait(5, "its reply field", |t| t.lists(l, 3));
        drop(chat);
        t.wait(5, "nothing to press once its app is gone", |t| t.lists(l, 0) && t.kept("Bye"));
    }
}

/// The kept list at the right edge: the notification centre of the Windows-style layout and the macOS-style layout's pane under
/// the calendar. Open, it takes the keyboard and shows a waiting question's buttons; a click answers it, and so do Tab and Enter.
/// It lies over the pop-ups' corner, so the question's pop-up, once it had its ordinary time, is away while it is open and back
/// when it closes. The pane's list has the style's colours: dark on light, or white on black with outlined buttons.
#[test]
fn a_question_is_answered_in_the_list_at_the_right_edge() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "a question in the list at the right edge");
    for l in [CENTRE, PANE] {
        let what = l.what;
        let mut t = Asked::start(&panel, l.conf);
        let mut keys = t.ask("Firewall", "By the keyboard", &ALLOW_OR_DENY);
        let mut mouse = t.ask("Stand-in", "By the mouse", &YES_OR_NO);
        t.wait(5, &format!("{what}: the pop-ups"), |t| t.shows(&[true, true]));
        std::thread::sleep(STAYS);
        assert!(t.pops_up(), "{what}: the pop-ups stay");
        t.panel_call(l.open);
        t.wait(5, &format!("{what}: the keyboard"), |t| t.comp.focus().starts_with("layer\tyggdrasil-popup\t"));
        t.wait(5, &format!("{what}: the pop-ups away, the buttons of both"), |t| t.lists(l, 5));
        t.comp.must("key Escape");
        t.wait(5, &format!("{what}: closed, the pop-ups back"), |t| t.shows(&[true, true]));
        t.panel_call(l.open);
        t.wait(5, &format!("{what}: the buttons again"), |t| t.lists(l, 5));
        if l.conf == PANE.conf {
            // the lettering of the last button, the darkest and the lightest of it
            let shades = |t: &Asked, (x, y): (i32, i32)| {
                let green = t.eye.look((x - 14, y - 6, 28, 16)).rgb.into_iter().skip(1).step_by(3);
                green.fold((255, 0), |(least, most), g| (g.min(least), g.max(most)))
            };
            let deny = t.buttons(l.area)[4];
            t.set("appearance.conf", "style = light\n");
            t.wait(5, "the pane in the light style", |t| matches!(shades(t, deny), (..60, 170..)));
            t.shot("pane-light");
            t.set("panel.conf", &format!("{}high_contrast = yes\n", l.conf));
            t.wait(5, "the pane with high contrast", |t| matches!(shades(t, deny), (..30, 250..)));
            t.shot("pane-contrast");
            t.set("panel.conf", l.conf);
            t.set("appearance.conf", "style = dark\n");
            t.wait(5, "the pane as it was", |t| t.lists(l, 5));
        }
        // the newest first
        t.click(t.buttons(l.area)[1]);
        t.answer(&mut mouse, "no");
        t.wait(3, &format!("{what}: the other one's buttons"), |t| t.lists(l, 3));
        t.keys(&["Tab", "Tab", "Tab", "Return"]);
        t.answer(&mut keys, "deny");
        t.wait(3, &format!("{what}: no buttons left"), |t| t.lists(l, 0));
        t.comp.must("key Escape");
        t.wait(5, &format!("{what}: closed"), |t| layer(&t.comp.layers(), "yggdrasil-popup").is_none());
        assert!(!t.pops_up(), "{what}: no pop-up left: {:?}", t.cards());
    }
}

/// A near miss does nothing: a click on a question beside its buttons, on its pop-up or in a list, neither answers it nor puts it
/// away. Only one whose app says what such a click means (its action "default") is answered by it, and only the x puts one away.
#[test]
fn a_click_beside_a_questions_buttons_does_nothing() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a click beside a button");
    let mut t = Asked::start(&panel, NOTCH.conf);
    let mut q = t.ask("Firewall", "Nearly missed", &ALLOW_OR_DENY);
    t.wait(5, "its pop-up", |t| t.shows(&[true]));
    // on its title, right of its last button, and between the first two
    let beside = |b: &[(i32, i32)]| [(b[0].0, b[0].1 - 40), (b[2].0 + 50, b[2].1), ((b[0].0 + b[1].0) / 2 - 6, b[0].1)];
    let opens = ["default=Open", "yes=Yes", "no=No"];
    for list in [false, true] {
        let buttons = |t: &Asked| if list { t.buttons(NOTCH.area) } else { t.card_buttons().concat() };
        if list {
            t.panel_call(NOTCH.open);
            t.wait(5, "the list", |t| t.lists(NOTCH, 3));
        }
        for place in beside(&buttons(&t)) {
            t.click(place);
            std::thread::sleep(Duration::from_millis(200));
            assert!(t.waits(&mut q) && buttons(&t).len() == 3, "in the list {list}, a click at {place:?}: {}", q.log());
        }
        let title = format!("Opens its app {list}");
        let mut own = t.ask("Stand-in", &title, &opens);
        t.wait(5, "its buttons too", |t| buttons(t).len() == 5);
        // in the list the newest is on top, among the pop-ups at the bottom
        let own_yes = buttons(&t)[if list { 0 } else { 3 }];
        t.click((own_yes.0, own_yes.1 - 40));
        t.answer(&mut own, "default");
        t.wait(5, "the other one's buttons left", |t| t.kept("Nearly missed") && !t.kept(&title));
    }
    // (the click that opened the app closed the list)
    t.wait(5, "the list closed", |t| layer(&t.comp.layers(), "yggdrasil-popup").is_none());
    t.panel_call(NOTCH.open);
    t.wait(5, "the list with it", |t| t.lists(NOTCH, 3));
    let mut away = t.ask("Stand-in", "Put away", &YES_OR_NO);
    t.wait(5, "the list with one more", |t| t.lists(NOTCH, 5));
    t.click_x((937, t.buttons(NOTCH.area)[0].1 - 51));
    t.wait(5, "put away by its x", |t| !t.kept("Put away"));
    assert!(away.wait_exit(5).is_some() && away.log().lines().count() == 1, "unanswered: {}", away.log());
    assert!(t.waits(&mut q) && t.kept("Nearly missed"));
}

/// An app muted while its question is on screen, or all pop-ups switched off: the pop-up goes, and the question stays in the list
/// with its buttons. The full list drops its oldest notification for a new one, but no question that waits; one that finds it full of
/// those is refused, which its program is told.
#[test]
fn a_question_stays_in_the_list_without_its_pop_up() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a question of a muted app");
    // the list one short of full
    let old = |i: u32| format!(r#"{{"id":{i},"app":"App","summary":"Kept long ago {i} of 199","time":{i}}}"#);
    let old: Vec<String> = (1..=199).map(old).collect();
    let mut t = Asked::start_on(ONE_SCREEN, &panel, NOTCH.conf, &[], |dir| kept_before(dir, &old));
    // in the place of the oldest, as its app may have it, and then the list is full
    let mut muted = t.send(&["-t", "0", "-r", "1"], "Firewall", "Asked by a muted app", &ALLOW_OR_DENY);
    let mut other = t.ask("Stand-in", "Asked by another", &YES_OR_NO);
    t.tell("One too many", &[]);
    assert!(t.kept("Asked by a muted app") && t.kept("Asked by another"), "both in the full list");
    assert!(!t.kept("ago 1 of 199") && !t.kept("ago 2 of 199") && t.kept("ago 3 of 199"), "the oldest other one went");
    t.wait(10, "their pop-ups", |t| t.shows(&[true, true]));
    t.set("notifications.conf", "muted = firewall\n");
    t.wait(3, "the muted app's gone", |t| t.has_buttons(&[2]));
    t.set("panel.conf", &format!("{}notify_toasts = no\n", NOTCH.conf));
    t.wait(3, "none with pop-ups off", |t| !t.pops_up());
    t.panel_call(NOTCH.open);
    t.wait(5, "both in the list", |t| t.lists(NOTCH, 5));
    // as many as the list holds, none of which can go: the next one's program is told that nobody will answer it
    t.comp.must("key Escape");
    let mut many = Caller::new(&t.bus);
    let asked: Vec<u32> = (3..=201).map(|i| many.asks(0, "Asks much", &format!("Question {i}."), &YES_OR_NO)).collect();
    t.wait(10, "the last that has room", |t| t.kept("Question 200."));
    assert_eq!(many.told(1), [("NotificationClosed".into(), asked[198], "4".into())]);
    assert!(!t.kept("Question 201.") && t.waits(&mut muted) && t.waits(&mut other), "the others still wait");
}

/// One press answers one question, and only one that was there to be read: as one is answered the next slides into its place, and a
/// new one shifts them all. Clicked, tapped or with Enter pressed over and over, each is answered only once it has been there for
/// its moment (a longer one here, so that a slow computer is as quick as this test), in the pop-ups and in all three lists.
#[test]
fn one_press_answers_no_question_that_only_just_came_there() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "a press on a question that just came");
    const MOMENT: Duration = Duration::from_millis(1000);
    let click = |t: &Asked| drop(t.comp.must("click"));
    for l in [NOTCH, CENTRE, PANE] {
        let what = l.what;
        let env = [("YGGDRASIL_PANEL_SEEN_MS", "1000"), ("YGGDRASIL_PANEL_TOAST_MS", "300")];
        let mut t = Asked::start_on(ONE_SCREEN, &panel, l.conf, &env, |_| {});
        // the pop-ups, once
        if what == NOTCH.what {
            let came = Instant::now();
            let [mut one, mut two] = ["One pops up", "Two pops up"].map(|q| t.ask("Stand-in", q, &ALLOW_OR_DENY));
            t.wait(5, "both pop-ups", |t| t.shows(&[true, true]));
            let allow = t.card_buttons()[1][0];
            t.comp.must(&format!("pointer {} {}", allow.0, allow.1));
            let at = t.pressed((&mut two, "Two pops up"), came, MOMENT, "a click on a pop-up", &click);
            t.pressed((&mut one, "One pops up"), at, MOMENT / 2, "a tap where the next one slid in", &|t| {
                t.comp.must(&format!("touch-down 0 {} {}", allow.0, allow.1));
                t.comp.must("touch-up 0");
            });
        }

        // so many that the notification centre, which hangs from its foot and is as tall as they need, stays full; the newest first
        let titles = [5, 4, 3, 2, 1, 0].map(|i| format!("Question {i}"));
        let mut q = titles.each_ref().map(|q| t.ask(&format!("Asks {q}"), q, &ALLOW_OR_DENY));
        let came = Instant::now();
        t.panel_call(l.open);
        t.wait(10, &format!("{what}: their buttons"), |t| t.lists(l, 3 * l.room));
        let (allow, deny) = (t.buttons(l.area)[0], t.buttons(l.area)[2]);
        t.comp.must(&format!("pointer {} {}", allow.0, allow.1));
        let at = t.pressed((&mut q[5], "Question 0"), came, MOMENT, &format!("{what}: a click"), &click);
        let what_next = format!("{what}: a click where the next one slid in");
        let at = t.pressed((&mut q[4], "Question 1"), at, MOMENT / 2, &what_next, &click);
        t.comp.must("key Down");
        let enter = |t: &Asked| drop(t.comp.must("key Return"));
        t.pressed((&mut q[3], "Question 2"), at, MOMENT / 2, &format!("{what}: Enter on the next one"), &enter);
        // one that comes takes the place of the one that is meant
        std::thread::sleep(MOMENT);
        let came = Instant::now();
        let mut new = t.ask("Asks last", "Question 6", &["allow=Allow", "deny=Deny"]);
        // (it is kept before it is drawn: until then a click is for the one that is still to be seen there, which has a third button)
        let third = |t: &Asked| t.buttons(l.area).iter().any(|b| (b.0 - deny.0).abs() < 14 && (b.1 - deny.1).abs() < 14);
        t.wait(10, &format!("{what}: the new one on top"), |t| !third(t));
        t.pressed((&mut new, "Question 6"), came, MOMENT, &format!("{what}: a click as a new one comes"), &click);
        assert!(t.waits(&mut q[2]), "{what}: the one it shifted: {}", q[2].log());
        // a row above it opens out
        Caller::new(&t.bus).notify(0, ["Updates", "Not finished", WARNING], &[], true);
        t.wait(10, &format!("{what}: a long text above the questions"), |t| t.opened(l, &[false]));
        std::thread::sleep(MOMENT);
        let came = Instant::now();
        t.click(t.carets(l)[0].0);
        t.wait(5, &format!("{what}: opened out"), |t| t.opened(l, &[true]));
        t.comp.must("key Down");
        t.pressed((&mut q[2], "Question 3"), came, MOMENT, &format!("{what}: Enter on one that an opened row moved"), &enter);
    }
}

/// An arrow key right after an answer goes to the next question, also while the list still shows the one that was answered: with the
/// pointer on it a list waits for the screen, here one of two pictures a second, before it is drawn again.
#[test]
fn a_key_right_after_an_answer_reaches_the_next_question() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(240, "a key right after an answer");
    for l in [NOTCH, CENTRE, PANE] {
        let what = l.what;
        let env = [("YGGDRASIL_PANEL_SEEN_MS", "300"), ("YGGDRASIL_PANEL_TOAST_MS", "300")];
        let mut t = Asked::start_on(&["--output", "1600x900@1@2"], &panel, l.conf, &env, |_| {});
        let titles = [7, 6, 5, 4, 3, 2, 1, 0].map(|i| format!("Question {i}"));
        let mut q = titles.each_ref().map(|q| t.ask(&format!("Asks {q}"), q, &ALLOW_OR_DENY));
        t.panel_call(l.open);
        t.wait(20, &format!("{what}: their buttons"), |t| t.lists(l, 3 * l.room));
        let (allow, all) = (t.buttons(l.area)[0], t.buttons(l.area)[1]);
        let to = |t: &Asked, at: (i32, i32)| drop(t.comp.must(&format!("pointer {} {}", at.0, at.1)));
        for i in 0..3 {
            let (asked, from) = (&titles[7 - 2 * i], Instant::now());
            while t.kept(asked) {
                assert!(from.elapsed().as_secs() < LONG, "{what}: a click: never answered\n{}", t.p.log());
                // another button is lit, so a picture is on its way; the click and the key come before the screen asks for the next
                to(&t, all);
                to(&t, allow);
                std::thread::sleep(Duration::from_millis(30));
                t.comp.must("click");
                let clicked = Instant::now();
                while t.kept(asked) && clicked.elapsed() < Duration::from_millis(100) {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            t.comp.must("key Down");
            t.answer(&mut q[7 - 2 * i], "allow");
            let enter = |t: &Asked| drop(t.comp.must("key Return"));
            let (next, title) = (&mut q[6 - 2 * i], &titles[6 - 2 * i]);
            t.pressed((next, title), Instant::now(), Duration::ZERO, &format!("{what}: Enter on the next one"), &enter);
        }
    }
}

/// A finger that touched a question leaves the mouse where it lies: a click without moving it answers what is under the mouse, not
/// what was under the finger.
#[test]
fn a_click_after_a_tap_is_for_what_is_under_the_mouse() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(60, "a tap, then a click at rest");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[], |_| {});
    t.touchscreen();
    let mut q = t.ask("Firewall", "Let it out?", &ALLOW_OR_DENY);
    t.wait(5, "its pop-up", |t| t.has_buttons(&[3]));
    let (title, deny) = (t.cards()[0].0 + 20, t.card_buttons()[0][2]);
    t.comp.must(&format!("pointer {} {}", deny.0, deny.1));
    std::thread::sleep(2 * SEEN);
    // (on the question's title, where a tap does nothing)
    t.comp.must(&format!("touch-down 0 {} {title}", deny.0));
    t.comp.must("touch-up 0");
    assert!(t.waits(&mut q), "the tap answers nothing: {}", q.log());
    t.comp.must("click");
    t.answer(&mut q, "deny");
}

/// Programs that count in their question's text, four times a second (a copy with Pause and Cancel): each question is where it was,
/// makes its sound once, and can be answered and put away, by its x and by "Clear all" in the list.
#[test]
fn a_question_that_counts_is_answered_and_put_away() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a question that counts");
    let mut t = Asked::start_on(ONE_SCREEN, &panel, NOTCH.conf, &[("YGGDRASIL_PANEL_SEEN_MS", "500")], |_| {});
    // it counts until it is told something: what that was
    let count = |t: &Asked, title: &'static str, buttons: &'static [&'static str]| {
        let mut c = Caller::new(&t.bus);
        std::thread::spawn(move || {
            let (mut id, mut left) = (0, 9000);
            loop {
                id = c.notify(id, ["Files", title, &format!("{left} files left")], buttons, true);
                left -= 1;
                std::thread::sleep(Duration::from_millis(250));
                let mut told = c.heard();
                if !told.is_empty() {
                    if told.len() == 1 && told[0].0 == "ActionInvoked" {
                        told.extend(c.told(1));
                    }
                    c.closes(id); // (counted on just as it was answered)
                    break told.into_iter().map(|t| (t.0, t.2)).collect::<Vec<_>>();
                }
            }
        })
    };
    let told = |c: std::thread::JoinHandle<Vec<(String, String)>>| c.join().expect("the program that counts");
    let (copy, load) = (count(&t, "Copying", &ALLOW_OR_DENY), count(&t, "Loading", &YES_OR_NO));
    let three_and_two = |t: &Asked| {
        let mut buttons: Vec<usize> = t.card_buttons().iter().map(Vec::len).collect();
        buttons.sort_unstable();
        buttons == [2, 3]
    };
    t.wait(5, "both pop-ups, each heard", |t| three_and_two(t) && t.sounds() == 2);
    let order = t.card_buttons();
    std::thread::sleep(Duration::from_millis(1500));
    for _ in 0..10 {
        assert_eq!(t.card_buttons(), order, "each stays in its place");
    }
    assert_eq!(t.sounds(), 2, "and is heard once");
    let deny = order.iter().find(|b| b.len() == 3).unwrap()[2];
    t.comp.must(&format!("pointer {} {}", deny.0, deny.1));
    std::thread::sleep(Duration::from_millis(500));
    t.comp.must("click");
    assert_eq!(told(copy), [("ActionInvoked".into(), "deny".into()), ("NotificationClosed".into(), "2".into())]);
    t.comp.must("pointer 100 300");
    t.wait(5, "the other pop-up", |t| t.has_buttons(&[2]));
    std::thread::sleep(Duration::from_millis(500));
    let x = layer(&t.comp.layers(), "yggdrasil-toast").unwrap().at.0;
    t.click((x + 342, t.cards()[0].0 + 15));
    t.wait(3, "its pop-up put away", |t| t.cards().is_empty());
    std::thread::sleep(Duration::from_millis(500));
    assert!(!t.pops_up(), "it counts on in the list: {:?}", t.cards());

    t.panel_call(NOTCH.open);
    t.wait(5, "it in the list", |t| t.lists(NOTCH, 2));
    std::thread::sleep(Duration::from_millis(500));
    // "Clear all", at the list's foot
    t.click((969, 375));
    assert_eq!(told(load), [("NotificationClosed".into(), "2".into())]);
}

/// What lies over a question hides it, whatever of the panel's own that is: the shortcuts, an open list, a screen's number, which
/// lets clicks through, or in a list a pop-up. A press on it there answers nothing, and once it is in sight again it is as new.
#[test]
fn a_question_that_was_hidden_takes_no_press_at_once() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "a question that was hidden");
    const MOMENT: Duration = Duration::from_millis(600);
    let click = |t: &Asked| drop(t.comp.must("click"));
    // a screen so low that the number in its middle reaches the pop-up
    let env = [("YGGDRASIL_PANEL_SEEN_MS", "600"), ("YGGDRASIL_PANEL_TOAST_MS", "60000")];
    let mut t = Asked::start_on(&["--outputs", "2", "--size", "700x300"], &panel, CENTRE.conf, &env, |_| {});
    let shortcuts = &["ToggleShortcuts"][..];
    let number = &["Identify", "s", "HEADLESS-1=1"][..];
    // the number at that place of another screen hides nothing here
    let mut q = t.ask("Firewall", "On another screen", &ALLOW_OR_DENY);
    t.wait(5, "its pop-up", |t| t.has_buttons(&[3]));
    let allow = t.card_buttons()[0][0];
    t.comp.must(&format!("pointer {} {}", allow.0, allow.1));
    std::thread::sleep(MOMENT + SEEN);
    t.panel_call(&["Identify", "s", "HEADLESS-2=2"]);
    t.wait(3, "the other screen's number", |t| layer(&t.comp.layers(), "yggdrasil-identify").is_some_and(|l| l.size.0 > 0));
    click(&t);
    t.answer(&mut q, "allow");
    t.comp.must("pointer 100 100");

    let mut places = vec![];
    for (over, open) in [("yggdrasil-shortcuts", shortcuts), ("yggdrasil-popup", CENTRE.open), ("yggdrasil-identify", number)] {
        let title = format!("Under {over}");
        let there = |t: &Asked| layer(&t.comp.layers(), over).is_some_and(|l| l.size.0 > 0);
        let mut q = t.ask("Firewall", &title, &ALLOW_OR_DENY);
        t.wait(5, "its pop-up", |t| t.has_buttons(&[3]));
        let allow = t.card_buttons()[0][0];
        let place = |t: &Asked| t.eye.look((allow.0 - 20, allow.1 - 8, 40, 16)).rgb;
        let seen = place(&t);
        std::thread::sleep(MOMENT);
        t.panel_call(open);
        t.wait(5, &format!("{over} over it"), |t| there(t) && place(t) != seen);
        t.comp.must(&format!("pointer {} {}", allow.0, allow.1));
        t.shot(over);
        let mut shown = (Instant::now(), MOMENT);
        match over {
            "yggdrasil-shortcuts" => t.panel_call(open),
            "yggdrasil-popup" => drop(t.comp.must("key Escape")),
            // it goes by itself
            _ => {
                click(&t);
                std::thread::sleep(Duration::from_millis(300));
                assert!(there(&t) && t.waits(&mut q), "a click through {over}: {}", q.log());
                t.wait(5, "the number gone", |t| !there(t));
                shown = (Instant::now(), MOMENT / 2);
            }
        }
        t.pressed((&mut q, &title), shown.0, shown.1, &format!("{over} gone"), &click);
        t.comp.must("pointer 100 100");
        places.push(allow);
    }

    // the compositor's own window switcher, open as the question is asked: Alt let go, and a click at once
    let mut c = t.comp.connect();
    for app in ["test.a", "test.b", "test.c"] {
        let w = c.window(app, app);
        c.draw(&w, (200, 150), 0xff00_ff00);
    }
    t.comp.must("key-down alt");
    t.comp.must("key Tab");
    let mut q = t.ask("Firewall", "Under the switcher", &ALLOW_OR_DENY);
    t.comp.must(&format!("pointer {} {}", places[0].0, places[0].1));
    std::thread::sleep(MOMENT + SEEN);
    assert!(t.pops_up() && t.card_buttons().concat().is_empty(), "the switcher over it");
    let shown = Instant::now();
    t.comp.must("key-up alt");
    t.pressed((&mut q, "Under the switcher"), shown, MOMENT, "the switcher gone", &click);

    // in a list: two messages change, one after the other, and the pop-up of the first lies over the lowest question for a moment
    let env = [("YGGDRASIL_PANEL_SEEN_MS", "1500"), ("YGGDRASIL_PANEL_TOAST_MS", "800")];
    let mut t = Asked::start_on(ONE_SCREEN, &panel, PANE.conf, &env, |_| {});
    let mut q = [0, 1, 2].map(|i| t.ask("Firewall", &format!("Question {i}"), &ALLOW_OR_DENY));
    let mut mail = Caller::new(&t.bus);
    let messages = [1, 2].map(|i| mail.notify(0, ["Mail", &format!("Message {i}"), ""], &[], true));
    t.panel_call(PANE.open);
    t.wait(10, "their buttons", |t| t.lists(PANE, 9));
    let allow = t.buttons(PANE.area)[6];
    std::thread::sleep(Duration::from_millis(1500));
    let came = Instant::now();
    for m in messages {
        mail.notify(m, ["Mail", "Changed", ""], &[], true);
        std::thread::sleep(Duration::from_millis(200));
    }
    t.wait(5, "a pop-up over it", |t| t.pops_up() && t.buttons(PANE.area).len() == 6);
    t.shot("over-pane");
    t.wait(5, "that one gone", |t| t.buttons(PANE.area).len() == 9);
    t.comp.must(&format!("pointer {} {}", allow.0, allow.1));
    t.pressed((&mut q[0], "Question 0"), came, Duration::from_millis(800 + 1500), "the pop-up over the list gone", &click);
}

/// A question is shown only while its screen shows the desktop. A press on a dark screen, as somebody wakes it, answers none,
/// however long the question has been there, neither by a click nor by Enter in a list; nor does one that goes through the idle
/// watch's black cover, nor the first one after the lock screen. Each counts once the desktop has been back for the moment.
#[test]
fn a_press_on_a_screen_that_does_not_show_the_question_answers_nothing() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a press on a dark screen");
    const MOMENT: Duration = Duration::from_millis(1000);
    let mut t = Asked::start_on(ONE_SCREEN, &panel, NOTCH.conf, &[("YGGDRASIL_PANEL_SEEN_MS", "1000")], |_| {});
    let mut dark = t.ask("Firewall", "In the dark", &ALLOW_OR_DENY);
    t.wait(5, "its pop-up", |t| t.shows(&[true]));
    let allow = t.card_buttons()[0][0];
    let click = |t: &Asked| {
        t.comp.must(&format!("pointer {} {}", allow.0, allow.1));
        t.comp.must("click");
    };
    // pressed while it is not shown, though it has been there for long; when that was
    let unseen = |t: &Asked, q: &mut App, press: &dyn Fn(&Asked), what: &str| {
        std::thread::sleep(MOMENT + SEEN);
        let at = Instant::now();
        press(t);
        std::thread::sleep(Duration::from_millis(300));
        assert!(t.waits(q), "{what}: {}", q.log());
        at
    };
    // (what is pressed on a dark screen lights it, YGG-567)
    t.comp.must("power HEADLESS-1 off");
    let shown = unseen(&t, &mut dark, &click, "a click on the dark screen");
    t.pressed((&mut dark, "In the dark"), shown, MOMENT, "a click as the screen is lit", &click);

    let mut list = t.ask("Firewall", "In the list", &ALLOW_OR_DENY);
    t.panel_call(NOTCH.open);
    t.wait(10, "its buttons in the list", |t| t.lists(NOTCH, 3));
    t.comp.must("key Down");
    t.comp.must("power HEADLESS-1 off");
    let enter = |t: &Asked| drop(t.comp.must("key Return"));
    let shown = unseen(&t, &mut list, &enter, "Enter on the dark screen");
    t.pressed((&mut list, "In the list"), shown, MOMENT, "Enter as the screen is lit", &enter);
    t.comp.must("key Escape");

    // the idle watch's cover (packages/idle/src/dim.rs): black, and every press goes through it
    let mut c = t.comp.connect();
    let all = Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right;
    let cover = c.layer_with(0, Layer::Overlay, "yggdrasil-dim", all, (0, 0), -1, KeyboardInteractivity::None);
    cover.surface.set_input_region(Some(&c.compositor.create_region(&c.qh, ())));
    c.draw_layer(&cover, 0xff00_0000);
    let mut under = t.ask("Firewall", "Under the cover", &ALLOW_OR_DENY);
    unseen(&t, &mut under, &click, "a click through the black cover");
    let shown = Instant::now();
    cover.layer.destroy();
    cover.surface.destroy();
    c.roundtrip();
    t.pressed((&mut under, "Under the cover"), shown, MOMENT, "a click as the cover goes", &click);

    let locks: ExtSessionLockManagerV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("ext-session-lock");
    let lock = locks.lock(&c.qh, ());
    c.until("locked", |s| s.locked);
    let mut behind = t.ask("Firewall", "Behind the lock", &ALLOW_OR_DENY);
    unseen(&t, &mut behind, &click, "a click on the lock screen");
    let shown = Instant::now();
    lock.unlock_and_destroy();
    c.roundtrip();
    t.pressed((&mut behind, "Behind the lock"), shown, MOMENT, "a click after the lock screen", &click);
}

/// The pen answers a question as the mouse does (the panel takes no pens, so the pen is the pointer to it): its tip counts on a
/// button only once the question has been there for the moment, also when the pen was at rest there before the question came.
#[test]
fn the_pens_tip_answers_a_question_as_a_click_does() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a question answered with the pen");
    const MOMENT: Duration = Duration::from_millis(1000);
    let mut t = Asked::start_on(ONE_SCREEN, &panel, NOTCH.conf, &[("YGGDRASIL_PANEL_SEEN_MS", "1000")], |_| {});
    let tap = |t: &Asked| ["pen-down", "pen-up"].iter().for_each(|c| drop(t.comp.must(c)));
    let came = Instant::now();
    let mut first = t.ask("Firewall", "Before the pen", &ALLOW_OR_DENY);
    t.wait(5, "its pop-up", |t| t.shows(&[true]));
    let allow = t.card_buttons()[0][0];
    t.comp.must(&format!("pen-in {} {}", allow.0, allow.1));
    t.pressed((&mut first, "Before the pen"), came, MOMENT, "the tip on its button", &tap);

    t.wait(5, "its pop-up gone", |t| t.cards().is_empty());
    let came = Instant::now();
    let mut second = t.ask("Firewall", "Under the pen", &ALLOW_OR_DENY);
    t.pressed((&mut second, "Under the pen"), came, MOMENT, "the tip of a pen at rest", &tap);
}

/// The auto-hidden taskbar that comes out and goes again leaves the pop-ups as they are: a question that was in sight all the time
/// takes a press as soon as the taskbar is gone, from a pointer that rests on it, and what is typed into its reply field goes on. A
/// pointer on a message goes on holding it.
#[test]
fn a_question_stays_as_it_is_while_the_taskbar_comes_and_goes() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a question and an auto-hidden taskbar");
    let conf = "reduce_motion = yes\nlayout = windows\ntaskbar_edge = top\ntaskbar_autohide = yes\n";
    let env = [("YGGDRASIL_PANEL_SEEN_MS", "2000")];
    let mut t = Asked::start_on(ONE_SCREEN, &panel, conf, &env, |_| {});
    let mut asker = Caller::new(&t.bus);
    let q = asker.asks(0, "Chat", "Lunch at noon?", &["yes=Yes", "no=No", "inline-reply=Reply"]);
    t.wait(5, "its pop-up", |t| t.pops_up() && t.card_buttons().concat().len() > 1);
    let (yes, toast) = (t.card_buttons()[0][0], layer(&t.comp.layers(), "yggdrasil-toast").cloned().unwrap());
    let typing = |t: &Asked| t.comp.focus().starts_with("layer\tyggdrasil-toast\t");
    t.click((toast.at.0 + 100, toast.at.1 + toast.size.1 - 29));
    t.wait(5, "the keyboard in its reply field", typing);
    std::thread::sleep(Duration::from_millis(2000) + SEEN);
    t.comp.must("pointer 800 0");
    t.wait(5, "the taskbar out", |t| taskbar(&t.comp).is_some());
    t.comp.must(&format!("pointer {} {}", yes.0, yes.1));
    t.wait(5, "the taskbar away", |t| taskbar(&t.comp).is_none());
    assert!(typing(&t), "typed into all the time: {}", t.comp.focus());
    t.comp.must("click");
    asker.answered(q, "yes");

    t.wait(5, "its pop-up gone", |t| !t.pops_up());
    t.tell("Held", &[]);
    t.wait(5, "the message's pop-up", |t| t.pops_up());
    t.comp.must("pointer 800 0");
    t.wait(5, "the taskbar out again", |t| taskbar(&t.comp).is_some());
    t.moved_onto((toast.at.0 + 180, toast.at.1 + toast.size.1 - 40));
    t.wait(5, "the taskbar away again", |t| taskbar(&t.comp).is_none());
    std::thread::sleep(STAYS + Duration::from_millis(1500));
    assert!(t.pops_up(), "the pointer holds it");
    t.comp.must("pointer 100 300");
    t.wait(5, "let go", |t| !t.pops_up());
}

/// Another main display is chosen in Settings: the pop-ups go there with the dock. One that only the pointer on it held goes, for the
/// pointer is on no pop-up any more.
#[test]
fn pop_ups_go_to_the_main_display_chosen_in_settings() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "pop-ups and the main display");
    let mut t = Asked::start_on(&["--outputs", "2", "--size", "800x600"], &panel, "", &[], |_| {});
    let on = |t: &Asked| layer(&t.comp.layers(), "yggdrasil-toast").filter(|l| l.size.0 > 0).map(|l| l.output.clone());
    t.tell("Held", &[]);
    t.wait(5, "its pop-up", |t| t.shows(&[false]) && on(t).as_deref() == Some("HEADLESS-1"));
    t.moved_onto((600, t.cards()[0].0 + 40));
    std::thread::sleep(STAYS + Duration::from_millis(1500));
    assert!(t.shows(&[false]), "the pointer holds it");
    t.set("display.conf", "main_make = Yggdrasil\nmain_model = headless\nmain_connector = HEADLESS-2\n");
    t.wait(5, "it on the chosen screen", |t| on(t).as_deref() == Some("HEADLESS-2"));
    t.wait(5, "gone, for nothing holds it there", |t| !t.pops_up());
    assert!(t.kept("Held"), "it stays in the list");
}

/// YGG-678: a font for Chinese is installed while a pop-up in Chinese is up: its boxes become letters, without a new sign-in.
/// fontconfig reads a folder of the test's own; its list in /var is touched as the package manager's `fc-cache` does (CI runs as
/// root in a container; where that folder cannot be written, the test is skipped).
#[test]
fn a_font_installed_now_is_used_by_the_panel_at_once() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let list = std::path::Path::new("/var/cache/fontconfig");
    let written =
        || std::fs::write(list.join("test.TMP"), "").and_then(|_| std::fs::rename(list.join("test.TMP"), list.join("test.cache")));
    if std::fs::create_dir_all(list).and_then(|_| written()).is_err() {
        eprintln!("skipped: {} cannot be written", list.display());
        return;
    }
    let _l = limit(60, "a font installed while the panel runs");
    let dir = std::env::temp_dir().join(format!("ygg-new-font-{}", std::process::id()));
    let fonts = dir.join("fonts");
    std::fs::create_dir_all(&fonts).unwrap();
    let plain = std::process::Command::new("fc-match").args(["-f", "%{file}", "sans-serif"]).output().unwrap();
    std::fs::copy(String::from_utf8(plain.stdout).unwrap(), fonts.join("plain.ttf")).unwrap();
    let conf = dir.join("fonts.conf");
    let text = format!("<fontconfig><dir>{}</dir><cachedir>{}</cachedir></fontconfig>", fonts.display(), dir.join("cache").display());
    std::fs::write(&conf, format!("<?xml version=\"1.0\"?><!DOCTYPE fontconfig SYSTEM \"fonts.dtd\">{text}")).unwrap();
    let env = [("YGGDRASIL_PANEL_TOAST_MS", "60000"), ("FONTCONFIG_FILE", conf.to_str().unwrap())];
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &env, |_| {});
    t.tell("报告文件", &[]);
    t.wait(5, "its pop-up", |t| t.shows(&[false]));
    // (at rest: slid in, and its text the same in two looks)
    let card = |t: &Asked| {
        let (top, height) = t.cards()[0];
        t.eye.look((500, top, 290, height)).rgb
    };
    let boxes = std::cell::RefCell::new(vec![]);
    t.wait(5, "it at rest", |t| {
        std::thread::sleep(Duration::from_millis(300));
        let now = card(t);
        now == boxes.replace(now.clone())
    });
    let boxes = boxes.into_inner();
    std::fs::copy("../yggdrasil-ui/tests/fixtures/noto-sans-cjk-sc-subset.otf", fonts.join("cjk.otf")).unwrap();
    written().unwrap();
    t.wait(10, "letters in place of the boxes", |t| card(t) != boxes);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Over a full-screen window the dock comes out on top of everything at its edge. A pop-up is in front of it all the same: its buttons,
/// which the dock would cover, are seen and take the press.
#[test]
fn a_pop_up_is_in_front_of_the_dock_that_comes_out_over_a_film() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a pop-up and the dock over a film");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[("YGGDRASIL_PANEL_TOAST_MS", "60000")], |_| {});
    let mut c = t.comp.connect();
    let (_k, _p) = c.input();
    // (so many that the dock reaches the pop-ups)
    for app in ["test.a", "test.b", "test.c", "test.d", "test.e", "test.film"] {
        let w = c.window(app, app);
        c.draw(&w, (400, 300), BLUE);
        t.wait(10, app, |t| t.comp.focus() == format!("window\t{app}\t{app}"));
        if app == "test.film" {
            w.toplevel.set_fullscreen(None);
            c.until("the film full screen", |s| s.wins[w.index].size == (800, 600));
            settle(&t.comp, &mut c, &w, app, BLUE);
        }
    }
    let dock = |t: &Asked| layer(&t.comp.layers(), "yggdrasil-dock").filter(|d| d.size.0 > 0).cloned();
    t.wait(10, "the film without the dock", |t| dock(t).is_none());
    let mut q = t.ask("Firewall", "Asked over the film", &ALLOW_OR_DENY);
    t.wait(5, "its pop-up", |t| t.has_buttons(&[3]));
    let allow = t.card_buttons()[0][0];
    // (its white lettering: the dock's icons shine through the card a little)
    let label = |t: &Asked| {
        let pic = t.eye.look((allow.0 - 20, allow.1 - 8, 40, 16));
        pic.rgb.chunks(3).filter(|p| p.iter().all(|c| *c > 180)).count()
    };
    let before = label(&t);
    assert!(before > 20, "the label is found: {before}");
    t.comp.must("pointer 400 599");
    t.wait(5, "the dock out", |t| dock(t).is_some());
    let d = dock(&t).unwrap();
    assert!(
        d.at.0 + d.size.0 > allow.0 && (d.at.1..d.at.1 + d.size.1).contains(&allow.1),
        "the dock is where the button is: {d:?} {allow:?}"
    );
    t.wait(5, "the button in front of it", |t| label(t).abs_diff(before) < before / 4);
    t.comp.must(&format!("pointer {} {}", allow.0, allow.1));
    std::thread::sleep(3 * SEEN);
    assert!(dock(&t).is_some(), "the dock stays, with the pointer near its edge");
    t.comp.must("click");
    t.answer(&mut q, "allow");
}

/// A press goes to what is under the pointer as it is pressed, also when that changed while the pointer lay still: with it on a
/// question's last button a message comes and pushes the question up, and the press is the message's, not another button's of the
/// question.
#[test]
fn a_press_is_for_what_is_under_the_pointer_now() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a press as the pop-ups move");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[], |_| {});
    let mut q = t.ask("Firewall", "Pushed up", &ALLOW_OR_DENY);
    t.wait(5, "its pop-up", |t| t.shows(&[true]));
    let deny = t.card_buttons()[0][2];
    t.comp.must(&format!("pointer {} {}", deny.0, deny.1));
    std::thread::sleep(2 * SEEN);
    t.tell("A message", &[]);
    t.wait(5, "the message's pop-up under it", |t| t.shows(&[true, false]));
    std::thread::sleep(2 * SEEN);
    t.comp.must("click");
    std::thread::sleep(Duration::from_millis(300));
    assert!(t.waits(&mut q), "the question still waits: {}", q.log());
    t.wait(3, "the message opened", |t| t.shows(&[true]) && !t.kept("A message"));
}

/// The operating system's security monitor, which a test's panel has only when the test gives it one: an integration file in its
/// addons folder names a stand-in on the loopback, and the warning that is raised there while the panel waits for it pops up, also
/// beside questions that wait, however many (YGG-516). The panel hears of no other (YGG-522: the tests' panel had the computer's
/// own, and a warning of it popped up inside a test).
#[test]
fn a_warning_of_the_security_monitor_pops_up() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a warning of the security monitor");
    static RAISED: AtomicU64 = AtomicU64::new(0);
    static WAITED_FOR: AtomicBool = AtomicBool::new(false);
    let monitor = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = monitor.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in monitor.incoming().flatten() {
            std::thread::spawn(move || {
                let mut asked = String::new();
                let _ = BufReader::new(&s).read_line(&mut asked);
                let mut raised = RAISED.load(Ordering::SeqCst);
                if asked.contains(&format!("/v1/alerts/wait?after={raised}&")) {
                    WAITED_FOR.store(true, Ordering::SeqCst);
                    while raised == RAISED.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    raised += 1;
                }
                let alert = r#"{"severity":"warning","detector_id":"stand-in-watch","summary":"Raised by a stand-in"}"#;
                let body = match asked.contains("/wait") {
                    true => format!(r#"{{"seq":{raised}}}"#),
                    false => format!("[{}]", vec![alert; raised as usize].join(",")),
                };
                let _ = write!(s, "HTTP/1.0 200 OK\r\n\r\n{body}");
            });
        }
    });
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "", &[], |dir| {
        std::fs::create_dir_all(dir.join("addons")).unwrap();
        let file = format!("kind = security\nname = Stand-in Monitor\napi = http://127.0.0.1:{port}\n");
        std::fs::write(dir.join("addons/stand-in.conf"), file).unwrap();
    });
    t.wait(20, "the panel waits for the monitor's next warning", |_| WAITED_FOR.load(Ordering::SeqCst));
    let _asked = [1, 2, 3].map(|i| t.ask("Stand-in", &format!("Question {i}"), &YES_OR_NO));
    t.wait(5, "two questions, and nothing raised yet", |t| t.shows(&[true, true]));
    RAISED.store(1, Ordering::SeqCst);
    t.wait(10, "its pop-up beside them", |t| t.shows(&[true, true, false]));
    t.wait(5, "in the list under the monitor's name", |t| t.kept("Stand-in Monitor") && t.kept("stand-in-watch"));
}

// ------------------------------------------------------------------ notifications longer than a line (YGG-550)

/// What the system says when something went wrong: six lines.
const WARNING: &str =
    "The new kernel does not have all of its files.\nThis computer may not start again.\nDo not switch it off before that is \
    repaired.\nOpen a terminal and run this command:\nyggdrasil-repair kernel\nIt says so when it is done.";

/// A pop-up is as high as its words need: up to three lines of its text, and a second line of a title that does not fit in one, with
/// the buttons and the reply field along its lower edge as ever. While it is up it gets no lower, so that nothing jumps as its text
/// gets shorter, and where its surface is empty a click goes to the window behind it.
#[test]
fn a_long_warning_is_read_on_its_pop_up() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "a long text on a pop-up");
    let mut t = Asked::start_on(ONE_SCREEN, &panel, "", &[("YGGDRASIL_PANEL_TOAST_MS", "60000")], |_| {});
    let high = |t: &Asked| t.cards().iter().map(|c| c.1).collect::<Vec<_>>();
    let mut c = t.comp.connect();
    let (_k, _p) = c.input();
    let under = c.window("test.under", "Under them");
    under.toplevel.set_maximized();
    c.draw(&under, (400, 300), BLUE);
    settle(&t.comp, &mut c, &under, "test.under", BLUE);

    let mut system = Caller::new(&t.bus);
    let title = "The update was cut short, and this computer may not start again before it is repaired";
    system.notify(0, ["Updates", "Up to date", "Nothing to do"], &[], true);
    system.notify(0, ["Updates", "Not finished", &WARNING.replace('\n', " ")], &[], true);
    let last = system.notify(0, ["Updates", title, WARNING], &ALLOW_OR_DENY, true);
    t.wait(5, "one line, three, and three under a title of two with buttons", |t| high(t) == [74, 106, 158]);
    t.shot("long-pop-up");

    // its text gets shorter, and its title
    let (cards, buttons) = (t.cards(), t.card_buttons());
    let x = layer(&t.comp.layers(), "yggdrasil-toast").unwrap().at.0;
    let words = |t: &Asked| t.eye.look((x + 62, cards[2].0 + 26, 280, 80)).rgb;
    let before = words(&t);
    assert_eq!(system.notify(last, ["Updates", "Nearly repaired", "3 files left"], &ALLOW_OR_DENY, true), last);
    t.wait(5, "its new words", |t| words(t) != before);
    assert_eq!((t.cards(), t.card_buttons()), (cards.clone(), buttons.clone()), "nothing moved");

    // over the cards there is nothing, and on them no window
    c.roundtrip();
    let pressed = c.state.buttons.len();
    t.click((x + 180, cards[0].0 - 20));
    c.until("the click above the pop-ups", |s| s.buttons.len() == pressed + 1);
    t.click(buttons[2][1]);
    system.answered(last, "all");
    c.roundtrip();
    assert_eq!(c.state.buttons.len(), pressed + 1, "the click on a button is the pop-up's");
    t.wait(5, "the other two", |t| high(t) == [74, 106]);

    // a reply under the buttons
    let q = system.notify(0, ["Chat", "Can I help?", WARNING], &["yes=Yes", "no=No", "inline-reply=Reply"], true);
    t.wait(5, "its pop-up, with a reply field", |t| high(t) == [74, 106, 178]);
    let foot = t.cards()[2].0 + 178;
    t.click((x + 100, foot - 27));
    t.wait(5, "the keyboard in its reply field", |t| t.comp.focus().starts_with("layer\tyggdrasil-toast\t"));
    t.comp.must("type yes");
    t.keys(&["Return"]);
    assert_eq!(system.told(2), [("NotificationReplied".into(), q, "yes".into()), ("NotificationClosed".into(), q, "2".into())]);
}

/// In each list a notification that is longer than its row has a caret, and a short one has none: pressed, by the mouse or a finger,
/// it opens the row out to the whole text, and pressed again closes it. The second press of a double click does nothing, whatever the
/// opened row brought to where the caret was. A click beside the caret does what it always did. What was opened out is closed once the
/// list was.
#[test]
fn a_long_text_opens_out_in_every_list() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a long text in the lists");
    const MOMENT: Duration = Duration::from_millis(1000);
    for l in [NOTCH, CENTRE, PANE] {
        let what = l.what;
        let mut t = Asked::start_on(ONE_SCREEN, &panel, l.conf, &[("YGGDRASIL_PANEL_SEEN_MS", "1000")], |dir| {
            kept_before(dir, &[said(1, "Mail", "Lunch at noon?", ""), said(2, "Updates", "Not finished", WARNING)]);
        });
        t.touchscreen();
        t.panel_call(l.open);
        t.wait(10, &format!("{what}: a caret on the long one"), |t| t.opened(l, &[false]));
        let closed = t.lines(l);
        // (the notch and the pane have the title and the text in one line, and the title in one of its own above the whole text)
        let open = closed + if what == CENTRE.what { 5 } else { 6 };
        let shows = |t: &Asked, whole: bool| t.opened(l, &[whole]) && t.lines(l) == if whole { open } else { closed };
        t.click(t.carets(l)[0].0);
        t.wait(5, &format!("{what}: a click: its six lines"), |t| shows(t, true));
        t.shot(&format!("long-{}", what.replace("the ", "")));
        std::thread::sleep(MOMENT);
        t.click(t.carets(l)[0].0);
        t.wait(5, &format!("{what}: a click: closed"), |t| shows(t, false));
        std::thread::sleep(MOMENT);
        t.tap(t.carets(l)[0].0);
        t.wait(5, &format!("{what}: a tap: its six lines"), |t| shows(t, true));
        std::thread::sleep(MOMENT);
        t.tap(t.carets(l)[0].0);
        t.wait(5, &format!("{what}: a tap: closed"), |t| shows(t, false));

        // a double click: the row of the notification centre, which hangs from its foot, opens upward, with its text under the pointer;
        // in the two others the caret stays under it
        std::thread::sleep(MOMENT);
        let (x, y) = t.carets(l)[0].0;
        t.comp.must(&format!("pointer {x} {y}"));
        t.comp.must("click");
        t.wait(5, &format!("{what}: a double click"), |t| t.opened(l, &[true]));
        assert_eq!(t.carets(l)[0].0 == (x, y), what != CENTRE.what, "{what}: whether the caret stays");
        t.comp.must("click");
        t.comp.must("pointer 100 300");
        std::thread::sleep(MOMENT);
        t.wait(5, &format!("{what}: its second press did nothing"), |t| shows(t, true));
        assert!(t.kept("Not finished") && t.kept("Lunch at noon?"), "{what}: both are there");

        t.comp.must("key Escape");
        t.wait(5, &format!("{what}: closed"), |t| layer(&t.comp.layers(), "yggdrasil-popup").is_none());
        t.panel_call(l.open);
        t.wait(5, &format!("{what}: as it was at first"), |t| shows(t, false));
        let (x, y) = t.carets(l)[0].0;
        t.click((x - 100, y));
        t.wait(5, &format!("{what}: a click beside the caret opens its app"), |t| !t.kept("Not finished") && t.kept("Lunch at noon?"));
    }
}

/// A finger that scrolls a list presses nothing, wherever it is lifted: a press on an ordinary notification would put it away and close
/// the list.
#[test]
fn a_finger_that_scrolls_a_list_presses_nothing() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a finger on the lists");
    let all: Vec<String> = (1..=9).map(|i| said(i, &format!("Program {i}"), &format!("Number {i}"), "It is done.")).collect();
    for l in [NOTCH, CENTRE, PANE] {
        let what = l.what;
        let mut t = Asked::start_on(ONE_SCREEN, &panel, l.conf, &[], |dir| kept_before(dir, &all));
        t.touchscreen();
        t.panel_call(l.open);
        t.wait(10, &format!("{what}: its rows"), |t| t.lines(l) > 3);
        std::thread::sleep(2 * SEEN);
        for (n, far) in [60, 100, 150, 55, 75, 200].into_iter().enumerate() {
            // up and down by turns
            let (y, way) = if n % 2 == 0 { (270, -far) } else { (60, far) };
            let (x, y) = (l.area.0 + 120, l.area.1 + y);
            let before = t.eye.look(l.area);
            t.comp.must(&format!("touch-down 0 {x} {y}"));
            (1..=5).for_each(|i| drop(t.comp.must(&format!("touch-move 0 {x} {}", y + way * i / 5))));
            t.wait(5, &format!("{what}: it scrolls by {way}"), |t| t.eye.look(l.area).rgb != before.rgb);
            t.comp.must("touch-up 0");
            std::thread::sleep(3 * SEEN);
            assert!(layer(&t.comp.layers(), "yggdrasil-popup").is_some(), "{what}: open still after {way}");
            assert!((1..=9).all(|i| t.kept(&format!("Number {i}"))), "{what}: all of them are there after {way}");
        }
        // (and one that does not move presses)
        t.tap((l.area.0 + 120, l.area.1 + 60));
        t.wait(5, &format!("{what}: a tap puts one away"), |t| !(1..=9).all(|i| t.kept(&format!("Number {i}"))));
    }
}

/// A row that is opened out may be higher than its list, soon so on a small screen with large text: in every list the wheel, a finger
/// and the keys reach its end, where the buttons of a question are, and answer it there. The question is below newer notifications,
/// where the list opens at it, and its row is cut off at the list's foot when it opens out there.
#[test]
fn a_row_higher_than_its_list_is_read_to_its_end() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(450, "a very long text in the lists");
    let newer: Vec<String> = (1..=12).map(|i| said(i, &format!("App {i}"), "Something newer", "")).collect();
    let env = [("YGGDRASIL_PANEL_TOAST_MS", "200")];
    let mut t = Asked::start_on(ONE_SCREEN, &panel, "", &env, |dir| kept_before(dir, &newer));
    t.touchscreen();
    let mut asker = Caller::new(&t.bus);
    let long: String = (1..=24).map(|i| format!("Line {i} of what it asks\n")).collect();
    for (text, way) in [(150, "keys"), (250, "wheel"), (250, "finger")] {
        for l in [NOTCH, CENTRE, PANE] {
            let what = format!("{} with text at {text} %, by the {way}", l.what);
            let screen = t.on_screen("1366x768", text, l);
            let l = l.on(screen, text);
            let q = asker.notify(0, ["Firewall", "A long question", &long], &YES_OR_NO, true);
            t.panel_call(l.open);
            t.wait(10, &format!("{what}: its caret and its buttons"), |t| t.opened(l, &[false]) && t.lists(l, 2));
            let caret = t.carets(l)[0].0;
            match way {
                "wheel" => t.click(caret),
                "finger" => t.tap(caret),
                _ => t.keys(&["Down", "Up", "Return"]),
            }
            t.wait(5, &format!("{what}: opened out, its buttons further down"), |t| t.opened(l, &[true]) && t.lists(l, 0));
            t.shot(&format!("high-{}-{text}-{way}", l.what.replace("the ", "")));
            // on and on, and a press on its first button once that is in sight: cut off by the list's foot it does not take it yet
            let (x, y) = (l.area.0 + l.area.2 / 2, caret.1.min(screen.1 * 3 / 5));
            let mut on_yes = false;
            let since = Instant::now();
            while t.kept("A long question") {
                assert!(since.elapsed() < Duration::from_secs(2 * LONG), "{what}: never answered\n{}", t.p.log());
                let before = t.eye.look(l.area);
                // (one that is still lit, as the pointer was on it, is not found, and the other alone is not to be taken for it)
                let yes = match buttons_in(&before, (0, 0, l.area.2, l.area.3))[..] {
                    [yes, _] => Some((yes.0 + l.area.0, yes.1 + l.area.1)),
                    _ => None,
                };
                match (way, yes) {
                    ("wheel", yes) => {
                        yes.into_iter().for_each(|yes| t.click(yes));
                        t.comp.must(&format!("pointer {x} {y}"));
                        t.comp.must("wheel 1");
                    }
                    ("finger", yes) => {
                        yes.into_iter().for_each(|yes| t.tap(yes));
                        t.comp.must(&format!("touch-down 0 {x} {y}"));
                        (1..=6).for_each(|i| drop(t.comp.must(&format!("touch-move 0 {x} {}", y - 40 * i))));
                        t.comp.must("touch-up 0");
                    }
                    // a press before the question has been in its place for SEEN is not taken: again, and no Tab, which goes on to "no"
                    _ if on_yes => t.keys(&["Return"]),
                    (_, None) => drop(t.comp.must("key Down")),
                    // (Down goes on from the last button to the calendar there, so from the caret with Tab, which shows the row's end)
                    (_, Some(_)) if l.conf == CENTRE.conf => {
                        t.keys(&["Tab"]);
                        std::thread::sleep(2 * SEEN);
                        t.keys(&["Return"]);
                        on_yes = true;
                    }
                    // (to the row's end, and from its caret to the button)
                    (_, Some(_)) => {
                        t.keys(&["Down", "Down"]);
                        t.keys(&["Return"]);
                    }
                }
                let moved = Instant::now();
                while t.eye.look(l.area).rgb == before.rgb && moved.elapsed() < Duration::from_secs(2) {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            asker.answered(q, "yes");
            t.comp.must("key Escape");
            t.wait(5, &format!("{what}: closed"), |t| layer(&t.comp.layers(), "yggdrasil-popup").is_none());
        }
    }
}

/// On a small screen with large text three long pop-ups do not fit: they have fewer lines of their text, all of them as many, before
/// one is missing or cut off. A button and the reply field are whole and work, and once there is more room there are more lines.
#[test]
fn pop_ups_are_whole_on_a_small_screen_with_large_text() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(90, "long pop-ups on a small screen");
    let mut t = Asked::start_on(ONE_SCREEN, &panel, "", &[("YGGDRASIL_PANEL_TOAST_MS", "60000")], |_| {});
    t.on_screen("1366x768", 250, NOTCH);
    let mut system = Caller::new(&t.bus);
    system.notify(0, ["Updates", "Not finished", WARNING], &[], true);
    system.notify(0, ["Backup", "Nothing was saved", WARNING], &[], true);
    // (a card's round corners are larger here)
    let line = 16 * LARGEST / 100;
    let high = |t: &Asked| t.cards().iter().map(|c| c.1).collect::<Vec<_>>();
    t.wait(5, "two", |t| t.cards().len() == 2);
    let three_lines = high(&t)[0];
    let mut told = vec![];
    for answer in ["button", "reply"] {
        let q = system.notify(0, ["Chat", "Can I help?", WARNING], &["yes=Yes", "no=No", "inline-reply=Reply"], true);
        t.wait(5, "three, with a line each", |t| high(t).len() == 3 && high(t)[..2] == [three_lines - 2 * line; 2]);
        let layers = t.comp.layers();
        let (bar, dock) = (layer(&layers, "yggdrasil-panel").unwrap(), layer(&layers, "yggdrasil-dock").unwrap());
        let ((top, _), (last, h)) = (t.cards()[0], t.cards()[2]);
        assert!(top > bar.size.1 && last + h < dock.at.1, "between the bar and the dock: {:?} {layers:?}", t.cards());
        t.shot("large-pop-ups");
        if answer == "button" {
            t.click(t.card_buttons()[2][1]);
        } else {
            t.click((t.card_buttons()[2][0].0, last + h - 27 * LARGEST / 100));
            t.wait(5, "the keyboard in its reply field", |t| t.comp.focus().starts_with("layer\tyggdrasil-toast\t"));
            t.comp.must("type sure");
            t.keys(&["Return"]);
        }
        told.push(system.told(2).into_iter().map(|t| (t.1 == q, t.2)).collect::<Vec<_>>());
        t.wait(5, "all three lines again", |t| high(t) == [three_lines; 2]);
    }
    let its = |what: &str| (true, what.to_string());
    assert_eq!(told, [[its("no"), its("2")], [its("sure"), its("2")]]);
}

/// On the smallest screen with the largest text each list shows an ordinary notification, and a pop-up too high for the screen gives up
/// its text and has its title, its buttons and its reply field. A click on the pane's date brings the month that made way.
#[test]
fn the_smallest_screen_has_room_for_a_notification() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a notification on the smallest screen");
    let all = [said(1, "Mail", "Lunch at noon?", "At the corner"), said(2, "Updates", "Three updates", "They wait")];
    let mut t = Asked::start_on(ONE_SCREEN, &panel, "", &[("YGGDRASIL_PANEL_TOAST_MS", "60000")], |dir| kept_before(dir, &all));
    for l in [NOTCH, CENTRE, PANE] {
        let (w, _) = t.on_screen("1024x600", 250, l);
        t.panel_call(l.open);
        // the light letters of a title and of its text, each in a row of its own: how many such lines are in this place
        let lines = |t: &Asked, (x, y, w, h): (i32, i32, i32, i32)| {
            let pic = t.eye.look((x, y, w, h));
            let bright = |y: i32| {
                (0..w).any(|x| {
                    let c = pic.at(x as usize, y as usize);
                    c.0.min(c.1).min(c.2) > 200
                })
            };
            (1..h).filter(|y| !bright(*y) && bright(*y - 1)).count()
        };
        let z = |n: i32| n * LARGEST / 100;
        // the newest one's title: under the notch's titles, under the centre's head and the app's name, under the pane's date
        let title = match l.what {
            "the notch" => (w / 2 - z(150), z(42), z(200), z(54)),
            "the centre" => (w - z(350), z(10 + 52 + 34), z(200), z(30)),
            _ => (w - z(330), z(28 + 59), z(200), z(54)),
        };
        t.wait(10, &format!("{}: its title", l.what), |t| lines(t, title) >= 1);
        std::thread::sleep(Duration::from_millis(300));
        t.shot(&format!("smallest-{}", l.what.replace("the ", "")));
        if l.what == PANE.what {
            // (the ground of the first one's card, left of its picture, and that of the pane over it: no letter is at either, whatever
            // the fonts and the icons)
            let ground = |t: &Asked, y: i32| t.eye.look((w - z(375), z(y), 1, 1)).at(0, 0);
            let card = |t: &Asked| ground(t, 107) != ground(t, 83);
            let month = |t: &Asked| !card(t) && lines(t, (w - z(352), z(28 + 82), z(20), z(150))) >= 2;
            assert!(card(&t), "the month made way");
            t.click((w - z(300), z(28 + 30)));
            t.wait(5, "the month, once the date is clicked", month);
            t.shot("smallest-pane-month");
            t.click((w - z(300), z(28 + 30)));
            t.wait(5, "the list again, at a second click", |t| !month(t) && lines(t, title) >= 1);
        }
        t.comp.must("key Escape");
        t.wait(5, "closed", |t| layer(&t.comp.layers(), "yggdrasil-popup").is_none());
    }

    t.on_screen("1024x600", 250, NOTCH);
    t.comp.must("scale HEADLESS-1 1.5");
    // (a pop-up keeps the height it came with: the bar and the dock take their room first)
    t.wait(10, "the bar and the dock on a screen of 683 x 400", |t| {
        let all = t.comp.layers();
        let has = |name: &str| layer(&all, name).is_some_and(|l| l.size.0 > 0 && l.at.0 + l.size.0 <= 683 && l.at.1 + l.size.1 <= 400);
        has("yggdrasil-panel") && has("yggdrasil-dock")
    });
    let mut system = Caller::new(&t.bus);
    let title = "May this program see what is on all of your screens and hear what they play?";
    system.notify(0, ["Chat", title, WARNING], &["yes=Yes", "no=No", "inline-reply=Reply"], true);
    // (cut off at its top, it filled the surface: now the ground is over it)
    t.wait(10, "its pop-up, whole", |t| {
        let toast = layer(&t.comp.layers(), "yggdrasil-toast").filter(|l| l.size.0 > 0).cloned();
        toast.is_some_and(|l| {
            let pic = t.comp.screenshot("HEADLESS-1");
            let at = |y: i32| pic.at(((l.at.0 + l.size.0 / 2) * 3 / 2) as usize, (y * 3 / 2) as usize);
            at(l.at.1 + 4).2 > 150 && at(l.at.1 + l.size.1 - 30).2 < 70
        })
    });
    std::thread::sleep(Duration::from_millis(500));
    t.shot("smallest-pop-up");
}

/// Where three pop-ups have no room even with a line of their text each there are two, both of them whole: on a screen that small, and
/// at once when the screen becomes one. The question that made way is there again as soon as the screen is larger, or another that is
/// larger becomes the main one.
#[test]
fn a_question_makes_way_where_there_is_no_room_for_it() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "pop-ups on the smallest screen");
    let mut t = Asked::start_on(&["--outputs", "2", "--size", "1366x768"], &panel, "", &[("YGGDRASIL_PANEL_TOAST_MS", "60000")], |_| {});
    // (so large that the pop-ups' surface gets all the height it asks for)
    t.comp.must("resize HEADLESS-2 3840x2160");
    t.on_screen("1366x768", 250, NOTCH);
    let mut system = Caller::new(&t.bus);
    system.notify(0, ["Backup", "Nothing was saved", WARNING], &[], true);
    t.wait(5, "one", |t| t.cards().len() == 1);
    // (one that is cut off is lower than with any number of whole lines)
    let (three_lines, buttons, line) = (t.cards()[0].1, 36 * LARGEST / 100, 16 * LARGEST / 100);
    let whole = |t: &Asked, questions: usize| {
        let all: Vec<i32> = [three_lines].into_iter().chain((0..questions).map(|_| three_lines + buttons)).collect();
        (0..3).any(|less| t.cards().iter().map(|c| c.1 + less * line).eq(all.iter().copied()))
    };
    for title in ["Can I help?", "And now?"] {
        system.notify(0, ["Chat", title, WARNING], &YES_OR_NO, true);
    }
    t.wait(5, "all three", |t| whole(t, 2));
    let size = |t: &Asked, size: &str| {
        t.comp.must(&format!("resize HEADLESS-1 {size}"));
        t.eye.resized(pair(size, 'x'));
    };
    size(&t, "1024x600");
    t.wait(10, "the smallest screen: the second question makes way", |t| whole(t, 1));
    t.shot("smallest-pop-ups");
    size(&t, "1366x768");
    t.wait(10, "a larger screen: there again", |t| whole(t, 2));
    size(&t, "1024x600");
    t.wait(10, "the smallest screen once more", |t| whole(t, 1));
    t.set("display.conf", "main_make = Yggdrasil\nmain_model = headless\nmain_connector = HEADLESS-2\n");
    let there = |t: &Asked| {
        let all = layer(&t.comp.layers(), "yggdrasil-toast").filter(|l| l.output == "HEADLESS-2" && l.size.0 > 0).cloned();
        all.map(|l| buttons_in(&t.comp.screenshot("HEADLESS-2"), (l.at.0 + 50, l.at.1, l.size.0 - 60, l.size.1)))
    };
    t.wait(10, "another main screen, a larger one: both questions", |t| there(t).is_some_and(|b| b.len() == 4));
}

// ------------------------------------------------------------------ a bar with more on it than it has room for (YGG-585)

/// A small laptop's screen.
const LAPTOP: &[&str] = &["--size", "1280x720"];
/// What an add-on that asks for attention is drawn in: red, as every sign is, or amber (`Level::colour` in the panel's addons.rs).
const ALERT: (u8, u8, u8) = (240, 96, 96);
const WARN: (u8, u8, u8) = (232, 176, 72);

/// The bar add-ons of a busy day and the sign of a shared screen, read from files. Only the one furthest from the clock is amber, and
/// one counts down. Each has a card with one button, which writes down whose it is; the sign's ends the sharing as yggdrasil-portal
/// does.
fn crowd(dir: &Path) {
    let (confs, state) = (dir.join("addons"), dir.join("home/.local/state/yggdrasil"));
    [&confs, &state].into_iter().for_each(|d| std::fs::create_dir_all(d).unwrap());
    let act = dir.join("act");
    let (pressed, sign) = (dir.join("pressed").display().to_string(), state.join("screen-sharing.json").display().to_string());
    write_script(&act, &format!("#!/bin/sh\necho \"$1\" >> '{pressed}'\n[ \"$1\" != stop ] || echo '{{\"state\": \"off\"}}' > '{sign}'\n"));
    let conf = |id: &str| {
        let text =
            format!("kind = bar-item\nname = {id}\nfile = {}\nact = {}\n", state.join(format!("{id}.json")).display(), act.display());
        std::fs::write(confs.join(format!("{id}.conf")), text).unwrap();
    };
    let all = [
        ("agents", "warn", "78% · 2d"),
        ("controllers", "ok", "Full in {countdown}"),
        ("health", "ok", "Break at 14:00"),
        ("timer", "ok", "Tea at 14:05 +1"),
        ("trash", "ok", "2.4 GB"),
        ("updates", "ok", "3 updates"),
        ("weather", "ok", "12°C · rain in 40 min"),
    ];
    let until = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 7200;
    for (id, level, text) in all {
        let button = format!(r#"{{"buttons": [{{"id": "{id}", "label": "Press", "accent": true}}]}}"#);
        let json = format!(r#"{{"text": "{text}", "until": {until}, "state": "{level}", "card": [{button}]}}"#);
        std::fs::write(state.join(format!("{id}.json")), json).unwrap();
        conf(id);
    }
    let battery = r#"{"text": "72 %", "lines": [{"title": "Battery", "value": "72 %", "percent": 72}]}"#;
    std::fs::write(state.join("yggdrasil-battery.json"), battery).unwrap();
    ["yggdrasil-battery", "screen-sharing"].into_iter().for_each(conf);
    shares(dir);
}

/// A program shares the screen: the sign's file, as yggdrasil-portal writes it.
fn shares(dir: &Path) {
    let button = r#"{"buttons": [{"id": "stop", "label": "Stop sharing", "accent": true, "close": true}]}"#;
    let text = format!(r#"{{"text": "Sharing", "state": "alert", "icon": "screen-shared-symbolic", "card": [{button}]}}"#);
    std::fs::write(dir.join("home/.local/state/yggdrasil/screen-sharing.json"), text).unwrap();
}

impl Asked {
    /// The top bar, or the taskbar.
    fn bar(&self) -> LayerInfo {
        let all = self.comp.layers();
        layer(&all, "yggdrasil-panel").or_else(|| layer(&all, "yggdrasil-taskbar")).expect("a bar").clone()
    }

    /// From where to where something is drawn in this colour on the bar. The strokes of small letters are thinner than a pixel and
    /// have the full colour only where they happen to lie on one, and the clock's width moves them: two thirds of the way from the
    /// pill's ground to the colour count.
    fn on_bar(&self, c: (u8, u8, u8)) -> Option<(i32, i32)> {
        const PILL: [f32; 3] = [24.0, 45.0, 83.0];
        let LayerInfo { at: (x, y), size: (w, h), .. } = self.bar();
        let pic = self.eye.look((x, y, w, h));
        let from_pill = |p: (u8, u8, u8)| [p.0 as f32 - PILL[0], p.1 as f32 - PILL[1], p.2 as f32 - PILL[2]];
        let whole = from_pill(c);
        let near = |p: (u8, u8, u8)| {
            let p = from_pill(p);
            let share = (0..3).map(|i| p[i] * whole[i]).sum::<f32>() / whole.iter().map(|v| v * v).sum::<f32>();
            share > 0.66 && (0..3).all(|i| (p[i] - share.min(1.0) * whole[i]).abs() < 24.0)
        };
        let mut there = (x..x + w).filter(|&i| (0..h).any(|j| near(pic.at((i - x) as usize, j as usize))));
        let first = there.next()?;
        Some((first, there.next_back().unwrap_or(first)))
    }

    /// The list or card that is open at the bar: where the room for windows is dark (the ground is light).
    fn card(&self) -> Option<(i32, i32, i32, i32)> {
        let (x, y, w, h) = free_of(&self.comp);
        let pic = self.eye.look((x, y, w, h));
        let dark = |i: i32, j: i32| {
            let p = pic.at(i as usize, j as usize);
            p.0.max(p.1).max(p.2) < 70
        };
        let xs: Vec<i32> = (0..w).filter(|&i| (0..h).any(|j| dark(i, j))).collect();
        let ys: Vec<i32> = (0..h).filter(|&j| (0..w).any(|i| dark(i, j))).collect();
        let (left, top) = (*xs.first()?, *ys.first()?);
        Some((x + left, y + top, xs.last()? - left + 1, ys.last()? - top + 1))
    }

    fn popup(&self) -> bool {
        layer(&self.comp.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0)
    }

    /// Whose buttons were pressed so far on the cards of [`crowd`].
    fn pressed_on_cards(&self) -> Vec<String> {
        std::fs::read_to_string(self.comp.dir.join("pressed")).unwrap_or_default().lines().map(String::from).collect()
    }

    /// Presses the one button on the open card, under its title, and waits for whose it is.
    fn card_button(&mut self, whose: &str, press: &dyn Fn(&Asked, (i32, i32))) {
        let (x, y, w, _) = self.card().expect("the card");
        let before = self.pressed_on_cards().len();
        press(self, (x + w / 2, y + 59));
        self.wait(10, "its button", |t| t.pressed_on_cards().len() > before);
        assert_eq!(self.pressed_on_cards()[before..], [whose], "whose card it is");
    }
}

/// On a small screen with a busy day's add-ons the sign of a shared screen is in its place, and opens its card. What there is no room
/// for is behind the arrow, which has a dot, as something behind it asks for attention: a press opens the list, another closes it,
/// and a press on a row opens that add-on's card, at the arrow. By mouse, then by finger, and the rows by the keys as well. And a line
/// in bar-hidden, which any program of the account can write, takes away an add-on, but no sign.
fn a_crowded_bar(screens: &[&str], conf: &str) {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(180, "a crowded bar");
    let mut t = Asked::start_on(screens, &panel, conf, &[], crowd);
    // one unread, which has a place on the bar too
    t.tell("Hello", &[]);
    t.wait(10, "its pop-up", |t| t.pops_up());
    t.wait(10, "its pop-up gone", |t| !t.pops_up());
    t.touchscreen();
    let LayerInfo { namespace, at, size, .. } = t.bar();
    let bar = at.1 + size.1 / 2;
    let mut card = None;
    for by in ["mouse", "finger"] {
        let press = |t: &Asked, at: (i32, i32)| if by == "mouse" { t.click(at) } else { t.tap(at) };
        shares(&t.comp.dir);
        t.wait(20, "the sign, and a dot at the arrow", |t| t.on_bar(ALERT).is_some() && t.on_bar(WARN).is_some());
        t.shot(&format!("{namespace}-{by}"));
        let ((from, to), dot) = (t.on_bar(ALERT).unwrap(), t.on_bar(WARN).unwrap());
        assert!(namespace != "yggdrasil-panel" || from > (size.0 + 150) / 2, "{by}: the sign is under the notch: {from} to {to}");
        assert!(dot.1 - dot.0 < 8, "{by}: a dot and not a text in amber: {dot:?}");
        let middle = |dot: (i32, i32)| (dot.0 + dot.1) / 2 - 6;
        let arrow = (middle(dot), bar);

        press(&t, ((from + to) / 2, bar));
        t.wait(5, "the sign's card", |t| t.card().is_some());
        t.card_button("stop", &press);
        t.wait(10, "no sharing, no sign, and its card closed", |t| t.on_bar(ALERT).is_none() && !t.popup());

        press(&t, arrow);
        t.wait(5, "the list", |t| t.card().is_some());
        t.shot(&format!("{namespace}-list-{by}"));
        press(&t, arrow);
        t.wait(5, "a second press closes it", |t| !t.popup());
        press(&t, arrow);
        t.wait(5, "the list again", |t| t.card().is_some());
        let (x, y, w, h) = t.card().unwrap();
        // (its last row is the add-on furthest from the clock)
        press(&t, (x + w / 2, y + h - 21));
        t.wait(5, "the card of that add-on", |t| t.card().is_some_and(|c| c.2 > w + 20));
        t.shot(&format!("{namespace}-card-{by}"));
        card = t.card();
        let (x, _, w, _) = t.card().unwrap();
        t.card_button("agents", &press);
        t.comp.must("key Escape");
        t.wait(5, "its card closed", |t| !t.popup());
        // (the clock and the countdown move the arrow by a few points when the minute turns: it was at one of the two places, or between)
        let now = middle(t.on_bar(WARN).unwrap());
        let places = arrow.0.min(now) - 2..=arrow.0.max(now) + 2;
        assert!(places.contains(&(x + w / 2)), "{by}: the card, at {x} and {w} wide, hangs from the arrow at {places:?}");
    }

    let dot = t.on_bar(WARN).unwrap();
    let arrow = ((dot.0 + dot.1) / 2 - 6, bar);
    // what is pressed beside the list gets the keyboard, so the list closes: here the pill of the desktop that is shown
    if namespace == "yggdrasil-panel" {
        t.click(arrow);
        t.wait(5, "the list, for a press beside it", |t| t.card().is_some());
        t.click((59, bar));
        t.wait(5, "a press on a desktop's pill closes it", |t| !t.popup());
    }

    // (the clock and the countdown have moved the arrow by a few points since that card was looked at, and at another place it can be
    // seen a point narrower or wider)
    let card = card.unwrap();
    let the_same =
        |t: &Asked| t.card().is_some_and(|c| (c.1, c.3) == (card.1, card.3) && (c.2 - card.2).abs() <= 1 && (c.0 - card.0).abs() <= 12);
    // the open list has the keyboard: Down goes to the first row, Up from there round to the last, Enter opens its card, which has
    // the keyboard then
    t.click(arrow);
    t.wait(5, "the list, for the keys", |t| t.card().is_some());
    for key in ["Down", "Up", "Return"] {
        t.comp.must(&format!("key {key}"));
    }
    t.wait(5, "the same card, by the keys", the_same);
    t.comp.must("key Escape");
    t.wait(5, "that card closed", |t| !t.popup());
    // and Enter presses the row that the pointer has lit
    t.click(arrow);
    t.wait(5, "the list, for the pointer and a key", |t| t.card().is_some());
    let (x, y, w, h) = t.card().unwrap();
    t.moved_onto((x + w / 2, y + h - 21));
    t.comp.must("key Return");
    t.wait(5, "the same card, by the pointer and Enter", the_same);
    t.comp.must("key Escape");
    t.wait(5, "that card closed too", |t| !t.popup());

    shares(&t.comp.dir);
    t.wait(10, "shared once more", |t| t.on_bar(ALERT).is_some());
    t.set("bar-hidden", "agents\nscreen-sharing\n");
    t.wait(10, "the hidden add-on is gone, and the dot with it", |t| t.on_bar(WARN).is_none());
    std::thread::sleep(Duration::from_millis(500));
    assert!(t.on_bar(ALERT).is_some(), "the sign is still there");

    // the countdown is behind the arrow: it goes on in the open list, and wakes nothing once that is closed (a minute's turn may come
    // between)
    t.click(arrow);
    t.wait(5, "the list with the countdown", |t| t.card().is_some());
    let list = t.card().unwrap();
    for _ in 0..2 {
        let was = t.eye.look(list).rgb;
        t.wait(5, "another second of it", |t| t.eye.look(list).rgb != was);
    }
    t.comp.must("key Escape");
    t.wait(5, "the list closed", |t| !t.popup());
    t.wait(20, "two seconds in which nothing wakes it", |t| wakeups(&t.p, 2000) == 0);
}

#[test]
fn a_crowded_bar_keeps_the_sign_and_lists_the_rest() {
    a_crowded_bar(LAPTOP, "reduce_motion = yes\n");
}

#[test]
fn a_crowded_taskbar_keeps_the_sign_and_lists_the_rest() {
    a_crowded_bar(SMALL_SCREEN, "reduce_motion = yes\nlayout = windows\n");
}

/// With no room for all the desktops the bar has one button for them, with the number of the one that is shown. A click lists them, with
/// New desktop at the end; a right click opens the menu of the one that is shown.
#[test]
fn a_narrow_bar_has_one_button_for_the_desktops() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "one button for the desktops");
    let mut t = Asked::start_on(SMALL_SCREEN, &panel, "reduce_motion = yes\ntext_scale = 175\n", &[], |_| ());
    let mut c = t.comp.connect();
    for id in ["one", "two", "three", "four"] {
        let w = c.window(id, id);
        c.draw(&w, (200, 100), BLUE);
    }
    t.wait(10, "four windows", |t| t.comp.must("clients").len() == 4);
    for (line, desktop) in t.comp.must("clients").iter().zip(1..) {
        t.comp.must(&format!("send {} {desktop}", line.split('\t').next().unwrap()));
    }
    let button = (104, t.bar().size.1 / 2);
    // (the button ends before this place; the desktops one by one, or the first one and "+", go past it)
    t.wait(20, "one button for all of them", |t| t.eye.look((150, button.1, 1, 1)).at(0, 0).2 > 150);
    for (key, n) in [("Home", "1"), ("End", "5")] {
        t.click(button);
        t.wait(10, "the list of the desktops", |t| t.card().is_some());
        // (another row lit is another picture: the panel's net looks at it, drawn.rs)
        t.comp.must("key Down");
        std::thread::sleep(Duration::from_millis(200));
        t.comp.must(&format!("key {key}"));
        t.comp.must("key Return");
        t.wait(10, key, |t| t.comp.must("workspace") == [n] && !t.popup());
    }
    t.moved_onto(button);
    t.comp.must("click right");
    t.wait(10, "the menu of the desktop that is shown", |t| t.card().is_some());
}

/// The slim bar of a tiling screen has the sign at its right end, whatever bar-hidden says, and none of the other add-ons. It opens its
/// card, whose button ends the sharing.
#[test]
fn a_tiling_screens_bar_shows_the_sign() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "the sign on a tiling screen");
    let mut t = Asked::start_on(LAPTOP, &panel, "reduce_motion = yes\n", &[], |dir| {
        crowd(dir);
        std::fs::write(dir.join("home/.config/yggdrasil/tiling"), "HEADLESS-1\n").unwrap();
        std::fs::write(dir.join("home/.config/yggdrasil/bar-hidden"), "screen-sharing\n").unwrap();
    });
    t.touchscreen();
    for by in ["mouse", "finger"] {
        let press = |t: &Asked, at: (i32, i32)| if by == "mouse" { t.click(at) } else { t.tap(at) };
        shares(&t.comp.dir);
        t.wait(20, "the sign", |t| t.on_bar(ALERT).is_some());
        t.shot(&format!("slim-{by}"));
        let (from, to) = t.on_bar(ALERT).unwrap();
        assert!(from > 1280 - 110, "{by}: at the right end: {from} to {to}");
        assert_eq!(t.on_bar(WARN), None, "{by}: the other add-ons stay away");
        press(&t, ((from + to) / 2, 14));
        t.wait(5, "its card", |t| t.card().is_some());
        t.card_button("stop", &press);
        t.wait(10, "no sharing, no sign", |t| t.on_bar(ALERT).is_none() && !t.popup());
    }
}

/// Proton VPN's state on the bar and on a taskbar at the bottom and at a side, by its app alone: with the pointer on it a card says it
/// in words, at the right place; a press starts the app, or brings its window forward. It goes when Settings hides it, comes back, and
/// goes with the app. NetworkManager and the app are not there.
#[test]
fn proton_vpns_state_is_on_the_bar_and_leads_to_its_app() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    for (conf, side) in [("", false), ("layout = windows\n", false), ("layout = windows\ntaskbar_edge = left\n", true)] {
        let _l = limit(200, "Proton VPN on the bar");
        let entry = "home/.local/share/applications/proton.vpn.app.gtk.desktop";
        // (without the apps of the computer this runs on, which may have it)
        let mut t = Asked::start_on(LAPTOP, &panel, conf, &[("XDG_DATA_DIRS", "/nowhere")], |dir| {
            std::fs::create_dir_all(dir.join(entry).parent().unwrap()).unwrap();
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            std::os::unix::fs::symlink("/usr/bin/setsid", dir.join("bin/setsid")).unwrap();
            write_script(&dir.join("bin/ygg-test-vpn"), &format!("#!/bin/sh\necho began >> '{}'\n", dir.join("began").display()));
            std::fs::write(dir.join(entry), "[Desktop Entry]\nType=Application\nName=Proton VPN\nExec=ygg-test-vpn\n").unwrap();
        });
        let card = |t: &Asked| layer(&t.comp.layers(), "yggdrasil-dock-name").filter(|l| l.size.0 > 0).cloned();
        let LayerInfo { at, size, .. } = t.bar();
        // from the far end on, until the card comes
        let place = |back: i32| if side { (at.0 + size.0 / 2, at.1 + size.1 - back) } else { (at.0 + size.0 - back, at.1 + size.1 / 2) };
        let found = |t: &Asked| {
            (20..400).step_by(8).map(place).find(|p| {
                t.moved_onto(*p);
                std::thread::sleep(Duration::from_millis(60));
                card(t).is_some()
            })
        };
        let mut on = None;
        for _ in 0..5 {
            on = on.or_else(|| found(&t));
        }
        let on = on.expect("Proton VPN's place");
        t.shot(&format!("vpn-{}", conf.replace([' ', '\n', '='], "")));
        let c = card(&t).unwrap();
        match (side, conf.is_empty()) {
            (true, _) => assert!(c.at.0 == at.0 + size.0 + 8 && c.at.1 < on.1 && on.1 < c.at.1 + c.size.1, "{c:?} beside {on:?}"),
            (_, true) => assert_eq!(c.at.1, at.1 + size.1 + 8, "under the bar"),
            _ => assert_eq!(c.at.1 + c.size.1 + 8, at.1, "over the taskbar"),
        }

        t.comp.must("click");
        t.wait(20, "the app is started", |t| t.comp.dir.join("began").exists());
        let mut client = t.comp.connect();
        for id in ["proton.vpn.app.gtk", "other"] {
            let w = client.window(id, id);
            client.draw(&w, (200, 100), BLUE);
        }
        t.wait(10, "another window in front", |t| t.comp.focus().contains("other"));
        t.click(on);
        t.wait(10, "its window in front", |t| t.comp.focus().contains("proton.vpn.app.gtk"));
        assert_eq!(std::fs::read_to_string(t.comp.dir.join("began")).unwrap().lines().count(), 1, "started once");

        t.moved_onto(on);
        t.wait(10, "the card", |t| card(t).is_some());
        t.set("bar-hidden", "proton-vpn\n");
        t.wait(10, "hidden in Settings", |t| card(t).is_none());
        t.set("bar-hidden", "");
        t.wait(10, "shown again", |t| card(t).is_some());
        std::fs::remove_file(t.comp.dir.join(entry)).unwrap();
        t.wait(20, "the app removed", |t| card(t).is_none());
    }
}

/// A right-click menu and an add-on's card have the keyboard as they open: Escape closes them before anything on them was pressed, and the
/// keys go through what is on them. A press on another button of the bar opens that one's card in the place of the open one, a second
/// press closes it. Beside a dock down the left side a menu hangs from its button too.
#[test]
fn a_menu_and_a_card_take_the_keyboard_and_another_press_opens_the_other() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "menus and cards with the keyboard");
    let mut t = Asked::start_on(LAPTOP, &panel, "reduce_motion = yes\ndock_pos = left\n", &[], |dir| {
        crowd(dir);
        for id in ["controllers", "health", "timer", "trash", "updates", "weather"] {
            std::fs::remove_file(dir.join(format!("addons/{id}.conf"))).unwrap();
        }
    });
    t.wait(20, "the sign and another add-on", |t| t.on_bar(ALERT).is_some() && t.on_bar(WARN).is_some());
    let middle = |(from, to): (i32, i32)| ((from + to) / 2, 14);
    let (sign, agents) = (middle(t.on_bar(ALERT).unwrap()), middle(t.on_bar(WARN).unwrap()));

    // the menu of the desktop that is shown, under its button
    let mut c = t.comp.connect();
    for n in 1..=8 {
        let w = c.window("far", &format!("far {n}"));
        c.draw(&w, (200, 100), BLUE);
    }
    t.wait(10, "eight windows", |t| t.comp.must("clients").len() == 8);
    for (line, desktop) in t.comp.must("clients").iter().zip(1..) {
        t.comp.must(&format!("send {} {desktop}", line.split('\t').next().unwrap()));
    }
    t.comp.must("workspace 9");
    const ACCENT: (u8, u8, u8) = (124, 86, 214);
    t.wait(10, "the ninth desktop's button", |t| t.on_bar(ACCENT).is_some_and(|(from, to)| from > 220 && to - from < 40));
    let desktop = middle(t.on_bar(ACCENT).unwrap());
    t.moved_onto(desktop);
    t.comp.must("click right");
    t.wait(5, "the desktop's menu", |t| t.card().is_some());
    t.shot("menu-beside-a-left-dock");
    let (x, _, w, _) = t.card().unwrap();
    let left = free_of(&t.comp).0;
    assert!(left > 40, "a dock down the left side: {left}");
    assert!((x + w / 2 - desktop.0).abs() <= 2, "the menu, {x} and {w} wide, hangs from its button at {}", desktop.0);
    t.comp.must("key Escape");
    t.wait(5, "Escape closes the menu", |t| !t.popup());

    // the same with the card: Escape alone, then its button by the keys alone
    t.click(agents);
    t.wait(5, "the card", |t| t.card().is_some());
    t.comp.must("key Escape");
    t.wait(5, "Escape closes the card", |t| !t.popup());
    t.click(agents);
    t.wait(5, "the card again", |t| t.card().is_some());
    t.comp.must("key Tab");
    std::thread::sleep(Duration::from_millis(300));
    t.shot("card-by-keys");
    t.comp.must("key Return");
    t.wait(5, "its button, by the keys", |t| t.pressed_on_cards() == ["agents"]);

    // with a text field over the button: what is typed while the keys are on the button goes to the field, its space too
    let before = t.card().unwrap().3;
    let card = r#"[{"field": {"id": "text", "hint": "Words"}}, {"buttons": [{"id": "agents", "label": "Press"}]}]"#;
    let text = format!(r#"{{"text": "78%", "state": "warn", "card": {card}}}"#);
    std::fs::write(t.comp.dir.join("home/.local/state/yggdrasil/agents.json"), text).unwrap();
    t.wait(5, "the field", |t| t.card().is_some_and(|c| c.3 > before + 20));
    for (key, pressed) in [("Home", 1), ("Tab", 1), ("a", 2), ("space", 3), ("Tab", 3), ("space", 4)] {
        t.comp.must(&format!("key {key}"));
        t.wait(5, &format!("{key}: {pressed} presses"), |t| t.pressed_on_cards().len() == pressed);
    }
    assert_eq!(t.pressed_on_cards(), ["agents", "text", "text", "agents"]);
    t.shot("card-with-a-field");

    // the sign's card in its place at one press, and away at the next
    t.click(sign);
    std::thread::sleep(Duration::from_millis(500));
    t.wait(5, "the other card", |t| t.card().is_some());
    t.card_button("stop", &|t, at| t.click(at));
    t.wait(10, "its button closes it, and the sign goes", |t| !t.popup() && t.on_bar(ALERT).is_none());
    let agents = middle(t.on_bar(WARN).unwrap());
    t.click(agents);
    t.wait(5, "the card once more", |t| t.card().is_some());
    t.click(agents);
    t.wait(5, "a second press closes it", |t| !t.popup());
}

/// Alt+Tab while a list of the panel has the keyboard: the window that comes forward has it, and the list closes.
#[test]
fn a_window_that_comes_forward_gets_the_keys_from_an_open_list() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "Alt+Tab from an open list");
    for l in [NOTCH, CENTRE, PANE] {
        let mut t = Asked::start(&panel, l.conf);
        let mut c = t.comp.connect();
        for id in ["one", "two"] {
            let w = c.window(id, id);
            c.draw(&w, (200, 100), BLUE);
        }
        t.wait(10, "two windows", |t| t.comp.must("clients").len() == 2);
        t.panel_call(l.open);
        t.wait(10, &format!("{} has the keyboard", l.what), |t| t.comp.must("focus").concat().contains("yggdrasil-popup"));
        t.comp.must("key alt+Tab");
        t.wait(5, &format!("{} closes", l.what), |t| !t.popup());
        std::thread::sleep(Duration::from_millis(300));
        let has = t.comp.must("focus").concat();
        assert!(has.contains("one"), "{}: the keys go to the window that came forward: {has}", l.what);
    }
}

/// A line of an add-on's card with rows of its own (the weather's rain): a click opens them under it, another closes them, and the card
/// opens with them closed.
#[test]
fn a_line_of_a_card_opens_its_rows() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "the rows of a line");
    let mut t = Asked::start_on(LAPTOP, &panel, "reduce_motion = yes\n", &[], |dir| {
        crowd(dir);
        let rows: Vec<String> = (0..12).map(|h| format!(r#"{{"title": "{h}:00", "value": "{h} mm", "percent": {h}}}"#)).collect();
        let rain = format!(r#"{{"title": "Rain", "value": "0 to 11 mm/h", "note": "66 mm in all", "more": [{}]}}"#, rows.join(","));
        let text = format!(r#"{{"text": "Rain", "state": "alert", "lines": [{rain}, {{"title": "Location", "value": "Here"}}]}}"#);
        std::fs::write(dir.join("home/.local/state/yggdrasil/weather.json"), text).unwrap();
        std::fs::write(dir.join("home/.local/state/yggdrasil/screen-sharing.json"), r#"{"state": "off"}"#).unwrap();
    });
    t.touchscreen();
    t.wait(20, "its pill", |t| t.on_bar(ALERT).is_some());
    let height = |t: &Asked| t.card().map_or(0, |c| c.3);
    for by in ["mouse", "finger"] {
        let press = |t: &Asked, at: (i32, i32)| if by == "mouse" { t.click(at) } else { t.tap(at) };
        let (from, to) = t.on_bar(ALERT).unwrap();
        press(&t, ((from + to) / 2, 14));
        t.wait(5, "its card", |t| t.card().is_some());
        let (x, y, _, closed) = t.card().unwrap();
        let line = (x + 60, y + 48);
        press(&t, line);
        t.wait(5, "the rows are there", |t| height(t) > closed + 200);
        t.shot(&format!("rows-{by}"));
        press(&t, line);
        t.wait(5, "they are gone", |t| height(t) == closed);
        press(&t, line);
        t.wait(5, "they are there again", |t| height(t) > closed + 200);
        t.comp.must("key Escape");
        t.wait(5, "the card is closed", |t| !t.popup());
        press(&t, ((from + to) / 2, 14));
        t.wait(5, "its card, as at first", |t| height(t) == closed);
        press(&t, ((from + to) / 2, 14));
        t.wait(5, "the card is closed", |t| !t.popup());
    }
}

/// A lock screen of this design on a 1280x720 screen, up and drawn; the programs' messages (WAYLAND_DEBUG) are in its log.
fn lock_of(comp: &Compositor, lock: &Path, design: &str, panel: &str) -> App {
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::write(conf.join("lock.conf"), format!("design = {design}\n")).unwrap();
    std::fs::write(conf.join("panel.conf"), panel).unwrap();
    let mut l = App::start(comp, lock, None, &[("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"), ("WAYLAND_DEBUG", "client")]);
    wait_for(comp, &mut l, 60, "locked and drawn", |c| lock_on(c, &["HEADLESS-1"]) && lock_drawn(c, "HEADLESS-1"));
    l
}

/// How many pictures the program has given the compositor since its log was `from` long.
fn pictures(l: &App, from: usize) -> usize {
    l.log()[from..].lines().filter(|line| line.contains("wl_surface") && line.contains(".attach(")).count()
}

/// The share of the points of two pictures that differ, in this rectangle.
fn differs(a: &Picture, b: &Picture, (x, y, w, h): (usize, usize, usize, usize)) -> f64 {
    let n = (y..y + h).flat_map(|y| (x..x + w).map(move |x| (x, y))).filter(|&(x, y)| a.at(x, y) != b.at(x, y)).count();
    n as f64 / (w * h) as f64
}

/// The falling characters (YGG-603): they move at the pace of the screen, the middle with the clock and the field stays still, a
/// dark screen gets no picture but the one of a typed key, and they go on when it is lit again. Reduce motion: they stand still.
#[test]
fn the_locks_characters_fall_only_while_the_screen_is_lit() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(120, "the falling characters");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let (left, middle) = ((0, 0, 300, 720), (560, 300, 160, 60));
    let mut l = lock_of(&comp, &lock, "characters", "");
    // how many pictures came in how many seconds, and how much of the two parts changed in them
    let falls = |l: &App| {
        let (since, from, a) = (Instant::now(), l.log().len(), comp.screenshot("HEADLESS-1"));
        std::thread::sleep(Duration::from_millis(700));
        let b = comp.screenshot("HEADLESS-1");
        let n = pictures(l, from);
        ((n, since.elapsed().as_secs_f32()), differs(&a, &b, left), differs(&a, &b, middle))
    };
    comp.wait(10, "they fall", |_| falls(&l).1 > 0.02);
    // (the clock may go on by a minute between two pictures, so more than one look)
    comp.wait(10, "the middle is still", |_| falls(&l).2 == 0.0);
    let (n, secs) = falls(&l).0;
    assert!(n > 0 && n as f32 <= 60.0 * secs + 3.0, "60 pictures a second at most: {n} in {secs} s");

    comp.must("power HEADLESS-1 off");
    std::thread::sleep(Duration::from_millis(1500));
    let from = l.log().len();
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(pictures(&l, from), 0, "nothing is painted for a dark screen");
    comp.must("power HEADLESS-1 on");
    comp.wait(10, "they fall again", |_| falls(&l).1 > 0.02);
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "{}", l.log());

    let l = lock_of(&comp, &lock, "characters", "reduce_motion = yes\n");
    std::thread::sleep(Duration::from_millis(500));
    comp.wait(10, "they stand still", |_| falls(&l).1 == 0.0);
}

/// The two designs that open (YGG-603): the lock ends at once with the right password and the keyboard is the window's again,
/// while what it showed goes away over the desktop, within a second, and takes no key and no click. After a wrong password nothing
/// opens. Reduce motion: the desktop is there at once.
#[test]
fn a_lock_screen_that_opens_lets_the_session_go_first() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(180, "the lock screens that open");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let mut c = comp.connect();
    let _input = c.input();
    let t = c.window("test.terminal", "Terminal");
    c.draw(&t, (1200, 640), BLUE);
    c.roundtrip();
    let opening = || layer(&comp.layers(), "yggdrasil-splash").is_some();
    let blue = || comp.screenshot("HEADLESS-1").count((0, 0, 1280, 720), RGB_BLUE);
    let whole = blue();
    assert!(whole > 500_000, "{whole}");
    comp.must("pointer 640 360");
    // (its layer is there already while a password is checked; what counts is that it is drawn)
    const DRAWN: &str = "first frame on screen";
    for design in ["characters", "doors"] {
        for still in [false, true] {
            let what = format!("{design}, reduce motion {still}");
            let mut l = lock_of(&comp, &lock, design, if still { "reduce_motion = yes\n" } else { "" });
            comp.must("type wrong");
            comp.must("key Return");
            std::thread::sleep(Duration::from_millis(800));
            assert!(l.running() && comp.must("lock")[0] == "locked", "{what}: {}", l.log());
            assert!(!l.log().contains(DRAWN), "{what}: a wrong password opens nothing: {}", l.log());
            comp.must("type correct horse");
            comp.must("key Return");
            while comp.must("lock")[0] == "locked" {
                std::thread::sleep(Duration::from_millis(2));
            }
            let open = Instant::now();
            assert_eq!(comp.focus(), "window\ttest.terminal\tTerminal", "{what}: the keyboard is the window's");
            c.roundtrip();
            let before = (c.state.keys.len(), c.state.buttons.len());
            comp.must("type a");
            comp.must("click");
            c.roundtrip();
            let there = opening();
            assert_eq!(
                (c.state.keys.len(), c.state.buttons.len()),
                (before.0 + 1, before.1 + 1),
                "{what}: a key and a click reach the window"
            );
            // (its own time is half a second, or 0.7 s for the doors: opening.rs's tests)
            while opening() {
                assert!(open.elapsed() < Duration::from_secs(5), "{what}: its layer stays: {}", l.log());
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(blue(), whole, "{what}: the desktop is there");
            assert_eq!(l.wait_exit(5), Some(0), "{what}: {}", l.log());
            assert_eq!(l.log().contains(DRAWN), !still, "{what}: {}", l.log());
            assert!(!still || !there, "{what}: a layer");
        }
    }
}

/// The screens change while a password is checked: what was made ready for them is given up, and the right password opens the desktop
/// at once. After a wrong password, and when the lock screen dies, nothing of it is left either.
#[test]
fn a_lock_screen_opens_at_once_when_its_screens_changed_during_the_check() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(180, "screens that change before the lock screen opens");
    let comp = Compositor::start(&["--output", "1280x720", "--output", "800x600"]);
    let gate = comp.dir.join("gate");
    let env = [("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"), ("YGGDRASIL_LOCK_TEST_GATE", gate.to_str().unwrap())];
    std::fs::write(comp.dir.join("home/.config/yggdrasil/panel.conf"), "").unwrap();
    let ready = |c: &Compositor| layer(&c.layers(), "yggdrasil-splash").is_some();
    let screens = |c: &Compositor| c.must("outputs").iter().map(|l| l.split(' ').next().unwrap().to_string()).collect::<Vec<_>>();
    for design in ["characters", "doors"] {
        std::fs::write(comp.dir.join("home/.config/yggdrasil/lock.conf"), format!("design = {design}\n")).unwrap();
        for change in ["", "resize HEADLESS-1 1600x900", "resize HEADLESS-1 1280x720", "add-output 640x480 NEW", "remove-output NEW"] {
            let what = format!("{design}: {change}");
            let _ = std::fs::remove_file(&gate);
            let mut l = App::start(&comp, &lock, None, &env);
            let on = screens(&comp);
            let on: Vec<&str> = on.iter().map(String::as_str).collect();
            wait_for(&comp, &mut l, 30, "locked", |c| lock_on(c, &on));
            comp.must(if change.is_empty() { "type wrong" } else { "type correct horse" });
            comp.must("key Return");
            comp.wait(20, &format!("{what}: ready to open"), ready);
            if change.is_empty() {
                std::fs::write(&gate, "").unwrap();
                comp.wait(5, "a wrong password: nothing is left of it", |c| !ready(c));
                comp.must("type correct horse");
                comp.must("key Return");
            } else {
                comp.must(change);
                comp.wait(5, &format!("{what}: it is given up"), |c| !ready(c));
                std::fs::write(&gate, "").unwrap();
            }
            assert_eq!(l.wait_exit(20), Some(0), "{what}: {}", l.log());
            assert_eq!(comp.must("lock"), ["unlocked"], "{what}");
            comp.wait(5, "nothing is left over the desktop", |c| !ready(c));
        }
        // (the lock screen dies during the check: what was to open goes with it)
        let _ = std::fs::remove_file(&gate);
        let mut l = App::start(&comp, &lock, None, &env);
        wait_for(&comp, &mut l, 30, "locked", |c| lock_on(c, &["HEADLESS-1", "HEADLESS-2"]));
        comp.must("type correct horse");
        comp.must("key Return");
        comp.wait(20, "ready to open", ready);
        l.child.kill().unwrap();
        comp.wait(5, "it ends with the lock screen", |c| !ready(c));
        assert_eq!(comp.must("locker"), ["missing"], "{design}: the session stays locked");
        std::fs::write(&gate, "").unwrap();
        let mut l = App::start(&comp, &lock, None, &env);
        wait_for(&comp, &mut l, 30, "locked again", |c| lock_on(c, &["HEADLESS-1", "HEADLESS-2"]));
        comp.must("type correct horse");
        comp.must("key Return");
        assert_eq!(l.wait_exit(20), Some(0), "{}", l.log());
    }
}

/// What changes on the lock screen by itself is painted without a key: after the fourth wrong password the field says "Please wait…",
/// and "Password" again when the two seconds are over (as the clock goes on: `App::look_at_words`).
#[test]
fn a_still_lock_screen_goes_on_by_itself() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "a still lock screen that goes on");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let mut l = lock_of(&comp, &lock, "classic", "");
    for _ in 0..4 {
        comp.must("type x");
        comp.must("key Return");
        std::thread::sleep(Duration::from_millis(300));
    }
    // (the field's left half, where the word stands)
    let field = |c: &Compositor| c.screenshot("HEADLESS-1");
    let (area, waits) = ((450, 415, 190, 60), field(&comp));
    comp.wait(10, "the field takes a password again", |c| differs(&waits, &field(c), area) > 0.0);
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "{}", l.log());
}

/// The minute the clock shows.
fn minute() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 60
}

/// How often the threads of this program have gone to sleep: they were woken as often.
fn sleeps(pid: u32) -> u64 {
    let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).unwrap().flatten();
    let of = |status: String| status.lines().find_map(|l| l.strip_prefix("voluntary_ctxt_switches:")?.trim().parse::<u64>().ok());
    tasks.filter_map(|t| of(std::fs::read_to_string(t.path().join("status")).ok()?)).sum()
}

/// Nothing wakes the program for four seconds. (The clock does on the full minute, so it has more than one try.)
fn sits_still(l: &App) -> bool {
    (0..4).any(|_| {
        let n = sleeps(l.child.id());
        std::thread::sleep(Duration::from_secs(4));
        sleeps(l.child.id()) == n
    })
}

/// The lock screen rests with the wallpaper and the clock, and the sign-in comes when somebody is there (YGG-760): with a key, which
/// is the first of the password, a click, a tap or a swipe, in a few pictures; not with the mouse only moved. Escape sends it back when
/// there is nothing to clear. With Reduce motion it is there in one picture.
#[test]
fn the_sign_in_comes_up_when_somebody_is_there() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(240, "the lock screen's rest");
    let comp = Compositor::start(&["--output", "1280x720"]);
    // (the first touch gives the seat its touchscreen)
    comp.must("touch-down 0 40 40");
    comp.must("touch-up 0");
    for (design, still) in [("split", false), ("classic", false), ("mist", false), ("zen", false), ("split", true)] {
        let mut l = lock_of(&comp, &lock, design, if still { "reduce_motion = yes\n" } else { "" });
        // (where every one of them has its field, and none its clock)
        let field = match design {
            "split" => (960, 330, 280, 140),
            "mist" => (480, 560, 320, 150),
            _ => (450, 410, 380, 80),
        };
        let shot = || comp.screenshot("HEADLESS-1");
        std::thread::sleep(Duration::from_millis(1200));
        let rest = shot();
        let is_up = || differs(&rest, &shot(), field) > 0.0;
        let gone = |what: &str| comp.wait(10, what, |_| !is_up());
        comp.must("pointer 200 200");
        comp.must("pointer 210 210");
        std::thread::sleep(Duration::from_millis(400));
        assert!(!is_up(), "{design}: a mouse that moves is nobody");

        let mut most = 0;
        for how in ["key Return", "click", "click right", "scroll 40", "scroll 0 40", "touch-down 0 200 200", "key Left"] {
            let (from, minute) = (l.log().len(), minute());
            comp.must(how);
            if how.starts_with("touch-down") {
                comp.must("touch-up 0");
            }
            comp.wait(10, how, |_| is_up());
            std::thread::sleep(Duration::from_millis(700));
            let n = pictures(&l, from);
            // (the clock may go on meanwhile)
            let more = usize::from(minute != self::minute());
            assert!(if still { (1..=1 + more).contains(&n) } else { n >= 1 }, "{design}, {how}: {n} pictures, {more}");
            most = most.max(n.saturating_sub(more));
            assert!(l.running() && comp.must("lock")[0] == "locked");
            comp.must("key Escape");
            gone("Escape sends it back");
            std::thread::sleep(Duration::from_millis(500));
        }
        // (on a busy computer the time of one can be over with its first picture)
        assert!(still || most > 1, "{design}: it never moved");
        // Escape clears what is typed first
        comp.must("type abc");
        comp.wait(10, "what is typed", |_| is_up());
        comp.must("key Escape");
        std::thread::sleep(Duration::from_millis(700));
        assert!(is_up(), "{design}: there was something to clear");
        comp.must("key Escape");
        gone("now it goes");
        // a whole password while it comes: no key is lost, and nothing waits for it
        comp.must("type correct horse");
        comp.must("key Return");
        assert_eq!(l.wait_exit(20), Some(0), "{design}: {}", l.log());
        assert_eq!(comp.must("lock"), ["unlocked"]);
    }
}

/// With nobody there the sign-in goes after half a minute, but not while something is typed; and then nothing wakes the lock screen but
/// the clock, nor does anything while the sign-in stands there.
#[test]
fn a_lock_screen_at_rest_sits_still() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(240, "the lock screen sits still");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let mut l = lock_of(&comp, &lock, "zen", "");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(sits_still(&l), "at rest: {}", l.log());
    let (field, rest) = ((450, 410, 380, 80), comp.screenshot("HEADLESS-1"));
    let is_up = || differs(&rest, &comp.screenshot("HEADLESS-1"), field) > 0.0;

    comp.must("type a");
    comp.wait(10, "the sign-in", |_| is_up());
    std::thread::sleep(Duration::from_millis(1000));
    assert!(sits_still(&l), "with something typed: {}", l.log());
    std::thread::sleep(Duration::from_secs(29));
    assert!(is_up(), "it stays with something typed");
    comp.must("key BackSpace");
    let since = Instant::now();
    comp.wait(40, "it goes when nobody types", |_| !is_up());
    assert!(since.elapsed() > Duration::from_secs(29), "after {:?}", since.elapsed());
    std::thread::sleep(Duration::from_millis(1000));
    assert!(sits_still(&l), "at rest again: {}", l.log());
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "{}", l.log());
}

/// What is typed shows in the still middle of the falling characters. On a dark screen nothing is painted, and the key that lights it is
/// not typed (YGG-567). In high contrast nothing falls and nothing opens.
#[test]
fn the_falling_characters_in_the_dark_and_in_high_contrast() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "a key in the dark");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let mut l = lock_of(&comp, &lock, "characters", "");
    // (the field is 48 points higher where the operating system has no logo)
    let (field, empty) = ((560, 397, 160, 98), comp.screenshot("HEADLESS-1"));
    comp.must("type abc");
    comp.wait(5, "what was typed shows", |c| differs(&empty, &c.screenshot("HEADLESS-1"), field) > 0.0);
    comp.must("key Escape");
    comp.wait(5, "and is taken away", |c| differs(&empty, &c.screenshot("HEADLESS-1"), field) == 0.0);
    comp.must("power HEADLESS-1 off");
    std::thread::sleep(Duration::from_millis(2500));
    let from = l.log().len();
    std::thread::sleep(Duration::from_secs(1));
    assert!(pictures(&l, from) <= 1, "nothing is painted in the dark");
    comp.must("key x");
    comp.wait(5, "the screen is lit", |c| !c.must("outputs").iter().any(|l| l.contains("power=off")));
    comp.wait(5, "the characters fall again", |_| pictures(&l, from) > 3);
    assert_eq!(differs(&empty, &comp.screenshot("HEADLESS-1"), field), 0.0, "the key that lit it is not typed");
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "{}", l.log());

    // (black: `lock_of` would wait for a picture)
    std::fs::write(comp.dir.join("home/.config/yggdrasil/panel.conf"), "high_contrast = yes\n").unwrap();
    let mut l = App::start(&comp, &lock, None, &[("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"), ("WAYLAND_DEBUG", "client")]);
    wait_for(&comp, &mut l, 30, "locked", |c| lock_on(c, &["HEADLESS-1"]));
    std::thread::sleep(Duration::from_millis(1500));
    let from = l.log().len();
    std::thread::sleep(Duration::from_secs(2));
    assert!(pictures(&l, from) <= 1, "it stands still");
    comp.must("type correct horse");
    comp.must("key Return");
    assert_eq!(l.wait_exit(20), Some(0), "{}", l.log());
    assert!(!l.log().contains("yggdrasil-splash"), "nothing opens: {}", l.log());
}

/// The lock screen's picture is over the desktop before the session is unlocked: the first look at the open session shows nothing of the
/// window behind it.
#[test]
fn the_desktop_is_not_seen_before_the_lock_screen_opens() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "the first look at the open session");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let mut c = comp.connect();
    let t = c.window("test.terminal", "Terminal");
    c.draw(&t, (1200, 640), BLUE);
    c.roundtrip();
    for design in ["characters", "doors"] {
        let mut l = lock_of(&comp, &lock, design, "");
        comp.must("type correct horse");
        comp.must("key Return");
        while comp.must("lock")[0] == "locked" {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(comp.screenshot("HEADLESS-1").count((0, 0, 1280, 720), RGB_BLUE), 0, "{design}");
        assert_eq!(l.wait_exit(20), Some(0), "{}", l.log());
        comp.wait(5, "it is open", |c| layer(&c.layers(), "yggdrasil-splash").is_none());
    }
}

/// The program that opens the paper doors gets their picture while the password is checked, and other programs can see it then: the field
/// in it is empty, whatever was typed.
#[test]
fn the_picture_that_opens_holds_no_dots() {
    let Some(lock) = test_lock() else { return };
    let _l = limit(90, "the picture that opens");
    let comp = Compositor::start(&["--output", "1280x720"]);
    let gate = comp.dir.join("gate");
    let conf = comp.dir.join("home/.config/yggdrasil");
    std::fs::write(conf.join("lock.conf"), "design = doors\n").unwrap();
    std::fs::write(conf.join("panel.conf"), "").unwrap();
    let env = [("YGGDRASIL_LOCK_TEST_PASSWORD", "correct horse"), ("YGGDRASIL_LOCK_TEST_GATE", gate.to_str().unwrap())];
    let mut l = App::start(&comp, &lock, None, &env);
    wait_for(&comp, &mut l, 60, "locked and drawn", |c| lock_on(c, &["HEADLESS-1"]) && lock_drawn(c, "HEADLESS-1"));
    // (the field, without the ends of its line)
    let (field, empty) = ((940, 320, 220, 44), comp.screenshot("HEADLESS-1"));
    comp.must("type correct horse");
    comp.wait(5, "the dots", |c| differs(&empty, &c.screenshot("HEADLESS-1"), field) > 0.0);
    comp.must("key Return");
    comp.wait(20, "ready to open", |c| layer(&c.layers(), "yggdrasil-splash").is_some());

    // what it was given: the screen's size and where the doors are in its words, the pictures in its standard input
    let of = |pid: &str, what: &str| std::fs::read(format!("/proc/{pid}/{what}")).unwrap_or_default();
    let words = |pid: &str| String::from_utf8_lossy(&of(pid, "cmdline")).split('\0').map(String::from).collect::<Vec<_>>();
    let parent = |pid: &str| String::from_utf8_lossy(&of(pid, "stat")).rsplit(") ").next().and_then(|s| s.split(' ').nth(1)?.parse().ok());
    let all = std::fs::read_dir("/proc").unwrap().filter_map(|e| e.ok()?.file_name().into_string().ok());
    let mut of_lock = all.filter(|p| parent(p) == Some(l.child.id()) && words(p).iter().any(|w| w == "--opening"));
    let splash = of_lock.next().expect("the program that opens it");
    let words = words(&splash);
    let door: Vec<usize> = words[words.iter().position(|w| w == "HEADLESS-1").unwrap() + 1]
        .split(' ')
        .nth(1)
        .expect("a door")
        .split(',')
        .map(|n| n.parse().unwrap())
        .collect();
    let (whole, wide) = (1280 * 720 * 4, door[2]);
    // (the lock fills the pictures in once the program is started, so more than one look)
    comp.wait(10, "the empty field in it", |_| {
        let memory = of(&splash, "fd/0");
        let picture = Picture::from_xrgb(wide, door[3], wide * 4, &memory[whole..whole + wide * door[3] * 4]);
        let there = |x: usize, y: usize| picture.at(x - door[0], y - door[1]);
        let mut points = (field.1..field.1 + field.3).flat_map(|y| (field.0..field.0 + field.2).map(move |x| (x, y)));
        points.all(|(x, y)| there(x, y) == empty.at(x, y))
    });
    std::fs::write(&gate, "").unwrap();
    assert_eq!(l.wait_exit(20), Some(0), "{}", l.log());
}

// ---- what the panel draws

/// The panel, and how many pictures it gave each of its surfaces (its debug interface).
struct Drawn {
    p: App,
    bus: Bus,
    comp: Compositor,
}

/// Pictures by surface and screen, "dock HEADLESS-1".
type Pictures = BTreeMap<String, u64>;

impl Drawn {
    /// Two apps that do not run are in the dock, and there is no picture on the wallpaper. `setup` gets the compositor's folder; the
    /// panel looks for programs in its `bin` first.
    fn start(screens: &[&str], panel: &Path, setup: impl FnOnce(&Path)) -> Drawn {
        let comp = Compositor::start_with(screens, |dir| {
            let home = dir.join("home");
            let apps = home.join(".local/share/applications");
            std::fs::create_dir_all(&apps).unwrap();
            for name in ["one", "two"] {
                let file = format!("[Desktop Entry]\nType=Application\nName=Test {name}\nExec=ygg-test-{name}\n");
                std::fs::write(apps.join(format!("ygg-test-{name}.desktop")), file).unwrap();
            }
            std::fs::write(home.join(".config/yggdrasil/dock"), "ygg-test-one\nygg-test-two\n").unwrap();
            std::fs::write(home.join(".config/yggdrasil/wallpaper"), NO_PICTURE).unwrap();
            setup(dir);
        });
        let bus = Bus::start(&comp.dir);
        let path = format!("{}:/usr/bin", comp.dir.join("bin").display());
        let own =
            [("YGGDRASIL_A11Y", "off"), ("XDG_CURRENT_DESKTOP", "Yggdrasil"), ("YGGDRASIL_PANEL_DEBUG", "1"), ("PATH", path.as_str())];
        let mut p = App::start(&comp, panel, Some(&bus), &own);
        wait_for(&comp, &mut p, 2 * LONG, "the bar and the dock", |c| {
            let l = c.layers();
            ["yggdrasil-panel", "yggdrasil-dock"].iter().all(|ns| layer(&l, ns).is_some_and(|x| x.size.0 > 0))
                && bus.has("org.yggdrasil.Panel")
        });
        let mut d = Drawn { p, bus, comp };
        d.at_rest();
        d
    }

    fn call(&self, args: &[&str]) {
        self.bus.call(&[&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel"], args].concat()).expect(args[0]);
    }

    fn pictures(&self) -> Pictures {
        let said = self.bus.call(&["call", "org.yggdrasil.Panel", "/Panel", "org.yggdrasil.Panel.Debug", "Pictures"]);
        let said = said.unwrap_or_else(|e| panic!("{e}\n{}", self.p.log()));
        // a(sst) 2 "bar" "HEADLESS-1" 3 "dock" "HEADLESS-1" 5
        let words: Vec<&str> = said.split_whitespace().skip(2).map(|w| w.trim_matches('"')).collect();
        words.chunks(3).map(|w| (format!("{} {}", w[0], w[1]), w[2].parse().unwrap())).collect()
    }

    fn since(&self, before: &Pictures) -> Pictures {
        let new = |(name, n): (String, u64)| (n - before.get(&name).copied().unwrap_or(0), name);
        self.pictures().into_iter().map(new).filter(|(n, _)| *n > 0).map(|(n, name)| (name, n)).collect()
    }

    /// Waits until nothing was drawn for most of a second.
    fn at_rest(&mut self) -> Pictures {
        let end = Instant::now() + Duration::from_secs(LONG);
        let (mut was, mut since) = (self.pictures(), Instant::now());
        while since.elapsed() < Duration::from_millis(800) {
            assert!(self.p.running() && Instant::now() < end, "it never stops drawing: {:?}\n{}", self.since(&was), self.p.log());
            std::thread::sleep(Duration::from_millis(100));
            let now = self.pictures();
            if now != was {
                (was, since) = (now, Instant::now());
            }
        }
        was
    }

    /// What is drawn for what `does` does, until nothing is any more; it is waited for the surface `first`. A minute that began meanwhile
    /// is taken off the bars.
    fn drawn_for(&mut self, what: &str, first: Option<&str>, does: impl FnOnce(&Drawn)) -> Pictures {
        let minute = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 60;
        let (began, before) = (minute(), self.pictures());
        does(self);
        let end = Instant::now() + Duration::from_secs(LONG);
        while first.is_some_and(|f| !self.since(&before).contains_key(f)) {
            assert!(self.p.running() && Instant::now() < end, "{what}: only {:?} was drawn\n{}", self.since(&before), self.p.log());
            std::thread::sleep(Duration::from_millis(20));
        }
        self.at_rest();
        let mut drawn = self.since(&before);
        if minute() != began {
            // (the minute and what was waited for can be in one picture)
            let least = |name: &str| u64::from(first == Some(name));
            drawn.iter_mut().filter(|(name, _)| name.starts_with("bar ")).for_each(|(name, n)| *n = (*n - 1).max(least(name)));
            drawn.retain(|_, n| *n > 0);
        }
        eprintln!("{what}: {drawn:?}");
        drawn
    }

    /// `drawn_for`, where these surfaces and no other are drawn, once each.
    fn once(&mut self, what: &str, surfaces: &[&str], does: impl FnOnce(&Drawn)) {
        let drawn = self.drawn_for(what, surfaces.first().copied(), does);
        let want: Pictures = surfaces.iter().map(|s| (s.to_string(), 1)).collect();
        assert_eq!(drawn, want, "{what}");
    }

    /// `drawn_for`, where these surfaces and no other are drawn, some more than once.
    fn alone(&mut self, what: &str, surfaces: &[&str], does: impl FnOnce(&Drawn)) -> Pictures {
        let drawn = self.drawn_for(what, surfaces.first().copied(), does);
        assert_eq!(drawn.keys().map(String::as_str).collect::<Vec<_>>(), surfaces, "{what}");
        drawn
    }

    fn popup(&self) -> bool {
        layer(&self.comp.layers(), "yggdrasil-popup").is_some()
    }
}

/// The operating system's launcher may take its time (YGG-617): the bar answers meanwhile, and an app the launcher could not start is
/// started by its own command afterwards.
#[test]
fn a_slow_launcher_does_not_hold_the_bar() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "an app started by a launcher that takes its time");
    let d = Drawn::start(LAPTOP, &panel, |dir| {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let (asked, go, began) = (dir.join("asked"), dir.join("go"), dir.join("began"));
        let waits = format!("while [ ! -e '{}' ]; do sleep 0.1; done", go.display());
        write_script(&bin.join("slow-launch"), &format!("#!/bin/sh\necho \"$@\" > '{}'\n{waits}\nexit 1\n", asked.display()));
        write_script(&bin.join("ygg-test-one"), &format!("#!/bin/sh\necho began > '{}'\n", began.display()));
        let addons = dir.join("addons");
        std::fs::create_dir_all(&addons).unwrap();
        std::fs::write(addons.join("apps.conf"), format!("kind = apps\nlaunch = {}\n", bin.join("slow-launch").display())).unwrap();
    });
    let has = |name: &str| d.comp.dir.join(name).exists();
    d.call(&["ToggleStart"]);
    d.comp.wait(LONG, "the start menu", |c| c.focus().starts_with("layer\tyggdrasil-popup\t"));
    for key in ["o", "n", "e", "Return"] {
        d.comp.must(&format!("key {key}"));
    }
    d.comp.wait(LONG, "the launcher asked", |_| has("asked"));
    d.comp.wait(LONG, "the start menu gone", |_| !d.popup());
    // the launcher has not answered, and does not before `go` is there
    d.comp.must("pointer 20 14");
    d.comp.must("click");
    d.comp.wait(LONG, "the menu a click on the bar opens", |_| d.popup());
    assert!(!has("began"), "started twice");
    std::fs::write(d.comp.dir.join("go"), "").unwrap();
    d.comp.wait(LONG, "the app, by its own command", |_| has("began"));
    assert_eq!(std::fs::read_to_string(d.comp.dir.join("asked")).unwrap().trim(), "ygg-test-one");
}

/// Only what changed is drawn (YGG-588): what the pointer lights, on its own surface and only when it lights something else; at rest
/// nothing at all, also while music plays; a new minute the bar; each second the calendar that shows it; other colours everything,
/// once.
#[test]
fn only_what_changed_is_drawn() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(400, "what the panel draws");
    let mut d = Drawn::start(&["--size", "1600x900"], &panel, |_| {});
    const BAR: &str = "bar HEADLESS-1";
    const DOCK: &str = "dock HEADLESS-1";
    let at = |d: &Drawn, x: i32, y: i32| _ = d.comp.must(&format!("pointer {x} {y}"));
    at(&d, 800, 300);
    let dock = layer(&d.comp.layers(), "yggdrasil-dock").cloned().unwrap();
    let icon = dock.size.1 - 24;
    let (x, y) = (dock.at.0 + 14 + icon / 2, dock.at.1 + 9 + icon / 2);

    d.once("the pointer comes to an app in the dock", &[DOCK, "dock-name HEADLESS-1"], |d| at(d, x, y));
    d.once("it moves on the same one", &[], |d| (1..8).for_each(|i| at(d, x + i, y + i)));
    d.once("it goes to the next", &[DOCK, "dock-name HEADLESS-1"], |d| at(d, x + icon + 10, y));
    d.once("it leaves the dock", &[DOCK], |d| at(d, 800, 300));
    d.once("it comes to the start button", &[BAR], |d| at(d, 20, 14));
    d.once("it leaves the bar", &[BAR], |d| at(d, 800, 300));
    d.once("it moves over the desktop", &[], |d| (1..20).for_each(|i| at(d, 800 + 5 * i, 300)));

    // in the start menu a row lights up, and moving within it draws nothing
    d.alone("the start menu opens", &["start-menu HEADLESS-1"], |d| d.call(&["ToggleStart"]));
    // (it ends on a row: a busy computer may see the end alone)
    let rows = d.alone("the pointer goes down its list", &["start-menu HEADLESS-1"], |d| {
        (0..30).for_each(|i| at(d, 80, 200 + 8 * i));
        at(d, 80, 300);
    });
    assert!(rows["start-menu HEADLESS-1"] <= 31, "{rows:?}");
    d.drawn_for("it stops", None, |d| at(d, 80, 300));
    d.once("it moves on a row", &[], |d| (1..4).for_each(|i| at(d, 80 + 5 * i, 300)));
    d.drawn_for("the start menu closes", None, |d| d.call(&["ToggleStart"]));
    at(&d, 800, 300);

    // the menu of an app in the dock: a row lights up, and goes dark as the pointer goes back to the dock
    d.once("the pointer comes back to the app", &[DOCK, "dock-name HEADLESS-1"], |d| at(d, x, y));
    d.alone("the app's menu opens", &["menu HEADLESS-1"], |d| _ = d.comp.must("click right"));
    d.once("the pointer on its last row", &["menu HEADLESS-1", DOCK], |d| at(d, x, dock.at.1 - 24));
    d.once("the pointer back in the dock", &["menu HEADLESS-1", DOCK], |d| at(d, x, y));
    at(&d, 800, 300);
    d.comp.must("click");
    d.comp.wait(LONG, "the menu closed", |_| !d.popup());

    // at rest, with something playing: until the minute is over, and then the bar alone
    let _player = Player::start(&d.bus, "test", "Playing", "");
    d.at_rest();
    let (began, before) = (Instant::now(), d.pictures());
    let first = loop {
        std::thread::sleep(Duration::from_millis(200));
        let drawn = d.since(&before);
        if !drawn.is_empty() {
            break drawn;
        }
        assert!(began.elapsed() < Duration::from_secs(60 + LONG), "a minute passed: {}", d.p.log());
    };
    assert_eq!(first, Pictures::from([(BAR.to_string(), 1)]), "the first after {:?}", began.elapsed());
    // (a minute has just begun)
    let before = d.pictures();
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(d.since(&before), Pictures::new(), "five seconds of music");

    // the calendar shows seconds: it is drawn with each, alone
    d.call(&["ToggleCalendar"]);
    d.comp.wait(LONG, "the calendar", |c| layer(&c.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0));
    std::thread::sleep(Duration::from_secs(1));
    let (began, before) = (Instant::now(), d.pictures());
    std::thread::sleep(Duration::from_secs(4));
    let (mut drawn, took) = (d.since(&before), began.elapsed().as_secs());
    let seconds = drawn.remove("calendar HEADLESS-1").unwrap_or(0);
    assert!((2..=took + 2).contains(&seconds), "{seconds} pictures in {took} s");
    assert!(drawn.is_empty() || drawn == Pictures::from([(BAR.to_string(), 1)]), "beside the calendar: {drawn:?}");
    d.call(&["ToggleCalendar"]);
    d.at_rest();

    // Settings writes a file of its own and puts it in the place of the old one
    let writes_to = |file: &str, text: &'static str| {
        let conf = d.comp.dir.join("home/.config/yggdrasil").join(file);
        move |_: &Drawn| {
            std::fs::write(conf.with_extension("new"), text).unwrap();
            std::fs::rename(conf.with_extension("new"), &conf).unwrap();
        }
    };
    let (seen_through, contrast) =
        (writes_to("panel.conf", "bar_opacity = 20\ndock_opacity = 20\n"), writes_to("panel.conf", "high_contrast = yes\n"));
    let usual = writes_to("panel.conf", "high_contrast = no\n");
    let writes = |text| writes_to("appearance.conf", text);
    let looks = [
        ("another accent", &[BAR, DOCK][..], writes("style = dark\naccent = 200,40,40\n")),
        ("the same again", &[], writes("style = dark\naccent = 200,40,40\n# nothing new\n")),
        ("a colour scheme", &[BAR, DOCK], writes("style = dark\nscheme = momiji\naccent = 200,40,40\n")),
        ("the light style", &[BAR, DOCK], writes("style = light\nscheme = momiji\naccent = 200,40,40\n")),
        ("more seen through", &[BAR, DOCK], seen_through),
        ("high contrast", &[BAR, DOCK], contrast),
        ("neither", &[BAR, DOCK], usual),
    ];
    for (what, drawn, does) in looks {
        d.once(what, drawn, does);
    }
    assert!(d.p.running(), "the panel is still running: {}", d.p.log());
}

/// Movement follows the screen (YGG-588): the notch slides with its bar and nothing else is drawn, no picture is drawn before the
/// screen has shown the last one, and nothing wakes the panel once it hangs. On a screen that shows nothing (its flips are held back,
/// or it is off) a slide and the circle around the pointer still end, by the clock.
#[test]
fn a_movement_follows_the_screen_and_ends_without_it() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "the panel's movements");
    let mut d = Drawn::start(&["--size", "1600x900"], &panel, |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), "reduce_motion = no\n").unwrap();
    });
    const NOTCH: [&str; 2] = ["bar HEADLESS-1", "notch HEADLESS-1"];
    let gone = |d: &Drawn, what: &str| d.comp.wait(LONG, what, |c| layer(&c.layers(), "yggdrasil-popup").is_none());
    let opens = |d: &Drawn| {
        d.comp.must("pointer 800 12");
        d.comp.must("click");
        d.comp.wait(LONG, "the notch", |_| d.popup());
    };
    let leaves = |d: &Drawn| {
        d.comp.must("pointer 800 700");
        gone(d, "the notch slid up");
    };
    d.comp.must("pointer 800 700");
    // (a computer that stands still for the whole of a slide draws only its end: another one then)
    let slid = (0..10).any(|_| {
        let down = d.alone("the notch slides down", &NOTCH, opens);
        let up = d.drawn_for("it slides back up", Some(NOTCH[0]), leaves);
        assert!(up.keys().all(|s| NOTCH.contains(&s.as_str())), "{up:?}");
        down[NOTCH[1]] > 2
    });
    assert!(slid, "no picture of a slide but its first and its last");
    let idle = at_rest(&d.p, 3000, 6);
    assert!(idle <= 6, "after it: {idle} wake-ups in 3 s");

    // the screen shows nothing more: the next picture goes up without its word, but only after a tenth of a second
    d.comp.must("flips HEADLESS-1 stop");
    let dock = layer(&d.comp.layers(), "yggdrasil-dock").cloned().unwrap();
    let took = std::cell::Cell::new(0);
    let passes = d.drawn_for("the pointer goes to and fro in the dock, unseen", Some("dock HEADLESS-1"), |d| {
        let began = Instant::now();
        let app = |i: i32| dock.at.0 + 14 + (dock.size.1 - 24) / 2 + i % 2 * (dock.size.1 - 14);
        for i in 0..80 {
            d.comp.must(&format!("pointer {} {}", app(i), dock.at.1 + 30));
            std::thread::sleep(Duration::from_millis(5));
        }
        took.set(began.elapsed().as_millis() as u64);
    });
    // (each time another app is lit; a few more for a panel that is behind)
    let most = took.get() / 100 + 8;
    assert!(passes["dock HEADLESS-1"] <= most, "{passes:?}, {most} at most in {} ms", took.get());
    d.drawn_for("it leaves the dock", Some("dock HEADLESS-1"), |d| _ = d.comp.must("pointer 800 700"));
    let slow = d.alone("a slide the screen does not show", &NOTCH, opens);
    assert!(slow["notch HEADLESS-1"] <= 6, "{slow:?}");
    let slow = d.drawn_for("back up unseen", None, leaves);
    assert!(slow.get("notch HEADLESS-1").is_none_or(|n| *n <= 6), "{slow:?}");
    d.comp.must("flips HEADLESS-1 run");
    d.at_rest();

    // the circle around the pointer (Ctrl twice), on a screen and on one that is off
    let finder = |d: &Drawn| {
        d.call(&["CursorTap"]);
        d.call(&["CursorTap"]);
        d.comp.wait(LONG, "the circle", |c| layer(&c.layers(), "yggdrasil-find-mouse").is_some());
        d.comp.wait(LONG, "the circle gone", |c| layer(&c.layers(), "yggdrasil-find-mouse").is_none());
    };
    let shown = d.alone("the circle around the pointer", &["finder HEADLESS-1"], finder);
    assert!(shown["finder HEADLESS-1"] >= 3, "{shown:?}");
    d.comp.must("power HEADLESS-1 off");
    let dark = d.drawn_for("the circle on a dark screen", None, finder);
    // (its 1.4 s with a tenth between two pictures)
    assert!(dark.get("finder HEADLESS-1").is_none_or(|n| *n <= 20), "{dark:?}");
    d.call(&["ShowFylgja", "u", "1"]);
    d.comp.wait(LONG, "the notch on a dark screen", |_| d.popup());
    d.at_rest();
    let idle = at_rest(&d.p, 3000, 20);
    // (Today shows the seconds)
    assert!(idle <= 20, "the notch open on a dark screen: {idle} wake-ups in 3 s");
    d.comp.must("power HEADLESS-1 on");
    d.call(&["ShowFylgja", "u", "1"]);
    d.comp.wait(LONG, "the notch closed", |_| !d.popup());
    assert!(d.p.running(), "the panel is still running: {}", d.p.log());
}

/// On a second screen the bar there is lit alone, and what opens there is drawn there.
#[test]
fn what_changes_on_a_second_screen_is_drawn_there() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "what the panel draws on a second screen");
    let mut d = Drawn::start(&["--outputs", "2", "--size", "1280x720"], &panel, |_| {});
    let at = |d: &Drawn, x: i32, y: i32| _ = d.comp.must(&format!("pointer {x} {y}"));
    at(&d, 1900, 400);
    let shown = d.pictures();
    assert!(shown.contains_key("bar HEADLESS-1") && shown.contains_key("bar HEADLESS-2"), "{shown:?}");
    d.once("the pointer comes to the second bar", &["bar HEADLESS-2"], |d| at(d, 1280 + 20, 14));
    d.once("it leaves it", &["bar HEADLESS-2"], |d| at(d, 1900, 400));
    d.once("it comes again", &["bar HEADLESS-2"], |d| at(d, 1280 + 20, 14));
    d.alone("the start menu opens there", &["start-menu HEADLESS-2"], |d| _ = d.comp.must("click"));
    assert!(d.p.running(), "the panel is still running: {}", d.p.log());
}

/// The voice island is drawn alone, thirty times a second at most and no faster than the screen shows it; on a screen that shows
/// nothing it still goes when the conversation is over.
#[test]
fn the_voice_island_follows_the_screen_and_goes_without_it() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "the voice island");
    let folder = |dir: &Path| {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(dir.join("addons")).unwrap();
        ["ask", "speak", "rest"].iter().for_each(|p| write_script(&bin.join(p), "#!/bin/sh\n"));
        write_script(&bin.join("pw-record"), "#!/bin/sh\nexec sleep 100\n");
        let file: String = ["ask", "speak", "rest"].iter().map(|p| format!("{p} = {}\n", bin.join(p).display())).collect();
        std::fs::write(dir.join("addons/stand-in.conf"), format!("kind = assistant\nname = Stand-in\nruntime = stand-in\n{file}")).unwrap();
    };
    let mut d = Drawn::start(&["--size", "1600x900"], &panel, folder);
    let island = |d: &mut Drawn, shows: bool| {
        d.call(&["AskPress"]);
        d.comp.wait(LONG, "the island", |c| layer(&c.layers(), "yggdrasil-voice").is_some() == shows);
    };
    for unseen in [false, true] {
        island(&mut d, true);
        if unseen {
            d.comp.must("flips HEADLESS-1 stop");
        }
        let (began, before) = (Instant::now(), d.pictures());
        std::thread::sleep(Duration::from_secs(2));
        let mut drawn = d.since(&before);
        let n = drawn.remove("voice HEADLESS-1").unwrap_or(0);
        let most = began.elapsed().as_millis() as u64 / if unseen { 100 } else { 33 } + 3;
        assert!((3..=most).contains(&n), "{n} pictures in {:?}, {most} at most (unseen: {unseen})", began.elapsed());
        drawn.remove("bar HEADLESS-1"); // (a new minute)
        assert!(drawn.is_empty(), "beside the island: {drawn:?}");
        island(&mut d, false);
        d.comp.must("flips HEADLESS-1 run");
        d.at_rest();
        let idle = at_rest(&d.p, 3000, 6);
        assert!(idle <= 6, "after it: {idle} wake-ups in 3 s");
    }
    assert!(d.p.running(), "the panel is still running: {}", d.p.log());
}

/// The button in Fylgja's Stats opens Task Manager, by the keyboard and by the mouse, and Fylgja closes.
#[test]
fn the_button_in_stats_opens_task_manager() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "the button in Stats");
    let d = Drawn::start(&["--size", "1600x900"], &panel, |dir| {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let opened = format!("#!/bin/sh\necho opened >> '{}'\n", dir.join("opened").display());
        write_script(&bin.join("yggdrasil-taskmanager"), &opened);
    });
    let opened = || std::fs::read_to_string(d.comp.dir.join("opened")).unwrap_or_default().lines().count();
    // (the card hangs from the bar)
    let bar = layer(&d.comp.layers(), "yggdrasil-panel").unwrap().size.1;
    let click = || {
        d.comp.must(&format!("pointer 800 {}", bar + 230));
        d.comp.must("click");
    };
    let press = || ["Down", "Return"].iter().for_each(|k| _ = d.comp.must(&format!("key {k}")));
    for (n, (what, does)) in [("the keyboard", &press as &dyn Fn()), ("the mouse", &click)].into_iter().enumerate() {
        d.call(&["ShowFylgja", "u", "2"]);
        d.comp.wait(LONG, "Stats", |_| d.popup());
        // (the button comes with the first readings)
        d.comp.wait(LONG, what, |_| {
            if d.popup() {
                does();
                std::thread::sleep(Duration::from_millis(200));
            }
            opened() > n && !d.popup()
        });
        assert_eq!(opened(), n + 1, "{what} opened it once");
    }
}

/// Every kind of surface is taken through what changes on it, for the panel's own net to look at (drawn.rs): in a debug build a surface
/// that was not drawn again, although it would be another picture, ends the panel, and its log names it.
#[test]
fn every_surface_shows_what_is_there_now() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(400, "a round through the panel's surfaces");
    let d = Drawn::start(&["--size", "1600x900"], &panel, |dir| {
        crowd(dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(dir.join("volume"), "Volume: 0.40\n").unwrap();
        std::fs::write(dir.join("sound"), "").unwrap();
        write_script(&bin.join("wpctl"), &format!("#!/bin/sh\ncat '{}'\n", dir.join("volume").display()));
        let events = format!("#!/bin/sh\n[ \"$1\" = subscribe ] && exec tail -f '{}'\n", dir.join("sound").display());
        write_script(&bin.join("pactl"), &events);
    });
    // what is done, and the surface that is drawn for it. A picture that nothing here asked for counts as well, and then this is a
    // picture ahead of the panel: what is done next must not bring back what was shown before, or the panel, which sees both at
    // once, rightly draws nothing.
    let draws = |surface: &str, does: &dyn Fn()| {
        let name = format!("{surface} HEADLESS-1");
        let before = d.pictures().get(&name).copied().unwrap_or(0);
        does();
        d.comp.wait(LONG, surface, |_| d.pictures().get(&name).copied().unwrap_or(0) > before);
    };
    let ctl = |what: &str| _ = d.comp.must(what);
    let conf = d.comp.dir.join("home/.config/yggdrasil");
    let set = |file: &str, text: &str| {
        std::fs::write(conf.join("new"), text).unwrap();
        std::fs::rename(conf.join("new"), conf.join(file)).unwrap();
    };
    let tell = |title: &str| {
        let args = ["Notify", "susssasa{sv}i", "Test", "0", "", title, "A line of text.", "0", "0", "4000"];
        d.bus.call(&[&["call", NOTIFICATIONS, "/org/freedesktop/Notifications", NOTIFICATIONS], &args[..]].concat()).expect("Notify");
    };
    let volume = |says: &str| {
        std::fs::write(d.comp.dir.join("volume"), format!("Volume: {says}\n")).unwrap();
        let mut sound = std::fs::File::options().append(true).open(d.comp.dir.join("sound")).unwrap();
        writeln!(sound, "Event 'change' on sink #53").unwrap();
    };
    // a card, drawn anew in other colours (each time ones that were not there yet) and with each thing that happens to it
    let accent = Cell::new(90);
    let card = |surface: &str, opens: &[&str], happens: &[&dyn Fn()]| {
        draws(surface, &|| d.call(opens));
        for style in ["light", "light\nscheme = aizome", "dark"] {
            accent.set(accent.get() + 1);
            draws(surface, &|| set("appearance.conf", &format!("style = {style}\naccent = 9,120,{}\n", accent.get())));
        }
        happens.iter().for_each(|does| draws(surface, does));
        ctl("key Escape");
        d.comp.wait(LONG, "the card closed", |_| !d.popup());
    };
    let other_end = || ["key BackSpace", "type s"].iter().for_each(|k| ctl(k));
    let typed: &[&dyn Fn()] = &[&|| ctl("type te"), &other_end, &|| ctl("key ctrl+a")];
    card("start-menu", &["ToggleStart"], typed);
    set("panel.conf", "start_theme = folders\n");
    card("start-menu", &["ToggleStart"], typed);

    set("panel.conf", "notify_pane = yes\n");
    ["One", "Two"].iter().for_each(|title| draws("toast", &|| tell(title)));
    card("calendar", &["ToggleCalendar"], &[&|| ctl("pointer 1400 200"), &|| ctl("wheel 1"), &|| tell("Three")]);
    set("panel.conf", "");
    let player = Player::start(&d.bus, "test", "Playing", "");
    // (the arrow puts the ring on a title in the bar)
    let next = || {
        draws("bar", &|| ctl("key Right"));
        ctl("key Return");
    };
    card("notch", &["ShowFylgja", "u", "0"], &[&|| volume("0.70"), &|| player.is("Paused", ""), &next]);
    card("notch", &["ShowFylgja", "u", "3"], &[&|| tell("Four"), &next]);
    // (the button "Folders" under the pictures, and its list)
    let to_folders = || ctl(&format!("pointer 940 {}", layer(&d.comp.layers(), "yggdrasil-popup").unwrap().at.1 + 146 + 13));
    // (the list makes the card longer: its last row, left of the dock)
    let ends = || {
        let screen = d.comp.screenshot("HEADLESS-1");
        (0..screen.h).rev().find(|&y| screen.at(600, y) == (0, 0, 0))
    };
    let short = Cell::new(None);
    let opens = || {
        short.set(ends());
        ctl("click");
        d.comp.wait(LONG, "the list of folders", |_| ends() > short.get());
    };
    let closes = || {
        ctl("click");
        d.comp.wait(LONG, "the list closed", |_| ends() == short.get());
    };
    card("notch", &["ShowFylgja", "u", "4"], &[&|| set("wallpaper", "/no/other.png\n"), &to_folders, &opens, &closes]);

    // an add-on's card, and its item in the bar: the sign of a shared screen, which alone is red
    let bar = layer(&d.comp.layers(), "yggdrasil-panel").cloned().unwrap();
    let sign = Cell::new(None);
    d.comp.wait(LONG, "the sign in the bar", |c| {
        let screen = c.screenshot("HEADLESS-1");
        let red = |x: &i32| (0..bar.size.1).any(|y| screen.at(*x as usize, y as usize) == ALERT);
        sign.set((0..bar.size.0).find(red));
        sign.get().is_some()
    });
    draws("add-on", &|| {
        ctl(&format!("pointer {} {}", sign.get().unwrap(), bar.size.1 / 2));
        ctl("click");
    });
    let state = d.comp.dir.join("home/.local/state/yggdrasil");
    for part in ["add-on", "bar"] {
        draws(part, &|| {
            for id in ["weather", "updates", "trash", "timer", "health", "controllers", "agents", "yggdrasil-battery", "screen-sharing"] {
                let lines = format!(r#"[{{"title": "{part}", "value": "new"}}]"#);
                let json = format!(r#"{{"text": "{part}", "state": "ok", "lines": {lines}}}"#);
                std::fs::write(state.join("new"), json).unwrap();
                std::fs::rename(state.join("new"), state.join(format!("{id}.json"))).unwrap();
            }
        });
    }
    ctl("pointer 100 500");
    ctl("click");
    d.comp.wait(LONG, "the add-on's card closed", |_| !d.popup());

    // what is not a card: the volume, a restart that counts down, the keys and a screen's number
    draws("osd", &|| volume("0.20"));
    draws("osd", &|| volume("0.20 [MUTED]"));
    draws("confirm", &|| d.call(&["Restart"]));
    ctl("pointer 800 700");
    (0..2).for_each(|_| draws("confirm", &|| {}));
    ctl("key Escape");
    draws("cheat", &|| d.call(&["ToggleShortcuts"]));
    draws("cheat", &|| set("appearance.conf", "style = light\n"));
    ctl("key Escape");
    draws("identify(3)", &|| d.call(&["Identify", "s", "HEADLESS-1=3"]));
    std::thread::sleep(Duration::from_secs(1));
    assert!(d.bus.has("org.yggdrasil.Panel"), "the panel is still running: {}", d.p.log());
}

/// The same for what is seldom open, or seldom changes while it is: the words in a new font and the icons of another pack, a name in a
/// window list, another month, an app installed under the open start menu, the button under the pointer on the restart card, what is
/// behind the arrow, a reply as it is written, and a folder of wallpapers that goes while the folders are listed.
#[test]
fn what_is_seldom_open_shows_what_is_there_now() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(400, "a round through what is seldom open");
    let mut d = Drawn::start(LAPTOP, &panel, |dir| {
        crowd(dir);
        let icons = dir.join("home/.local/share/icons");
        for (pack, colour) in [("First", "red"), ("Second", "blue")] {
            let apps = icons.join(pack).join("scalable/apps");
            std::fs::create_dir_all(&apps).unwrap();
            let theme = format!("[Icon Theme]\nName={pack}\nDirectories=scalable/apps\n\n[scalable/apps]\nSize=48\nType=Scalable\n");
            std::fs::write(icons.join(pack).join("index.theme"), theme).unwrap();
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48"><rect width="48" height="48" fill="{colour}"/></svg>"#
            );
            std::fs::write(apps.join("ygg-test-one.svg"), svg).unwrap();
        }
        let one = "[Desktop Entry]\nType=Application\nName=Test one\nExec=ygg-test-one\nIcon=ygg-test-one\n";
        std::fs::write(dir.join("home/.local/share/applications/ygg-test-one.desktop"), one).unwrap();
        std::fs::write(dir.join("home/.config/yggdrasil/appearance.conf"), "style = dark\nicons = First\n").unwrap();
        std::fs::create_dir_all(dir.join("home/Walls")).unwrap();
        let walls = format!("folder = {}\n", dir.join("home/Walls").display());
        std::fs::write(dir.join("home/.config/yggdrasil/wallpapers.conf"), walls).unwrap();
    });
    let count = |d: &Drawn, name: &str| d.pictures().get(&format!("{name} HEADLESS-1")).copied().unwrap_or(0);
    // (a picture that nothing here asked for counts as well: what is done next brings back nothing that was shown before, as in
    // `every_surface_shows_what_is_there_now`)
    let draws = |d: &Drawn, surface: &str, does: &dyn Fn()| {
        let before = count(d, surface);
        does();
        d.comp.wait(LONG, surface, |_| count(d, surface) > before);
    };
    let home = d.comp.dir.join("home");
    let puts = |at: &str, text: &str| {
        let file = home.join(at);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file.with_extension("new"), text).unwrap();
        std::fs::rename(file.with_extension("new"), &file).unwrap();
    };
    let closed = |d: &Drawn, opens: &[&str]| {
        d.call(opens);
        d.comp.wait(LONG, "the card closed", |_| !d.popup());
    };
    let at = |d: &Drawn, x: i32, y: i32| _ = d.comp.must(&format!("pointer {x} {y}"));
    const APPEARANCE: &str = ".config/yggdrasil/appearance.conf";

    draws(&d, "dock", &|| puts(APPEARANCE, "style = dark\nicons = Second\n"));
    let font = "<?xml version=\"1.0\"?><fontconfig><match target=\"pattern\"><test name=\"family\"><string>sans-serif</string></test>\
        <edit name=\"family\" mode=\"assign\" binding=\"strong\"><string>monospace</string></edit></match></fontconfig>";
    puts(".config/fontconfig/conf.d/56-yggdrasil-font.conf", font);
    draws(&d, "bar", &|| puts(APPEARANCE, "style = dark\nicons = Second\nfont = other\n"));

    draws(&d, "start-menu", &|| d.call(&["ToggleStart"]));
    let two = "[Desktop Entry]\nType=Application\nName=A new one\nExec=ygg-test-new\n";
    draws(&d, "start-menu", &|| puts(".local/share/applications/ygg-test-new.desktop", two));
    closed(&d, &["ToggleStart"]);

    // (a second may come between: the net looks at every month all the same)
    draws(&d, "calendar", &|| d.call(&["ToggleCalendar"]));
    let card = layer(&d.comp.layers(), "yggdrasil-popup").cloned().unwrap();
    at(&d, card.at.0 + card.size.0 - 120, card.at.1 + 120);
    (0..4).for_each(|_| draws(&d, "calendar", &|| _ = d.comp.must("wheel 1")));
    closed(&d, &["ToggleCalendar"]);

    draws(&d, "confirm", &|| d.call(&["Restart"]));
    let card = layer(&d.comp.layers(), "yggdrasil-confirm").cloned().unwrap();
    for x in (20..card.size.0).step_by(20) {
        at(&d, card.at.0 + x, card.at.1 + card.size.1 - 35);
        std::thread::sleep(Duration::from_millis(30));
    }
    draws(&d, "confirm", &|| {});
    d.comp.must("key Escape");
    d.comp.wait(LONG, "the question gone", |c| layer(&c.layers(), "yggdrasil-confirm").is_none());
    at(&d, 640, 300);

    // the list of an app's windows, while one gets another name
    let mut c = d.comp.connect();
    let w = c.window("ygg-test-one", "Its first name");
    c.draw(&w, (300, 200), BLUE);
    d.at_rest();
    let dock = layer(&d.comp.layers(), "yggdrasil-dock").cloned().unwrap();
    let icon = dock.size.1 - 24;
    at(&d, dock.at.0 + 14 + icon / 2, dock.at.1 + 9 + icon / 2);
    d.comp.wait(LONG, "its windows", |_| count(&d, "menu") > 0);
    d.at_rest();
    let before = count(&d, "menu");
    w.toplevel.set_title("Another name".into());
    c.roundtrip();
    d.comp.wait(LONG, "the new name in the list", |_| count(&d, "menu") > before);
    at(&d, 640, 300);
    d.comp.wait(LONG, "the list gone", |_| !d.popup());

    // a folder of wallpapers goes while the folders are listed (nothing tells the panel: it looks again each second)
    draws(&d, "notch", &|| d.call(&["ShowFylgja", "u", "4"]));
    d.at_rest();
    let folders = layer(&d.comp.layers(), "yggdrasil-popup").unwrap().at.1 + 146 + 13;
    // what is to be seen under that button
    let list = |c: &Compositor| {
        let screen = c.screenshot("HEADLESS-1");
        let dots = (folders as usize + 20..600).flat_map(|y| (400..880).map(move |x| (x, y)));
        dots.map(|(x, y)| screen.at(x, y)).collect::<Vec<_>>()
    };
    let shut = list(&d.comp);
    at(&d, 780, folders);
    d.comp.must("click");
    d.comp.wait(LONG, "the list of folders", |c| list(c) != shut);
    d.at_rest();
    let there = list(&d.comp);
    std::fs::remove_dir(home.join("Walls")).unwrap();
    d.comp.wait(LONG, "a folder gone in the list", |c| list(c) != there);
    std::fs::create_dir(home.join("Walls")).unwrap();
    d.comp.wait(LONG, "the folder back in the list", |c| list(c) == there);
    closed(&d, &["ShowFylgja", "u", "4"]);

    // what there is no room for on the bar, listed behind its arrow
    let away = |d: &Drawn| {
        at(d, 100, 500);
        d.comp.must("click");
        d.comp.wait(LONG, "the card closed", |_| !d.popup());
    };
    // (it has a dot, the only thing in amber on the bar: one add-on behind it asks for attention)
    let bar = layer(&d.comp.layers(), "yggdrasil-panel").cloned().unwrap().size;
    let dot = Cell::new(None);
    d.comp.wait(LONG, "the arrow's dot", |c| {
        let screen = c.screenshot("HEADLESS-1");
        dot.set((0..bar.0).find(|x| (0..bar.1).any(|y| screen.at(*x as usize, y as usize) == WARN)));
        dot.get().is_some()
    });
    draws(&d, "menu", &|| {
        at(&d, dot.get().unwrap() - 4, bar.1 / 2);
        d.comp.must("click");
    });
    draws(&d, "menu", &|| {
        for id in ["weather", "updates", "trash", "timer", "health", "controllers", "agents"] {
            puts(&format!(".local/state/yggdrasil/{id}.json"), r#"{"text": "another text of it", "state": "ok"}"#);
        }
    });
    away(&d);

    // a reply as it is written
    let args = ["Notify", "susssasa{sv}i", "Chat", "0", "", "A message", "Lunch?", "2", "inline-reply", "Reply", "0", "0"];
    let sends = || _ = d.bus.call(&[&["call", NOTIFICATIONS, "/org/freedesktop/Notifications", NOTIFICATIONS], &args[..]].concat());
    draws(&d, "toast", &sends);
    let toast = layer(&d.comp.layers(), "yggdrasil-toast").cloned().unwrap();
    at(&d, toast.at.0 + 100, toast.at.1 + toast.size.1 - 29);
    d.comp.wait(LONG, "the reply's field", |c| {
        c.must("click");
        std::thread::sleep(Duration::from_millis(300));
        c.focus().starts_with("layer\tyggdrasil-toast\t")
    });
    draws(&d, "toast", &|| _ = d.comp.must("type on"));
    draws(&d, "toast", &|| ["key BackSpace", "type s"].iter().for_each(|k| _ = d.comp.must(k)));
    assert!(d.p.running(), "the panel is still running: {}", d.p.log());
}

/// panel.conf written once with another text size and another edge for the taskbar (a layout that is restored, a file edited by
/// hand): the taskbar is made anew at its edge. Asked for its new size at the old one, the compositor would end the panel.
#[test]
fn the_taskbar_moves_and_grows_with_the_text_at_once() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "the taskbar's edge and the text size");
    let base = "reduce_motion = yes\nlayout = windows\n";
    let comp = Compositor::start_with(LAPTOP, |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/wallpaper"), NO_PICTURE).unwrap();
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), format!("{base}taskbar_edge = bottom\n")).unwrap();
    });
    let bus = Bus::start(&comp.dir);
    let mut p = App::start(&comp, &panel, Some(&bus), &[("XDG_CURRENT_DESKTOP", "Yggdrasil")]);
    let taskbar = |c: &Compositor| layer(&c.layers(), "yggdrasil-taskbar").map(|l| l.size).unwrap_or_default();
    let stands = |(w, h): (i32, i32)| h > w && w > 0;
    wait_for(&comp, &mut p, 2 * LONG, "the taskbar at the bottom", |c| taskbar(c).0 > taskbar(c).1);
    let conf = comp.dir.join("home/.config/yggdrasil/panel.conf");
    let mut widths = vec![];
    for (edge, text) in [("left", 150), ("bottom", 100), ("right", 100)] {
        std::fs::write(&conf, format!("{base}taskbar_edge = {edge}\ntext_scale = {text}\n")).unwrap();
        wait_for(&comp, &mut p, LONG, edge, |c| taskbar(c).0 > 0 && stands(taskbar(c)) == (edge != "bottom"));
        widths.push(taskbar(&comp).0);
    }
    assert!(widths[0] > widths[2], "as much wider as the text is bigger: {widths:?}");
    assert!(p.running(), "the panel is still running: {}", p.log());
}
