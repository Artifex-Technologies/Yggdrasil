//! Nothing that the login or the lock screen shows lies on anything else, in any design (YGG-584, YGG-651): every word that is drawn, the
//! picture of the account, the field, the buttons, the keys and the drop-downs, by the places where they were drawn.

use tiny_skia::Pixmap;

use crate::design::{self, Design, Look, PowerButton, Scene, ALL};
use crate::draw::{fc_match, Fonts};
use crate::osk::{Cap, Keyboard};
use crate::picker::{self, Pick, Picker};
use crate::readable::tests::PLACES;

type Area = (f32, f32, f32, f32);

/// The system's font, and each other one that Settings offers for text and this computer has, with its name: what is placed by the width
/// of the words has to hold in all of them.
pub fn each_font() -> Vec<(&'static str, Fonts)> {
    let Some(usual) = Fonts::for_tests() else { return vec![] };
    let file = fc_match("sans-serif");
    let others = yggdrasil_conf::fonts::SANS.iter().filter(|c| fc_match(c.family) != file).filter_map(|c| {
        // (fc-match answers with another font for one that is not there)
        let found = std::process::Command::new("fc-match").args(["-f", "%{family[0]}", c.family]).output().ok()?;
        let fonts = (found.stdout == c.family.as_bytes()).then(|| Fonts::named(c.family)).flatten();
        if fonts.is_none() {
            eprintln!("not tested with {}: it isn't installed", c.name);
        }
        Some((c.name, fonts?))
    });
    std::iter::once(("the system's font", usual)).chain(others).collect()
}

/// What is on the screen besides the design.
#[derive(Clone, Copy, Debug)]
struct Case<'a> {
    look: Look,
    /// The on-screen keyboard shows.
    keys: bool,
    /// The login screen: with its power buttons, the last of which may ask its question, and the drop-downs that a touch brings.
    login: bool,
    asks: bool,
    drops: bool,
    user: &'a str,
    message: &'a str,
    time: &'a str,
}

/// Something on the screen: what it is or says, its size when it is a word, and where it is.
#[derive(Clone, Debug)]
struct Thing {
    what: String,
    size: f32,
    at: Area,
}

