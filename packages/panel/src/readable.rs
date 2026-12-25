//! Whether what the panel writes can be read: while a test draws, each text is measured against the ground it is written on. The
//! cards are drawn here in both styles, with every accent that Settings offers and with high contrast.

use crate::drawn::Moment;
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::shell::{self, Model, PowerAct};
use crate::{addons, apps::App, assist, cheatsheet, confirm, fylgja, notify, quick, stats, taskbar, tones, tray, trayui, zones};
use resvg::tiny_skia::Pixmap;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

/// A text, the contrast it has, its colour and its ground's.
type Seen = (String, f32, Rgba, [u8; 3]);

thread_local! {
    /// the accent, and the one on what is dark in both styles
    static ACCENT: Cell<Option<[[u8; 3]; 2]>> = const { Cell::new(None) };
    static SEEN: RefCell<Option<Vec<Seen>>> = const { RefCell::new(None) };
}

/// The accent of this test alone, 1 for `night_accent`: the panel's own is one for all threads.
pub fn accent(which: usize) -> Option<u32> {
    let [r, g, b] = ACCENT.get()?[which];
    Some(u32::from_be_bytes([0, r, g, b]))
}

/// One of Settings' accents for this test.
pub fn set_accent(name: &str) {
    ACCENT.set(Some([accents().iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("{name} is none of Settings'")).1; 2]));
}

/// `text` is about to be written on `pix` in `ink`, from `x` on, `w` wide and with its middle at `cy`.
pub fn look(pix: &Pixmap, (x, cy, w, size): (f32, f32, f32, f32), ink: Rgba, text: &str) {
    if SEEN.with(|s| s.borrow().is_none()) || text.trim().is_empty() {
        return;
    }
    // (what lies under the middle of its letters; a ground that lets the wallpaper through is taken for whole)
    let (mut sum, mut n) = ([0f32; 3], 0f32);
    for y in (cy - size * 0.3) as i32..=(cy + size * 0.3) as i32 {
        for x in x as i32..=(x + w) as i32 {
            let at = (x >= 0 && y >= 0).then(|| pix.pixel(x as u32, y as u32)).flatten().filter(|p| p.alpha() >= 100);
            let Some(p) = at.map(|p| p.demultiply()) else { continue };
            sum = [sum[0] + f32::from(p.red()), sum[1] + f32::from(p.green()), sum[2] + f32::from(p.blue())];
            n += 1.0;
        }
    }
    if n == 0.0 {
        return;
    }
    let ground = sum.map(|v| v / n);
    let a = f32::from(ink.3) / 255.0;
    let over = |i: u8, g: f32| (f32::from(i) * a + g * (1.0 - a)).round() as u8;
    let mixed = [over(ink.0, ground[0]), over(ink.1, ground[1]), over(ink.2, ground[2])];
    let ground = ground.map(|v| v.round() as u8);
    let ratio = yggdrasil_conf::contrast::ratio(mixed, ground);
    SEEN.with(|s| s.borrow_mut().as_mut().unwrap().push((text.into(), ratio, ink, ground)));
}

/// What `draw` writes.
fn written(draw: impl FnOnce()) -> Vec<Seen> {
    SEEN.set(Some(vec![]));
    draw();
    SEEN.take().unwrap()
}

fn app(id: &str) -> App {
    App {
        id: id.into(),
        name: format!("App {id}"),
        icon: "no such icon".into(),
        exec: "true".into(),
        wm_class: String::new(),
        no_display: false,
        categories: vec!["Utility".into()],
        terminal: false,
        keywords: vec![],
    }
}

