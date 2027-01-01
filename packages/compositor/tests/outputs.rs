//! The system's settings for input and the screens:
//! the keyboard layout from the file the installer writes (/etc/X11/xorg.conf.d/00-keyboard.conf; here the test's own etc
//! folder), Settings > Displays' file (~/.config/yggdrasil/monitors.lua, in the form Settings writes it) read through
//! yggdrasil-wm as Settings does, the standard wlr-output-management protocol (list, change, test, refuse), and screens plugged
//! in and out while running, with the windows moving off a screen that goes.
//!
//! Every test starts a compositor of its own in a private folder and has a time limit.

mod common;

use std::ffi::OsString;
use std::time::{Duration, Instant};

use common::*;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols_wlr::output_management::v1::client::zwlr_output_manager_v1::ZwlrOutputManagerV1;
use yggdrasil_wm::Desk;

const RED: u32 = 0xffff0000;
const BLUE: u32 = 0xff0000ff;
const YELLOW: u32 = 0xffffff00;

/// The keyboard file as packages/install-system writes it.
fn x11_keyboard(layout: &str, variant: &str) -> String {
    let v = if variant.is_empty() { String::new() } else { format!("    Option \"XkbVariant\" \"{variant}\"\n") };
    format!("Section \"InputClass\"\n    Identifier \"system-keyboard\"\n    MatchIsKeyboard \"on\"\n    Option \"XkbLayout\" \"{layout}\"\n{v}EndSection\n")
}

fn write_etc(dir: &std::path::Path, file: &str, text: &str) {
    let p = dir.join("etc").join(file);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// yggdrasil-wm as a program inside this compositor finds it (Settings does the same).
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
        c.draw(w, given, argb);
        assert!(Instant::now() < deadline, "{app_id} did not settle at {given:?}: {info:?}");
    }
}

#[test]
fn the_keyboard_layout_is_the_systems() {
    let _l = limit(60, "the system's keyboard layout");
    let comp = Compositor::start_with(&["--size", "800x600"], |dir| {
        write_etc(dir, "X11/xorg.conf.d/00-keyboard.conf", &x11_keyboard("de", "nodeadkeys"));
        write_etc(dir, "vconsole.conf", "KEYMAP=de-latin1-nodeadkeys\nXKBLAYOUT=de\nXKBVARIANT=nodeadkeys\n");
    });
    assert_eq!(comp.must("keyboard"), ["de nodeadkeys"]);
    // a program is given that keymap
    let mut c = comp.connect();
    let _input = c.input();
    c.until("a keymap", |s| s.keymap);
    assert!(
        c.state.keymap_text.contains("xkb_symbols \"pc_de(nodeadkeys)_"),
        "the German keymap: {}",
        &c.state.keymap_text[..400.min(c.state.keymap_text.len())]
    );

    // the system's file changes (`localectl set-x11-keymap fr`): taken at once (the config files' watch), and programs get the
    // new keymap
    write_etc(&comp.dir, "X11/xorg.conf.d/00-keyboard.conf", &x11_keyboard("fr", ""));
    c.until("the French keymap", |s| s.keymap_text.contains("xkb_symbols \"pc_fr_"));
    assert_eq!(comp.must("keyboard"), ["fr"]);
    assert_eq!(c.state.keymaps, 2);

    // the installer's try-out sets one from outside; it stays while the system's file does not change
    let d = desk(&comp);
    assert!(d.set_keyboard("us", ""));
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(comp.must("keyboard"), ["us"], "nothing takes the system's layout back while its file stays as it is");
}

#[test]
fn without_the_x11_file_vconsole_conf_then_us() {
    let _l = limit(60, "the keyboard's second and last choice");
    let comp = Compositor::start_with(&["--size", "640x480"], |dir| write_etc(dir, "vconsole.conf", "KEYMAP=fr-latin9\nXKBLAYOUT=fr\n"));
    assert_eq!(comp.must("keyboard"), ["fr"], "vconsole.conf when there is no X11 file");
    drop(comp);
    let comp = Compositor::start(&["--size", "640x480"]);
    assert_eq!(comp.must("keyboard"), ["us"], "neither: US, as the session");
    drop(comp);
    let comp = Compositor::start_with(&["--size", "640x480"], |dir| {
        write_etc(dir, "X11/xorg.conf.d/00-keyboard.conf", &x11_keyboard("no-such-layout", ""))
    });
    assert!(comp.must("keyboard").is_empty(), "a layout xkb cannot load: its default");
    let mut c = comp.connect();
    let _input = c.input();
    c.until("a keymap", |s| s.keymap);
    assert!(c.state.keymap_text.contains("xkb_symbols \"pc_us_"), "programs still get a keymap");
    comp.wait(5, "the reason in the log", |c| c.log_tail(50).contains("could not be loaded"));
}

/// monitors.lua as Settings > Displays writes it (packages/settings: monitors_lua).
fn monitors_lua(lines: &[&str]) -> String {
    let mut t = String::from("-- Written by Settings > Displays. Loaded by Yggdrasil's compositor.\n");
    for l in lines {
        t.push_str(l);
        t.push('\n');
    }
    t
}

fn write_monitors(dir: &std::path::Path, text: &str) {
    std::fs::write(dir.join("home/.config/yggdrasil/monitors.lua"), text).unwrap();
}

#[test]
fn settings_monitors_file_sets_modes_scales_places_and_screens_off() {
    let _l = limit(60, "Settings > Displays' file");
    let comp = Compositor::start_with(&["--outputs", "3", "--size", "1600x900"], |dir| {
        write_monitors(
            dir,
            &monitors_lua(&[
                "hl.monitor({ output = \"HEADLESS-1\", mode = \"1280x720@60.00\", position = \"0x0\", scale = 1 })",
                "hl.monitor({ output = \"HEADLESS-2\", mode = \"1600x900@60.00\", position = \"-1280x100\", scale = 1.25 })",
                "hl.monitor({ output = \"HEADLESS-3\", disabled = true })",
            ]),
        );
    });
    assert_eq!(
        comp.must("outputs"),
        [
            "HEADLESS-1 1280x720 scale=1 at=0,0 logical=1280x720",
            "HEADLESS-2 1600x900 scale=1.25 at=-1280,100 logical=1280x720",
            "HEADLESS-3 1600x900 scale=1 at=3200,0 logical=1600x900 disabled",
        ]
    );
    // programs see the two that are on, where they are
    let c = comp.connect();
    let seen: Vec<String> = c.state.outputs.iter().map(|o| format!("{} {:?} {:?}", o.name, o.position, o.logical)).collect();
    assert_eq!(seen, ["HEADLESS-1 (0, 0) (1280, 720)", "HEADLESS-2 (-1280, 100) (1280, 720)"]);

    // Settings lists them through yggdrasil-wm: every screen, the one that is off too, with its rate and modes
    let d = desk(&comp);
    let all = d.screens_all();
    let names: Vec<(&str, bool)> = all.iter().map(|s| (s.name.as_str(), s.disabled)).collect();
    assert_eq!(names, [("HEADLESS-1", false), ("HEADLESS-2", false), ("HEADLESS-3", true)]);
    assert_eq!((all[0].width, all[0].height, all[0].refresh), (1280, 720, Some(60.0)));
    assert_eq!(all[0].modes, ["1600x900@60.00Hz", "1280x720@60.00Hz"], "its own mode and the one Settings chose");
    assert_eq!((all[1].x, all[1].y, all[1].scale), (-1280, 100, Some(1.25)));
    assert!(all.iter().all(|s| s.make == "Yggdrasil" && s.model == "headless"), "each says its maker and model, a switched-off one too");

    // Settings changes them: it writes the file and asks for a reload
    write_monitors(
        &comp.dir,
        &monitors_lua(&[
            "hl.monitor({ output = \"HEADLESS-1\", mode = \"1600x900@60.00\", position = \"0x0\", scale = 1 })",
            "hl.monitor({ output = \"HEADLESS-2\", mode = \"1600x900@60.00\", position = \"-1280x100\", scale = 1.25 })",
            "hl.monitor({ output = \"HEADLESS-3\", mode = \"1600x900@60.00\", position = \"1600x0\", scale = 2 })",
        ]),
    );
    d.reload().unwrap();
    assert_eq!(
        comp.must("outputs"),
        [
            "HEADLESS-1 1600x900 scale=1 at=0,0 logical=1600x900",
            "HEADLESS-2 1600x900 scale=1.25 at=-1280,100 logical=1280x720",
            "HEADLESS-3 1600x900 scale=2 at=1600,0 logical=800x450",
        ]
    );
    assert_eq!(comp.connect().state.outputs.len(), 3, "the screen switched on is offered to programs again");

    // no file: every screen as it is by itself (the command line's size and scale), side by side
    std::fs::remove_file(comp.dir.join("home/.config/yggdrasil/monitors.lua")).unwrap();
    d.reload().unwrap();
    assert_eq!(
        comp.must("outputs"),
        [
            "HEADLESS-1 1600x900 scale=1 at=0,0 logical=1600x900",
            "HEADLESS-2 1600x900 scale=1 at=1600,0 logical=1600x900",
            "HEADLESS-3 1600x900 scale=1 at=3200,0 logical=1600x900",
        ]
    );
}

