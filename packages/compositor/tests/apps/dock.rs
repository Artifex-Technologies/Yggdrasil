//! The dock (YGG-589), as a person sees it: that it fits its screen, its three parts, dragging between them, and the cards beside an
//! icon on every edge. The test's apps have icons of one colour each, so what a screen shows says which app is where.

use super::*;

/// How many apps are installed.
const APPS: usize = 40;

fn id(app: usize) -> String {
    format!("ygg-app-{app:02}")
}

fn colour(app: usize) -> (u8, u8, u8) {
    (40 + 40 * (app % 6) as u8, 24 + 32 * (app / 6) as u8, 250)
}

/// An icon that is to be seen in the dock: its app, and where it is on its screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Icon {
    app: usize,
    at: (i32, i32),
    size: (i32, i32),
}

impl Icon {
    fn middle(&self) -> (i32, i32) {
        (self.at.0 + self.size.0 / 2, self.at.1 + self.size.1 / 2)
    }
}

type Place = (i32, i32, i32, i32);

struct Dock {
    d: Drawn,
    c: Client,
}

impl Dock {
    /// The first `pinned` of the apps are in the dock.
    fn start(screens: &[&str], panel: &Path, pinned: usize, conf: &str) -> Dock {
        let d = Drawn::start(screens, panel, |dir| {
            let home = dir.join("home");
            for app in 0..APPS {
                let icon = home.join(format!("{}.png", id(app)));
                solid_png(&icon, (128, 128), colour(app));
                let file = format!("[Desktop Entry]\nType=Application\nName=App {app}\nExec=dock-app {app}\nIcon={}\n", icon.display());
                std::fs::write(home.join(format!(".local/share/applications/{}.desktop", id(app))), file).unwrap();
            }
            let list: String = (0..pinned).map(|app| id(app) + "\n").collect();
            let list = if pinned == 0 { NOTHING_PINNED.to_string() } else { list };
            std::fs::write(home.join(".config/yggdrasil/dock"), list).unwrap();
            std::fs::write(home.join(".config/yggdrasil/panel.conf"), format!("reduce_motion = yes\n{conf}")).unwrap();
            // the second of two screens is the main one
            let main = "main_make = Yggdrasil\nmain_model = headless\nmain_connector = HEADLESS-2\n";
            std::fs::write(home.join(".config/yggdrasil/display.conf"), main).unwrap();
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            write_script(&dir.join("bin/dock-app"), "#!/bin/sh\necho \"$1\" >> \"$HOME/started\"\n");
            write_script(&dir.join("bin/minos"), "#!/bin/sh\necho \"$@\" > \"$HOME/minos-was-started\"\n");
        });
        let c = d.comp.connect();
        Dock { d, c }
    }

    /// The dock's surface, its place counted from the corner of all screens as the pointer's is.
    fn surface(&self) -> LayerInfo {
        let mut s = layer(&self.d.comp.layers(), "yggdrasil-dock").cloned().expect("the dock");
        s.at.0 += self.screen().0;
        s
    }

    /// The dock's screen: the second one is to the right of the first.
    fn screen(&self) -> Place {
        let second = layer(&self.d.comp.layers(), "yggdrasil-dock").is_some_and(|l| l.output == "HEADLESS-2");
        (if second { 1280 } else { 0 }, 0, 1280, 720)
    }

    fn picture(&self) -> Picture {
        self.d.comp.screenshot(&self.surface().output)
    }

    /// The icons in the dock from its start to its end (without the Trash).
    fn icons(&self) -> Vec<Icon> {
        let (pic, s, screen) = (self.picture(), self.surface(), self.screen());
        let mut found: BTreeMap<usize, Place> = BTreeMap::new();
        for y in s.at.1..s.at.1 + s.size.1 {
            for x in s.at.0..s.at.0 + s.size.0 {
                let c = pic.at((x - screen.0) as usize, (y - screen.1) as usize);
                let is = |app: &usize| {
                    let of = colour(*app);
                    c.0.abs_diff(of.0) <= 2 && c.1.abs_diff(of.1) <= 2 && c.2.abs_diff(of.2) <= 2
                };
                if let Some(app) = (0..APPS).find(is) {
                    let r = found.entry(app).or_insert((x, y, x, y));
                    *r = (r.0.min(x), r.1.min(y), r.2.max(x), r.3.max(y));
                }
            }
        }
        let icon = |(app, (x, y, to_x, to_y)): (usize, Place)| Icon { app, at: (x, y), size: (to_x - x + 1, to_y - y + 1) };
        let mut icons: Vec<Icon> = found.into_iter().map(icon).collect();
        icons.sort_by_key(|i| (i.at.0 + i.at.1, i.app));
        icons
    }

    fn order(&self) -> Vec<usize> {
        self.icons().iter().map(|i| i.app).collect()
    }