/// Draws `case`; for the places of all there is, with PLACES ready for them.
fn draw(fonts: &Fonts, d: Design, pix: &mut Pixmap, case: &Case, wall: Option<&(Pixmap, Pixmap)>) -> Vec<Thing> {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let of = |(label, question), asking| PowerButton { label, question, focused: false, asking };
    let power =
        [of(("Sleep", "Sleep now?"), false), of(("Restart", "Restart now?"), false), of(("Shut down", "Shut down now?"), case.asks)];
    let power = if case.login { &power[..] } else { &[] };
    let (sessions, accounts) = (["Yggdrasil", "Plasma (Wayland)"].map(String::from), ["demo", case.user].map(String::from));
    let pickers =
        [Picker { kind: Pick::Session, items: &sessions, chosen: 0 }, Picker { kind: Pick::Account, items: &accounts, chosen: 1 }];
    let pickers = if case.drops { &pickers[..] } else { &[] };
    let k = design::power_scale(&case.look);
    let characters = design::Characters::with_logo();
    let scene = Scene {
        fonts,
        user: case.user,
        dots: 0,
        waiting: false,
        message: case.message,
        hint: true,
        time: case.time.into(),
        date: "Wednesday, September 30, 2026".into(),
        greeting: "Good afternoon,".into(),
        wall: wall.map(|w| &w.0),
        blurred: wall.map(|w| &w.1),
        avatar: None,
        initials: None,
        accent: (124, 84, 214, 255),
        power,
        drops: picker::reach(fonts, w, pickers, k),
        field_focus: true,
        look: case.look,
        characters: (d == Design::Characters).then_some(&characters),
        falling: false,
        evening: true,
    };
    let kb = Keyboard { shown: case.keys, ..Default::default() };
    let place = design::ground(d, pix, &scene, &kb);
    let hits = design::over(pix, &scene, &kb, &place);
    let drops = picker::layout(fonts, w, hits.design_h, pickers, None, k);
    picker::draw(pix, fonts, pickers, &drops, None, &case.look, scene.accent);
    let mut words: Vec<Thing> =
        PLACES.with_borrow_mut(|all| all.take()).unwrap_or_default().into_iter().map(|(what, size, at)| Thing { what, size, at }).collect();
    // what stands on Split's pane is to the right of its edge, and the clock to the left
    if let Some(pane) = place.pane(w, h) {
        let on_edge = |t: &&Thing| t.at.0 < pane.0 && t.at.0 + t.at.2 > pane.0 && ("23:58 Wednesday, September 30, 2026").contains(&t.what);
        assert!(words.iter().find(on_edge).is_none(), "{d:?} {w}x{h} {case:?}: on the pane's edge at {}: {words:?}", pane.0);
    }
    // (the drop-downs can take the pane's left side, and under the keyboard the pane is not known here)
    if d == Design::Split && !case.keys && !case.drops {
        let (pane, button) = (place.pane(w, h).map_or(0.0, |p| p.0), hits.osk_button);
        let (left, right) = (place.field.0 - pane, w - button.0 - button.2);
        assert!((left - right).abs() <= 1.0, "{w}x{h} {case:?}: {left} to the left of the field, {right} to the right of its button");
    }
    // what can be pressed, each with the word that stands on it
    let labels: Vec<&str> = power.iter().map(PowerButton::says).collect();
    let buttons = labels.iter().map(|l| l.to_string()).zip(design::power_layout(fonts, w, hits.design_h, &labels, k));
    let keys = hits.keys.iter().map(|p| (if p.cap == Cap::Space { String::new() } else { kb.label(p.cap) }, p.rect));
    let account = pickers.last().map_or(String::new(), |p| p.in_box(1, fonts, w, k));
    let drops = drops.boxes.iter().map(|b| (if b.0 == Pick::Session { "Yggdrasil session" } else { account.as_str() }.to_string(), b.1));
    let field = [("Password".to_string(), place.field), (String::new(), hits.osk_button)];
    let pressed: Vec<(String, Area)> = field.into_iter().chain(buttons).chain(keys).chain(drops).collect();
    for (word, at) in pressed {
        let on = |t: &Thing| t.what == word && within(t.at, at);
        let own = words.iter().position(on).map(|i| words.remove(i));
        assert!(
            own.is_some() || word.is_empty() || wall.is_some(),
            "{d:?} {w}x{h} {case:?}: {word:?} does not stand on its part {at:?}: {words:?}"
        );
        words.push(Thing { what: format!("[{word}]"), size: 0.0, at });
    }
    words
}

/// (the letters are measured in whole pixels)
fn within(a: Area, b: Area) -> bool {
    a.0 >= b.0 - 1.0 && a.1 >= b.1 - 1.0 && a.0 + a.2 <= b.0 + b.2 + 1.0 && a.1 + a.3 <= b.1 + b.3 + 1.0
}

fn places(fonts: &Fonts, d: Design, pix: &mut Pixmap, case: &Case) -> Vec<Thing> {
    PLACES.set(Some(vec![]));
    draw(fonts, d, pix, case, None)
}

const SCREENS: [(u32, u32); 9] =
    [(1024, 600), (1024, 768), (1280, 720), (1366, 768), (1920, 1080), (3440, 1440), (768, 1024), (800, 1280), (1080, 1920)];
const TEXTS: [f32; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5];

const HINT: &str = "Yggdrasil session \u{b7} F2 to change \u{b7} Up/Down: switch user";
/// The session's name makes it longer than anything else that is said.
const LONG_HINT: &str = "Hyprland (uwsm-managed) session \u{b7} F2 to change \u{b7} Up/Down: switch user";
const ASKS: &str = "Shut down now? Click again or press Enter to confirm, or Esc to cancel";

