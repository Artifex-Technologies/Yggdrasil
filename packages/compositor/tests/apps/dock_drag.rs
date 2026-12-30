//! What a drag in the dock leaves behind when something else happens meanwhile, and the list of an app's windows (YGG-589).
use super::*;

const AWAY: (i32, i32) = (640, 200);

impl Dock {
    pub fn at(&self, app: usize) -> (i32, i32) {
        self.icon(app).middle()
    }

    /// The dock as it is with the pointer elsewhere: nothing lit.
    pub fn quiet(&mut self) -> Vec<(u8, u8, u8)> {
        self.ctl("pointer", AWAY);
        self.d.at_rest();
        let (pic, s, o) = (self.picture(), self.surface(), self.screen());
        let r = (s.at.0 - o.0 - 12, s.at.1 - o.1 - 12);
        let mut v = vec![];
        for y in r.1.max(0)..(r.1 + s.size.1 + 24).min(720) {
            for x in r.0.max(0)..(r.0 + s.size.0 + 24).min(1280) {
                v.push(pic.at(x as usize, y as usize));
            }
        }
        v
    }

    pub fn conf(&self, more: &str) {
        let conf = self.d.comp.dir.join("home/.config/yggdrasil/panel.conf");
        let text = std::fs::read_to_string(&conf).unwrap();
        std::fs::write(&conf, format!("{text}{more}\n")).unwrap();
    }

    pub fn write_list(&self, apps: &[usize]) {
        let list: String = apps.iter().map(|a| id(*a) + "\n").collect();
        std::fs::write(self.d.comp.dir.join("home/.config/yggdrasil/dock"), list).unwrap();
    }

    pub fn sleep(&mut self, ms: u64) {
        self.c.roundtrip();
        std::thread::sleep(Duration::from_millis(ms));
        self.c.roundtrip();
    }
}

/// The screen is locked while an app is dragged: the panel hears the pointer leave and never of the button. Unlocked, the drag is over:
/// nothing is lit, the pointer over the dock drags nothing, and nothing was pinned.
#[test]
fn a_drag_ends_when_the_screen_is_locked() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "locked in a drag");
    let mut t = Dock::start(LAPTOP, &panel, 4, "");
    let _open = t.open(8);
    t.wait_order("the dock", &[0, 1, 2, 3, 8]);
    let (was, list) = (t.quiet(), t.list());
    let (from, to) = (t.at(1), t.at(2));
    t.ctl("pointer", from);
    t.d.comp.must("press");
    t.goes("pointer", from, to);
    t.wait_order("dragged", &[0, 2, 1, 3, 8]);
    let mut lock = Locker::ask(&t.d.comp);
    lock.until_told();
    t.d.comp.must("release");
    lock.unlock(&t.d.comp);
    t.sleep(500);
    let at = t.at(3);
    t.ctl("pointer", at);
    t.ctl("pointer", (at.0 + 20, at.1));
    t.ctl("pointer", (at.0 + 3, at.1));
    t.sleep(300);
    let hot = t.order();
    let after = t.quiet();
    assert_eq!(hot, [0, 1, 2, 3, 8], "it is dragged with no button down");
    assert!(after == was, "something stays lit");
    assert_eq!(t.list(), list);
}

/// The touchscreen takes the finger back (the palm, a gesture, the lock screen): no app is clicked.
#[test]
fn a_finger_taken_back_clicks_nothing() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "a finger taken back");
    let mut t = Dock::start(LAPTOP, &panel, 3, "");
    let _open = [t.open(6), t.open(4), t.open(1)];
    t.wait_order("the dock", &[0, 1, 2, 6, 4]);
    // (the first finger may be lost)
    let end = Instant::now() + Duration::from_secs(LONG);
    while !t.d.comp.focus().contains(&id(6)) {
        assert!(Instant::now() < end, "a tap: {}", t.d.comp.focus());
        t.ctl("touch-down 0", t.at(6));
        t.d.comp.must("touch-up 0");
        t.d.at_rest();
    }
    for app in [4, 1] {
        t.ctl("touch-down 0", t.at(app));
        t.d.comp.must("touch-cancel");
        t.sleep(700);
        assert!(t.d.comp.focus().contains(&id(6)), "app {app} was clicked: {}", t.d.comp.focus());
    }
}