/// An add-on that uses each part a card can have.
fn addon() -> addons::View {
    use addons::{Block, Button, Line, Row, Tab};
    let line = |alert| Line { title: "Weekly".into(), value: "31%".into(), percent: Some(31.0), note: "resets in 16 h".into(), alert };
    let button = |accent| Button { id: "b".into(), label: "Start".into(), accent, ..Default::default() };
    let row = |on| Row { id: "r".into(), title: "A row".into(), note: "its note".into(), value: "12".into(), on, close: false };
    addons::View {
        id: "addon".into(),
        name: "An add-on".into(),
        text: "31%".into(),
        help: "What it is for.".into(),
        tabs: ["One", "Two"].map(|label| Tab { label: label.into(), ..Default::default() }).to_vec(),
        lines: vec![line(false), line(true)],
        settings: Some(vec!["true".into()]),
        act: Some(vec!["true".into()]),
        card: vec![
            Block::Big { text: "12:00".into(), caption: "left".into(), progress: None },
            Block::Section("A part".into()),
            Block::Buttons { items: vec![button(true), button(false)], columns: 2 },
            Block::Stepper { label: "Minutes".into(), value: "25".into(), minus: "m".into(), plus: "p".into() },
            Block::Field { id: "f".into(), hint: "A hint".into(), value: String::new(), submit: "s".into() },
            Block::List(vec![row(true), row(false)]),
            Block::Text { text: "Some words".into(), dim: false },
            Block::Text { text: "Faint words".into(), dim: true },
        ],
        ..Default::default()
    }
}

/// A panel with something of everything.
fn model(dark: bool) -> Model {
    let mut m = quick::tests_model();
    m.dark = dark;
    *m.apps = ["one", "two", "three"].map(app).to_vec();
    m.pinned = vec!["one".into(), "two".into()];
    m.addons = vec![addon()];
    (m.clock, m.clock_secs, m.date, m.user) = ("16:41".into(), "16:41:23".into(), "Wed 2 Dec".into(), "Example User".into());
    (m.notch_open, m.notch_w) = (true, 440.0);
    let f = &mut m.fylgja;
    f.snap = fylgja::Snapshot {
        ready: true,
        slow_ready: true,
        master: Some((60, false)),
        apps: vec![fylgja::AppVol { id: 1, name: "Player".into(), percent: 40 }],
        wifi: Some((true, "Example".into())),
        bt: Some((false, String::new())),
        sinks: vec![("a".into(), "Speakers".into()), ("b".into(), "Headphones".into())],
        default_sink: "a".into(),
        cpu: 30,
        mem: (4000, 16000),
        disk: (100, 500),
        temp: Some(50),
        ..Default::default()
    };
    f.quick.brightness = Some(50);
    f.quick.networks = quick::parse_networks("*:72:WPA2:Example\n:80:WPA2:Cafe\n:40::Library\n", "Example:802-11-wireless\n");
    f.quick.devices =
        quick::parse_devices("Device AA:BB:CC:DD:EE:01 Headphones\nDevice AA:BB:CC:DD:EE:02 Mouse\n", "Device AA:BB:CC:DD:EE:02 Mouse\n");
    let top = |comm: &str| stats::TopApp { comm: comm.into(), cpu: 12.0, rss_mb: 300 };
    f.stats = stats::StatsSnap {
        ready: true,
        cpu_name: "Processor".into(),
        cpu_percent: 40,
        cpu_ghz: 3.5,
        procs: 300,
        gpu: Some(stats::Gpu { name: "Graphics".into(), percent: 50, clock_mhz: 1500, vram_used_mb: 2000, vram_total_mb: 8000 }),
        mem_used_mb: 4000,
        mem_total_mb: 16000,
        mem_free_mb: 12000,
        disk_name: "Disk".into(),
        disk_used_gb: 100,
        disk_total_gb: 500,
        down_bps: 1000,
        up_bps: 100,
        uptime_s: 4000,
        top_cpu: vec![top("one"), top("two")],
        top_ram: vec![top("one"), top("two")],
    };
    for (id, urgency) in [(1, 1), (2, 2)] {
        let mut n = notify::tests::n(id, "Messages", "A title", 100 + u64::from(id));
        (n.body, n.urgency, n.actions) = ("Some words".into(), urgency, vec![("a".into(), "Allow".into()), ("b".into(), "Deny".into())]);
        m.notifs.add(n);
    }
    m
}

