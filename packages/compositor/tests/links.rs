//! Screens whose link goes and comes back (src/outputs.rs, `connectors_changed`), on the headless backend, whose pretend
//! connectors go through the same code as a GPU's: the last screen is kept for as long as its link is gone and is the same one
//! when it is back; another monitor, on its connector or on another one, takes its place with everything on it, and nothing is
//! left of the first. Each unlocked and locked. A link that bounces is in tests/outputs.rs, screens while a lock waits for its
//! answer in tests/lock.rs.

mod common;

use std::time::Duration;

use common::*;
use wayland_client::{protocol::wl_output::WlOutput, Proxy};
use wayland_protocols_wlr::output_management::v1::client::zwlr_output_manager_v1::ZwlrOutputManagerV1;

const RED: u32 = 0xffff0000;
const BLUE: u32 = 0xff0000ff;
const GREEN: u32 = 0xff00ff00;
const YELLOW: u32 = 0xffffff00;
const RGB_RED: (u8, u8, u8) = (255, 0, 0);
const RGB_BLUE: (u8, u8, u8) = (0, 0, 255);
const RGB_GREEN: (u8, u8, u8) = (0, 255, 0);
const RGB_YELLOW: (u8, u8, u8) = (255, 255, 0);

/// Longer than a screen whose link went is kept for when another one is on (UNPLUG_GRACE, 2 s).
const LONG_GONE: Duration = Duration::from_millis(2600);

/// A session with a bar, a maximized window and a small one on its only screen, and a program that lists the screens; locked, a
/// locker over it.
struct World {
    comp: Compositor,
    c: Client,
    bar: LayerSurf,
    lister: Client,
    /// the locker, and the screens (their numbers in the registry) it has covered
    locker: Option<(Locker, Vec<u32>)>,
}

/// The screens a program is told of now: their numbers in the registry.
fn told(c: &Client) -> Vec<u32> {
    c.globals.contents().clone_list().iter().filter(|g| g.interface == "wl_output").map(|g| g.name).collect()
}

impl World {
    /// `name`: the screen there is, `size` its size.
    fn new(comp: Compositor, name: &str, size: (i32, i32), locked: bool) -> World {
        let mut c = comp.connect();
        let _ = c.input();
        let anchor = Anchor::Top | Anchor::Left | Anchor::Right;
        let bar = c.layer_with(0, Layer::Top, "test-bar", anchor, (0, 32), 32, KeyboardInteractivity::None);
        c.draw_layer(&bar, GREEN);
        let big = c.window("test.big", "Big");
        c.draw(&big, (300, 200), BLUE);
        comp.must("key super+up");
        c.until("the maximized size", |s| s.wins[0].size == (size.0, size.1 - 32));
        c.draw(&big, (0, 0), BLUE);
        let small = c.window("test.small", "Small");
        c.draw(&small, (200, 150), BLUE);
        let mut lister = comp.connect();
        let _: ZwlrOutputManagerV1 = lister.globals.bind(&lister.qh, 4..=4, ()).expect("wlr-output-management");
        lister.until("the screens listed", |s| s.mgmt.dones >= 1);
        let locker = locked.then(|| {
            let mut l = Locker::ask(&comp);
            let _ = l.c.input();
            l.until_told();
            l.draw(0, RED);
            let covered = told(&l.c);
            (l, covered)
        });
        let mut w = World { comp, c, bar, lister, locker };
        w.is_on(name, size, "at the start");
        w
    }