/// Whatever changes under a drag: afterwards nothing is lit or lost, and the dock answers.
#[test]
fn whatever_changes_under_a_drag() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(900, "changes under a drag");
    let sorted = |mut v: Vec<usize>| {
        v.sort();
        v
    };
    let mut bad = vec![];
    for case in [
        "closed",
        "closed over the line",
        "unpinned",
        "pinned elsewhere",
        "uninstalled",
        "size",
        "edge",
        "autohide",
        "layout",
        "right click",
        "outside",
        "middle",
        "wheel",
        "screen off",
        "text",
        "opens",
    ] {
        let mut t = Dock::start(LAPTOP, &panel, 4, "");
        let w = t.open(8);
        let _w = t.open(9);
        t.wait_order("the dock", &[0, 1, 2, 3, 8, 9]);
        let list = t.list();
        let app = if ["closed", "closed over the line", "pinned elsewhere"].contains(&case) { 8 } else { 1 };
        let (from, to) = (
            t.at(app),
            if app == 8 {
                if case == "closed" {
                    t.at(9)
                } else {
                    t.at(2)
                }
            } else {
                t.at(3)
            },
        );
        t.ctl("pointer", from);
        t.d.comp.must("press");
        t.goes("pointer", from, to);
        t.sleep(200);
        let mut w = Some(w);
        let mut extra = None;
        match case {
            "closed" | "closed over the line" => t.close(w.take().unwrap()),
            "unpinned" => t.write_list(&[0, 2, 3]),
            "pinned elsewhere" => t.write_list(&[8, 0, 1, 2, 3]),
            "uninstalled" => std::fs::remove_file(t.d.comp.dir.join(format!("home/.local/share/applications/{}.desktop", id(1)))).unwrap(),
            "size" => t.conf("dock_icon = 72"),
            "edge" => t.conf("dock_pos = left"),
            "autohide" => t.conf("dock_autohide = yes"),
            "layout" => t.conf("layout = windows"),
            "right click" => _ = t.d.comp.must("click right"),
            "middle" => _ = t.d.comp.must("click middle"),
            "wheel" => _ = t.d.comp.must("wheel 2"),
            "screen off" => {
                t.d.comp.must("power HEADLESS-1 off");
                t.sleep(300);
                t.d.comp.must("power HEADLESS-1 on");
            }
            "text" => t.conf("text_scale = 200"),
            "opens" => extra = Some(t.open(20)),
            "outside" => t.goes("pointer", to, AWAY),
            _ => {}
        }
        t.sleep(700);
        t.ctl("pointer", (to.0 + 2, to.1));
        t.sleep(200);
        t.d.comp.must("release");
        t.sleep(500);
        if case == "right click" && t.popup() {
            t.ctl("pointer", AWAY);
            t.d.comp.must("click");
        }
        if ["autohide", "layout"].contains(&case) {
            t.ctl("pointer", AWAY);
            t.sleep(1500);
            if t.d.comp.layers().iter().any(|l| l.namespace == "yggdrasil-dock") {
                bad.push(format!("{case}: still out"));
            }
            if t.list() != list || !t.d.p.running() {
                bad.push(format!("{case}: running {}, the list {:?}", t.d.p.running(), t.list()));
            }
            continue;
        }
        let now = t.quiet();
        let order = t.order();
        // (an app that is gone keeps its place for when it is installed again)
        let pinned: Vec<String> = t.list().lines().filter(|l| case != "uninstalled" || *l != id(1)).map(String::from).collect();
        if order.iter().take(pinned.len()).map(|a| id(*a)).ne(pinned.iter().cloned()) {
            bad.push(format!("{case}: it shows {order:?} and has saved {pinned:?}"));
        }
        // the pointer over each icon, then away: no icon stays lit, and a click opens
        let a = t.at(9);
        t.ctl("pointer", a);
        t.sleep(150);
        let again = t.quiet();
        if again != now {
            bad.push(format!("{case}: the picture changes when the pointer comes and goes"));
        }
        let f = t.d.comp.focus();
        t.ctl("pointer", t.at(9));
        t.d.comp.must("click");
        t.sleep(400);
        if t.d.comp.focus() == f {
            bad.push(format!("{case}: a click does nothing ({f})"));
        }
        let want = match case {
            "closed" => vec![0, 1, 2, 3, 9],
            "uninstalled" => vec![0, 2, 3, 8, 9],
            "opens" => vec![0, 1, 2, 3, 8, 9, 20],
            _ => vec![0, 1, 2, 3, 8, 9],
        };
        if sorted(order.clone()) != want {
            bad.push(format!("{case}: {order:?}"));
        }
        if !t.d.p.running() {
            bad.push(format!("{case}: it ended"));
        }
        drop(extra);
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// From an app whose window list is open the pointer goes to the Trash beside it: the list goes, as it does for any other icon.
#[test]
fn the_list_goes_when_the_pointer_goes_to_the_trash() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "from a list to the Trash");
    for edge in ["bottom", "left", "right"] {
        let mut t = Dock::start(LAPTOP, &panel, 2, &format!("dock_pos = {edge}\n"));
        let _w = t.open(1);
        t.quiet();
        let (at, s) = (t.at(1), t.surface());
        t.ctl("pointer", at);
        t.wait_popup("the list", true);
        t.sleep(300);
        let trash = if edge == "bottom" { (s.at.0 + s.size.0 - 36, at.1) } else { (at.0, s.at.1 + s.size.1 - 36) };
        t.ctl("pointer", trash);
        t.sleep(1500);
        assert!(!t.popup(), "{edge}: the list stays while the pointer rests on the Trash");
    }
}

