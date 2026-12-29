//! Settings > Peripherals' mouse and keyboard settings on the compositor: `~/.config/yggdrasil/input.conf` (yggdrasil-wm's
//! form) taken at start and again when Settings applies a change (yggdrasil-wm's `apply_input`:
//! a reload here). Key repeat as programs are told it; the headless virtual mouse's speed, left-handed buttons, scroll factor
//! and natural scrolling, every mouse's and in a section of its own; the devices as yggdrasil-wm lists them for Settings.

mod common;

use std::ffi::OsString;

use common::*;
use yggdrasil_wm::input::{DeviceKind, InputConf};
use yggdrasil_wm::Desk;

const BLUE: u32 = 0xff0000ff;
const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const VERTICAL: u32 = 0;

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

#[test]
fn input_conf_is_taken_at_start_and_when_settings_applies_it() {
    let _l = limit(60, "input.conf");
    // as Settings > Peripherals writes it: every mouse a little faster and scrolling naturally, keys repeating sooner; the
    // headless mouse slower, flat and left-handed in a section of its own
    let conf = InputConf::parse(
        "sensitivity = 0.5\nnatural_scroll = 1\nscroll_factor = 2\nrepeat_rate = 40\nrepeat_delay = 300\n\n[yggdrasil-headless-mouse]\nsensitivity = -0.5\naccel_profile = flat\nleft_handed = 1\n",
    );
    let comp = Compositor::start_with(&["--size", "800x600"], |dir| {
        conf.save_to(&dir.join("home/.config/yggdrasil/input.conf")).unwrap();
    });
    assert_eq!(
        comp.must("input"),
        [
            "yggdrasil-headless-keyboard\trepeat_rate=40\trepeat_delay=300",
            "yggdrasil-headless-mouse\tsensitivity=-0.5\taccel_profile=flat\tscroll_factor=2\tnatural_scroll=1\tleft_handed=1"
        ]
    );
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    assert_eq!(c.state.repeats.last(), Some(&(40, 300)), "programs are told the key repeat");
    let w = c.window("test.w", "W");
    c.draw(&w, (400, 300), BLUE);
    let info = comp.window("test.w").unwrap();

    // the mouse at half speed: 100 to the right moves the pointer 50
    comp.must(&format!("pointer {} {}", info.at.0 + 100, info.at.1 + 100));
    comp.must("pointer-move 100 40");
    assert_eq!(comp.must("cursor"), [format!("{} {}", info.at.0 + 150, info.at.1 + 120)]);
    c.until("the motion", |s| s.pointer_at == (150.0, 120.0));
    // left-handed: its left button is the right one
    comp.must("click left");
    comp.must("click right");
    c.until("two clicks", |s| s.buttons.len() == 2);
    assert_eq!(c.state.buttons, [RIGHT, LEFT]);
    // natural scrolling at twice the distance: a turn down scrolls up, twice as far
    comp.must("scroll 10");
    comp.must("wheel 1");
    c.until("the scroll and a notch of the wheel", |s| s.axis.len() == 2);
    assert_eq!(c.state.axis, [(VERTICAL, -20.0), (VERTICAL, -30.0)]);
    // the pointer stays on the screens
    comp.must("pointer-move -60000 0");
    assert_eq!(comp.must("cursor")[0].split(' ').next(), Some("0"));

    // Settings > Peripherals changes them: saved, then applied through yggdrasil-wm (a reload here)
    let d = desk(&comp);
    let devices = d.input_devices().expect("the devices");
    assert!(devices.iter().any(|x| x.name == "yggdrasil-headless-mouse" && x.kind == DeviceKind::Pointer), "{devices:?}");
    assert_eq!(yggdrasil_wm::input::mice(&devices), ["yggdrasil-headless-mouse"], "Settings offers the mouse");
    let now = InputConf::parse("repeat_rate = 30\nrepeat_delay = 500\n");
    now.save_to(&comp.dir.join("home/.config/yggdrasil/input.conf")).unwrap();
    d.reload().expect("applied at once");
    c.until("the new key repeat", |s| s.repeats.last() == Some(&(30, 500)));
    assert_eq!(
        comp.must("input")[1],
        "yggdrasil-headless-mouse\tsensitivity=0\taccel_profile=default\tscroll_factor=1\tnatural_scroll=0\tleft_handed=0"
    );
    comp.must(&format!("pointer {} {}", info.at.0 + 100, info.at.1 + 100));
    comp.must("click left");
    c.until("a third click", |s| s.buttons.len() == 3);
    assert_eq!(c.state.buttons[2], LEFT, "right-handed again");
    // no file: the defaults
    std::fs::remove_file(comp.dir.join("home/.config/yggdrasil/input.conf")).unwrap();
    d.reload().unwrap();
    c.until("the default key repeat", |s| s.repeats.last() == Some(&(25, 600)));
}