    /// `name` is the only screen, in every list there is and in the pointer's way, with all of the session on it, or the lock.
    fn is_on(&mut self, name: &str, size: (i32, i32), when: &str) {
        let World { comp, c, lister, .. } = self;
        let (w, h) = size;
        assert_eq!(comp.must("outputs"), [format!("{name} {w}x{h} scale=1 at=0,0 logical={w}x{h}")], "{when}: the layout");
        let all = comp.must("screens all");
        let screens = all.iter().enumerate().filter_map(|(i, l)| yggdrasil_wm::own::parse_screen(i, l, None));
        assert_eq!(screens.map(|s| s.name).collect::<Vec<_>>(), [name], "{when}: the tools' list");
        assert_eq!(comp.must("main"), [name], "{when}");
        // a program that starts now is told of it alone, and one that was there before too
        let fresh = comp.connect();
        assert_eq!(fresh.state.outputs.iter().map(|o| (o.name.as_str(), o.mode)).collect::<Vec<_>>(), [(name, size)], "{when}");
        c.roundtrip();
        assert_eq!(told(c), told(&fresh), "{when}: a program that was there before");
        // Settings' list
        lister.roundtrip();
        let m = &lister.state.mgmt;
        let heads: Vec<_> = m.heads.iter().filter(|h| !h.finished).map(|h| (h.name.as_str(), h.enabled)).collect();
        assert_eq!(heads, [(name, true)], "{when}: Settings' list");
        assert_eq!(m.current_size(name), Some(size), "{when}: Settings' list");
        // the pointer ends at its edges
        comp.must("pointer 10 10");
        comp.must("pointer-move 9000 9000");
        assert_eq!(comp.must("cursor"), [format!("{} {}", w - 1, h - 1)], "{when}: the pointer's way");
        // the windows are on it, the maximized one in its free room
        for app in ["test.big", "test.small"] {
            let r = comp.window(app).unwrap().rect();
            assert!(r.0 >= 0 && r.1 >= 0 && r.0 + r.2 <= w && r.1 + r.3 <= h, "{when}: {app} on the screen: {r:?}");
        }
        let given = c.state.wins[0].size;
        assert_eq!(given.0, w, "{when}: the maximized window fits it");
        match self.locker.is_some() {
            true => self.shows_the_lock(name, size, when),
            false => self.shows_the_session(name, size, when),
        }
    }

    fn shows_the_session(&mut self, name: &str, (w, h): (i32, i32), when: &str) {
        assert_eq!(self.comp.must("lock"), ["unlocked"]);
        // a strip put up now along the lower edge is on it, over the maximized window
        let mut p = self.comp.connect();
        let low = Anchor::Bottom | Anchor::Left | Anchor::Right;
        let strip = p.layer_with(0, Layer::Top, "test-strip", low, (0, 8), -1, KeyboardInteractivity::None);
        p.draw_layer(&strip, YELLOW);
        let pic = self.comp.screenshot(name);
        assert_eq!((pic.w as i32, pic.h as i32), (w, h), "{when}");
        assert_eq!(pic.count((0, h - 8, w, h), RGB_YELLOW), pic.w * 8, "{when}: the strip shows");
        assert!(pic.count((0, 0, w, h), RGB_BLUE) > 200 * 100, "{when}: the windows show");
    }

    fn shows_the_lock(&mut self, name: &str, (w, h): (i32, i32), when: &str) {
        let (l, covered) = self.locker.as_mut().unwrap();
        l.c.roundtrip();
        let all = (0, 0, w, h);
        let new: Vec<u32> = told(&l.c).into_iter().filter(|n| !covered.contains(n)).collect();
        for n in new {
            let pic = self.comp.screenshot(name);
            assert_eq!(pic.count(all, (0, 0, 0)), pic.w * pic.h, "{when}: black until the lock screen covers it");
            let o: WlOutput = l.c.globals.registry().bind(n, 4, &l.c.qh, 0);
            l.cover(&o);
            let i = l.surfaces.len() - 1;
            l.draw(i, RED);
            covered.push(n);
        }
        assert_eq!(self.comp.must("lock"), ["locked".to_string(), format!("{name}\t{w}x{h}")], "{when}");
        let pic = self.comp.screenshot(name);
        assert_eq!(pic.count(all, RGB_RED), pic.w * pic.h, "{when}: the lock, all over it");
        assert_eq!(self.comp.focus(), format!("lock\t{name}"), "{when}");
        let heard = l.c.state.keys.len();
        self.comp.must("type a");
        l.c.roundtrip();
        assert_eq!(l.c.state.keys.len(), heard + 1, "{when}: the lock screen has the keyboard");
    }