/// A surface drawn as programs do at a fractional scale: a buffer of its size in the screen's pixels, shown at its size in points.
fn sharp(c: &mut Client, s: &WlSurface, points: (i32, i32), argb: u32) {
    let px = |v: i32| (f64::from(v) * f64::from(c.state.preferred_scale.unwrap()) / 120.0).round() as i32;
    let (w, h) = (px(points.0), px(points.1));
    let viewporter: WpViewporter = c.globals.bind(&c.qh, 1..=1, ()).unwrap();
    let view = viewporter.get_viewport(s, &c.qh, ());
    view.set_destination(points.0, points.1);
    s.attach(Some(&c.buffer(w, h, argb)), 0, 0);
    s.damage_buffer(0, 0, w, h);
    s.commit();
    c.roundtrip();
}

/// At every scale that Settings offers, a wallpaper and a full screen window cover the screen to its last column and row (the large
/// sizes at 175 % alone, where they did not; yggdrasil-conf's tests count all the common sizes).
#[test]
fn every_offered_scale_covers_the_whole_screen() {
    let _l = limit(300, "the scales on screens of many sizes");
    let comp = Compositor::start(&["--size", "1280x720"]);
    for (w, h) in [(1280, 720), (1280, 800), (1366, 768), (2256, 1504), (3840, 2400)] {
        comp.must(&format!("resize HEADLESS-1 {w}x{h}"));
        for scale in ["1", "1.25", "1.5", "1.75", "2"].into_iter().filter(|s| w < 2000 || *s == "1.75") {
            comp.must(&format!("scale HEADLESS-1 {scale}"));
            let uncovered = |argb: u32| {
                let pic = comp.screenshot("HEADLESS-1");
                let (r, g, b) = ((argb >> 16) as u8, (argb >> 8) as u8, argb as u8);
                assert_eq!((pic.w as i32, pic.h as i32), (w, h));
                pic.w * pic.h - pic.count((0, 0, w, h), (r, g, b))
            };
            let mut c = comp.connect();
            let wall = c.layer_with(0, Layer::Background, "test-wallpaper", Anchor::all(), (0, 0), -1, KeyboardInteractivity::None);
            let (pw, ph) = *c.state.layer_configures[&wall.index].last().unwrap();
            sharp(&mut c, &wall.surface, (pw as i32, ph as i32), RED);
            assert_eq!(uncovered(RED), 0, "the wallpaper on {w}x{h} at {scale}");
            let win = c.window("test.game", "Game");
            c.draw(&win, (200, 100), BLUE);
            win.toplevel.set_fullscreen(None);
            c.until("full screen", |s| s.wins[win.index].size != (200, 100) && s.wins[win.index].size.0 > w / 3);
            let size = c.state.wins[win.index].size;
            sharp(&mut c, &win.surface, size, BLUE);
            comp.wait(5, &format!("the full screen window over all of {w}x{h} at {scale}"), |_| uncovered(BLUE) == 0);
        }
    }
}

/// A scale moved to cover the screen (175 % at 1280x720 is 212/120) is told to programs as it is drawn, and stays the one chosen
/// through a change of mode, the file read again, and a program that sends the whole state back.
#[test]
fn a_scale_moved_to_cover_the_screen_stays_the_one_chosen() {
    let _l = limit(60, "a moved scale");
    let file = monitors_lua(&[
        "hl.monitor({ output = \"HEADLESS-1\", mode = \"1280x720@60.00\", position = \"0x0\", scale = 1.75 })",
        "hl.monitor({ output = \"HEADLESS-2\", mode = \"1600x900@60.00\", position = \"731x0\", scale = 1 })",
    ]);
    let comp = Compositor::start_with(&["--outputs", "2", "--size", "1600x900"], |dir| write_monitors(dir, &file));
    let first = || comp.must("outputs")[0].clone();
    let moved = "HEADLESS-1 1280x720 scale=1.7666666666666666 at=0,0 logical=725x408";
    // (its neighbour, placed against 731 points, stands against the 725)
    assert_eq!(comp.must("outputs"), [moved, "HEADLESS-2 1600x900 scale=1 at=725,0 logical=1600x900"]);
    let mut c = comp.connect();
    assert_eq!(c.state.outputs[0].logical, (725, 408));
    let _bar = c.layer(0);
    c.until("the scale in 120ths", |s| s.preferred_scale == Some(212));
    let all = desk(&comp).screens_all();
    assert_eq!(yggdrasil_conf::display::chosen_scale(all[0].scale.unwrap(), (1280, 720)), 1.75, "what Settings shows");

    // another mode, asked for with every other value sent back as it was told (wlr-randr does so): still 175 %
    let mgr: ZwlrOutputManagerV1 = c.globals.bind(&c.qh, 4..=4, ()).expect("wlr-output-management");
    c.until("the heads", |s| s.mgmt.dones >= 1);
    for (id, (mw, mh), want) in [(0, (1920, 1080), "HEADLESS-1 1920x1080 scale=1.75 at=0,0 logical=1097x617"), (1, (1280, 720), moved)] {
        let (h1, told) = (c.state.mgmt.head("HEADLESS-1").head.clone(), c.state.mgmt.head("HEADLESS-1").scale);
        let h2 = c.state.mgmt.head("HEADLESS-2").head.clone();
        let cfg = mgr.create_configuration(c.state.mgmt.serial.unwrap(), &c.qh, id);
        let ch = cfg.enable_head(&h1, &c.qh, ());
        ch.set_custom_mode(mw, mh, 60_000);
        ch.set_scale(told);
        cfg.enable_head(&h2, &c.qh, ());
        cfg.apply();
        c.until("the answer", |s| s.mgmt.answers.contains_key(&id));
        assert_eq!(c.state.mgmt.answers[&id], "succeeded");
        assert_eq!(first(), want);
        c.until("the mode told", |s| s.mgmt.current_size("HEADLESS-1") == Some((mw, mh)));
    }
}