    /// Waits until these are the apps in the dock, in this order.
    fn wait_order(&mut self, what: &str, want: &[usize]) {
        let end = Instant::now() + Duration::from_secs(LONG);
        loop {
            self.c.roundtrip();
            let now = self.order();
            if now == want {
                return;
            }
            assert!(self.d.p.running() && Instant::now() < end, "{what}: {now:?}, not {want:?}\n{}", self.d.p.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn icon(&self, app: usize) -> Icon {
        self.icons().into_iter().find(|i| i.app == app).unwrap_or_else(|| panic!("app {app} is not in the dock"))
    }

    fn open(&mut self, app: usize) -> Window {
        let w = self.c.window(&id(app), &format!("A window of {app}"));
        self.c.draw(&w, (200, 120), 0xff202020);
        w
    }

    fn close(&mut self, w: Window) {
        w.toplevel.destroy();
        w.xdg.destroy();
        w.surface.destroy();
        self.c.roundtrip();
    }

    fn ctl(&self, cmd: &str, at: (i32, i32)) {
        self.d.comp.must(&format!("{cmd} {} {}", at.0, at.1));
    }

    /// From one place to the other in steps, as a hand moves.
    fn goes(&self, cmd: &str, from: (i32, i32), to: (i32, i32)) {
        for i in 1..=8 {
            self.ctl(cmd, (from.0 + (to.0 - from.0) * i / 8, from.1 + (to.1 - from.1) * i / 8));
        }
    }

    fn list(&self) -> String {
        std::fs::read_to_string(self.d.comp.dir.join("home/.config/yggdrasil/dock")).unwrap()
    }

    fn wait_list(&mut self, want: &[usize]) {
        let want: String = want.iter().map(|app| id(*app) + "\n").collect();
        let file = self.d.comp.dir.join("home/.config/yggdrasil/dock");
        self.d.comp.wait(LONG, "the pinned apps saved", |_| std::fs::read_to_string(&file).is_ok_and(|l| l == want));
    }

    /// The card that has opened since `before`: what is different on the screen outside the dock and the bar.
    fn card(&mut self, before: &Picture) -> Place {
        let (dock, screen) = (self.surface(), self.screen());
        let bar = layer(&self.d.comp.layers(), "yggdrasil-panel").expect("the bar").size.1;
        let (end, mut last) = (Instant::now() + Duration::from_secs(LONG), None);
        loop {
            let pic = self.picture();
            let mut r: Option<Place> = None;
            for y in bar..screen.3 {
                for x in 0..screen.2 {
                    let (gx, gy) = (x + screen.0, y + screen.1);
                    let on_dock = gx >= dock.at.0 && gx < dock.at.0 + dock.size.0 && gy >= dock.at.1 && gy < dock.at.1 + dock.size.1;
                    if !on_dock && pic.at(x as usize, y as usize) != before.at(x as usize, y as usize) {
                        let (a, b, c, d) = r.unwrap_or((gx, gy, gx, gy));
                        r = Some((a.min(gx), b.min(gy), c.max(gx), d.max(gy)));
                    }
                }
            }
            if let Some(r) = r.filter(|_| r == last) {
                return (r.0, r.1, r.2 - r.0 + 1, r.3 - r.1 + 1);
            }
            last = r;
            assert!(self.d.p.running() && Instant::now() < end, "no card, or it does not stand still: {last:?}\n{}", self.d.p.log());
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn popup(&self) -> bool {
        layer(&self.d.comp.layers(), "yggdrasil-popup").is_some_and(|l| l.size.0 > 0)
    }

    fn wait_popup(&mut self, what: &str, open: bool) {
        let end = Instant::now() + Duration::from_secs(LONG);
        while self.popup() != open {
            assert!(self.d.p.running() && Instant::now() < end, "{what}\n{}", self.d.p.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The size along the dock and across it.
    fn turned(&self, vertical: bool, (a, b): (i32, i32)) -> (i32, i32) {
        if vertical {
            (b, a)
        } else {
            (a, b)
        }
    }
}

/// Thirty apps on a small screen (until YGG-589 the dock was cut off there, the Trash first): all are to be seen, as large as each
/// other, and the Trash opens. The pointer on one of them draws the dock and the app's name, each once, and nothing else.
#[test]
fn thirty_apps_fit_and_the_trash_is_there() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "a full dock");
    let mut t = Dock::start(LAPTOP, &panel, 30, "");
    let (icons, s) = (t.icons(), t.surface());
    keep_shot(&t.picture(), "dock-30-apps");
    assert_eq!(icons.iter().map(|i| i.app).collect::<Vec<_>>(), (0..30).collect::<Vec<_>>());
    assert!(s.at.0 >= 8 && s.at.0 + s.size.0 <= 1280 - 8, "on the screen: {s:?}");
    let size = icons[0].size;
    assert!(size.0 >= 16 && size.0 == size.1 && icons.iter().all(|i| i.size == size), "{icons:?}");
    let step = icons[1].at.0 - icons[0].at.0;
    assert!(icons.windows(2).all(|two| two[1].at.0 - two[0].at.0 == step), "{icons:?}");
    // the shelf is as thick as its icons need, and stays at the screen's edge: 15 under them
    assert_eq!(icons[0].at.1 + size.1 + 15, s.at.1 + s.size.1, "{s:?}");

    let y = icons[0].middle().1;
    let at = |t: &Drawn, x: i32| _ = t.comp.must(&format!("pointer {x} {y}"));
    t.d.once("the pointer comes to an app", &["dock HEADLESS-1", "dock-name HEADLESS-1"], |d| at(d, icons[4].middle().0));
    t.d.once("it moves on it", &[], |d| at(d, icons[4].middle().0 + 3));
    t.d.once("it goes to the next", &["dock HEADLESS-1", "dock-name HEADLESS-1"], |d| at(d, icons[5].middle().0));

    t.ctl("pointer", (s.at.0 + s.size.0 - 14 - size.0 / 2, y));
    t.d.comp.must("click");
    let opened = t.d.comp.dir.join("home/minos-was-started");
    t.d.comp.wait(LONG, "the Trash open", |_| std::fs::read_to_string(&opened).is_ok_and(|a| a.trim_end().ends_with("Trash/files")));
    assert!(t.d.p.running(), "{}", t.d.p.log());
}

/// YGG-592: with the pointer on the dock the icon under it is the largest and its neighbours fall away from it; nothing else moves, and
/// what a click hits is what is seen there, also where the icon reaches out of the dock. Not for a finger, nor while an app is dragged.
#[test]
fn icons_grow_under_the_pointer_and_nothing_else_moves() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "the dock's growing icons");
    for edge in ["bottom", "left", "right"] {
        let mut t = Dock::start(LAPTOP, &panel, 9, &format!("dock_pos = {edge}\nreduce_motion = no\n"));
        let vertical = edge != "bottom";
        let (rest, stage) = (t.icons(), t.surface());
        assert!(rest.len() == 9 && rest.iter().all(|i| i.size == (44, 44)), "{edge}: {rest:?}");
        // the side of an icon that is at the screen's edge, and its size
        let foot = |i: &Icon| match edge {
            "bottom" => i.at.1 + i.size.1,
            "left" => i.at.0,
            _ => i.at.0 + i.size.0,
        };
        let sizes = |icons: &[Icon]| icons.iter().map(|i| i.size.0).collect::<Vec<_>>();
        let until = |t: &mut Dock, what: &str, good: &dyn Fn(&[Icon]) -> bool| {
            let end = Instant::now() + Duration::from_secs(LONG);
            loop {
                let icons = t.icons();
                if good(&icons) {
                    return icons;
                }
                assert!(t.d.p.running() && Instant::now() < end, "{edge}, {what}: {icons:?}\n{}", t.d.p.log());
                std::thread::sleep(Duration::from_millis(30));
            }
        };
        t.ctl("pointer", rest[4].middle());
        let grown = until(&mut t, "the pointer is on an app", &|i| i.len() == 9 && i[4].size.0 >= 64);
        keep_shot(&t.picture(), &format!("dock-grown-{edge}"));
        let s = sizes(&grown);
        assert!(s[4] <= 67 && s[4] > s[3] && s[3] > s[2] && s[2] > s[1] && s[4] > s[5] && s[5] > s[6] && s[6] > s[7], "{edge}: {s:?}");
        assert!(s[0] <= 45 && s[8] <= 45, "{edge}: the ones far from it are at rest: {s:?}");
        assert!(grown.iter().zip(&rest).all(|(a, b)| (foot(a) - foot(b)).abs() <= 1), "{edge}: {grown:?} from {rest:?}");
        let off = (grown[4].middle().0 - rest[4].middle().0, grown[4].middle().1 - rest[4].middle().1);
        assert!(if vertical { off.1 } else { off.0 }.abs() <= 1, "{edge}: it grows where it is: {off:?}");
        assert_eq!((t.surface().at, t.surface().size), (stage.at, stage.size), "{edge}");
        // along the dock the largest is always the one that the pointer is on
        for app in [0, 6, 8] {
            t.ctl("pointer", rest[app].middle());
            until(&mut t, "the pointer goes along", &|i| {
                i.len() == 9 && i[app].size.0 >= 64 && i.iter().all(|other| other.app == app || other.size.0 < i[app].size.0)
            });
        }
        // pressed and moved along: the app is dragged, and all are of one size again
        t.ctl("pointer", rest[2].middle());
        t.d.comp.must("press");
        let (x, y) = rest[2].middle();
        t.goes("pointer", (x, y), if vertical { (x, y + 40) } else { (x + 40, y) });
        until(&mut t, "an app is dragged", &|i| i.len() == 9 && sizes(i).iter().all(|s| *s == 44));
        t.goes("pointer", if vertical { (x, y + 40) } else { (x + 40, y) }, (x, y));
        t.d.comp.must("release");

        // the Trash is at the end; it is clicked where it reaches out of the dock
        let step = if vertical { rest[8].at.1 - rest[7].at.1 } else { rest[8].at.0 - rest[7].at.0 };
        let (x, y) = rest[8].middle();
        let trash = if vertical { (x, y + step + 11) } else { (x + step + 11, y) };
        t.ctl("pointer", trash);
        until(&mut t, "on the Trash", &|i| i.last().is_some_and(|i| i.size.0 > 56));
        let out = match edge {
            "bottom" => (trash.0, rest[8].at.1 - 15),
            "left" => (rest[8].at.0 + 44 + 14, trash.1),
            _ => (rest[8].at.0 - 15, trash.1),
        };
        t.goes("pointer", trash, out);
        t.d.comp.must("click");
        let opened = t.d.comp.dir.join("home/minos-was-started");
        t.d.comp.wait(LONG, "the Trash open", |_| std::fs::read_to_string(&opened).is_ok_and(|a| a.trim_end().ends_with("Trash/files")));

        // away: all as before, and a finger grows nothing
        t.ctl("pointer", (640, 200));
        until(&mut t, "the pointer is away", &|i| i == rest);
        t.ctl("touch-down 0", rest[4].middle());
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(30));
            assert_eq!(sizes(&t.icons()), [44; 9], "{edge}: a finger is on it");
        }
        t.d.comp.must("touch-up 0");
        assert!(t.d.p.running(), "{}", t.d.p.log());
    }
}

/// The menu and the window list of an app stand beside its icon on every edge, also on a second screen, and are kept on the screen; the
/// pointer may take its time between the icon and the list.
#[test]
fn cards_stand_beside_their_icon_on_every_edge() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(600, "the dock's cards");
    for edge in ["left", "right", "bottom"] {
        // (the bar and the cards grow with the text size, the dock does not)
        for (pinned, text) in [(5, 100), (30, 150)] {
            let conf = format!("dock_pos = {edge}\ntext_scale = {text}\n");
            let mut t = Dock::start(&["--outputs", "2", "--size", "1280x720"], &panel, pinned, &conf);
            let grown = |px: i32| px * text / 100;
            let vertical = edge != "bottom";
            let (screen, dock) = (t.screen(), t.surface());
            assert_eq!((dock.output.as_str(), screen.0), ("HEADLESS-2", 1280), "the dock is on the second screen");
            let away = (screen.0 + 640, 100);
            // the free room along the dock, and the side of the dock's surface that the cards are at
            let (from, to) = if vertical { (grown(28), 720) } else { (screen.0, screen.0 + 1280) };
            for app in [0, pinned / 2, pinned - 1] {
                let _w = t.open(app);
                t.ctl("pointer", away);
                t.d.at_rest();
                let (before, icon) = (t.picture(), t.icon(app));
                for menu in [false, true] {
                    let what = format!("{}, app {app} of {pinned}, {edge}", if menu { "the menu" } else { "the window list" });
                    t.ctl("pointer", icon.middle());
                    if menu {
                        t.d.comp.must("click right");
                    }
                    t.wait_popup(&what, true);
                    let card = t.card(&before);
                    if app == pinned / 2 {
                        keep_shot(&t.picture(), &format!("dock-{edge}-{pinned}-{}", if menu { "menu" } else { "list" }));
                    }
                    let (at, _) = t.turned(vertical, (card.0, card.1));
                    let (long, _) = t.turned(vertical, (card.2, card.3));
                    let (middle, _) = t.turned(vertical, icon.middle());
                    let want = (middle - long / 2).clamp(from + grown(10), to - grown(10) - long);
                    assert!((at - want).abs() <= 2, "{what}: {card:?} beside {icon:?}, from {at}, not {want}");
                    let gap = match edge {
                        "left" => card.0 - (dock.at.0 + dock.size.0),
                        "right" => dock.at.0 - (card.0 + card.2),
                        _ => dock.at.1 - (card.1 + card.3),
                    };
                    assert!((gap - grown(4)).abs() <= 1, "{what}: {gap} px from the dock: {card:?} {dock:?}");
                    if !menu {
                        // slowly from the icon over the shelf's side to the list: longer everywhere than it waits before it goes
                        let out = |by: i32| match edge {
                            "left" => (icon.at.0 + icon.size.0 + by, icon.middle().1),
                            "right" => (icon.at.0 - 1 - by, icon.middle().1),
                            _ => (icon.middle().0, icon.at.1 - 1 - by),
                        };
                        for by in [7, 11] {
                            t.ctl("pointer", out(by));
                            std::thread::sleep(Duration::from_millis(600));
                            assert!(t.popup(), "{what}: it went with the pointer {by} px from the icon");
                        }
                        t.ctl("pointer", (card.0 + card.2 / 2, card.1 + card.3 / 2));
                        std::thread::sleep(Duration::from_millis(600));
                        assert!(t.popup(), "{what}: it went with the pointer on it");
                    }
                    t.ctl("pointer", away);
                    if menu {
                        t.d.comp.must("click");
                    }
                    t.wait_popup(&format!("{what}: it goes"), false);
                }
            }
            assert!(t.d.p.running(), "{}", t.d.p.log());
        }
    }
}

/// The name of the app under the pointer stands beside its icon on every edge without a wait, goes along from icon to icon, and goes when
/// the window list or a menu opens, and with the pointer. A finger has none.
#[test]
fn a_name_stands_beside_the_icon_under_the_pointer() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "the dock's names");
    for (edge, text, moves) in [("bottom", 100, "yes"), ("left", 150, "yes"), ("right", 100, "yes"), ("bottom", 100, "no")] {
        let conf = format!("dock_pos = {edge}\ntext_scale = {text}\nreduce_motion = {moves}\n");
        let mut t = Dock::start(&["--size", "1280x720"], &panel, 5, &conf);
        let (what, away) = (format!("{edge}, {text} %, reduce motion {moves}"), (640, 200));
        let name = |t: &Dock| layer(&t.d.comp.layers(), "yggdrasil-dock-name").filter(|l| l.size.0 > 0).cloned();
        let _w = t.open(3);
        t.ctl("pointer", away);
        t.d.at_rest();
        let rest = t.icons();
        assert_eq!(rest.len(), 5, "{what}: {rest:?}");
        assert!(name(&t).is_none(), "{what}: the pointer is not on it");
        let mut places = vec![];
        for app in [0, 1, 4] {
            t.ctl("pointer", rest[app].middle());
            // (beside its icon: that it is there says nothing yet about whose name it is)
            t.d.comp.wait(LONG, &format!("{what}: the name of {app}"), |c| {
                let Some(n) = layer(&c.layers(), "yggdrasil-dock-name").cloned() else { return false };
                let (icon, at) = (rest[app].middle(), (n.at.0 + n.size.0 / 2, n.at.1 + n.size.1 / 2));
                n.size == (280 * text / 100, 28 * text / 100)
                    && if edge == "bottom" { (at.0 - icon.0).abs() <= 1 } else { (at.1 - icon.1).abs() <= 1 }
            });
            t.d.at_rest();
            let (n, icon, pic) = (name(&t).unwrap(), t.icon(app), t.picture());
            let gap = match edge {
                "left" => n.at.0 - (icon.at.0 + icon.size.0),
                "right" => icon.at.0 - (n.at.0 + n.size.0),
                _ => icon.at.1 - (n.at.1 + n.size.1),
            };
            assert!((8..=18).contains(&gap), "{what}: {gap} px from the icon: {n:?} {icon:?}");
            // its card is there: what is at the side of the surface that is at the icon is not the wallpaper
            let (x, y) = match edge {
                "left" => (n.at.0 + 5, n.at.1 + n.size.1 / 2),
                "right" => (n.at.0 + n.size.0 - 6, n.at.1 + n.size.1 / 2),
                _ => (n.at.0 + n.size.0 / 2 - 24, n.at.1 + 5),
            };
            assert_ne!(pic.at(x as usize, y as usize), pic.at(away.0 as usize, away.1 as usize), "{what}: nothing at {x}, {y}");
            if app == 1 {
                keep_shot(&pic, &format!("dock-name-{edge}-{text}-{moves}"));
            }
            places.push(n.at);
        }
        assert!(places[0] != places[1] && places[1] != places[2], "{what}: {places:?}");
        assert!(!t.popup(), "{what}: an app without a window has no list");

        // an open app: its window list comes and has the name itself
        t.ctl("pointer", rest[3].middle());
        t.wait_popup(&format!("{what}: the list"), true);
        t.d.at_rest();
        assert!(name(&t).is_none(), "{what}: the list is open");
        // on to the next icon: the list goes, and the name is back
        t.ctl("pointer", rest[4].middle());
        t.d.comp.wait(LONG, "the next one's name", |c| layer(&c.layers(), "yggdrasil-dock-name").is_some());
        t.d.comp.must("click right");
        t.wait_popup(&format!("{what}: the menu"), true);
        t.d.at_rest();
        assert!(name(&t).is_none(), "{what}: the menu is open");
        t.ctl("pointer", away);
        t.d.comp.must("click");
        t.wait_popup(&format!("{what}: the menu goes"), false);

        t.ctl("pointer", rest[0].middle());
        t.d.comp.wait(LONG, "the name again", |c| layer(&c.layers(), "yggdrasil-dock-name").is_some());
        t.ctl("pointer", away);
        t.d.comp.wait(LONG, "the name goes with the pointer", |c| layer(&c.layers(), "yggdrasil-dock-name").is_none());
        t.ctl("touch-down 0", rest[0].middle());
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(30));
            assert!(name(&t).is_none(), "{what}: a finger is on it");
        }
        t.d.comp.must("touch-up 0");
        t.d.at_rest();
        assert!(name(&t).is_none(), "{what}: a finger was on it");
        assert!(t.d.p.running(), "{}", t.d.p.log());
    }
}