/// Each card of the panel by its name, and what is written on it. A pointer is on nothing.
fn cards(dark: bool, fonts: &Fonts, icons: &mut Icons) -> Vec<(String, Vec<Seen>)> {
    let away = (-9.0, -9.0);
    let m = model(dark);
    let mut pix = Pixmap::new(1280, 900).unwrap();
    let mut all: Vec<(String, Vec<Seen>)> = vec![];
    let mut card = |name: String, draw: &mut dyn FnMut(&mut Pixmap)| all.push((name, written(|| draw(&mut pix))));
    for page in [quick::Page::Main, quick::Page::Wifi, quick::Page::Bluetooth, quick::Page::Sound] {
        let st = quick::QState { page, tiles: 0 };
        card(format!("quick settings, {page:?}"), &mut |pix| _ = quick::paint(pix, 1.0, &m, &st, away, fonts, icons));
    }
    for section in 0..6 {
        let st = fylgja::FyState { section, open: true, ..Default::default() };
        card(format!("Fylgja, section {section}"), &mut |pix| {
            _ = fylgja::paint(pix, 1.0, &m, &st, 1.0, away, &Moment::now(), fonts, icons)
        });
    }
    let mut toasts = notify::Toasts::default();
    [1, 2].iter().for_each(|id| toasts.add(*id));
    toasts.fill(&m.notifs, None, 900.0, |n| notify::toast_heights(n, fonts));
    card("pop-ups".into(), &mut |pix| _ = notify::paint_toasts(pix, 1.0, &m.notifs, &toasts, None, None, notify::now_secs(), fonts, icons));
    let mut chat = notify::tests::n(3, "Messages", "A title", 103);
    chat.actions = vec![(notify::INLINE_REPLY.into(), "Reply".into())];
    let (mut store, mut toasts) = (notify::Store::default(), notify::Toasts::default());
    store.add(chat);
    toasts.add(3);
    toasts.fill(&store, None, 900.0, |n| notify::toast_heights(n, fonts));
    for text in ["", "on my way"] {
        let reply = notify::Reply { id: 3, text: text.into(), typing: true };
        card(format!("a pop-up's reply, {text:?}"), &mut |pix| {
            _ = notify::paint_toasts(pix, 1.0, &store, &toasts, None, Some(&reply), notify::now_secs(), fonts, icons);
        });
    }
    card("an add-on's card".into(), &mut |pix| _ = shell::paint_addon(pix, 1.0, &m, 0, fonts, icons, None, None));
    let layouts = yggdrasil_conf::zones::builtin();
    let monitor = yggdrasil_conf::zones::Monitor {
        name: "DP-1".into(),
        x: 0,
        y: 0,
        width: 1280,
        height: 900,
        scale: 1.0,
        transform: 0,
        reserved: [0, 28, 0, 70],
    };
    let win = |n: &str| assist::Win { address: n.into(), class: n.into(), title: format!("Window {n}") };
    let a = assist::Assist {
        monitor: monitor.clone(),
        layout: layouts[0].clone(),
        gap: 8,
        empty: vec![1],
        wins: vec![win("one"), win("two")],
        sel: 0,
        scroll: 0,
    };
    card("the windows for a zone".into(), &mut |pix| _ = assist::paint(pix, 1.0, &a, (0.0, 0.0), &m.apps, None, fonts, icons));
    let z = zones::Session {
        mode: zones::Mode::Pick,
        address: "one".into(),
        monitor,
        layouts,
        gap: 8,
        hover: Some((0, 0)),
        pointer: None,
        moved: Instant::now(),
    };
    card("the zones".into(), &mut |pix| _ = zones::paint(pix, 1.0, &z, fonts, dark));
    let bind = yggdrasil_wm::own::parse_bind("64\tE\tFiles\t-");
    let keys = yggdrasil_conf::shortcuts::list(&bind.into_iter().collect::<Vec<_>>());
    card("the keys".into(), &mut |pix| cheatsheet::paint(pix, 1.0, &keys, dark, fonts));
    for act in [PowerAct::Restart, PowerAct::Shutdown] {
        let c = confirm::Confirm { act, until: Instant::now() + Duration::from_secs(21) };
        card(format!("the question, {act:?}"), &mut |pix| _ = confirm::paint(pix, 1.0, &c, Instant::now(), None, fonts));
    }
    for pane in [false, true] {
        card(format!("the calendar, {pane}"), &mut |pix| _ = shell::paint_calendar(pix, 1.0, &m, Some(0), fonts, pane));
    }
    for (query, power) in [("", false), ("", true), ("app", false)] {
        card(format!("the start menu, {query:?} {power}"), &mut |pix| {
            _ = shell::paint_start(pix, 1.0, &m, query, false, 0, power, away, fonts, icons);
        });
        for focus in [shell::StartFocus::List, shell::StartFocus::Sub, shell::StartFocus::Power] {
            let v = shell::FoldersView {
                query,
                select_all: false,
                scroll: 0,
                focus,
                sel: 0,
                sub_sel: 0,
                power_sel: 0,
                cat: Some(0),
                sub_scroll: 0,
                power_open: power,
            };
            card(format!("the folders, {query:?} {power} {focus:?}"), &mut |pix| {
                _ = shell::paint_start_folders(pix, 1.0, &m, &v, away, fonts, icons);
            });
        }
    }
    let mut none = Icons::none();
    let items = shell::dock_items(&m);
    let layout = shell::dock_layout(&m, &items, 1280);
    card("the dock".into(), &mut |pix| _ = shell::paint_dock(pix, 1.0, &m, &items, &layout, fonts, &mut none, None));
    let edge = yggdrasil_conf::TaskbarEdge::Bottom;
    card("the taskbar".into(), &mut |pix| _ = taskbar::paint(pix, 1.0, &m, edge, fonts, &mut none, None, &mut Default::default()));
    let item = |id, label: &str, enabled, checked| tray::MenuItem {
        id,
        label: label.into(),
        enabled,
        separator: false,
        checked,
        children: vec![],
    };
    let items = vec![item(1, "Open", true, None), item(2, "Quiet", true, Some(true)), item(3, "Off", false, None)];
    let pop = trayui::TrayPop { anchor_x: 600.0, mode: trayui::TrayMode::Menu { key: "k".into(), items, path: vec![] } };
    card("an app's menu".into(), &mut |pix| _ = trayui::paint(pix, 1.0, &pop, &m, &Default::default(), (away, None), fonts, icons));
    let mut plan = Default::default();
    let mut bar = Pixmap::new(1280, shell::bar_h(&m.conf)).unwrap();
    all.push(("the bar".into(), written(|| _ = shell::paint_bar(&mut bar, 1.0, false, &m, fonts, icons, None, &mut plan))));
    all
}