const NUM_LOCK: u32 = 16;

fn numlock_file(comp: &Compositor) -> std::path::PathBuf {
    numlock_file_in(&comp.dir)
}

/// The file is written by a thread of its own: soon after the key.
fn kept(comp: &Compositor, want: &str) {
    comp.wait(10, "the state kept", |c| std::fs::read_to_string(numlock_file(c)).is_ok_and(|t| t == want));
}

#[test]
fn num_lock_is_on_at_the_start_and_the_key_turns_it_off_and_on() {
    let _l = limit(60, "num lock on");
    let comp = Compositor::start(&["--size", "800x600"]);
    assert_eq!(comp.must("leds"), ["num=on caps=off scroll=off"], "on without a setting");
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let w = c.window("test.w", "W");
    c.draw(&w, (400, 300), BLUE);
    c.until("programs told Num Lock is on", |s| s.locked_mods & NUM_LOCK != 0);
    comp.must("key numlock");
    assert_eq!(comp.must("leds"), ["num=off caps=off scroll=off"], "the light follows the key");
    c.until("programs told it is off", |s| s.locked_mods & NUM_LOCK == 0);
    comp.must("key numlock");
    assert_eq!(comp.must("leds"), ["num=on caps=off scroll=off"]);
    assert!(!numlock_file(&comp).exists(), "only Remember keeps the state");
}

#[test]
fn num_lock_off_in_settings_starts_off() {
    let _l = limit(60, "num lock off");
    let comp = Compositor::start_with(&["--size", "800x600"], |dir| {
        InputConf::parse("numlock = off\n").save_to(&dir.join("home/.config/yggdrasil/input.conf")).unwrap();
    });
    assert_eq!(comp.must("leds"), ["num=off caps=off scroll=off"]);
    comp.must("key numlock");
    assert_eq!(comp.must("leds"), ["num=on caps=off scroll=off"]);
}

#[test]
fn remember_keeps_num_lock_across_a_restart() {
    let _l = limit(60, "num lock remember");
    let conf = |dir: &std::path::Path| {
        InputConf::parse("numlock = remember\n").save_to(&dir.join("home/.config/yggdrasil/input.conf")).unwrap();
    };
    // the first start: nothing kept yet, so on; turned off, it is kept
    let first = Compositor::start_with(&["--size", "800x600"], conf);
    assert_eq!(first.must("leds"), ["num=on caps=off scroll=off"]);
    first.must("key numlock");
    kept(&first, "off\n");
    // the next start, in a session whose state folder holds that file
    let second = Compositor::start_with(&["--size", "800x600"], |dir| {
        conf(dir);
        let file = numlock_file_in(dir);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "off\n").unwrap();
    });
    assert_eq!(second.must("leds"), ["num=off caps=off scroll=off"], "left off, it starts off");
    second.must("key numlock");
    kept(&second, "on\n");
}

#[test]
fn a_new_keyboard_layout_keeps_num_lock_and_remember_does_not_keep_it_off() {
    let _l = limit(60, "num lock across a layout");
    let comp = Compositor::start_with(&["--size", "800x600"], |dir| {
        InputConf::parse("numlock = remember\n").save_to(&dir.join("home/.config/yggdrasil/input.conf")).unwrap();
    });
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let w = c.window("test.w", "W");
    c.draw(&w, (400, 300), BLUE);
    c.until("programs told Num Lock is on", |s| s.locked_mods & NUM_LOCK != 0);
    // a new keymap starts with every lock off; the compositor puts Num Lock back
    comp.must("keyboard de");
    assert_eq!(comp.must("leds"), ["num=on caps=off scroll=off"], "the light stays on");
    let keymaps = c.state.keymaps;
    c.until("the new keymap reached the window", |s| s.keymaps > keymaps);
    c.until("programs still told Num Lock is on", |s| s.locked_mods & NUM_LOCK != 0);
    assert!(!numlock_file(&comp).exists(), "the passing off was not kept");
    // turned off by hand, a new layout keeps it off
    comp.must("key numlock");
    comp.must("keyboard us");
    assert_eq!(comp.must("leds"), ["num=off caps=off scroll=off"]);
    kept(&comp, "off\n");
}