/// A dock that hides itself has no room of its own: its cards do not lie over it either.
#[test]
fn the_cards_of_a_hidden_dock_leave_it_free() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "a hidden dock's cards");
    for (edge, at_edge) in [("left", (0, 400)), ("right", (1279, 400)), ("bottom", (640, 719))] {
        let mut t = Dock::start(LAPTOP, &panel, 5, &format!("dock_pos = {edge}\n"));
        let _w = t.open(2);
        t.ctl("pointer", (640, 200));
        t.d.at_rest();
        let (dock, icon) = (t.surface(), t.icon(2));
        let conf = t.d.comp.dir.join("home/.config/yggdrasil/panel.conf");
        let text = std::fs::read_to_string(&conf).unwrap();
        std::fs::write(&conf, format!("{text}dock_autohide = yes\n")).unwrap();
        let out = |c: &Compositor| layer(&c.layers(), "yggdrasil-dock").is_some_and(|d| d.size.0 > 0);
        t.d.comp.wait(LONG, "the dock hidden", |c| !out(c) && layer(&c.layers(), "yggdrasil-dock-edge").is_some());
        t.ctl("pointer", at_edge);
        t.d.comp.wait(LONG, "the dock out", out);
        t.ctl("pointer", icon.middle());
        t.wait_popup("the window list", true);
        t.d.at_rest();
        assert_eq!((t.surface().at, t.surface().size), (dock.at, dock.size));
        assert_eq!(t.icons().len(), 5, "{edge}: the list lies on the dock: {:?}", t.icons());
        // nor does it take the clicks there
        t.ctl("pointer", t.icon(4).middle());
        t.d.comp.must("click right");
        t.wait_popup("the menu of another app", true);
        t.d.at_rest();
        assert_eq!(t.icons().len(), 5, "{edge}: the menu lies on the dock: {:?}", t.icons());
        assert!(t.d.p.running(), "{}", t.d.p.log());
    }
}