/// Clicks: a press that moves a little, one that ends on another icon or over the desktop, two quick ones, the other buttons and the wheel; the same for a
/// pinned app and one that is not.
#[test]
fn a_click_is_a_click() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(400, "clicks");
    let mut t = Dock::start(LAPTOP, &panel, 3, "");
    let _open = [t.open(0), t.open(1), t.open(6), t.open(7)];
    t.wait_order("the dock", &[0, 1, 2, 6, 7]);
    let mut bad = vec![];
    for (app, other) in [(0, 1), (6, 7)] {
        let (a, b) = (t.at(app), t.at(other));
        let is = |t: &Dock, app: usize| t.d.comp.focus().contains(&id(app));
        // (a busy computer takes longer than any fixed time)
        let comes = |t: &mut Dock, is: &dyn Fn(&Dock) -> bool| {
            let end = Instant::now() + Duration::from_secs(LONG);
            while !is(t) && Instant::now() < end {
                t.sleep(20);
            }
            t.sleep(100);
            is(t)
        };
        // a click on the other's icon: its window has the focus then, or no longer
        let click = |t: &mut Dock, at, has: bool| {
            t.ctl("pointer", at);
            t.d.comp.must("click");
            comes(t, &|t| is(t, other) == has)
        };
        if !click(&mut t, b, true) {
            bad.push(format!("{app}: a click on the other"));
        }
        // 2 px
        t.ctl("pointer", a);
        t.d.comp.must("press");
        t.ctl("pointer", (a.0 + 2, a.1 - 1));
        t.d.comp.must("release");
        if !comes(&mut t, &|t| is(t, app)) {
            bad.push(format!("{app}: a press that moves by 2 px: {}", t.d.comp.focus()));
        }
        // ends on the other
        click(&mut t, b, true);
        t.ctl("pointer", a);
        t.d.comp.must("press");
        t.goes("pointer", a, b);
        t.d.comp.must("release");
        t.sleep(300);
        if !comes(&mut t, &|t| is(t, other)) || t.order() != [1, 0, 2, 6, 7] {
            bad.push(format!("{app}: let go on the other: {} {:?}", t.d.comp.focus(), t.order()));
        }
        // up and away from the dock
        let a = t.at(app);
        let b = t.at(other);
        // (it has the focus: the click puts its window away, and the focus goes to the app itself)
        click(&mut t, b, false);
        let before = t.d.comp.focus();
        t.ctl("pointer", a);
        t.d.comp.must("press");
        t.goes("pointer", a, (a.0, 300));
        t.d.comp.must("release");
        t.sleep(300);
        if t.d.comp.focus() != before {
            bad.push(format!("{app}: let go over the desktop: {} and before {before}", t.d.comp.focus()));
        }
        // a double click brings the window, at any pace, and does not put it away again; the next click does
        for pause in [0, 150] {
            click(&mut t, b, true);
            t.ctl("pointer", a);
            t.d.comp.must("click");
            t.sleep(pause);
            t.d.comp.must("click");
            t.sleep(500);
            if !comes(&mut t, &|t| is(t, app)) || t.d.comp.window(&id(app)).is_none_or(|w| w.has("minimized")) {
                bad.push(format!("{app}: a double click, {pause} ms: {}", t.d.comp.focus()));
            }
        }
        t.d.comp.must("click");
        if !comes(&mut t, &|t| t.d.comp.window(&id(app)).is_some_and(|w| w.has("minimized"))) {
            bad.push(format!("{app}: a click later: {}", t.d.comp.focus()));
        }
        // the middle button and the wheel (the other's window has the focus again)
        comes(&mut t, &|t| is(t, other));
        t.ctl("pointer", AWAY);
        t.wait_popup("the list of windows", false);
        t.ctl("pointer", a);
        t.d.comp.must("click middle");
        t.d.comp.must("wheel 1");
        t.sleep(300);
        if !is(&t, other) || t.popup() {
            bad.push(format!("{app}: the middle button: {}, a list {}", t.d.comp.focus(), t.popup()));
        }
        t.ctl("pointer", AWAY);
        t.sleep(600);
    }
    // a double click starts an app once
    t.ctl("pointer", t.at(2));
    t.d.comp.must("click");
    t.sleep(150);
    t.d.comp.must("click");
    let started = |t: &Dock| std::fs::read_to_string(t.d.comp.dir.join("home/started")).unwrap_or_default();
    let end = Instant::now() + Duration::from_secs(LONG);
    while started(&t).is_empty() && Instant::now() < end {
        t.sleep(20);
    }
    t.sleep(700);
    if started(&t) != "2\n" {
        bad.push(format!("a double click on an app that is not open: {:?}", started(&t)));
    }
    t.ctl("pointer", AWAY);
    t.sleep(600);
    // the dots of an app with three windows: each its own window
    let more = [t.c.window(&id(6), "second"), t.c.window(&id(6), "third")];
    for w in &more {
        t.c.draw(w, (200, 120), 0xff202020);
    }
    t.quiet();
    let (icon, s) = (t.icon(6), t.surface());
    let mut hit = std::collections::BTreeSet::new();
    for x in (icon.at.0..icon.at.0 + icon.size.0).step_by(4) {
        t.ctl("pointer", (x, s.at.1 + s.size.1 - 8));
        t.d.comp.must("click");
        t.sleep(200);
        hit.insert(t.d.comp.focus().split('\t').next_back().unwrap_or_default().to_string());
    }
    assert!(hit.iter().eq(["A window of 6", "second", "third"]), "the dots lead to {hit:?}");
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Dragging on the sides, at two text sizes.
#[test]
fn a_drag_on_a_side_dock() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(400, "drags at the side");
    for edge in ["left", "right"] {
        for text in [100, 175] {
            for pinned in [3, 20] {
                let mut t = Dock::start(LAPTOP, &panel, pinned, &format!("dock_pos = {edge}\ntext_scale = {text}\n"));
                let _open = [t.open(26), t.open(24)];
                let rest: Vec<usize> = (0..pinned).collect();
                let order = |v: &[usize], end: &[usize]| [v, end].concat();
                t.wait_order("the dock", &order(&rest, &[26, 24]));
                let (from, to) = (t.at(24), t.at(1));
                t.ctl("pointer", from);
                t.d.comp.must("press");
                t.goes("pointer", from, to);
                let mut with = rest.clone();
                with.insert(1, 24);
                t.wait_order(&format!("{edge} {text} {pinned}: over the line"), &order(&with, &[26]));
                t.goes("pointer", to, from);
                t.wait_order("back", &order(&rest, &[26, 24]));
                t.goes("pointer", from, to);
                t.d.comp.must("release");
                t.wait_list(&with);
                let (from, to) = (t.at(0), t.at(26));
                t.ctl("pointer", from);
                t.d.comp.must("press");
                t.goes("pointer", from, to);
                t.d.comp.must("release");
                let mut end = with[1..].to_vec();
                end.push(0);
                t.wait_list(&end);
                t.wait_order("to the end", &order(&end, &[26]));
            }
        }
    }
}