#[test]
fn programs_list_and_change_the_screens_through_wlr_output_management() {
    let _l = limit(60, "wlr-output-management");
    let comp = Compositor::start(&["--outputs", "2", "--size", "1280x720"]);
    let mut c = comp.connect();
    let mgr: ZwlrOutputManagerV1 = c.globals.bind(&c.qh, 4..=4, ()).expect("wlr-output-management");
    c.until("the heads", |s| s.mgmt.dones >= 1);
    {
        let m = &c.state.mgmt;
        let heads: Vec<(&str, bool, (i32, i32), f64)> = m.heads.iter().map(|h| (h.name.as_str(), h.enabled, h.at, h.scale)).collect();
        assert_eq!(heads, [("HEADLESS-1", true, (0, 0), 1.0), ("HEADLESS-2", true, (1280, 0), 1.0)]);
        assert_eq!(m.current_size("HEADLESS-1"), Some((1280, 720)));
        let modes: Vec<((i32, i32), i32, bool)> = m.modes_of("HEADLESS-2").into_iter().map(|(s, r, p, _)| (s, r, p)).collect();
        assert_eq!(modes, [((1280, 720), 60_000, true)]);
    }

    // a bar on the second screen, and a window opened there (the pointer is there)
    let bar =
        c.layer_with(1, Layer::Top, "test-bar-2", Anchor::Top | Anchor::Left | Anchor::Right, (0, 32), 32, KeyboardInteractivity::None);
    c.draw_layer(&bar, RED);
    comp.must("pointer 1900 300");
    let w = c.window("test.on2", "On 2");
    c.draw(&w, (400, 300), BLUE);
    assert_eq!(comp.window("test.on2").unwrap().rect(), (1720, 226, 400, 300), "centred in the second screen's free room");

    // the first screen at another mode and scale, the second off
    let head = |c: &Client, n: &str| c.state.mgmt.head(n).head.clone();
    let (h1, h2) = (head(&c, "HEADLESS-1"), head(&c, "HEADLESS-2"));
    let serial = c.state.mgmt.serial.unwrap();
    let cfg = mgr.create_configuration(serial, &c.qh, 0);
    let ch = cfg.enable_head(&h1, &c.qh, ());
    ch.set_custom_mode(1600, 900, 0);
    ch.set_scale(1.25);
    ch.set_position(0, 0);
    cfg.disable_head(&h2);
    cfg.apply();
    c.until("the answer", |s| s.mgmt.answers.contains_key(&0));
    assert_eq!(c.state.mgmt.answers[&0], "succeeded");
    cfg.destroy();
    assert_eq!(
        comp.must("outputs"),
        ["HEADLESS-1 1600x900 scale=1.25 at=0,0 logical=1280x720", "HEADLESS-2 1280x720 scale=1 at=1280,0 logical=1280x720 disabled"]
    );
    c.until("the changes told", |s| !s.mgmt.head("HEADLESS-2").enabled && s.mgmt.current_size("HEADLESS-1") == Some((1600, 900)));
    assert_eq!(c.state.mgmt.head("HEADLESS-1").scale, 1.25);
    assert!(
        c.state.mgmt.modes_of("HEADLESS-1").iter().any(|(s, r, p, _)| *s == (1600, 900) && *r == 60_000 && !p),
        "the custom mode is listed"
    );
    // the bar of the screen that went is closed; the window moved to the first screen, at its place on it
    c.until("the bar closed", |s| s.layer_closed);
    assert_eq!(comp.window("test.on2").unwrap().rect(), (440, 226, 400, 300));

    // a configuration made for an older state is cancelled; one with every screen off fails; a test changes nothing
    let old = mgr.create_configuration(serial, &c.qh, 1);
    old.enable_head(&h1, &c.qh, ());
    old.enable_head(&h2, &c.qh, ());
    old.apply();
    c.until("cancelled", |s| s.mgmt.answers.contains_key(&1));
    assert_eq!(c.state.mgmt.answers[&1], "cancelled");
    let serial = c.state.mgmt.serial.unwrap();
    let none = mgr.create_configuration(serial, &c.qh, 2);
    none.disable_head(&h1);
    none.disable_head(&h2);
    none.apply();
    c.until("refused", |s| s.mgmt.answers.contains_key(&2));
    assert_eq!(c.state.mgmt.answers[&2], "failed", "at least one screen stays on");
    let test = mgr.create_configuration(serial, &c.qh, 3);
    test.enable_head(&h1, &c.qh, ());
    test.enable_head(&h2, &c.qh, ());
    test.test();
    c.until("tested", |s| s.mgmt.answers.contains_key(&3));
    assert_eq!(c.state.mgmt.answers[&3], "succeeded");
    assert!(comp.must("outputs")[1].ends_with(" disabled"), "a test changes nothing");

    // the second screen on again: to the right of the first, offered to programs again
    let on = mgr.create_configuration(serial, &c.qh, 4);
    on.enable_head(&h1, &c.qh, ());
    on.enable_head(&h2, &c.qh, ());
    on.apply();
    c.until("on again", |s| s.mgmt.answers.contains_key(&4));
    assert_eq!(c.state.mgmt.answers[&4], "succeeded");
    assert_eq!(
        comp.must("outputs"),
        ["HEADLESS-1 1600x900 scale=1.25 at=0,0 logical=1280x720", "HEADLESS-2 1280x720 scale=1 at=1280,0 logical=1280x720"]
    );
    assert_eq!(comp.connect().state.outputs.len(), 2);

    // a mode the screen's GPU refuses (as the hardware backend's test commit can): applying or testing it is answered
    // 'failed' and nothing changes, the other screen's change in the same configuration neither; another mode still goes
    comp.must("refuse-mode HEADLESS-1 1280x720@60");
    c.until("the heads told again", |s| s.mgmt.serial != Some(serial));
    let serial = c.state.mgmt.serial.unwrap();
    for (id, test) in [(5, true), (6, false)] {
        let cfg = mgr.create_configuration(serial, &c.qh, id);
        cfg.enable_head(&h1, &c.qh, ()).set_custom_mode(1280, 720, 60_000);
        cfg.enable_head(&h2, &c.qh, ()).set_scale(2.0);
        if test {
            cfg.test();
        } else {
            cfg.apply();
        }
        c.until("the answer", |s| s.mgmt.answers.contains_key(&id));
        assert_eq!(c.state.mgmt.answers[&id], "failed", "a refused mode, test {test}");
    }
    assert_eq!(
        comp.must("outputs"),
        ["HEADLESS-1 1600x900 scale=1.25 at=0,0 logical=1280x720", "HEADLESS-2 1280x720 scale=1 at=1280,0 logical=1280x720"],
        "nothing changed"
    );
    comp.wait(5, "the reason in the log", |c| c.log_tail(20).contains("HEADLESS-1: 1280x720 at 60 Hz: its GPU refused it"));
    let ok = mgr.create_configuration(serial, &c.qh, 7);
    ok.enable_head(&h1, &c.qh, ()).set_custom_mode(1024, 768, 60_000);
    ok.enable_head(&h2, &c.qh, ());
    ok.apply();
    c.until("the answer", |s| s.mgmt.answers.contains_key(&7));
    assert_eq!(c.state.mgmt.answers[&7], "succeeded");
    assert_eq!(comp.must("outputs")[0], "HEADLESS-1 1024x768 scale=1.25 at=0,0 logical=819x614");
}