/// How far a surface's near side is from its edge, looked at every few milliseconds until it has kept its place (or been away) for a while.
fn way(t: &Dock, name: &str, distance: impl Fn(&LayerInfo) -> i32) -> Vec<i32> {
    let (mut seen, mut still) = (vec![], Instant::now());
    let _l = limit(60, "it comes to rest");
    while still.elapsed() < Duration::from_millis(700) {
        let now = layer(&t.d.comp.layers(), name).filter(|l| l.size.0 > 0).map(&distance);
        if let Some(d) = now.filter(|d| seen.last() != Some(d)) {
            seen.push(d);
            still = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    seen
}

/// The dock and the taskbar that hide slide out from their edge and back behind it, on every edge; nothing runs once they have
/// arrived. The pointer that comes back on the way turns them round, and what is under a pointer that rests is lit when they have
/// arrived. With Reduce motion they are there and gone at once (YGG-360).
#[test]
fn what_hides_slides_out_and_back() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(600, "the slide of the dock and the taskbar");
    let mid = (640, 360);
    for (what, conf, at_edge) in [
        ("dock", "dock_pos = bottom\n", (640, 719)),
        ("dock", "dock_pos = left\n", (0, 360)),
        ("dock", "dock_pos = right\n", (1279, 360)),
        ("taskbar", "layout = windows\ntaskbar_edge = bottom\n", (900, 719)),
        ("taskbar", "layout = windows\ntaskbar_edge = top\n", (900, 0)),
        ("taskbar", "layout = windows\ntaskbar_edge = left\n", (0, 360)),
        ("taskbar", "layout = windows\ntaskbar_edge = right\n", (1279, 360)),
    ] {
        let mut without = 0;
        for moves in [false, true] {
            let what_now = format!("{} moves={moves}", conf.trim().replace('\n', ", "));
            let name = format!("yggdrasil-{what}");
            let gone = |c: &Compositor| {
                let l = c.layers();
                layer(&l, &format!("yggdrasil-{what}")).is_none() && layer(&l, &format!("yggdrasil-{what}-edge")).is_some()
            };
            let still = if moves { "no" } else { "yes" };
            let conf = format!("{conf}{what}_autohide = yes\nreduce_motion = {still}\n");
            // (it starts with the dock in sight, which the harness waits for)
            let mut t = Dock::start(LAPTOP, &panel, 5, "");
            t.ctl("pointer", mid);
            t.conf(&conf);
            t.d.comp.wait(LONG, "it is away", gone);
            // the distance between the screen's edge and the surface's side there: less than nothing on the way
            let distance = |l: &LayerInfo| match at_edge {
                (0, _) => l.at.0,
                (_, 0) => l.at.1,
                (1279, _) => 1280 - l.at.0 - l.size.0,
                _ => 720 - l.at.1 - l.size.1,
            };
            t.ctl("pointer", at_edge);
            let out = way(&t, &name, distance);
            assert!(out.last().is_some_and(|d| *d >= 0), "{what_now}: in its place: {out:?}");
            // (at least one place on the way: a busy computer shows few of them)
            if moves {
                assert!(out.len() >= 3 && out[0] < 0 && out.windows(2).all(|w| w[0] < w[1]), "{what_now}: slides out: {out:?}");
            } else {
                assert_eq!(out.len(), 1, "{what_now}: there at once: {out:?}");
            }
            t.d.at_rest();
            // (while it is out it looks where the pointer is, ten times a second: no more than without the slide)
            // (a slide that went on would add some 120. On a busy computer the count differs by up to 17 from one time to the next, so
            // too many are counted again)
            let most = if moves { without + 20 } else { u64::MAX };
            let ticks = at_rest(&t.d.p, 2000, most);
            println!("{what_now}: {out:?}, at rest {ticks} wake-ups in 2 s");
            if moves {
                assert!(ticks <= most, "{what_now}: out and at rest: {ticks} wake-ups in 2 s, {without} without the slide");
            } else {
                without = ticks;
            }

            t.ctl("pointer", mid);
            let back = way(&t, &name, distance);
            assert!(gone(&t.d.comp), "{what_now}: gone");
            if moves {
                assert!(back.len() >= 3 && back.windows(2).all(|w| w[0] > w[1]), "{what_now}: slides back: {back:?}");
                assert_eq!(back[0], *out.last().unwrap(), "{what_now}: from its place");
            } else {
                assert_eq!(back.len(), 1, "{what_now}: gone at once: {back:?}");
            }
            t.sleep(300);
            let ticks = wakeups(&t.d.p, 2000);
            assert!(ticks <= 6, "{what_now}: away: {ticks} wake-ups in 2 s");
            assert!(t.d.p.running(), "{}", t.d.p.log());
        }
    }
}

/// The pointer comes back while the dock is on its way behind the edge: it turns round where it is, and what lies under the pointer
/// that rests at the edge is lit once it has arrived.
#[test]
fn a_dock_on_its_way_back_turns_round() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "a dock that turns round");
    let mut t = Dock::start(LAPTOP, &panel, 5, "reduce_motion = no\n");
    t.conf("dock_autohide = yes");
    let below = |t: &Dock| layer(&t.d.comp.layers(), "yggdrasil-dock").map(|l| 720 - l.at.1 - l.size.1);
    t.d.comp.wait(LONG, "it is away", |c| layer(&c.layers(), "yggdrasil-dock-edge").is_some());
    t.ctl("pointer", (640, 719));
    let gap = *way(&t, "yggdrasil-dock", |l| 720 - l.at.1 - l.size.1).last().unwrap();
    let mut turned = 0;
    for _ in 0..12 {
        t.ctl("pointer", (640, 300));
        t.d.comp.wait(LONG, "it sets off", |_| below(&t) != Some(gap));
        if below(&t).is_none() {
            // (too late this time)
            t.ctl("pointer", (640, 719));
            _ = way(&t, "yggdrasil-dock", |l| 720 - l.at.1 - l.size.1);
            continue;
        }
        t.ctl("pointer", (640, 700));
        let rest = way(&t, "yggdrasil-dock", |l| 720 - l.at.1 - l.size.1);
        if rest.last() == Some(&gap) {
            turned += 1;
            break;
        }
    }
    assert_eq!(turned, 1, "it came back: {:?}", below(&t));
    t.d.at_rest();
    // the pointer has not moved since: the app under it is told
    t.d.comp.wait(LONG, "the name of the app under the pointer", |c| layer(&c.layers(), "yggdrasil-dock-name").is_some());
    assert!(t.d.p.running(), "{}", t.d.p.log());
}