    /// The lock screen gives up what it has on screens that are gone, as ours does: one that is switched off and on again is the
    /// same to the compositor, which takes one lock surface for it.
    fn locker_lets_go_of_gone_screens(&mut self) {
        let Some((l, covered)) = self.locker.as_mut() else { return };
        l.c.roundtrip();
        let there = told(&l.c);
        for ((surface, role), _) in l.surfaces.iter().zip(covered.iter()).filter(|(x, n)| x.1.is_alive() && !there.contains(n)) {
            role.destroy();
            surface.destroy();
        }
    }

    /// The bar is still there and drawn (its screen never went).
    fn keeps_its_bar(&mut self, name: &str, when: &str) {
        self.c.roundtrip();
        assert!(!self.c.state.layer_closed, "{when}: the bar was never told its screen went");
        if self.locker.is_none() {
            let pic = self.comp.screenshot(name);
            assert_eq!(pic.count((0, 0, pic.w as i32, 32), RGB_GREEN), pic.w * 32, "{when}: the bar");
        }
    }

    fn end(mut self) {
        if let Some((l, _)) = self.locker.take() {
            l.unlock(&self.comp);
            assert!(self.comp.focus().starts_with("window\ttest."), "{}", self.comp.focus());
        }
    }
}

/// The only screen, with its link gone for longer than a screen is kept when another one is on.
fn long_gone(comp: &Compositor, name: &str) {
    comp.must(&format!("unplug {name}"));
    std::thread::sleep(LONG_GONE);
}

/// The only screen's link comes back after a while with the same monitor: it is the same screen, with its bar, its windows and its
/// lock surface, and nothing was told of it. Twice.
fn back_with_the_same_monitor(locked: bool) {
    let size = (800, 600);
    let mut w = World::new(Compositor::start(&["--size", "800x600"]), "HEADLESS-1", size, locked);
    let there = told(&w.c);
    for n in ["the first time", "the second time"] {
        long_gone(&w.comp, "HEADLESS-1");
        w.comp.must("replug HEADLESS-1");
        w.is_on("HEADLESS-1", size, n);
        w.keeps_its_bar("HEADLESS-1", n);
        assert_eq!(told(&w.c), there, "{n}: the same wl_output");
        assert_eq!(w.lister.state.mgmt.heads.len(), 1, "{n}: and the same screen in Settings' list");
    }
    w.end();
}

#[test]
fn the_only_screen_comes_back_as_it_was() {
    let _l = limit(60, "the only screen back");
    back_with_the_same_monitor(false);
}

#[test]
fn the_only_screen_comes_back_as_it_was_while_locked() {
    let _l = limit(60, "the only screen back while locked");
    back_with_the_same_monitor(true);
}

/// Another monitor on the connector of the only screen: a screen of its own under the same name, with everything that was on the
/// first. After the grace, and before it is over; then the first monitor again, which is another one to it.
fn another_monitor_on_the_connector(locked: bool) {
    let mut w = World::new(Compositor::start(&["--size", "800x600"]), "HEADLESS-1", (800, 600), locked);
    long_gone(&w.comp, "HEADLESS-1");
    let mut there = told(&w.c);
    for (spec, size, n) in
        [("1024x768", (1024, 768), "after the grace"), ("1280x800", (1280, 800), "within it"), ("900x700", (900, 700), "again")]
    {
        w.comp.must(&format!("replug HEADLESS-1 {spec}"));
        w.is_on("HEADLESS-1", size, n);
        let now = told(&w.c);
        assert!(now.len() == 1 && now != there, "{n}: a wl_output of its own: {now:?}, after {there:?}");
        there = now;
        assert!(w.c.state.layer_closed, "{n}: the first one's bar was closed");
        w.comp.must("unplug HEADLESS-1");
        if n == "within it" {
            std::thread::sleep(LONG_GONE);
        }
    }
    // the last one again: the same screen as before
    w.comp.must("replug HEADLESS-1");
    w.is_on("HEADLESS-1", (900, 700), "the same monitor");
    assert_eq!(told(&w.c), there);
    // and nothing is left that goes off later
    std::thread::sleep(LONG_GONE);
    w.is_on("HEADLESS-1", (900, 700), "a while later");
    w.end();
}