/// Taken along the dock and back, and let go away from it: as before, and nothing lit; with the mouse, a finger and a pen.
#[test]
fn a_drag_that_comes_back_leaves_nothing() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(400, "a drag there and back");
    let mut t = Dock::start(LAPTOP, &panel, 3, "");
    let _open = [t.open(6), t.open(4)];
    t.wait_order("the dock", &[0, 1, 2, 6, 4]);
    t.ctl("touch-down 0", AWAY);
    t.d.comp.must("touch-up 0");
    let was = t.quiet();
    for app in [1, 4] {
        let (from, to) = (t.at(app), t.at(if app == 1 { 2 } else { 1 }));
        for how in ["mouse", "finger", "two fingers", "pen"] {
            let (down, step, up) = match how {
                "mouse" => ("press".to_string(), "pointer", "release"),
                "pen" => ("pen-down".into(), "pen-move", "pen-up"),
                _ => (format!("touch-down 0 {} {}", from.0, from.1), "touch-move 0", "touch-up 0"),
            };
            if how == "mouse" {
                t.ctl("pointer", from);
            }
            if how == "pen" {
                t.ctl("pen-in", from);
            }
            t.d.comp.must(&down);
            t.goes(step, from, to);
            t.sleep(200);
            let on_way = t.order();
            if how == "two fingers" {
                t.ctl("touch-down 1", t.at(0));
                t.ctl("touch-move 1", AWAY);
                t.d.comp.must("touch-up 1");
            }
            t.goes(step, to, from);
            t.goes(step, from, (from.0, 400));
            t.sleep(200);
            t.d.comp.must(up);
            if how == "pen" {
                t.d.comp.must("pen-out");
            }
            let now = t.quiet();
            assert_ne!(on_way, [0, 1, 2, 6, 4], "{how}: it was dragged");
            assert!(now == was, "{app} {how}");
        }
    }
}