/// Settings' accents, by name.
fn accents() -> Vec<(String, [u8; 3])> {
    let text = include_str!("../../settings/src/sys.rs");
    let list = text.split_once("pub const ACCENTS: ").unwrap().1.split_once("= [").unwrap().1.split_once("\n];").unwrap().0;
    let number = |w: &str| w.strip_prefix("0x").map_or_else(|| w.parse(), |h| u8::from_str_radix(h, 16)).unwrap();
    let one = |l: &str| {
        let (name, rgb) = l.trim().strip_prefix("(\"")?.split_once("\", [")?;
        let rgb: Vec<u8> = rgb.strip_suffix("]),")?.split(", ").map(number).collect();
        Some((name.to_string(), rgb.try_into().ok()?))
    };
    let all: Vec<_> = list.lines().filter_map(one).collect();
    assert_eq!(all.len(), list.lines().filter(|l| l.trim().starts_with('(')).count());
    all
}

/// How little a text may stand out: WCAG's 4.5:1 but for what is not to catch the eye, or was so before there were other accents.
fn least(card: &str, text: &str) -> f32 {
    match (card.split(',').next().unwrap(), text) {
        // the weekdays' letters and the days of the months beside this one
        ("the calendar", _) => 2.2,
        // a choice that cannot be made, and white on the red of an app that asks for attention
        ("an app's menu", "Off") | ("Fylgja", "2") => 3.6,
        // the small words under a name
        ("quick settings", "Connected" | "In use") => 4.3,
        _ => 4.5,
    }
}