#[test]
fn nothing_lies_on_anything_else_in_any_design() {
    let fonts = each_font();
    // (as long as Settings lets a full name be: 60 letters; and one as an account's name can be)
    let (long, longest) = ("christopher-montgomery", "Maximiliana Wilhelmina Montgomery-Wolkenstein von Hohenwalde");
    let usual = Case { look: Look::default(), keys: false, login: false, asks: false, drops: false, user: "", message: "", time: "23:58" };
    let of = |user, message, login, drops| Case { login, asks: message == ASKS, drops, user, message, ..usual };
    let cases = [
        of("example", "Wrong password. Wait 16 s", false, false),
        of(long, "", false, false),
        of("example", "Wrong password. Wait 16 s", true, false),
        of(long, HINT, true, false),
        of("example", LONG_HINT, true, false),
        of("example", ASKS, true, false),
        of("example", HINT, true, true),
        of(long, ASKS, true, true),
        of(longest, "", false, false),
        of(longest, HINT, true, true),
        of(longest, ASKS, true, false),
        of(longest, ASKS, true, true),
        // (some that stand beside the session's box, and some that stand under it)
        of("Maria Fernanda Rodriguez", HINT, true, true),
        of("Maria Fernanda Rodriguez Hernan", HINT, true, true),
        of("Maximiliana Wilhelmina Montgomery-Wolkenstein", HINT, true, true),
    ];
    let cases = &cases;
    std::thread::scope(|scope| {
        for ((font, fonts), (_, d)) in fonts.iter().flat_map(|f| ALL.map(|d| (f, d))) {
            scope.spawn(move || {
                for (w, h) in SCREENS {
                    let mut pix = Pixmap::new(w, h).unwrap();
                    let all = TEXTS.into_iter().flat_map(|t| [false, true].map(|k| (t, k))).flat_map(|t| cases.iter().map(move |c| (t, c)));
                    for ((text, keys), case) in all {
                        // (high contrast has the same places, and nothing behind them that takes time to draw)
                        let look = Look { text, high_contrast: true, ..Look::default() };
                        let case = Case { look, keys, ..*case };
                        let all = places(fonts, d, &mut pix, &case);
                        let what = format!("{font}: {d:?} {w}x{h} {case:?}");
                        // (the name, in one line or in two)
                        let name: Vec<&Thing> = all.iter().filter(|t| !t.what.is_empty() && case.user.contains(&t.what)).collect();
                        // (Classic's is small on a low screen, however short)
                        let small = name.iter().find(|t| t.size < 12.0 && d != Design::Classic);
                        assert!(small.is_none(), "{what}: {small:?} is too small to read");
                        for (i, a) in all.iter().enumerate() {
                            let (x, y, aw, ah) = a.at;
                            assert!(within(a.at, (0.0, 0.0, w as f32, h as f32)), "{what}: {a:?} leaves the picture");
                            assert!(a.size == 0.0 || a.size >= 12.0 || text == 1.0, "{what}: {a:?} is too small to read");
                            for b in &all[i + 1..] {
                                let (bx, by, bw, bh) = b.at;
                                let apart = x + aw <= bx || bx + bw <= x || y + ah <= by || by + bh <= y;
                                assert!(apart, "{what}: {a:?} and {b:?} lie on each other");
                            }
                        }
                        // all that has to be there is
                        let said: String = all.iter().filter(|t| case.message.contains(&t.what)).map(|t| t.what.as_str()).collect();
                        assert!(said.len() + 4 >= case.message.len(), "{what}: {said:?} is said");
                        let name = name.iter().map(|t| t.what.as_str()).collect::<Vec<_>>().join(" ");
                        assert!(
                            name == case.user || matches!(d, Design::Zen | Design::Poster),
                            "{what}: whose password it is, not {name:?}"
                        );
                    }
                }
            });
        }
    });
}

/// Split's field and the keyboard's button beside it have as much room to the left as to the right, on its pane or, where that takes
/// all of the picture, in the picture (`draw` looks). The low pictures are what the on-screen keyboard leaves of 1280x720 and
/// 1920x1080.
#[test]
fn the_field_of_split_is_in_the_middle_of_its_pane() {
    let Some(fonts) = Fonts::for_tests() else { return };
    for (w, h) in SCREENS.into_iter().chain([(1280, 396), (1920, 594)]) {
        let mut pix = Pixmap::new(w, h).unwrap();
        for (text, login) in TEXTS.into_iter().flat_map(|t| [false, true].map(|l| (t, l))) {
            let look = Look { text, high_contrast: true, ..Look::default() };
            let case = Case { look, keys: false, login, asks: false, drops: false, user: "example", message: "", time: "23:58" };
            places(&fonts, Design::Split, &mut pix, &case);
        }
    }
}

