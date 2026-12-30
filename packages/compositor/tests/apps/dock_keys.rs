//! The dock and the bar with the keyboard alone (Win + B, YGG-28).

use super::*;

impl Dock {
    fn keyboard_to(&mut self, on: &str) {
        let end = Instant::now() + Duration::from_secs(LONG);
        while !self.d.comp.focus().contains(on) {
            assert!(
                self.d.p.running() && Instant::now() < end,
                "the keyboard on {on}: it is on {:?}\n{}",
                self.d.comp.focus(),
                self.d.p.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        self.d.at_rest();
    }

    fn key(&mut self, key: &str) {
        self.d.comp.must(&format!("key {key}"));
        self.d.at_rest();
    }

    /// The app whose icon has the ring: the accent is on the icon's left and right, where the dock is one colour otherwise.
    fn ringed(&self) -> Option<usize> {
        let (pic, screen) = (self.picture(), self.screen());
        let accent = |x: i32, y: i32| {
            let (r, g, b) = pic.at((x - screen.0) as usize, (y - screen.1) as usize);
            r.max(g).max(b) - r.min(g).min(b) > 60
        };
        let beside = |i: &Icon| {
            let (y, right) = (i.middle().1, i.at.0 + i.size.0);
            (1..10).any(|d| accent(i.at.0 - d, y)) && (0..9).any(|d| accent(right + d, y))
        };
        self.icons().iter().find(|i| beside(i)).map(|i| i.app)
    }
}

#[test]
fn the_dock_and_the_bar_with_the_keyboard_alone() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "the dock by keyboard");
    let mut t = Dock::start(LAPTOP, &panel, 3, "");
    t.ctl("pointer", (640, 300));
    let _open = [t.open(0), t.open(1), t.open(2)];
    t.wait_order("the dock", &[0, 1, 2]);
    t.keyboard_to(&id(2));
    assert_eq!(t.ringed(), None, "no ring before it was asked for");

    // the first app, along the dock, and Enter goes to its window
    t.d.call(&["Keyboard"]);
    t.keyboard_to("yggdrasil-dock");
    keep_shot(&t.picture(), "dock-keys");
    assert_eq!(t.ringed(), Some(0));
    // (its name stands beside it, as for the pointer)
    let name = |t: &Dock| layer(&t.d.comp.layers(), "yggdrasil-dock-name").filter(|l| l.size.0 > 0).map(|l| l.at.0 + l.size.0 / 2);
    let beside = |t: &Dock, app: usize| name(t).is_some_and(|x| (x - t.icon(app).middle().0).abs() <= 1);
    assert!(beside(&t, 0), "{:?}", name(&t));
    t.key("Right");
    assert_eq!(t.ringed(), Some(1));
    assert!(beside(&t, 1), "{:?}", name(&t));
    t.key("Return");
    t.keyboard_to(&id(1));
    assert_eq!(t.ringed(), None, "the ring goes with the keyboard");
    assert_eq!(name(&t), None, "and the name");

    // Escape gives the keyboard back to the window that had it
    t.d.call(&["Keyboard"]);
    t.keyboard_to("yggdrasil-dock");
    t.key("Escape");
    t.keyboard_to(&id(1));

    // Shift + F10 (or the Menu key): the app's menu, which has the keyboard; Escape closes it
    t.d.call(&["Keyboard"]);
    t.keyboard_to("yggdrasil-dock");
    t.key("shift+F10");
    t.wait_popup("its menu", true);
    t.keyboard_to("yggdrasil-popup");
    let before = t.picture();
    t.key("Down");
    let now = t.picture();
    assert!((0..now.h).any(|y| (0..now.w).any(|x| now.at(x, y) != before.at(x, y))), "the keys go along the menu");
    t.key("Escape");
    t.wait_popup("its menu closed", false);
    t.keyboard_to(&id(1));

    // again, or Tab at the end: on to the bar, and round to the dock
    t.d.call(&["Keyboard"]);
    t.keyboard_to("yggdrasil-dock");
    t.key("End");
    t.key("Tab");
    t.keyboard_to("yggdrasil-panel");
    keep_shot(&t.picture(), "bar-keys");
    t.d.call(&["Keyboard"]);
    t.keyboard_to("yggdrasil-dock");
    assert_eq!(t.ringed(), Some(0));
    // a click on a window takes the keyboard, and the ring goes
    t.d.comp.must("click");
    t.keyboard_to("window");
    assert_eq!(t.ringed(), None);

    // on the bar Enter opens what a click opens: the start menu at its start
    t.d.call(&["Keyboard"]);
    t.keyboard_to("yggdrasil-dock");
    t.d.call(&["Keyboard"]);
    t.keyboard_to("yggdrasil-panel");
    t.key("Return");
    t.wait_popup("the start menu", true);
    t.keyboard_to("yggdrasil-popup");
    t.key("Escape");
    t.wait_popup("the start menu closed", false);
}

/// A dock that hides comes out for the keyboard, stays while it is there, and goes after it.
#[test]
fn a_hidden_dock_comes_out_for_the_keyboard() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(150, "the hidden dock by keyboard");
    let mut t = Dock::start(LAPTOP, &panel, 3, "");
    t.ctl("pointer", (640, 300));
    let _open = t.open(0);
    t.keyboard_to(&id(0));
    let out = |c: &Compositor| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0);
    t.conf("dock_autohide = yes");
    t.d.comp.wait(LONG, "hidden", |c| !out(c));
    t.d.call(&["Keyboard"]);
    t.keyboard_to("yggdrasil-dock");
    t.sleep(1500);
    assert!(out(&t.d.comp), "it stays, far from the pointer");
    assert_eq!(t.ringed(), Some(0));
    t.key("Escape");
    t.keyboard_to(&id(0));
    t.d.comp.wait(LONG, "hidden again", |c| !out(c));
}

/// The Windows-style layout: the taskbar in the dock's place, along the bottom and down a side, always there and one that hides.
#[test]
fn the_taskbar_with_the_keyboard_alone() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "the taskbar by keyboard");
    let mut t = Dock::start(LAPTOP, &panel, 2, "");
    t.ctl("pointer", (640, 300));
    let _open = [t.open(0), t.open(1)];
    t.keyboard_to(&id(1));
    let out = |c: &Compositor| layer(&c.layers(), "yggdrasil-taskbar").is_some_and(|d| d.size.0 > 0);
    for conf in ["layout = windows", "taskbar_edge = left", "taskbar_autohide = yes"] {
        t.conf(conf);
        let hides = conf.contains("autohide");
        t.d.comp.wait(LONG, conf, |c| out(c) != hides);
        t.d.at_rest();
        t.d.call(&["Keyboard"]);
        t.keyboard_to("yggdrasil-taskbar");
        keep_shot(&t.d.comp.screenshot("HEADLESS-1"), &format!("taskbar-keys-{}", conf.replace(' ', "")));
        // there is no other part: Tab from the last one goes round to the first
        t.key("End");
        t.key("Tab");
        t.keyboard_to("yggdrasil-taskbar");
        t.key("Escape");
        t.keyboard_to(&id(1));
        t.d.comp.wait(LONG, conf, |c| out(c) != hides);
    }
}
