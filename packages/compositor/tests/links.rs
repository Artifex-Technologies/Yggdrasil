//! Screens whose link goes and comes back (src/outputs.rs, `connectors_changed`), on the headless backend, whose pretend
//! connectors go through the same code as a GPU's: the last screen is kept for as long as its link is gone and is the same one
//! when it is back; another monitor, on its connector or on another one, takes its place with everything on it, and nothing is
//! left of the first. Each unlocked and locked. A link that bounces is in tests/outputs.rs, screens while a lock waits for its
//! answer in tests/lock.rs.

mod common;

use std::time::Duration;

use common::*;
use wayland_client::protocol::wl_output::WlOutput;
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
        c.until("the maximized size", |s| s.wins[0].size == (size.0 - 18, size.1 - 32 - 18));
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
        assert_eq!(given.0, w - 18, "{when}: the maximized window fits it");
        match self.locker.is_some() {
            true => self.shows_the_lock(name, size, when),
            false => self.shows_the_session(name, size, when),
        }
    }

    fn shows_the_session(&mut self, name: &str, (w, h): (i32, i32), when: &str) {
        assert_eq!(self.comp.must("lock"), ["unlocked"]);
        // a wallpaper put up now is on it
        let mut p = self.comp.connect();
        let wall = p.layer_with(0, Layer::Background, "test-wallpaper", Anchor::all(), (0, 0), -1, KeyboardInteractivity::None);
        p.draw_layer(&wall, YELLOW);
        let pic = self.comp.screenshot(name);
        assert_eq!((pic.w as i32, pic.h as i32), (w, h), "{when}");
        assert!(pic.count((0, 32, w, h), RGB_YELLOW) > 0, "{when}: the wallpaper shows");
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