fn numlock_file_in(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("home/.local/state/yggdrasil/numlock")
}

#[test]
fn a_game_gets_relative_motion_and_can_lock_or_confine_the_pointer() {
    let _l = limit(60, "pointer locks");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let mut c = comp.connect();
    let (_k, p) = c.input();
    let w = c.window("test.game", "Game");
    c.draw(&w, (400, 300), 0xff0000ff);
    let at = |comp: &Compositor| -> (f64, f64) {
        let l = comp.must("cursor");
        let (x, y) = l[0].split_once(' ').unwrap();
        (x.parse().unwrap(), y.parse().unwrap())
    };
    comp.must("pointer 640 360");
    let _rel = c.relative_motion(&p);

    // a movement is told as relative motion (with and without the mouse's acceleration), and the pointer moves
    comp.must("pointer-move 10 5");
    c.roundtrip();
    let (dx, dy, ux, uy) = *c.state.relative.last().expect("relative motion");
    assert_eq!((ux, uy), (10.0, 5.0), "as the mouse moved");
    assert!(dx != 0.0 && dy != 0.0);
    let moved = at(&comp);
    assert!(moved != (640.0, 360.0), "the pointer moved: {moved:?}");

    // locked (a first-person game): active at once with the pointer over its window; the pointer stays, the motion goes on
    let lock = c.lock_pointer(&w, &p);
    c.roundtrip();
    assert_eq!(c.state.held, ["locked"]);
    assert_eq!(comp.must("pointer-held"), ["locked"]);
    let n = c.state.relative.len();
    comp.must("pointer-move 300 0");
    c.roundtrip();
    assert_eq!(at(&comp), moved, "a locked pointer stays");
    assert_eq!(c.state.relative.len(), n + 1, "the game still hears the motion");
    // its window moves: a locked pointer moves nowhere, so the game hears of its place in the window once it is free
    let (told, r) = (c.state.pointer_at, comp.window("test.game").unwrap().rect());
    let id = comp.must("clients")[0].split('\t').next().unwrap().to_string();
    comp.must(&format!("place {id} {} {} {} {}", r.0 - 30, r.1 - 20, r.2, r.3));
    c.roundtrip();
    assert_eq!((c.state.pointer_at, comp.must("pointer-held")), (told, vec!["locked".to_string()]), "no motion while locked");
    lock.destroy();
    // (told with the compositor's next look at the pointer, which can come after the answer to a round trip)
    c.until("free: where it is now", |s| s.pointer_at == (told.0 + 30.0, told.1 + 20.0));
    assert_eq!(comp.must("pointer-held"), ["free"]);
    comp.must("pointer-move 10 0");
    assert!(at(&comp) != moved, "free again");

    // confined (an edge-scrolling game): the pointer moves inside its window and no further
    let conf = c.confine_pointer(&w, &p);
    c.roundtrip();
    assert_eq!(c.state.held.last(), Some(&"confined"));
    assert_eq!(comp.must("pointer-held"), ["confined"]);
    let inside = at(&comp);
    comp.must("pointer-move 5000 0");
    c.roundtrip();
    let after = at(&comp);
    let r = comp.window("test.game").unwrap().rect();
    assert!(after.0 < (r.0 + r.2) as f64 && after.0 >= inside.0, "kept inside the window: {after:?} in {r:?}");
    conf.destroy();
    c.roundtrip();
    comp.must("pointer-move 5000 0");
    assert!(at(&comp).0 > (r.0 + r.2) as f64, "free again: {:?}", at(&comp));
}