/// The accents that are the lightest and the darkest, and one that takes dark text.
#[test]
fn every_text_on_every_card_can_be_read_in_every_accent() {
    let Some(fonts) = Fonts::load() else { return };
    let mut icons = Icons::new();
    let mut low = std::collections::BTreeSet::new();
    for (high_contrast, accent) in [(false, "White"), (false, "Rosewood"), (false, "Yellow"), (true, "Rosewood")] {
        paint::set_access(&yggdrasil_conf::PanelConf { high_contrast, ..Default::default() });
        set_accent(accent);
        for dark in [true, false] {
            for (card, texts) in cards(dark, &fonts, &mut icons) {
                assert!(!texts.is_empty(), "nothing is written on {card}");
                for (text, ratio, ink, ground) in texts {
                    // (these two lie on the volume, partly on its fill: `what_stands_on_the_accent_is_in_its_ink`)
                    let on_the_volume = card == "Fylgja, section 0" && ["Master", "60%"].contains(&text.as_str());
                    if ratio + 0.01 < least(&card, &text) && !on_the_volume {
                        low.insert(format!(
                            "{ratio:.1}:1 for {text:?} on {card} ({accent}, dark {dark}, high contrast {high_contrast}): {ink:?} on {ground:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(low.is_empty(), "{low:#?}");
}

/// What a button and what is chosen say, in each of Settings' accents, at rest and under the pointer. White on Red has a little less than
/// the rest.
#[test]
fn the_words_on_a_button_and_on_what_is_chosen_read_in_every_accent() {
    for high_contrast in [false, true] {
        paint::set_access(&yggdrasil_conf::PanelConf { high_contrast, ..Default::default() });
        for (name, rgb) in accents() {
            ACCENT.set(Some([rgb; 2]));
            let ink = paint::on_accent();
            let least = if name == "Red" && !high_contrast { 4.2 } else { 4.5 };
            for (what, ground) in
                [("button", paint::button as fn(bool) -> Rgba), ("night button", paint::night_button), ("chosen", paint::chosen)]
            {
                for hot in [false, true] {
                    // (one that lets some of a card through, on either style's)
                    for under in [tones::of(true).card, tones::of(false).card].map(|c| [c.0, c.1, c.2]) {
                        let (g, a) = (ground(hot), f32::from(ground(hot).3) / 255.0);
                        let over = |i: u8, u: u8| (f32::from(i) * a + f32::from(u) * (1.0 - a)).round() as u8;
                        let g = [over(g.0, under[0]), over(g.1, under[1]), over(g.2, under[2])];
                        let ratio = yggdrasil_conf::contrast::ratio([ink.0, ink.1, ink.2], g);
                        assert!(
                            ratio >= least,
                            "{ratio:.1}:1 on what is a {what} in {name}, hot {hot}, high contrast {high_contrast}, {under:?}"
                        );
                    }
                }
            }
        }
    }
}

/// In a colour scheme's light style the accent on what is dark in both styles is another one, and has its own ink.
#[test]
fn a_button_on_what_is_always_dark_is_in_the_accent_for_that() {
    let scheme = &yggdrasil_conf::scheme::SCHEMES[1];
    let [light, dark] = [false, true].map(|dark| scheme.colours(dark).accent.unwrap());
    ACCENT.set(Some([light, dark]));
    assert_eq!(paint::night_button(false), {
        ACCENT.set(Some([dark; 2]));
        paint::button(false)
    });
    ACCENT.set(Some([light, dark]));
    assert_ne!(paint::night_button(false), paint::button(false));
    for hot in [false, true] {
        let (ink, ground) = (paint::on_night_accent(), paint::night_button(hot));
        let ratio = yggdrasil_conf::contrast::ratio([ink.0, ink.1, ink.2], [ground.0, ground.1, ground.2]);
        assert!(ratio >= 4.5, "{ratio:.1}:1, hot {hot}");
    }
}

/// Under the pointer a tile of Fylgja that is on stays in the accent, and its words in the ink for that.
#[test]
fn what_is_under_the_pointer_in_fylgja_can_still_be_read() {
    let Some(fonts) = Fonts::load() else { return };
    let (m, mut icons, mut pix) = (model(true), Icons::none(), Pixmap::new(1280, 900).unwrap());
    set_accent("Yellow");
    let st = fylgja::FyState { section: 0, open: true, ..Default::default() };
    let (_, hits) = fylgja::paint(&mut pix, 1.0, &m, &st, 1.0, (-9.0, -9.0), &Moment::now(), &fonts, &mut icons);
    assert!(!hits.is_empty());
    for h in hits {
        let at = (h.rect.0 + h.rect.2 / 2.0, h.rect.1 + h.rect.3 / 2.0);
        for (text, ratio, ink, ground) in written(|| _ = fylgja::paint(&mut pix, 1.0, &m, &st, 1.0, at, &Moment::now(), &fonts, &mut icons))
        {
            let on_the_volume = ["Master", "60%"].contains(&text.as_str());
            assert!(
                ratio + 0.01 >= least("Fylgja", &text) || on_the_volume,
                "{ratio:.1}:1 for {text:?} with the pointer at {at:?}: {ink:?} on {ground:?}"
            );
        }
    }
}