#[test]
fn another_monitor_on_the_same_connector_takes_the_only_screens_place() {
    let _l = limit(60, "another monitor on the connector");
    another_monitor_on_the_connector(false);
}

#[test]
fn another_monitor_on_the_same_connector_takes_the_only_screens_place_while_locked() {
    let _l = limit(60, "another monitor on the connector while locked");
    another_monitor_on_the_connector(true);
}

/// A monitor on another connector while the only screen's link is gone: the first goes at once, and everything on it moves. Twice,
/// and then the first monitor beside the second one, as a screen of its own.
fn a_monitor_on_another_connector(locked: bool) {
    let mut w = World::new(Compositor::start(&["--size", "800x600"]), "HEADLESS-1", (800, 600), locked);
    long_gone(&w.comp, "HEADLESS-1");
    w.comp.must("add-output 1024x768 DP-2");
    w.is_on("DP-2", (1024, 768), "the first time");
    long_gone(&w.comp, "DP-2");
    w.comp.must("replug HEADLESS-1");
    w.is_on("HEADLESS-1", (800, 600), "the second time");
    w.comp.must("replug DP-2");
    let names: Vec<String> = w.comp.must("outputs").iter().map(|l| l.split(' ').next().unwrap().to_string()).collect();
    assert_eq!(names, ["HEADLESS-1", "DP-2"], "both are there: two screens");
    w.comp.must("unplug DP-2");
    w.comp.wait(5, "the second one gone after its grace", |c| c.must("outputs").len() == 1);
    w.is_on("HEADLESS-1", (800, 600), "alone again");
    w.end();
}

#[test]
fn a_monitor_on_another_connector_takes_the_only_screens_place() {
    let _l = limit(60, "a monitor on another connector");
    a_monitor_on_another_connector(false);
}

#[test]
fn a_monitor_on_another_connector_takes_the_only_screens_place_while_locked() {
    let _l = limit(60, "a monitor on another connector while locked");
    a_monitor_on_another_connector(true);
}

/// A laptop put on its dock with the lid closed, its own screen the only one until the monitor is set up, and taken off again,
/// twice; then the lid open. Never a screen that is not there.
fn docked_with_the_lid_closed(locked: bool) {
    let comp = Compositor::start(&["--size", "800x600"]);
    comp.must("add-output 1280x800 eDP-1");
    comp.must("remove-output HEADLESS-1");
    let panel = (1280, 800);
    let mut w = World::new(comp, "eDP-1", panel, locked);
    w.comp.must("lid closed");
    w.is_on("eDP-1", panel, "the lid closed with no other screen");
    w.comp.must("add-output 1920x1080 HDMI-A-1");
    for n in ["the first time", "the second time"] {
        w.is_on("HDMI-A-1", (1920, 1080), &format!("docked {n}"));
        w.comp.must("unplug HDMI-A-1");
        w.comp.wait(5, "the monitor gone after its grace", |c| c.must("outputs").len() == 1);
        w.is_on("eDP-1", panel, &format!("undocked {n}"));
        w.comp.must("replug HDMI-A-1");
    }
    w.is_on("HDMI-A-1", (1920, 1080), "docked again");
    // the lid opened as the monitor goes: its own screen is there before the other is given up
    w.comp.must("unplug HDMI-A-1");
    w.comp.must("lid open");
    std::thread::sleep(LONG_GONE);
    w.is_on("eDP-1", panel, "the lid open");
    w.end();
}

#[test]
fn a_laptop_docked_with_the_lid_closed_has_one_screen_at_a_time() {
    let _l = limit(60, "docked with the lid closed");
    docked_with_the_lid_closed(false);
}

#[test]
fn a_laptop_docked_with_the_lid_closed_has_one_screen_at_a_time_while_locked() {
    let _l = limit(60, "docked with the lid closed while locked");
    docked_with_the_lid_closed(true);
}