/// A pop-up that comes up where a game holds the pointer does not take it (YGG-516): the game's lock stays, its motion and its clicks
/// go on, until something else has the keyboard. As the game has it again, so has it its lock, without the mouse being moved.
#[test]
fn a_game_keeps_the_pointer_it_holds_under_a_pop_up() {
    use wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer,
        zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity as Keys},
    };
    let _l = limit(60, "a pop-up over a game");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let (mut c, mut p) = (comp.connect(), comp.connect());
    p.input();
    let (_k, mouse) = c.input();
    let w = c.window("test.game", "Game");
    c.draw(&w, (400, 300), 0xff0000ff);
    comp.must("pointer 640 360");
    let _rel = c.relative_motion(&mouse);
    for confined in [false, true] {
        let what = if confined { "confined" } else { "locked" };
        let hold = match confined {
            true => Err(c.confine_pointer(&w, &mouse)),
            false => Ok(c.lock_pointer(&w, &mouse)),
        };
        assert_eq!(comp.must("pointer-held"), [what]);
        let popup = p.layer_with(0, Layer::Overlay, "test-popup", Anchor::empty(), (900, 700), 0, Keys::None);
        p.draw_layer(&popup, 0xffff0000);
        comp.must("pointer-move 5 0");
        comp.must("pointer-move 5000 0");
        comp.must("click");
        c.roundtrip();
        p.roundtrip();
        assert_eq!((comp.must("pointer-held"), p.state.pointer_on.is_some()), (vec![what.to_string()], false), "{what}: the game's still");
        assert_eq!((c.state.relative.len(), c.state.buttons.len()), (2, 1), "{what}: it hears the mouse");

        // a list opened by its key
        let list = p.layer_with(0, Layer::Overlay, "test-list", Anchor::empty(), (900, 700), 0, Keys::Exclusive);
        p.draw_layer(&list, 0xff00ff00);
        c.until("the game lets go", |s| s.held.len() == 2);
        assert_eq!((comp.must("pointer-held"), p.state.pointer_on.is_some()), (vec!["free".to_string()], true), "{what}: with the list");
        for l in [list, popup] {
            l.layer.destroy();
            l.surface.destroy();
            p.roundtrip();
        }
        // (a surface that is gone is not told that the pointer left)
        p.state.pointer_on = None;
        comp.wait(5, "the game with the keyboard", |c| c.focus() == "window\ttest.game\tGame");
        assert_eq!(comp.must("pointer-held"), [what], "it holds the pointer again");
        match hold {
            Ok(l) => l.destroy(),
            Err(l) => l.destroy(),
        }
        c.roundtrip();
        (c.state.relative, c.state.buttons, c.state.held) = Default::default();
    }
}

/// A game played with the mouse alone, its pointer locked or confined: the motion is the person there, so the screen does
/// not dim or lock meanwhile (YGG-446: a held pointer's motion returned before the idle timer heard of it). Each part has a
/// notification of its own, asked for just before its motion, so time spent setting up is not counted.
#[test]
fn a_held_pointers_motion_keeps_the_screen_awake() {
    use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;
    let _l = limit(60, "a held pointer and idle");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let mut c = comp.connect();
    let (_k, p) = c.input();
    let w = c.window("test.game", "Game");
    c.draw(&w, (400, 300), 0xff0000ff);
    comp.must("pointer 640 360");
    let notifier: ExtIdleNotifierV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("ext-idle-notify");
    // moved every 100 ms for 2.5 s, against an idle time of 1 s
    let keep_moving = |c: &mut Client, by: &str| {
        for _ in 0..25 {
            comp.must(&format!("pointer-move {by}"));
            std::thread::sleep(std::time::Duration::from_millis(100));
            c.roundtrip();
        }
    };

    let lock = c.lock_pointer(&w, &p);
    c.roundtrip();
    assert_eq!(comp.must("pointer-held"), ["locked"]);
    let n = notifier.get_idle_notification(1000, &c.seat, &c.qh, 0);
    keep_moving(&mut c, "20 0");
    assert_eq!(c.state.idled.get(&0), None, "idle while the locked pointer moved");
    n.destroy();
    lock.destroy();
    c.roundtrip();

    // confined and pushed against its window's edge: the motion moves nothing
    let conf = c.confine_pointer(&w, &p);
    c.roundtrip();
    assert_eq!(comp.must("pointer-held"), ["confined"]);
    comp.must("pointer-move 5000 0");
    let n = notifier.get_idle_notification(1000, &c.seat, &c.qh, 1);
    keep_moving(&mut c, "50 0");
    assert_eq!(c.state.idled.get(&1), None, "idle while the confined pointer pushed at its edge");

    // the mouse at rest: idle comes
    c.until("idle once the mouse rests", |s| s.idled.get(&1) == Some(&1));
    n.destroy();
    conf.destroy();
}