#[test]
fn screens_plugged_in_and_out_and_the_windows_move_off() {
    let _l = limit(60, "screens that come and go");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let mut c = comp.connect();
    let bar = c.layer_with(0, Layer::Top, "test-bar", Anchor::Top | Anchor::Left | Anchor::Right, (0, 32), 32, KeyboardInteractivity::None);
    c.draw_layer(&bar, RED);

    // plugged in: the next name, to the right; a program connecting now sees both
    assert_eq!(comp.must("add-output 1024x768"), ["HEADLESS-2"]);
    assert_eq!(comp.must("outputs")[1], "HEADLESS-2 1024x768 scale=1 at=1280,0 logical=1024x768");
    let mut c2 = comp.connect();
    let names: Vec<&str> = c2.state.outputs.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["HEADLESS-1", "HEADLESS-2"]);

    // on the new screen: a window minimized there, one maximized, and a floating one in front of it
    comp.must("pointer 1700 300");
    let m = c2.window("test.m", "M");
    c2.draw(&m, (200, 100), RED);
    let (mx, my, mw, mh) = comp.window("test.m").unwrap().rect();
    comp.must(&format!("minimize {}", number_of(&comp, "test.m")));
    let b = c2.window("test.b", "B");
    c2.draw(&b, (300, 200), YELLOW);
    comp.must("key super+up");
    assert_eq!(settle(&comp, &mut c2, &b, "test.b", YELLOW).rect(), (1280, 0, 1024, 768), "maximized on its own screen");
    let a = c2.window("test.a", "A");
    c2.draw(&a, (400, 300), BLUE);
    assert_eq!(comp.window("test.a").unwrap().rect(), (1592, 234, 400, 300), "centred on the screen the pointer is on");

    // unplugged: the windows go to the first screen, at their place on it, the maximized one maximized there
    comp.must("remove-output HEADLESS-2");
    assert_eq!(comp.must("outputs"), ["HEADLESS-1 1280x720 scale=1 at=0,0 logical=1280x720"]);
    assert_eq!(comp.window("test.a").unwrap().rect(), (312, 234, 400, 300));
    let there = (mx - 1280, my, mw, mh);
    assert_eq!(comp.window("test.m").unwrap().rect(), there, "the place the minimized one has when it comes back");
    let info = settle(&comp, &mut c2, &b, "test.b", YELLOW);
    assert_eq!(info.rect(), (0, 32, 1280, 688), "maximized in the first screen's free room");
    assert!(info.has("maximized"));
    assert!(comp.ctl("remove-output HEADLESS-1").is_err(), "the last screen stays");
    snapshot!(comp.screenshot("HEADLESS-1"), "outputs-unplugged");
    comp.must(&format!("activate {}", number_of(&comp, "test.m")));
    assert_eq!(comp.window("test.m").unwrap().rect(), there, "and has then");

    // plugged back in: a name not used before, and the windows stay where they are
    assert_eq!(comp.must("add-output 1024x768@2"), ["HEADLESS-3"]);
    assert_eq!(comp.must("outputs")[1], "HEADLESS-3 1024x768 scale=2 at=1280,0 logical=512x384");
    assert_eq!(comp.window("test.a").unwrap().rect(), (312, 234, 400, 300));

    // locked, a screen plugged in shows nothing of the session (no lock surface for it yet: black)
    let mut l = comp.connect();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
    let lock = mgr.lock(&l.qh, ());
    for (i, o) in l.wl_outputs.clone().iter().enumerate() {
        let s = l.compositor.create_surface(&l.qh, ());
        lock.get_lock_surface(&s, o, &l.qh, i);
    }
    l.until("locked", |s| s.locked);
    assert_eq!(comp.must("add-output 800x600"), ["HEADLESS-4"]);
    comp.must("pointer 2000 100");
    let w = c.window("test.new", "New");
    c.draw(&w, (300, 200), BLUE);
    let pic = comp.screenshot("HEADLESS-4");
    assert_eq!(pic.count((0, 0, 800, 600), (0, 0, 0)), 800 * 600, "all black, the window opened there too");
    lock.unlock_and_destroy();
    l.roundtrip();
    assert_eq!(comp.must("lock"), ["unlocked"]);
}

#[test]
fn a_laptops_own_screen_is_first_and_main_and_gets_main_back_after_the_lid() {
    let _l = limit(60, "the laptop's screen is main");
    let comp = Compositor::start(&["--size", "1280x720"]);
    assert_eq!(comp.must("main"), ["HEADLESS-1"]);
    // a monitor, then the laptop's own panel, named as the kernel names them
    assert_eq!(comp.must("add-output 2560x1440 HDMI-A-1"), ["HDMI-A-1"]);
    assert_eq!(comp.must("main"), ["HEADLESS-1"], "a monitor plugged in to the right does not take main");
    assert_eq!(comp.must("add-output 1920x1200@1.25 eDP-1"), ["eDP-1"]);
    assert_eq!(comp.must("main"), ["eDP-1"], "the laptop's own screen is main");
    comp.must("remove-output HEADLESS-1");
    let both = ["eDP-1 1920x1200 scale=1.25 at=0,0 logical=1536x960", "HDMI-A-1 2560x1440 scale=1 at=1536,0 logical=2560x1440"];
    assert_eq!(comp.must("outputs"), both, "listed first, at the left");
    assert!(comp.ctl("add-output 800x600 eDP-1").is_err(), "a name in use");

    // a window on the monitor
    comp.must("pointer 2500 300");
    let mut c = comp.connect();
    let w = c.window("test.w", "W");
    c.draw(&w, (400, 300), BLUE);
    let on_hdmi = comp.window("test.w").unwrap().rect();
    assert!(on_hdmi.0 >= 1536, "{on_hdmi:?}");

    // the lid closed with the monitor in: the panel leaves, the monitor is main
    comp.must("remove-output eDP-1");
    assert_eq!(comp.must("main"), ["HDMI-A-1"]);
    // opened: the panel comes back first and at the left, and is main again; the window stays on the monitor
    comp.must("add-output 1920x1200@1.25 eDP-1");
    assert_eq!(comp.must("main"), ["eDP-1"], "main back on the laptop's screen");
    assert_eq!(comp.must("outputs"), both);
    assert_eq!(comp.window("test.w").unwrap().rect(), on_hdmi, "the window kept its place on the monitor");

    // Settings > Displays' choice comes first (display.conf, matched by its connector when it has no maker and model)
    std::fs::write(comp.dir.join("home/.config/yggdrasil/display.conf"), "main_connector = HDMI-A-1\n").unwrap();
    comp.must("reload");
    assert_eq!(comp.must("main"), ["HDMI-A-1"], "the monitor chosen in Settings");
}

#[test]
fn a_screen_whose_link_bounces_keeps_its_windows_and_panels() {
    let _l = limit(60, "a link that bounces");
    let comp = Compositor::start(&["--outputs", "2", "--size", "1280x720"]);
    let mut c = comp.connect();
    let bar =
        c.layer_with(1, Layer::Top, "test-bar-2", Anchor::Top | Anchor::Left | Anchor::Right, (0, 32), 32, KeyboardInteractivity::None);
    c.draw_layer(&bar, RED);
    comp.must("pointer 1900 300");
    let w = c.window("test.on2", "On 2");
    c.draw(&w, (400, 300), BLUE);
    let on2 = comp.window("test.on2").unwrap().rect();
    assert!(on2.0 >= 1280, "{on2:?}");
    let both = comp.must("outputs");
    assert!(comp.ctl("replug HEADLESS-2").is_err(), "a screen that did not go cannot come back");

    // the monitor drops its link and brings it back within a second, three times: nothing changes for programs
    for _ in 0..3 {
        comp.must("unplug HEADLESS-2");
        assert_eq!(comp.must("outputs"), both, "kept while it may come back");
        std::thread::sleep(Duration::from_millis(400));
        comp.must("replug HEADLESS-2");
    }
    std::thread::sleep(Duration::from_millis(2500));
    c.roundtrip();
    assert_eq!(comp.must("outputs"), both, "still there after the grace");
    assert_eq!(comp.window("test.on2").unwrap().rect(), on2, "the window stayed");
    assert!(!c.state.layer_closed, "its panel was never closed");

    // gone for good: after the grace it is removed, its panel closed and its window moved to the first screen
    let t = Instant::now();
    comp.must("unplug HEADLESS-2");
    comp.wait(10, "the screen removed", |c| c.must("outputs").len() == 1);
    assert!(t.elapsed() >= Duration::from_millis(1800), "not before the grace: {:?}", t.elapsed());
    c.until("the bar closed", |s| s.layer_closed);
    assert!(comp.window("test.on2").unwrap().rect().0 < 1280);
}

/// A window's number in `clients`.
fn number_of(comp: &Compositor, app_id: &str) -> String {
    let lines = comp.must("clients");
    let line = lines.iter().find(|l| l.split('\t').nth(1) == Some(app_id)).unwrap_or_else(|| panic!("{app_id} in {lines:?}"));
    line.split('\t').next().unwrap().to_string()
}