/// An app of the middle part is pinned where it is let go beyond the line, and goes back when it is not let go there; a pinned one that
/// is dragged out stays pinned, at the end. With the pointer and with a finger.
#[test]
fn an_open_app_is_pinned_by_dragging_it_over_the_line() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "dragging in the dock");
    let mut t = Dock::start(LAPTOP, &panel, 3, "");
    let _open = [t.open(6), t.open(4)];
    t.wait_order("two open apps after the pinned ones", &[0, 1, 2, 6, 4]);
    keep_shot(&t.picture(), "dock-three-parts");
    let list = t.list();
    let at = |t: &Dock, app: usize| t.icon(app).middle();

    // over the line it is shown where it would go; nothing is saved before it is let go
    let (from, to) = (at(&t, 4), at(&t, 1));
    t.ctl("pointer", from);
    t.d.comp.must("press");
    t.goes("pointer", from, to);
    t.wait_order("the app over the line", &[0, 4, 1, 2, 6]);
    keep_shot(&t.picture(), "dock-dragged-over-the-line");
    assert_eq!(t.list(), list);
    // back, and let go there: as it was
    t.goes("pointer", to, from);
    t.wait_order("the app back in its part", &[0, 1, 2, 6, 4]);
    t.d.comp.must("release");
    t.d.at_rest();
    assert_eq!((t.order(), t.list()), (vec![0, 1, 2, 6, 4], list));

    // let go beyond the line
    t.ctl("pointer", from);
    t.d.comp.must("press");
    t.goes("pointer", from, to);
    t.d.comp.must("release");
    t.wait_list(&[0, 4, 1, 2]);
    t.wait_order("the app pinned", &[0, 4, 1, 2, 6]);

    // a pinned one dragged to the end of the dock
    let (from, end) = (at(&t, 0), at(&t, 6));
    t.ctl("pointer", from);
    t.d.comp.must("press");
    t.goes("pointer", from, (end.0 + 40, end.1));
    t.d.comp.must("release");
    t.wait_list(&[4, 1, 2, 0]);
    t.wait_order("still pinned", &[4, 1, 2, 0, 6]);

    // within the middle part the order is that of opening
    let _more = t.open(5);
    t.wait_order("a third open app", &[4, 1, 2, 0, 6, 5]);
    let (from, to) = (at(&t, 5), at(&t, 6));
    t.ctl("pointer", from);
    t.d.comp.must("press");
    t.goes("pointer", from, (to.0 - 8, to.1));
    t.d.comp.must("release");
    t.d.at_rest();
    assert_eq!(t.order(), [4, 1, 2, 0, 6, 5]);

    // a finger's tap is a click. (The panel hears of the touchscreen with the first finger on it, so that one may be lost)
    let end = Instant::now() + Duration::from_secs(LONG);
    while !t.d.comp.focus().contains(&id(6)) {
        assert!(Instant::now() < end, "a finger's tap: {}", t.d.comp.focus());
        t.ctl("touch-down 0", at(&t, 6));
        t.d.comp.must("touch-up 0");
        t.d.at_rest();
    }
    let (from, to) = (at(&t, 5), at(&t, 4));
    t.ctl("touch-down 0", from);
    t.goes("touch-move 0", from, to);
    t.wait_order("over the line with a finger", &[5, 4, 1, 2, 0, 6]);
    t.d.comp.must("touch-up 0");
    t.wait_list(&[5, 4, 1, 2, 0]);
    t.wait_order("pinned with a finger", &[5, 4, 1, 2, 0, 6]);

    // pressed and not dragged it is a click: the window comes to the front
    assert!(!t.d.comp.focus().contains(&id(4)), "{}", t.d.comp.focus());
    t.ctl("pointer", at(&t, 4));
    t.d.comp.must("click");
    t.d.comp.wait(LONG, "the app's window in front", |c| c.focus().contains(&id(4)));
    assert!(t.d.p.running(), "{}", t.d.p.log());
}