/// An app that gives itself another name keeps its place; one whose window has no name yet comes when it has one, and all stay where they
/// are when a window is put away, or goes to another workspace.
#[test]
fn an_app_with_a_late_name_keeps_its_place() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "late names");
    let mut t = Dock::start(LAPTOP, &panel, 2, "");
    let first = t.open(20);
    t.wait_order("one", &[0, 1, 20]);
    let _b = t.open(8);
    t.wait_order("two", &[0, 1, 20, 8]);
    first.toplevel.set_app_id(id(9));
    first.surface.commit();
    t.sleep(700);
    assert_eq!(t.order(), [0, 1, 9, 8], "the window was opened first");
    let late = t.c.window("", "no name yet");
    t.c.draw(&late, (200, 120), 0xff202020);
    t.sleep(300);
    let _c = t.open(12);
    // (of two that come at once the window opened first is the first)
    t.wait_order("three", &[0, 1, 9, 8, 12]);
    late.toplevel.set_app_id(id(13));
    late.surface.commit();
    t.sleep(700);
    let named = [0, 1, 9, 8, 12, 13];
    assert_eq!(t.order(), named, "a name that came late");
    for cmd in ["key super+Down", "key super+shift+2", "workspace 2", "workspace 1"] {
        t.d.comp.must(cmd);
        t.sleep(500);
        assert_eq!(t.order(), named, "{cmd}");
    }
}

/// On a side dock the list of the first app hangs right under the bar: it goes when the pointer goes from it to the bar.
#[test]
fn the_list_goes_when_the_pointer_goes_to_the_bar() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "from a list to the bar");
    for edge in ["left", "right"] {
        let mut t = Dock::start(LAPTOP, &panel, 9, &format!("dock_pos = {edge}\n"));
        let _w = t.open(0);
        t.quiet();
        let before = t.picture();
        let at = t.at(0);
        t.ctl("pointer", at);
        t.wait_popup("the list", true);
        let card = t.card(&before);
        let on = (card.0 + card.2 / 2, card.1 + 40);
        t.goes("pointer", at, on);
        t.sleep(600);
        assert!(t.popup(), "{edge}: it stays with the pointer on it");
        for y in (4..on.1).rev() {
            t.ctl("pointer", (on.0, y));
        }
        t.sleep(1500);
        assert!(!t.popup(), "{edge}: the list stays with the pointer on the bar");
    }
}

/// A click of the mouse while a finger drags an app: both are over then, nothing is lit and the dock shows what is saved.
#[test]
fn a_click_while_a_finger_drags() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "a finger and the mouse");
    let mut t = Dock::start(LAPTOP, &panel, 4, "");
    let _open = [t.open(8), t.open(9)];
    t.wait_order("the dock", &[0, 1, 2, 3, 8, 9]);
    // (the first finger may be lost)
    t.ctl("touch-down 0", AWAY);
    t.d.comp.must("touch-up 0");
    let was = t.quiet();
    let (from, to, other) = (t.at(1), t.at(3), t.at(9));
    t.ctl("touch-down 0", from);
    t.goes("touch-move 0", from, to);
    t.wait_order("dragged", &[0, 2, 3, 1, 8, 9]);
    t.ctl("pointer", other);
    t.d.comp.must("click");
    t.d.comp.must("touch-up 0");
    t.quiet();
    let (shown, saved) = (t.order(), t.list());
    let want: Vec<usize> = saved.lines().map(|l| l.trim_start_matches("ygg-app-").parse().unwrap()).chain([8, 9]).collect();
    assert_eq!(shown, want, "the dock shows another order than it saved");
    if want == [0, 1, 2, 3, 8, 9] {
        // (the click put the window of 9 away: back with it)
        t.ctl("pointer", t.at(9));
        t.d.comp.must("click");
        assert!(t.quiet() == was, "something stays lit");
    }
}