#[test]
fn a_screen_turns_with_its_bar_and_windows_and_programs_are_told() {
    let _l = limit(60, "a screen turned");
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let mgr: ZwlrOutputManagerV1 = c.globals.bind(&c.qh, 4..=4, ()).expect("wlr-output-management");
    c.until("the heads", |s| s.mgmt.dones >= 1);
    assert_eq!(comp.must("transform"), ["HEADLESS-1\t0"], "upright at first");
    let bar = c.layer_with(0, Layer::Top, "test-bar", Anchor::Top | Anchor::Left | Anchor::Right, (0, 32), 32, KeyboardInteractivity::None);
    c.draw_layer(&bar, RED);
    let w = c.window("test.w", "W");
    c.draw(&w, (400, 300), BLUE);
    comp.must(&format!("maximize {} on", number_of(&comp, "test.w")));
    let wide = settle(&comp, &mut c, &w, "test.w", BLUE);
    assert!(wide.has("maximized") && wide.size.0 > wide.size.1, "{wide:?}");

    // turned a quarter (as the tablet watcher does when the laptop is held with its left edge up): the screen is as wide as it
    // was high, the bar is told the new width, the maximized window refits upright, programs hear the turn
    comp.must("transform HEADLESS-1 1");
    assert_eq!(comp.must("transform"), ["HEADLESS-1\t1"]);
    assert_eq!(comp.must("outputs"), ["HEADLESS-1 1600x900 scale=1 at=0,0 logical=900x1600"]);
    c.until("the bar's new width", |s| s.layer_configures[&bar.index].last().is_some_and(|(w, _)| *w == 900));
    c.until("the window told the new size", |s| s.wins[w.index].size.0 <= 900);
    let upright = settle(&comp, &mut c, &w, "test.w", BLUE);
    assert!(upright.has("maximized") && upright.size.0 <= 900 && upright.size.1 > upright.size.0, "{upright:?}");
    c.until("the turn told", |s| s.mgmt.head("HEADLESS-1").transform == 1);
    let pic = comp.screenshot("HEADLESS-1");
    assert!(pic.count((0, 0, 1600, 900), (0, 0, 255)) > 1600 * 900 / 2, "the window still fills the turned screen");

    // a program turns it back (wlr-output-management's set_transform); a turn that is not one is refused
    let serial = c.state.mgmt.serial.unwrap();
    let cfg = mgr.create_configuration(serial, &c.qh, 0);
    let ch = cfg.enable_head(&c.state.mgmt.head("HEADLESS-1").head.clone(), &c.qh, ());
    ch.set_transform(wayland_client::protocol::wl_output::Transform::Normal);
    cfg.apply();
    c.until("the answer", |s| s.mgmt.answers.contains_key(&0));
    assert_eq!(c.state.mgmt.answers[&0], "succeeded");
    assert_eq!(comp.must("outputs"), ["HEADLESS-1 1600x900 scale=1 at=0,0 logical=1600x900"]);
    c.until("upright told", |s| s.mgmt.head("HEADLESS-1").transform == 0);
    c.until("the bar wide again", |s| s.layer_configures[&bar.index].last().is_some_and(|(w, _)| *w == 1600));
    assert!(comp.ctl("transform HEADLESS-1 9").is_err());
    assert!(comp.ctl("transform NOPE 1").is_err());
    // Settings' file names no turn: reading it again leaves the turn as it is
    comp.must("transform HEADLESS-1 2");
    comp.must("reload");
    assert_eq!(comp.must("transform"), ["HEADLESS-1\t2"]);
}

#[test]
fn night_light_sets_a_screens_colour_matrix_one_program_at_a_time() {
    use common::ctm_proto::hyprland_ctm_control_manager_v1::HyprlandCtmControlManagerV1;
    let _l = limit(60, "colour matrices");
    let comp = Compositor::start(&["--outputs", "2", "--size", "1280x720"]);
    let mut c = comp.connect();
    let none = "1.000 0.000 0.000 0.000 1.000 0.000 0.000 0.000 1.000";
    // (wl_fixed has steps of 1/256: these two are exact)
    let warm = "1.000 0.000 0.000 0.000 0.750 0.000 0.000 0.000 0.500";
    let matrices = |comp: &Compositor| comp.must("ctm");
    assert_eq!(matrices(&comp), [format!("HEADLESS-1\t{none}"), format!("HEADLESS-2\t{none}")], "no tint at first");

    // hyprsunset's way: a warm matrix for the first screen, then commit
    let m: HyprlandCtmControlManagerV1 = c.globals.bind(&c.qh, 2..=2, 0usize).expect("hyprland-ctm-control-v1");
    m.set_ctm_for_output(&c.wl_outputs[0], 1.0, 0.0, 0.0, 0.0, 0.75, 0.0, 0.0, 0.0, 0.5);
    c.roundtrip();
    assert_eq!(matrices(&comp)[0], format!("HEADLESS-1\t{none}"), "nothing before the commit");
    m.commit();
    c.roundtrip();
    assert_eq!(matrices(&comp), [format!("HEADLESS-1\t{warm}"), format!("HEADLESS-2\t{none}")]);

    // a second program is told it is blocked, and what it sets is ignored
    let mut c2 = comp.connect();
    let other: HyprlandCtmControlManagerV1 = c2.globals.bind(&c2.qh, 2..=2, 1usize).expect("a second manager");
    c2.roundtrip();
    assert_eq!(c2.state.ctm_blocked, [1]);
    other.set_ctm_for_output(&c2.wl_outputs[1], 0.5, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.5);
    other.commit();
    c2.roundtrip();
    assert_eq!(matrices(&comp)[1], format!("HEADLESS-2\t{none}"));

    // a commit naming no screen takes the tint off every one; the program that counts going takes it off too
    m.commit();
    c.roundtrip();
    assert_eq!(matrices(&comp)[0], format!("HEADLESS-1\t{none}"));
    m.set_ctm_for_output(&c.wl_outputs[1], 1.0, 0.0, 0.0, 0.0, 0.75, 0.0, 0.0, 0.0, 0.5);
    m.commit();
    c.roundtrip();
    assert_eq!(matrices(&comp)[1], format!("HEADLESS-2\t{warm}"));
    m.destroy();
    c.roundtrip();
    assert_eq!(matrices(&comp), [format!("HEADLESS-1\t{none}"), format!("HEADLESS-2\t{none}")]);
    // a matrix with a value below 0 is a protocol error for that program
    let bad: HyprlandCtmControlManagerV1 = c2.globals.bind(&c2.qh, 2..=2, 2usize).expect("a manager again");
    bad.set_ctm_for_output(&c2.wl_outputs[0], -1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0);
    assert!(c2.queue.roundtrip(&mut c2.state).is_err(), "refused");
}

/// Night Light's own way (YGG-219): one tint for every screen through the control socket, a screen plugged in later gets it
/// too, a program's matrix through the protocol is multiplied with it, and `ctm clear` takes it off.
#[test]
fn the_desktops_tint_is_set_through_the_control_socket_for_every_screen() {
    use common::ctm_proto::hyprland_ctm_control_manager_v1::HyprlandCtmControlManagerV1;
    let _l = limit(60, "the desktop's tint");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let none = "1.000 0.000 0.000 0.000 1.000 0.000 0.000 0.000 1.000";
    let warm = "1.000 0.000 0.000 0.000 0.750 0.000 0.000 0.000 0.500";
    comp.must("ctm set 1 0 0 0 0.75 0 0 0 0.5");
    assert_eq!(comp.must("ctm"), [format!("HEADLESS-1\t{warm}")]);
    // a screen plugged in later has it at once
    comp.must("add-output 800x600 EXTRA");
    assert_eq!(comp.must("ctm"), [format!("HEADLESS-1\t{warm}"), format!("EXTRA\t{warm}")]);
    // a program's matrix is multiplied with it
    let mut c = comp.connect();
    let m: HyprlandCtmControlManagerV1 = c.globals.bind(&c.qh, 2..=2, 0usize).expect("hyprland-ctm-control-v1");
    m.set_ctm_for_output(&c.wl_outputs[0], 1.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 1.0);
    m.commit();
    c.roundtrip();
    assert_eq!(comp.must("ctm")[0], "HEADLESS-1\t1.000 0.000 0.000 0.000 0.375 0.000 0.000 0.000 0.500");
    m.destroy();
    c.roundtrip();
    // bad numbers are refused and change nothing; clear takes it off everywhere
    assert!(comp.ctl("ctm set 1 0 0 0 2 0 0 0 1").is_err());
    assert!(comp.ctl("ctm set 1 0 0").is_err());
    assert_eq!(comp.must("ctm")[0], format!("HEADLESS-1\t{warm}"));
    comp.must("ctm clear");
    assert_eq!(comp.must("ctm"), [format!("HEADLESS-1\t{none}"), format!("EXTRA\t{none}")]);
}