/// An app can be pinned where nothing is pinned: a line stands before the first icon while it is dragged.
#[test]
fn the_first_app_is_pinned_by_dragging_it() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(120, "the first pinned app");
    let mut t = Dock::start(LAPTOP, &panel, 0, "");
    let _open = [t.open(7), t.open(3)];
    t.wait_order("two open apps", &[7, 3]);
    let (from, to) = (t.icon(3).middle(), t.surface().at);
    t.ctl("pointer", from);
    t.d.comp.must("press");
    t.goes("pointer", from, (to.0 + 2, from.1));
    t.wait_order("before the line", &[3, 7]);
    t.d.comp.must("release");
    // (the list names an app that is not installed: "nothing pinned" to these tests)
    let file = t.d.comp.dir.join("home/.config/yggdrasil/dock");
    t.d.comp.wait(LONG, "it is pinned", |_| std::fs::read_to_string(&file).is_ok_and(|l| l.lines().any(|l| l == id(3))));
    t.d.at_rest();
    assert_eq!(t.order(), [3, 7]);
}

/// The open apps that are not pinned stand in the order in which they were opened, whichever window of theirs is the oldest and
/// whichever has the focus; one leaves with its last window. A pinned app stays where it is when it is opened.
#[test]
fn open_apps_stand_in_the_order_they_were_opened_in() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "the order of the open apps");
    let mut t = Dock::start(LAPTOP, &panel, 3, "");
    let pinned_only = t.surface().size;
    assert_eq!(pinned_only.0, 28 + 4 * 44 + 3 * 10 + 11, "a line before the Trash");
    let first = t.open(7);
    t.wait_order("an app that is not pinned", &[0, 1, 2, 7]);
    assert_eq!(t.surface().size.0, pinned_only.0 + 44 + 10 + 11, "and a line before it");
    let three = t.open(3);
    t.wait_order("another one", &[0, 1, 2, 7, 3]);
    let _pinned = t.open(1);
    t.d.at_rest();
    assert_eq!(t.order(), [0, 1, 2, 7, 3], "a pinned app that is opened");
    // its first window goes, a newer one stays
    let second = t.open(7);
    t.d.at_rest();
    t.close(first);
    t.d.at_rest();
    assert_eq!(t.order(), [0, 1, 2, 7, 3], "an app with a window left");
    t.close(second);
    t.wait_order("its last window closed", &[0, 1, 2, 3]);
    let _again = t.open(7);
    t.wait_order("opened again", &[0, 1, 2, 3, 7]);
    t.close(three);
    t.close(_again);
    t.wait_order("both closed", &[0, 1, 2]);
    assert_eq!(t.surface().size, pinned_only);
}