/// Two monitors that both sleep through the night: in the morning there are two screens again, whichever comes back first, and
/// nothing is added night after night.
#[test]
fn two_monitors_are_two_screens_after_every_night() {
    let _l = limit(90, "two monitors overnight");
    let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
    let names = |comp: &Compositor| -> Vec<String> {
        let mut v: Vec<String> = comp.must("outputs").iter().map(|l| l.split(' ').next().unwrap().to_string()).collect();
        v.sort();
        v
    };
    for (n, back) in [["HEADLESS-1", "HEADLESS-2"], ["HEADLESS-2", "HEADLESS-1"], ["HEADLESS-1", "HEADLESS-2"]].iter().enumerate() {
        comp.must("unplug HEADLESS-1");
        comp.must("unplug HEADLESS-2");
        std::thread::sleep(LONG_GONE);
        assert_eq!(names(&comp).len(), 1, "night {n}: the last one stays");
        for name in back {
            comp.must(&format!("replug {name}"));
        }
        assert_eq!(names(&comp), ["HEADLESS-1", "HEADLESS-2"], "the morning after night {n}");
        let mut p = comp.connect();
        assert_eq!(p.state.outputs.len(), 2, "the morning after night {n}: a program is told of both");
        for (i, name) in p.state.outputs.iter().map(|o| o.name.clone()).collect::<Vec<_>>().into_iter().enumerate() {
            let s = p.layer_with(i, Layer::Background, "test-wallpaper", Anchor::all(), (0, 0), -1, KeyboardInteractivity::None);
            p.draw_layer(&s, YELLOW);
            let pic = comp.screenshot(&name);
            assert_eq!(pic.count((0, 0, pic.w as i32, pic.h as i32), RGB_YELLOW), pic.w * pic.h, "{name}, night {n}");
        }
    }
}

/// A monitor whose EDID cannot be read counts as the one that was there: the same screen, at a mode this one has, with the bar and
/// the windows on it fitted to that.
#[test]
fn a_monitor_that_does_not_say_which_it_is_counts_as_the_one_before() {
    let _l = limit(60, "an unreadable EDID");
    let mut w = World::new(Compositor::start(&["--size", "800x600"]), "HEADLESS-1", (800, 600), false);
    let there = told(&w.c);
    long_gone(&w.comp, "HEADLESS-1");
    w.comp.must("replug HEADLESS-1 1024x768 unreadable");
    w.is_on("HEADLESS-1", (1024, 768), "at its own mode");
    assert_eq!(told(&w.c), there, "the same wl_output");
    assert_eq!(w.c.state.layer_configures[&w.bar.index].last(), Some(&(1024, 32)), "the bar is told the screen's width now");
    w.c.draw_layer(&w.bar, GREEN);
    w.keeps_its_bar("HEADLESS-1", "drawn again");
    w.end();
}

/// Settings > Displays has the screen `name` off.
fn off_in_settings(comp: &Compositor, name: &str) {
    let text = format!("hl.monitor({{ output = \"{name}\", disabled = true }})\n");
    std::fs::write(comp.dir.join("home/.config/yggdrasil/monitors.lua"), text).unwrap();
    comp.must("reload");
}

/// What Settings lists: each screen, and whether it is on.
fn listed(comp: &Compositor) -> Vec<(String, bool)> {
    let line = |l: &String| (l.split(' ').next().unwrap().to_string(), !l.ends_with(" disabled"));
    comp.must("outputs").iter().map(line).collect()
}

/// The only screen that is on loses its link, and `other`, which Settings has off, is there: it is on until the first is back.
/// `came`: it is plugged in only then; otherwise it was there all the time (a laptop's own screen).
fn a_screen_that_is_off_stands_in(other: &str, came: bool, locked: bool) {
    let (first, small) = ((800, 600), (1280, 800));
    let mut w = World::new(Compositor::start(&["--size", "800x600"]), "HEADLESS-1", first, locked);
    off_in_settings(&w.comp, other);
    let plug = format!("add-output 1280x800 {other}");
    if !came {
        w.comp.must(&plug);
    }
    for n in ["the first time", "the second time"] {
        w.comp.must("unplug HEADLESS-1");
        // a link that is gone for a moment only switches nothing on
        std::thread::sleep(Duration::from_millis(1000));
        assert!(!listed(&w.comp).contains(&(other.into(), true)), "{n}: not at once");
        if came {
            std::thread::sleep(LONG_GONE - Duration::from_millis(1000));
            w.comp.must(if n == "the first time" { &plug } else { "replug DP-2" });
        }
        w.comp.wait(6, "the other screen on", |c| listed(c) == [(other.to_string(), true)]);
        w.locker_lets_go_of_gone_screens();
        w.is_on(other, small, n);
        w.comp.must("replug HEADLESS-1");
        w.locker_lets_go_of_gone_screens();
        let mut both = listed(&w.comp);
        both.sort();
        let mut set = [(other.to_string(), false), ("HEADLESS-1".to_string(), true)];
        set.sort();
        assert_eq!(both, set, "{n}: as Settings has them");
        if came {
            w.comp.must("unplug DP-2");
            w.comp.wait(5, "the other one gone", |c| c.must("outputs").len() == 1);
            w.is_on("HEADLESS-1", first, n);
        }
    }
    w.end();
}