/// Settings > Accessibility's colour filters (filter.rs, panel.conf's `color_filter`), drawn by the compositor through its
/// shader where a screen has no colour matrix of its own: headless with OpenGL ES (Mesa's software device; skipped without
/// it), two screens, each covered by a panel of one colour. The filter in panel.conf when the compositor starts is in force
/// from the first frame (as after a sign-in); each screen's pixel is the filter's matrix times its colour; another filter or
/// none is drawn the moment the file changes; a screen plugged in later is filtered too; nothing is drawn while nothing changes.
#[test]
fn a_colour_filter_draws_every_screen_through_its_matrix_at_once() {
    if !smithay::backend::egl::EGLDevice::enumerate().is_ok_and(|mut all| all.any(|d| d.is_software())) {
        eprintln!("no software EGL device (Mesa): skipped");
        return;
    }
    let _l = limit(90, "the colour filters");
    let choose = |dir: &std::path::Path, filter: &str| {
        let conf = format!("reduce_motion = yes\ncolor_filter = {filter}\n");
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), conf).unwrap();
    };
    let comp = Compositor::start_env(&["--outputs", "2", "--size", "320x200"], &[("YGGDRASIL_COMPOSITOR_RENDERER", "gles")], |dir| {
        choose(dir, "greyscale")
    });
    let mut c = comp.connect();
    let all = Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right;
    for (output, colour) in [(0, RED), (1, BLUE)] {
        let l = c.layer_with(output, Layer::Background, &format!("test-{output}"), all, (0, 0), -1, KeyboardInteractivity::None);
        c.draw_layer(&l, colour);
    }
    let pixel = |name: &str| comp.screenshot(name).at(160, 100);
    let near = |have: (u8, u8, u8), want: (u8, u8, u8)| {
        let d = |a: u8, b: u8| a.abs_diff(b) <= 1;
        assert!(d(have.0, want.0) && d(have.1, want.1) && d(have.2, want.2), "{have:?}, the filter makes {want:?}");
    };
    // greyscale: the grey of each colour's lightness (Rec. 709: red 0.2126 of full, blue 0.0722)
    near(pixel("HEADLESS-1"), (54, 54, 54));
    near(pixel("HEADLESS-2"), (18, 18, 18));
    // a screen plugged in now: its background (0.05, 0.05, 0.08) as a grey too
    comp.must("add-output 200x100 EXTRA");
    let (r, g, b) = comp.screenshot("EXTRA").at(100, 50);
    assert!(r == g && g == b && r.abs_diff(13) <= 1, "({r}, {g}, {b}): the background in grey");
    // nothing changes: nothing is drawn (the filter's pass included)
    let drawn = |comp: &Compositor| comp.must("frames")[0].clone();
    let before = drawn(&comp);
    std::thread::sleep(Duration::from_millis(300));
    pixel("HEADLESS-1");
    assert_eq!(drawn(&comp), before, "drawn again with nothing changed");
    // protanopia, chosen as Settings does (the file, then `reload`): red keeps its red with green and blue added, blue stays
    choose(&comp.dir, "protanopia");
    comp.must("reload");
    near(pixel("HEADLESS-1"), (255, 130, 157));
    near(pixel("HEADLESS-2"), (0, 0, 255));
    // and off: the colours as the programs drew them
    choose(&comp.dir, "none");
    comp.must("reload");
    assert_eq!(pixel("HEADLESS-1"), (255, 0, 0));
    assert_eq!(pixel("HEADLESS-2"), (0, 0, 255));
}

/// Every screen's line, on or off.
fn outputs(comp: &Compositor) -> Vec<String> {
    comp.must("outputs")
}

#[test]
fn a_virtual_screen_comes_and_goes_beside_the_others() {
    let _l = limit(60, "a virtual screen");
    let comp = Compositor::start(&["--size", "1280x720"]);
    comp.must("virtual-output add IPAD 1210x834@1@30");
    assert_eq!(outputs(&comp)[1], "IPAD 1210x834 scale=1 at=1280,0 logical=1210x834");
    let c = comp.connect();
    let names: Vec<&str> = c.state.outputs.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["HEADLESS-1", "IPAD"], "programs see it by its name");
    // the same name again: its new size and scale, and still one screen
    comp.must("virtual-output add IPAD 2420x1668@2@60");
    assert_eq!(outputs(&comp)[1], "IPAD 2420x1668 scale=2 at=1280,0 logical=1210x834");
    assert_eq!(outputs(&comp).len(), 2);
    comp.must("virtual-output remove IPAD");
    assert_eq!(outputs(&comp), ["HEADLESS-1 1280x720 scale=1 at=0,0 logical=1280x720"]);
    // refused: gone already, a real screen's name, names and sizes that are none, more than four
    for bad in [
        "virtual-output remove IPAD",
        "virtual-output remove HEADLESS-1",
        "virtual-output add HEADLESS-1 800x600",
        "virtual-output add I/PAD 800x600",
        "virtual-output add IPAD 0x600",
        "virtual-output add IPAD 800x600@99",
        "virtual-output add IPAD 99999x600",
        "virtual-output add IPAD 800x600 alon",
    ] {
        assert!(comp.ctl(bad).is_err(), "{bad}");
    }
    assert_eq!(outputs(&comp).len(), 1, "a refused one leaves nothing behind");
    for i in 1..=4 {
        comp.must(&format!("virtual-output add V-{i} 640x480"));
    }
    assert!(comp.ctl("virtual-output add V-5 640x480").is_err());
}