/// Opening the fortieth app makes the icons smaller, not the room of the windows.
#[test]
fn no_window_moves_when_the_fortieth_app_opens() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(300, "forty apps");
    let mut t = Dock::start(LAPTOP, &panel, 9, "");
    let (_k, _p) = t.c.input();
    let mut open = vec![t.open(9)];
    t.wait_order("ten apps", &(0..10).collect::<Vec<_>>());
    let w = &open[0];
    t.d.comp.must("key super+Up");
    let info = settle(&t.d.comp, &mut t.c, w, &id(9), 0xff202020);
    assert!(info.has("maximized"), "{info:?}");
    let was = info.rect();
    let (room, dock) = (free_of(&t.d.comp), t.surface());
    assert_eq!(t.icon(0).size, (44, 44));
    for app in 10..APPS {
        open.push(t.open(app));
    }
    t.wait_order("forty apps", &(0..APPS).collect::<Vec<_>>());
    let (icon, now) = (t.icon(39), t.surface());
    assert!(icon.size.0 < 44 && icon.size.0 >= 16, "{icon:?}");
    assert_eq!((free_of(&t.d.comp), now.size.1, now.at.1), (room, dock.size.1, dock.at.1), "the dock's room stays");
    assert_eq!(t.d.comp.window(&id(9)).unwrap().rect(), was);
    // beside the thinner shelf the pointer is on what is there, not on the dock
    let all = Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right;
    let ground = t.c.layer_with(0, Layer::Bottom, "test-ground", all, (0, 0), -1, KeyboardInteractivity::None);
    t.c.draw_layer(&ground, 0xff102030);
    for (y, beside) in [(now.at.1 + 2, true), (icon.middle().1, false), (now.at.1 + 2, true)] {
        t.ctl("pointer", (icon.middle().0, y));
        t.c.roundtrip();
        assert_eq!(t.c.state.pointer_on == Some(ground.surface.id()), beside, "{y}, the dock from {}", now.at.1);
    }
    assert!(t.d.p.running(), "{}", t.d.p.log());
}

#[path = "dock_cards.rs"]
mod cards;
#[path = "dock_drag.rs"]
mod drag;
#[path = "dock_keys.rs"]
mod keys;
#[path = "dock_shelf.rs"]
mod shelf;

/// Where `colour` is to be seen on the dock's (or the taskbar's) surface `name`.
fn seen(t: &Dock, name: &str, colour: (u8, u8, u8)) -> Option<Place> {
    let s = layer(&t.d.comp.layers(), name).cloned()?;
    let pic = t.d.comp.screenshot(&s.output);
    let mut r: Option<Place> = None;
    for y in s.at.1..s.at.1 + s.size.1 {
        for x in s.at.0..s.at.0 + s.size.0 {
            if pic.at(x as usize, y as usize) == colour {
                let (a, b, c, d) = r.unwrap_or((x, y, x, y));
                r = Some((a.min(x), b.min(y), c.max(x), d.max(y)));
            }
        }
    }
    r.map(|(a, b, c, d)| (a, b, c - a + 1, d - b + 1))
}