/// Where there was room for everything the designs stay as they were: the field at 1920x1080 with the usual text.
#[test]
fn with_the_usual_text_everything_is_where_it_was() {
    let Some(fonts) = Fonts::for_tests() else { return };
    for (name, at) in [
        ("characters", (762.0, 674.4, 396.0, 60.0)),
        ("doors", (1416.0, 488.5, 400.0, 54.0)),
        ("split", (1416.0, 566.0, 400.0, 54.0)),
        ("classic", (675.0, 626.4, 570.0, 78.0)),
        ("mist", (768.0, 936.0, 384.0, 57.6)),
        ("zen", (810.0, 626.4, 300.0, 44.0)),
        ("poster", (72.0, 970.0, 340.0, 46.0)),
    ] {
        let d = Design::parse(name).unwrap();
        for login in [false, true] {
            let case =
                Case { look: Look::default(), keys: false, login, asks: false, drops: login, user: "example", message: "", time: "23:58" };
            let all = places(&fonts, d, &mut Pixmap::new(1920, 1080).unwrap(), &case);
            let field = all.iter().find(|t| t.what == "[Password]").unwrap().at;
            assert!(within(field, at) && within(at, field), "{name}, login {login}: {field:?}, not {at:?}");
        }
    }
}

/// Where the clock is as large as there is room for, it has the same size at 11:11 as at 00:00, and nothing moves with the minute.
#[test]
fn the_clock_keeps_its_size_from_minute_to_minute() {
    for (font, fonts) in &each_font() {
        let (short, long) = ("example", "Maria Fernanda Rodriguez Hernan");
        for (d, w, h, text, keys, user) in [
            (Design::Split, 1080, 1920, 1.5, false, short),
            (Design::Split, 1080, 1920, 1.75, false, short),
            (Design::Split, 1024, 600, 2.0, false, short),
            (Design::Poster, 1024, 600, 1.5, false, short),
            (Design::Poster, 1280, 720, 2.0, false, short),
            (Design::Classic, 1024, 600, 1.5, false, long),
            (Design::Classic, 1280, 720, 1.75, false, long),
            (Design::Characters, 1280, 720, 1.5, true, short),
            (Design::Doors, 1024, 600, 1.5, false, short),
            (Design::Doors, 1080, 1920, 1.0, false, short),
        ] {
            let at = |time: &str, drops| {
                let look = Look { text, high_contrast: true, ..Look::default() };
                let case = Case { look, keys, login: true, asks: false, drops, user, message: "", time };
                let all = places(fonts, d, &mut Pixmap::new(w, h).unwrap(), &case);
                // (the hour alone in Poster; with the date after it in Doors, where there is little height)
                let clock = all.iter().find(|t| !t.what.is_empty() && (time.starts_with(&t.what) || t.what.starts_with(time)));
                (clock.unwrap().size, all.iter().find(|t| t.what == "[Password]").unwrap().at)
            };
            for drops in [false, true] {
                let usual = at("00:00", drops);
                for time in ["09:59", "11:11", "12:47", "20:08", "23:58"] {
                    assert_eq!(at(time, drops), usual, "{font}: {d:?} {w}x{h}, text {text}, drop-downs {drops}: {time} and 00:00");
                }
            }
        }
    }
}

/// YGGDRASIL_TEST_SHOTS=DIR: the login screen with large text on a small screen, in every design, with and without the keyboard.
#[test]
fn pictures() {
    let (Some(dir), Some(fonts)) = (std::env::var_os("YGGDRASIL_TEST_SHOTS"), Fonts::load()) else { return };
    for (w, h) in [(1024, 600), (768, 1024)] {
        // a made-up wallpaper: an evening sky
        let mut sky = Pixmap::new(w, h).unwrap();
        for (i, p) in sky.pixels_mut().iter_mut().enumerate() {
            let down = (i as u32 / w) as f32 / h as f32;
            let part = |from: f32, to: f32| (from + (to - from) * down) as u8;
            *p = tiny_skia::PremultipliedColorU8::from_rgba(part(46.0, 214.0), part(58.0, 122.0), part(120.0, 96.0), 255).unwrap();
        }
        let wall = design::blur(&sky).map(|soft| (sky, soft));
        for ((name, d), text) in ALL.into_iter().flat_map(|d| [1.5, 2.0, 2.5].map(|t| (d, t))) {
            for keys in [false, true] {
                let look = Look { text, ..Look::default() };
                let case =
                    Case { look, keys, login: true, asks: false, drops: text == 2.0, user: "Example User", message: HINT, time: "23:58" };
                let mut pix = Pixmap::new(w, h).unwrap();
                draw(&fonts, d, &mut pix, &case, wall.as_ref());
                let file = format!("{name}-{w}x{h}-{}{}.png", text * 100.0, if keys { "-keyboard" } else { "" });
                pix.save_png(std::path::Path::new(&dir).join(file)).unwrap();
            }
        }
    }
}