#[test]
fn a_virtual_screen_alone_has_the_whole_session_until_it_goes() {
    let _l = limit(90, "a virtual screen alone");
    let comp = Compositor::start(&["--output", "1720x720", "--output", "1024x768"]);
    let before = outputs(&comp);
    let mut c = comp.connect();
    comp.must("pointer 300 300");
    let a = c.window("test.a", "A");
    c.draw(&a, (400, 300), BLUE);
    comp.must("pointer 2000 300");
    let b = c.window("test.b", "B");
    c.draw(&b, (300, 200), YELLOW);
    comp.must("workspace 2");
    let d = c.window("test.d", "D");
    c.draw(&d, (300, 200), RED);
    comp.must("workspace 1");
    let (at_a, at_b) = (comp.window("test.a").unwrap().rect(), comp.window("test.b").unwrap().rect());

    // the screens had gone dark meanwhile: whoever asks for the virtual one finds it lit
    comp.must("power HEADLESS-1 off");
    comp.must("virtual-output add IPAD 2420x1668@2@60 alone");
    let now = outputs(&comp);
    assert!(now.iter().any(|l| l == "IPAD 2420x1668 scale=2 at=0,0 logical=1210x834"), "{now:?}");
    assert_eq!(now.iter().filter(|l| l.ends_with(" disabled")).count(), 2, "both others are off: {now:?}");
    assert_eq!(comp.must("main"), ["IPAD"]);
    c.roundtrip();
    let names: Vec<String> = comp.connect().state.outputs.iter().map(|o| o.name.clone()).collect();
    assert_eq!(names, ["IPAD"], "the only screen programs see");
    let inside = |r: (i32, i32, i32, i32)| r.0 >= 0 && r.1 >= 0 && r.0 + r.2 <= 1210 && r.1 + r.3 <= 834;
    for w in ["test.a", "test.b"] {
        let r = settle(&comp, &mut c, if w == "test.a" { &a } else { &b }, w, BLUE).rect();
        assert!(inside(r), "{w} is on it: {r:?}");
    }
    comp.must("pointer 600 400");
    let shot = comp.screenshot("IPAD");
    assert!(shot.count((0, 0, 2420, 1668), (0, 0, 255)) > 10_000, "the windows are drawn on it");

    // Settings' file written meanwhile, and a monitor plugged in again: they stay off
    write_monitors(
        &comp.dir,
        &monitors_lua(&[r#"hl.monitor({ output = "HEADLESS-1", mode = "1720x720@60", position = "0x0", scale = 1 })"#]),
    );
    comp.must("reload");
    assert!(outputs(&comp).iter().any(|l| l.starts_with("HEADLESS-1 ") && l.ends_with(" disabled")), "{:?}", outputs(&comp));
    assert!(outputs(&comp).iter().any(|l| l.starts_with("IPAD ") && l.contains("at=0,0")));
    // asked for again (a second launch): the same, and it still knows what to bring back
    comp.must("virtual-output add IPAD 1920x1080@1.5@60 alone");
    assert_eq!(outputs(&comp).iter().filter(|l| l.ends_with(" disabled")).count(), 2);

    comp.must("virtual-output remove IPAD");
    assert_eq!(outputs(&comp), before, "every screen as it was, lit");
    let back = |app: &str| comp.window(app).unwrap().rect();
    assert!(back("test.a").0 >= 0 && back("test.a").0 < 1720 && back("test.b").0 < 1720 + 1024, "{at_a:?} {at_b:?}");
    comp.must("workspace 2");
    assert!(comp.window("test.d").is_some(), "the window of the other desktop is still there");
    c.roundtrip();
}

#[test]
fn a_virtual_screen_stays_while_no_other_is_there_to_take_the_windows() {
    let _l = limit(60, "the last screen");
    let comp = Compositor::start(&["--size", "1280x720"]);
    comp.must("virtual-output add IPAD 1210x834 alone");
    // the monitor's cable is pulled while it is off
    comp.must("remove-output HEADLESS-1");
    assert!(comp.ctl("virtual-output remove IPAD").is_err(), "programs always have a screen");
    assert_eq!(outputs(&comp).len(), 1);
    // it is plugged in again: kept off for the stream, and back with its end
    comp.must("add-output 1280x720 HEADLESS-1");
    assert!(outputs(&comp).iter().any(|l| l.starts_with("HEADLESS-1 ") && l.ends_with(" disabled")), "{:?}", outputs(&comp));
    comp.must("virtual-output remove IPAD");
    assert_eq!(outputs(&comp), ["HEADLESS-1 1280x720 scale=1 at=0,0 logical=1280x720"]);
}

#[test]
fn windows_on_a_virtual_screen_are_told_its_scale() {
    let _l = limit(60, "the scale on a virtual screen");
    let comp = Compositor::start(&["--size", "1720x720"]);
    let (mut seen, mut hidden) = (comp.connect(), comp.connect());
    let window = |c: &mut common::Client, app: &str| {
        let w = c.window(app, app);
        let _fs = c.fractional.get_fractional_scale(&w.surface, &c.qh, ());
        c.draw(&w, (400, 300), BLUE);
        c.until("its scale", |s| s.preferred_scale == Some(120));
        w
    };
    comp.must("workspace 2");
    let _h = window(&mut hidden, "test.hidden");
    comp.must("workspace 1");
    let _s = window(&mut seen, "test.seen");
    comp.must("virtual-output add IPAD 2420x1668@2@60 alone");
    let pause = || std::thread::sleep(std::time::Duration::from_millis(400));
    let mut told = |when: &str| {
        pause();
        seen.roundtrip();
        hidden.roundtrip();
        eprintln!("{when}: seen {:?}, hidden {:?}", seen.state.preferred_scale, hidden.state.preferred_scale);
        (seen.state.preferred_scale, hidden.state.preferred_scale)
    };
    let first = told("added");
    if std::env::var_os("YGGDRASIL_TEST_AGAIN").is_some() {
        comp.must("virtual-output add IPAD 2420x1668@2@60 alone");
        told("added again");
    }
    comp.must("workspace 2");
    let shown = told("the other desktop shown");
    assert_eq!(first.0, Some(240), "the window on screen draws at the new scale");
    assert_eq!(shown.1, Some(240), "the one of another desktop, once it is shown");
}

#[test]
fn a_lock_is_confirmed_without_a_frame_on_a_virtual_screen() {
    let _l = limit(60, "a lock beside a virtual screen");
    let comp = Compositor::start(&["--size", "1280x720"]);
    comp.must("virtual-output add IPAD 800x600 alone");
    comp.must("refuse-frames IPAD on");
    let mut l = comp.connect();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
    let lock = mgr.lock(&l.qh, ());
    let at = Instant::now();
    l.until("locked", |s| s.locked);
    assert!(at.elapsed() < Duration::from_millis(700), "not only when the wait for a missing screen is over: {:?}", at.elapsed());
    assert_eq!(comp.screenshot("IPAD").count((0, 0, 800, 600), (0, 0, 0)), 800 * 600, "its copies are the locked picture");
    lock.unlock_and_destroy();
    l.roundtrip();
}

/// A monitors.lua line: a screen in its place, with what else it says.
fn line(name: &str, mode: &str, at: &str, rest: &str) -> String {
    format!("hl.monitor({{ output = \"{name}\", mode = \"{mode}@60.00\", position = \"{at}\", scale = 1{rest} }})")
}

/// HEADLESS-1 at 640x360, and HEADLESS-2, 1024x768, to show a copy of it: 1024x576 of it, 96 black rows above and below.
fn a_copy(rest: &str) -> String {
    let (one, two) =
        (line("HEADLESS-1", "640x360", "0x0", ""), line("HEADLESS-2", "1024x768", "auto", &format!(", mirror = \"HEADLESS-1\"{rest}")));
    monitors_lua(&[&one, &two])
}

const EVERYWHERE: fn() -> Anchor = || Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right;

/// A window of 100x100 at 200,100 on a red ground, on the first screen.
fn red_with_a_window(comp: &Compositor, c: &mut Client) -> Window {
    let ground = c.layer_with(0, Layer::Background, "test-ground", EVERYWHERE(), (0, 0), -1, KeyboardInteractivity::None);
    c.draw_layer(&ground, RED);
    let w = c.window("test.w", "W");
    c.draw(&w, (100, 100), BLUE);
    comp.must(&format!("place {} 200 100 100 100", number_of(comp, "test.w")));
    settle(comp, c, &w, "test.w", BLUE);
    w
}

fn copy_of_the_first(renderer: &str) {
    let env = [("YGGDRASIL_COMPOSITOR_RENDERER", renderer)];
    let comp = Compositor::start_env(&["--outputs", "2", "--size", "1024x768"], &env, |dir| write_monitors(dir, &a_copy("")));
    comp.must("pointer 5 5");
    // the plain arrow, with or without a cursor theme here
    comp.must("cursor-theme NOSUCH 24");
    let lines = comp.must("outputs");
    assert_eq!(lines[0], "HEADLESS-1 640x360 scale=1 at=0,0 logical=640x360");
    assert!(lines[1].starts_with("HEADLESS-2 1024x768 ") && lines[1].ends_with(" copies=HEADLESS-1"), "{lines:?}");
    let mut c = comp.connect();
    assert_eq!(c.state.outputs.len(), 1, "no program is told of the copy");
    let w = red_with_a_window(&comp, &mut c);

    // whole and in the middle, 1.6 times as large, black above and below
    let pic = comp.screenshot("HEADLESS-2");
    assert_eq!(pic.count((0, 0, 1024, 96), (0, 0, 0)), 1024 * 96, "{renderer}: black above");
    assert_eq!(pic.count((0, 672, 1024, 96), (0, 0, 0)), 1024 * 96, "{renderer}: black below");
    assert_eq!(
        (pic.at(0, 400), pic.at(1023, 400), pic.at(500, 97), pic.at(500, 670)),
        ((255, 0, 0), (255, 0, 0), (255, 0, 0), (255, 0, 0))
    );
    // (between the window's round corners)
    assert_eq!(pic.count((323, 290, 154, 90), (0, 0, 255)), 154 * 90, "{renderer}: the window from 320,256 to 480,416");
    assert_eq!((pic.at(316, 330).2, pic.at(484, 330).2), (0, 0), "{renderer}: nothing of it beside, its shadow apart");

    // what changes is changed there too, by itself (a screenshot draws every screen), and nothing is drawn once nothing does
    nothing_is_old(&comp, "the copy at rest");
    let drawn = counts(&comp, "HEADLESS-2").1;
    c.draw(&w, (100, 100), YELLOW);
    comp.wait(5, "the copy drawn", |c| counts(c, "HEADLESS-2").1 > drawn);
    nothing_is_old(&comp, "the copy");
    comp.wait(5, "the new colour on the copy", |c| c.screenshot("HEADLESS-2").at(400, 330) == (255, 255, 0));
    let drawn = |comp: &Compositor| comp.must("frames")[0].clone();
    comp.wait(5, "rest", |c| {
        let before = drawn(c);
        std::thread::sleep(Duration::from_millis(300));
        drawn(c) == before
    });

    // the pointer is in it, where it is on the screen it copies, and leaves nothing behind
    comp.must("pointer 100 200");
    let near = |pic: &Picture, x: i32, y: i32| 40 * 40 - pic.count((x, y, 40, 40), (255, 0, 0));
    comp.wait(5, "the pointer on the copy", |c| near(&c.screenshot("HEADLESS-2"), 160, 416) > 50);
    comp.must("pointer 500 300");
    comp.wait(5, "the pointer gone from there", |c| near(&c.screenshot("HEADLESS-2"), 160, 416) == 0);

    // turned, it shows the picture turned: 432 wide of 1024, black beside it (the pointer, in the picture, has black in it too)
    write_monitors(&comp.dir, &a_copy(", transform = 1"));
    comp.must("reload");
    let pic = comp.screenshot("HEADLESS-2");
    for (bar, x) in [("left", 0), ("right", 728)] {
        assert_eq!(pic.count((x, 0, 296, 768), (0, 0, 0)), 296 * 768, "{renderer}: black at the {bar}");
    }
    assert_eq!((pic.at(297, 20), pic.at(726, 740)), ((255, 0, 0), (255, 0, 0)), "{renderer}: the picture between them");
}

#[test]
fn a_screen_shows_a_copy_of_another() {
    let _l = limit(90, "a screen that copies another");
    copy_of_the_first("pixman");
}

#[test]
fn a_copy_is_the_same_with_opengl() {
    if !smithay::backend::egl::EGLDevice::enumerate().is_ok_and(|mut all| all.any(|d| d.is_software())) {
        eprintln!("no software EGL device (Mesa): skipped");
        return;
    }
    let _l = limit(90, "a copy drawn with OpenGL ES");
    copy_of_the_first("gles");
}

#[test]
fn a_copy_is_a_screen_of_its_own_while_the_one_it_copies_is_gone() {
    let _l = limit(60, "a copy whose source goes and comes");
    let comp = Compositor::start_with(&["--outputs", "2", "--size", "1024x768"], |dir| {
        write_monitors(dir, &monitors_lua(&[&line("HEADLESS-1", "640x360", "0x0", ""), &line("HEADLESS-2", "1024x768", "640x0", "")]))
    });
    let mut c = comp.connect();
    comp.must("pointer 1200 300");
    let w = c.window("test.w", "W");
    c.draw(&w, (100, 100), BLUE);
    assert!(comp.window("test.w").unwrap().rect().0 >= 640, "on the second screen");

    // made a copy, as Settings does it: its window goes to the screen that stays, its wl_output goes
    let d = desk(&comp);
    write_monitors(&comp.dir, &a_copy(", vrr = 1"));
    d.reload().unwrap();
    assert!(comp.must("outputs")[1].ends_with(" copies=HEADLESS-1 vrr=always"), "{:?}", comp.must("outputs"));
    let (x, y, ..) = comp.window("test.w").unwrap().rect();
    assert!((0..640).contains(&x) && (0..360).contains(&y), "at {x},{y}");
    assert_eq!(comp.connect().state.outputs.len(), 1);
    let all = d.screens_all();
    assert_eq!((all[1].disabled, all[1].copy_of.as_deref(), all[0].copy_of.as_deref()), (true, Some("HEADLESS-1"), None));
    assert_eq!(d.screens().len(), 1, "no part of the desktop");
    assert!(comp.ctl("remove-output HEADLESS-1").is_ok(), "the screen it copies may go: this one is there");

    // the screen it copied went: it is the desktop, with the window
    assert_eq!(comp.must("outputs"), ["HEADLESS-2 1024x768 scale=1 at=0,0 logical=1024x768 vrr=always"]);
    c.roundtrip();
    assert_eq!(comp.connect().state.outputs.len(), 1);
    assert!(comp.window("test.w").is_some());
    // and it is a copy again as soon as that one is back
    comp.must("add-output 1024x768 HEADLESS-1");
    let lines = comp.must("outputs");
    assert!(lines.iter().any(|l| l.starts_with("HEADLESS-2 ") && l.contains(" copies=HEADLESS-1")), "{lines:?}");

    // that one switched off, nothing or itself to copy, a copy of a copy: a screen of its own each time
    let two = |rest: &str| line("HEADLESS-2", "1024x768", "auto", rest);
    for (one, two) in [
        ("hl.monitor({ output = \"HEADLESS-1\", disabled = true })".to_string(), two(", mirror = \"HEADLESS-1\"")),
        (line("HEADLESS-1", "640x360", "0x0", ""), two(", mirror = \"DP-9\"")),
        (line("HEADLESS-1", "640x360", "0x0", ""), two(", mirror = \"HEADLESS-2\"")),
        (line("HEADLESS-1", "640x360", "0x0", ", mirror = \"HEADLESS-2\""), two(", mirror = \"HEADLESS-1\"")),
    ] {
        write_monitors(&comp.dir, &monitors_lua(&[&one, &two]));
        d.reload().unwrap();
        let lines = comp.must("outputs");
        assert!(lines.iter().any(|l| l.starts_with("HEADLESS-2 ") && !l.contains("copies") && !l.contains("disabled")), "{lines:?}");
    }
}

#[test]
fn a_copy_shows_the_lock_before_it_is_confirmed_and_goes_dark_with_its_screen() {
    let _l = limit(60, "a lock beside a copy");
    let comp = Compositor::start_with(&["--outputs", "2", "--size", "1024x768"], |dir| write_monitors(dir, &a_copy("")));
    let mut c = comp.connect();
    red_with_a_window(&comp, &mut c);
    comp.wait(5, "the desktop on the copy", |c| c.screenshot("HEADLESS-2").at(100, 400) == (255, 0, 0));

    // dark with the screen it copies
    let off = |on: &str| comp.must(&format!("power HEADLESS-1 {on}"));
    off("off");
    comp.wait(5, "the copy dark", |c| c.screenshot("HEADLESS-2").count((0, 0, 1024, 768), (0, 0, 0)) == 1024 * 768);
    assert!(comp.must("outputs")[1].contains(" power=off"), "{:?}", comp.must("outputs"));
    off("on");
    comp.wait(5, "the copy lit", |c| c.screenshot("HEADLESS-2").at(100, 400) == (255, 0, 0));

    // its frames are refused: it goes on showing the desktop, so the lock is not confirmed
    comp.must("refuse-frames HEADLESS-2 on");
    let mut l = comp.connect();
    let mgr: ExtSessionLockManagerV1 = l.globals.bind(&l.qh, 1..=1, ()).unwrap();
    let lock = mgr.lock(&l.qh, ());
    let at = Instant::now();
    while at.elapsed() < Duration::from_millis(400) {
        l.roundtrip();
        assert!(!l.state.locked, "confirmed while the copy shows the desktop");
        std::thread::sleep(Duration::from_millis(20));
    }
    comp.must("refuse-frames HEADLESS-2 off");
    l.until("locked", |s| s.locked);
    assert_eq!(comp.screenshot("HEADLESS-2").count((0, 0, 1024, 768), (255, 0, 0)), 0, "nothing of the desktop");
    lock.unlock_and_destroy();
    l.roundtrip();
}