/// Two guests of Limbo's with windows that call themselves what an app here is called: each guest is one thing in the dock, in its
/// colour, and the app has its own window alone (YGG-747). The same on the taskbar.
#[test]
fn a_guest_stands_in_the_dock_as_itself() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "guests in the dock");
    const GREEN: (u8, u8, u8) = (52, 168, 83);
    const RED: (u8, u8, u8) = (224, 60, 70);
    let mut t = Dock::start(LAPTOP, &panel, 2, "");
    let _app = t.open(0);
    let (mut lab, _lab_open) = common::guest::guest(&t.d.comp, "guest/lab/green");
    let (mut old, _old_open) = common::guest::guest(&t.d.comp, "guest/old/red/throwaway");
    for (of_lab, n) in [(true, 1), (true, 2), (false, 1)] {
        let c = if of_lab { &mut lab } else { &mut old };
        let w = c.window(&id(0), &format!("A window of {n}"));
        c.draw(&w, (200, 120), 0xff202020);
    }
    for name in ["yggdrasil-dock", "yggdrasil-taskbar"] {
        if name == "yggdrasil-taskbar" {
            std::fs::write(t.d.comp.dir.join("home/.config/yggdrasil/panel.conf"), "reduce_motion = yes\nlayout = windows\n").unwrap();
        }
        t.d.comp.wait(LONG, name, |_| seen(&t, name, GREEN).is_some() && seen(&t, name, RED).is_some());
        t.d.at_rest();
        let (green, red) = (seen(&t, name, GREEN).unwrap(), seen(&t, name, RED).unwrap());
        keep_shot(&t.d.comp.screenshot("HEADLESS-1"), &format!("guests-{name}"));
        assert_eq!((green.1, green.2, green.3), (red.1, red.2, red.3), "{name}: one picture each, its two windows in one");
        assert!(red.0 > green.0, "{name}: in the order they were opened in");
        if name == "yggdrasil-dock" {
            assert_eq!((green.2, green.3, red.0 - green.0), (44, 44, 54), "as large as an icon, side by side");
            assert_eq!(t.order(), [0, 1], "the app here is there once");
        }
        // the list of its windows, and its menu
        let (at, away) = ((green.0 + green.2 / 2, green.1 + green.3 / 2), (640, 100));
        for menu in [false, true] {
            let what = format!("{name}, {}", if menu { "menu" } else { "list" });
            t.ctl("pointer", at);
            if menu {
                t.d.comp.must("click right");
            }
            t.wait_popup(&what, true);
            t.d.at_rest();
            keep_shot(&t.d.comp.screenshot("HEADLESS-1"), &format!("guests-{name}-{}", if menu { "menu" } else { "list" }));
            t.ctl("pointer", away);
            if menu {
                t.d.comp.must("click");
            }
            t.wait_popup(&what, false);
        }
    }
    assert!(t.d.p.running(), "{}", t.d.p.log());
}

/// The Windows-style taskbar has the Recycle Bin (YGG-361): it fills as a file is deleted, a click opens it in Minos, its menu empties it,
/// and switched off in panel.conf it goes at once.
#[test]
fn the_taskbar_has_the_recycle_bin() {
    let Some(panel) = program("YGGDRASIL_TEST_PANEL") else { return };
    let _l = limit(200, "the Recycle Bin");
    const BAR: &str = "yggdrasil-taskbar";
    const EMPTY: (u8, u8, u8) = (52, 168, 83);
    const FULL: (u8, u8, u8) = (224, 60, 70);
    let mut t = Dock::start(LAPTOP, &panel, 2, "");
    let home = t.d.comp.dir.join("home");
    // (the panel reads the pack's folders when it starts and when the pack changes)
    let pack = home.join(".local/share/icons/bins/64x64/places");
    std::fs::create_dir_all(&pack).unwrap();
    solid_png(&pack.join("user-trash.png"), (64, 64), EMPTY);
    solid_png(&pack.join("user-trash-full.png"), (64, 64), FULL);
    std::fs::write(home.join(".config/yggdrasil/appearance.conf"), "style = dark\nicons = bins\n").unwrap();
    let conf = |more: &str| {
        std::fs::write(home.join(".config/yggdrasil/panel.conf"), format!("reduce_motion = yes\nlayout = windows\n{more}")).unwrap()
    };
    conf("");
    t.d.comp.wait(LONG, "the empty bin on the taskbar", |_| seen(&t, BAR, EMPTY).is_some());
    t.d.at_rest();
    let at = seen(&t, BAR, EMPTY).unwrap();
    keep_shot(&t.d.comp.screenshot("HEADLESS-1"), "recycle-bin-empty");
    assert_eq!((at.2, at.3), (24, 24), "as large as an app's icon: {at:?}");
    assert!(at.0 > 1280 / 2, "toward the far end: {at:?}");

    let files = home.join(".local/share/Trash/files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("a letter"), "x").unwrap();
    t.d.comp.wait(LONG, "the full bin", |_| seen(&t, BAR, FULL) == Some(at) && seen(&t, BAR, EMPTY).is_none());

    let middle = (at.0 + 12, at.1 + 12);
    let started = home.join("minos-was-started");
    let asked = |t: &Dock, what: &str, end: &str| {
        t.d.comp.wait(LONG, what, |_| std::fs::read_to_string(&started).is_ok_and(|a| a.trim_end().ends_with(end)));
        std::fs::remove_file(&started).unwrap();
    };
    t.ctl("pointer", middle);
    t.d.comp.must("click");
    asked(&t, "the bin open in Minos", "Trash/files");
    t.d.comp.must("click right");
    t.wait_popup("its menu", true);
    t.d.at_rest();
    keep_shot(&t.d.comp.screenshot("HEADLESS-1"), "recycle-bin-menu");
    // Open, and Empty Recycle Bin: rows of 30 in a card that ends 10 above the taskbar, with 6 of room in it
    t.ctl("pointer", (middle.0, 720 - 48 - 10 - 6 - 15));
    t.d.comp.must("click");
    asked(&t, "the question whether to empty it", "trash: --empty-trash");

    conf("taskbar_bin = no\n");
    t.d.comp.wait(LONG, "no bin", |_| seen(&t, BAR, FULL).is_none());
    assert!(layer(&t.d.comp.layers(), BAR).is_some() && t.d.p.running(), "{}", t.d.p.log());
}