#[test]
fn a_laptop_taken_from_its_dock_uses_its_own_screen_that_was_off() {
    let _l = limit(60, "the laptop's own screen stands in");
    a_screen_that_is_off_stands_in("eDP-1", false, false);
}

#[test]
fn a_laptop_taken_from_its_dock_uses_its_own_screen_that_was_off_while_locked() {
    let _l = limit(60, "the laptop's own screen stands in while locked");
    a_screen_that_is_off_stands_in("eDP-1", false, true);
}

#[test]
fn a_screen_that_is_off_and_plugged_in_when_no_other_is_there_goes_on() {
    let _l = limit(60, "a screen plugged in stands in");
    a_screen_that_is_off_stands_in("DP-2", true, false);
}

#[test]
fn a_screen_that_is_off_and_plugged_in_when_no_other_is_there_goes_on_while_locked() {
    let _l = limit(60, "a screen plugged in stands in while locked");
    a_screen_that_is_off_stands_in("DP-2", true, true);
}

/// Two monitors at a desk, the second one off in Settings: when the first drops its link in its sleep, the second stays dark.
#[test]
fn a_second_monitor_that_is_off_stays_off_while_the_first_one_sleeps() {
    let _l = limit(60, "the second monitor stays off");
    let comp = Compositor::start(&["--size", "800x600"]);
    comp.must("add-output 1024x768 DP-2");
    off_in_settings(&comp, "DP-2");
    let both = [("HEADLESS-1".to_string(), true), ("DP-2".to_string(), false)];
    assert_eq!(listed(&comp), both);
    comp.must("unplug HEADLESS-1");
    std::thread::sleep(LONG_GONE + LONG_GONE);
    assert_eq!(listed(&comp), both);
    comp.must("replug HEADLESS-1");
    assert_eq!(listed(&comp), both);
}

/// The laptop's own screen is off in Settings. It is on while it is the only one, also from the start, and goes off as a monitor
/// comes, unless Settings has it on by then.
#[test]
fn a_screen_that_stands_in_goes_off_again_unless_settings_switched_it_on() {
    let _l = limit(60, "a screen that stands in");
    let comp = Compositor::start(&["--size", "800x600"]);
    off_in_settings(&comp, "eDP-1");
    let is = |what: &str, expected: &[(&str, bool)]| {
        let expected: Vec<(String, bool)> = expected.iter().map(|(n, on)| (n.to_string(), *on)).collect();
        comp.wait(6, what, |c| listed(c) == expected);
    };
    comp.must("add-output 1280x800 eDP-1");
    is("off beside a monitor", &[("eDP-1", false), ("HEADLESS-1", true)]);
    comp.must("unplug HEADLESS-1");
    is("on alone", &[("eDP-1", true)]);
    comp.must("add-output 1024x768 DP-2");
    is("off as another one comes", &[("eDP-1", false), ("DP-2", true)]);
    comp.must("unplug DP-2");
    is("on alone again", &[("eDP-1", true)]);
    std::fs::write(comp.dir.join("home/.config/yggdrasil/monitors.lua"), "").unwrap();
    comp.must("reload");
    comp.must("replug DP-2");
    is("both on, as Settings has them now", &[("eDP-1", true), ("DP-2", true)]);
}
