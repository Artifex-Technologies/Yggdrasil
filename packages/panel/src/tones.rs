//! The panel's fixed colours, each named by what it is for, in one table: no other file of this crate writes a colour as numbers
//! (`no_other_file_writes_a_colour_as_numbers` reads them all). What follows the accent is in `paint` (`accent`, `night_accent`,
//! `lighter`, `accent_pale`, `accent_words`, `select`, `letter_tile`), and what high contrast draws instead are `paint::HC_*`.

use std::cell::Cell;
use std::sync::OnceLock;

use yggdrasil_conf::contrast;
use yggdrasil_conf::scheme::{self, mix, Rgb, Scheme, SCHEMES};

use crate::paint::Rgba;

/// What the panel draws in one style, dark or light: the bar, the dock, the start menu and every card that follows the style.
pub struct Tones {
    /// The bar, the dock and the taskbar, with the usual look's touch of purple (`bar_color`, `dock_color`), whatever the accent, and plain.
    pub shelf_tinted: Rgba,
    pub shelf_plain: Rgba,
    pub shelf_text: Rgba,
    pub shelf_dim: Rgba,
    /// The start menu.
    pub start: Rgba,
    pub start_line: Rgba,
    pub start_field: Rgba,
    pub start_text: Rgba,
    pub start_dim: Rgba,
    /// A pop-up's card: quick settings, the previews, an add-on's card, the zones, the list of shortcuts.
    pub card: Rgba,
    /// The strip at a card's foot.
    pub foot: Rgba,
    /// The calendar with the list under it, and the tray's cards.
    pub pane: Rgba,
    /// Text on a card or a pane.
    pub text: Rgba,
    /// Dim text: on the quick settings and the previews, on the other cards, in the calendar and in the tray's cards.
    pub dim: Rgba,
    pub dim_note: Rgba,
    pub dim_month: Rgba,
    pub dim_tray: Rgba,
    /// What is there but not meant: the days of the months beside this one.
    pub faint: Rgba,
    /// A window that asks blinks in it; in the usual scheme only when the operating system's branding names no colour
    /// (`shell::ask_colour`).
    pub highlight: Rgba,
    /// An add-on's words when they need attention, soon or now, and the battery's charge while it takes some.
    pub warn: Rgba,
    pub alert: Rgba,
    pub charging: Rgba,
}

const DARK: Tones = Tones {
    shelf_tinted: (18, 11, 30, 255),
    shelf_plain: (22, 22, 26, 255),
    shelf_text: (236, 230, 248, 255),
    shelf_dim: (178, 168, 200, 255),
    start: (14, 15, 20, 255),
    start_line: (38, 39, 53, 255),
    start_field: (27, 28, 37, 255),
    start_text: (230, 231, 238, 255),
    start_dim: (154, 155, 171, 255),
    card: (24, 24, 30, 255),
    foot: (17, 17, 22, 255),
    pane: (18, 18, 24, 255),
    text: (240, 240, 246, 255),
    dim: (150, 150, 166, 255),
    dim_note: (150, 150, 166, 255),
    dim_month: (160, 160, 176, 255),
    dim_tray: (140, 140, 156, 255),
    faint: (128, 128, 144, 255),
    highlight: (255, 140, 50, 255),
    warn: (232, 176, 72, 255),
    alert: (240, 96, 96, 255),
    charging: (52, 199, 89, 255),
};

const LIGHT: Tones = Tones {
    shelf_tinted: (240, 234, 252, 255),
    shelf_plain: (246, 246, 249, 255),
    shelf_text: (28, 22, 44, 255),
    shelf_dim: (96, 88, 120, 255),
    start: (248, 248, 251, 255),
    start_line: (214, 214, 224, 255),
    start_field: (234, 234, 242, 255),
    start_text: (28, 28, 38, 255),
    start_dim: (104, 104, 122, 255),
    card: (250, 250, 252, 255),
    foot: (240, 240, 244, 255),
    pane: (250, 250, 252, 255),
    text: (24, 24, 32, 255),
    dim: (104, 104, 120, 255),
    dim_note: (100, 100, 115, 255),
    dim_month: (96, 96, 112, 255),
    dim_tray: (108, 108, 124, 255),
    faint: (112, 112, 126, 255),
    highlight: (234, 108, 16, 255),
    warn: (144, 86, 0, 255),
    alert: (190, 50, 60, 255),
    charging: (40, 128, 72, 255),
};

fn solid([r, g, b]: Rgb) -> Rgba {
    (r, g, b, 255)
}

impl Tones {
    /// The panel in the colours of the scheme S. Its bar is the same with and without a tint: the scheme is the tint.
    fn from(s: &Scheme, dark: bool) -> Tones {
        let (c, usual) = (s.colours(dark), if dark { DARK } else { LIGHT });
        let card = if dark { c.field } else { c.page };
        let (text, dim) = (solid(c.text), solid(c.dim));
        Tones {
            shelf_tinted: solid(c.strip),
            shelf_plain: solid(c.strip),
            shelf_text: text,
            shelf_dim: dim,
            start: solid(c.side),
            start_line: solid(c.border),
            start_field: solid(c.field),
            start_text: text,
            start_dim: dim,
            card: solid(card),
            foot: solid(c.side),
            pane: solid(c.page),
            text,
            dim,
            dim_note: dim,
            dim_month: dim,
            dim_tray: dim,
            faint: solid(contrast::toward(mix(card, c.dim, 0.5), &[c.page, card], contrast::STATUS)),
            highlight: c.highlight.map_or(usual.highlight, solid),
            // the dark style's say it in every scheme; on a light ground they are the scheme's, which read there
            warn: if dark { usual.warn } else { solid(c.amber) },
            alert: if dark { usual.alert } else { solid(c.red) },
            charging: if dark { usual.charging } else { solid(c.green) },
        }
    }
}

thread_local! {
    /// The place in SCHEMES of the scheme in use, as last read from appearance.conf (`set_scheme`); per thread, as `paint::ACCESS`.
    static SCHEME: Cell<usize> = const { Cell::new(0) };
}

/// Draws in the colours of the scheme with this name from now on; true when that changes something.
pub fn set_scheme(id: &str) -> bool {
    let n = SCHEMES.iter().position(|s| std::ptr::eq(s, scheme::of(id))).unwrap_or(0);
    SCHEME.replace(n) != n
}

/// The place of the scheme in use among all.
pub fn in_use() -> usize {
    SCHEME.get()
}

/// The tables of the scheme in use; none for the usual one, and with high contrast, which goes before every scheme.
fn schemed() -> Option<&'static ([Tones; 2], Night)> {
    static ALL: OnceLock<Vec<([Tones; 2], Night)>> = OnceLock::new();
    let n = if crate::paint::high_contrast() { 0 } else { SCHEME.get() };
    let make = || SCHEMES[1..].iter().map(|s| ([true, false].map(|dark| Tones::from(s, dark)), Night::from(s))).collect();
    n.checked_sub(1).map(|n| &ALL.get_or_init(make)[n])
}

/// Whether the usual colours are drawn.
pub fn usual() -> bool {
    schemed().is_none()
}

/// The colours of what says something in a pill, a row or a card of this style; with high contrast the ground is black in both.
pub fn signals(dark: bool) -> &'static Tones {
    of(dark || crate::paint::high_contrast())
}

/// The dark style's colours, or the light one's.
pub fn of(dark: bool) -> &'static Tones {
    match schemed() {
        Some((styles, _)) => &styles[usize::from(!dark)],
        None if dark => &DARK,
        None => &LIGHT,
    }
}

/// What is black whatever the style: the notch and Fylgja, the notifications, the volume pill, the question before a restart, the
/// tiles of windows beside a snapped one.
pub struct Night {
    /// The question's card and the number on each screen, and a notification under the pointer.
    pub raised: Rgba,
    /// A card in the card (the mixer, what is playing, the system's numbers), a tile, a tile under the pointer, a menu, and a
    /// chosen window's tile.
    pub well: Rgba,
    pub tile: Rgba,
    pub tile_lit: Rgba,
    pub menu: Rgba,
    pub picked: Rgba,
    /// Faint lines, and the ground of a gauge or of a letter without an icon.
    pub line: Rgba,
    pub groove: Rgba,
    /// A switch that is off, a volume that is muted.
    pub off: Rgba,
    pub muted: Rgba,
    /// Text a step below white: names and buttons, the line under a title, the program a notification is from, dim text.
    pub soft: Rgba,
    pub body: Rgba,
    pub label: Rgba,
    pub dim: Rgba,
}

const NIGHT: Night = Night {
    raised: (16, 16, 22, 255),
    well: (24, 24, 30, 255),
    tile: (30, 30, 38, 255),
    tile_lit: (44, 44, 54, 255),
    menu: (38, 38, 48, 255),
    picked: (60, 56, 76, 255),
    line: (60, 60, 72, 255),
    groove: (52, 52, 62, 255),
    off: (70, 70, 84, 255),
    muted: (90, 90, 104, 255),
    soft: (235, 235, 242, 255),
    body: (210, 210, 220, 255),
    label: (190, 190, 205, 255),
    dim: (150, 150, 166, 255),
};

impl Night {
    /// The same in the colours of the scheme S: its dark ones, whatever the style.
    fn from(s: &Scheme) -> Night {
        let c = s.colours(true);
        let raised = |by: f32| solid(mix(c.border, c.text, by));
        let text = |less: f32| solid(mix(c.text, c.page, less));
        Night {
            raised: solid(c.page),
            well: solid(mix(c.page, c.field, 0.5)),
            tile: solid(c.field),
            tile_lit: solid(c.hover),
            menu: solid(c.field),
            picked: solid(c.border),
            line: raised(0.06),
            groove: solid(c.border),
            off: raised(0.12),
            muted: raised(0.22),
            soft: text(0.0),
            body: text(0.1),
            label: text(0.2),
            dim: solid(c.dim),
        }
    }
}

pub fn night() -> &'static Night {
    schemed().map_or(&NIGHT, |(_, night)| night)
}

/// Colours that say something, the same in both styles and in every scheme.
pub struct Status {
    /// Something is wrong: the ground of an urgent notification's dot and of a close button, a line of text.
    pub red: Rgba,
    pub red_text: Rgba,
    /// The bolt on a battery that takes charge, on what of it is full in the dark style, and in the light one.
    pub bolt: Rgba,
    pub bolt_light: Rgba,
    /// The second and the third gauge beside the one in the accent.
    pub gauge_2: Rgba,
    pub gauge_3: Rgba,
}

const STATUS: Status = Status {
    red: (206, 54, 54, 255),
    red_text: (232, 120, 120, 255),
    bolt: (20, 20, 24, 255),
    bolt_light: WHITE,
    gauge_2: (206, 150, 232, 255),
    gauge_3: (138, 204, 150, 255),
};

pub fn status() -> &'static Status {
    &STATUS
}

/// The voice wave in copper, and as Siri's (Settings > Panel; the third choice follows the accent).
pub const WAVE_COPPER: [Rgba; 3] = [(214, 120, 52, 255), (255, 178, 92, 255), (255, 226, 176, 255)];
pub const WAVE_SIRI: [Rgba; 3] = [(32, 133, 252, 255), (94, 252, 169, 255), (253, 71, 103, 255)];

pub const WHITE: Rgba = (255, 255, 255, 255);
pub const BLACK: Rgba = (0, 0, 0, 255);
/// The compositor's own ground, where there is no wallpaper (its udev.rs, `BACKGROUND`).
pub const NO_WALLPAPER: Rgba = (13, 13, 20, 255);

/// `c` at opacity `a`.
pub const fn at(c: Rgba, a: u8) -> Rgba {
    (c.0, c.1, c.2, a)
}

/// White at opacity `a`: what sets a tile, a line or the place under the pointer off from a dark ground.
pub const fn white(a: u8) -> Rgba {
    at(WHITE, a)
}

/// The same over a ground that follows the style: white at `on_dark`, or black at `on_light`.
pub const fn veil(dark: bool, on_dark: u8, on_light: u8) -> Rgba {
    if dark {
        white(on_dark)
    } else {
        at(BLACK, on_light)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yggdrasil_conf::contrast::{ratio, LINES, STATUS, TEXT};

    /// Every text of the table can be read on every ground it is written on: at 4.5:1 or more.
    #[test]
    fn every_text_reads_on_its_grounds() {
        let reads = |text: Rgba, ground: Rgba, least: f32| {
            let r = yggdrasil_conf::contrast::ratio([text.0, text.1, text.2], [ground.0, ground.1, ground.2]);
            assert!(r >= least, "{text:?} on {ground:?}: {r:.1}:1");
        };
        for t in [of(true), of(false)] {
            for shelf in [t.shelf_tinted, t.shelf_plain] {
                reads(t.shelf_text, shelf, 4.5);
                reads(t.shelf_dim, shelf, 4.5);
            }
            for ground in [t.start, t.start_field] {
                reads(t.start_text, ground, 4.5);
                reads(t.start_dim, ground, 4.5);
            }
            for ground in [t.card, t.foot, t.pane] {
                reads(t.text, ground, 4.5);
            }
            for (dim, ground) in [(t.dim, t.card), (t.dim, t.foot), (t.dim_note, t.card), (t.dim_month, t.pane), (t.dim_tray, t.pane)] {
                reads(dim, ground, 4.5);
            }
            reads(t.faint, t.pane, 4.5);
            reads(t.faint, t.card, 4.5);
        }
        let n = night();
        for ground in [BLACK, n.raised, n.well, n.tile, n.menu] {
            for text in [WHITE, n.soft, n.body, n.label, n.dim] {
                reads(text, ground, 4.5);
            }
        }
        // what they say: a battery that takes charge is green, an alert red, a warning amber
        assert!([status().red, status().red_text].iter().all(|c| c.0 > 200 && c.1 < 130 && c.2 < 130));
        for t in [of(true), of(false)] {
            assert!(t.charging.1 > t.charging.0 && t.charging.1 > t.charging.2);
            assert!(t.alert.0 > t.alert.1 + 80 && t.alert.0 > t.alert.2 + 80);
            assert!(t.warn.0 > t.warn.1 && t.warn.1 > t.warn.2 + 50);
        }
    }

    /// What is written in the panel can be read on what it is written on, in every scheme but the usual one, whose colours are older
    /// than these levels.
    #[test]
    fn every_scheme_reads_in_the_panel() {
        for s in &SCHEMES[1..] {
            assert!(set_scheme(s.id) && !set_scheme(s.id) && !usual());
            let least = |what: &str, text: Rgba, grounds: &[Rgba], level: f32| {
                for g in grounds {
                    let r = ratio([text.0, text.1, text.2], [g.0, g.1, g.2]);
                    assert!(r >= level, "{}: {what} {text:?} on {g:?} is {r:.2}:1", s.id);
                }
            };
            for (dark, t) in [(true, of(true)), (false, of(false))] {
                let shelf = [t.shelf_tinted, t.shelf_plain];
                assert_eq!(signals(dark).card, t.card);
                let all = [shelf[0], t.card, t.foot, t.pane];
                least("amber words", t.warn, &all, STATUS);
                least("red words", t.alert, &all, STATUS);
                least("a battery that takes charge", t.charging, &all, LINES);
                least("its bolt", if dark { super::STATUS.bolt } else { super::STATUS.bolt_light }, &[t.charging], STATUS);
                least("the bar's text", t.shelf_text, &shelf, TEXT);
                least("the bar's dim text", t.shelf_dim, &shelf, STATUS);
                least("the start menu's text", t.start_text, &[t.start, t.start_field], TEXT);
                least("its dim text", t.start_dim, &[t.start, t.start_field], STATUS);
                let cards = [t.card, t.foot, t.pane];
                least("text", t.text, &cards, TEXT);
                for dim in [t.dim, t.dim_note, t.dim_month, t.dim_tray] {
                    least("dim text", dim, &cards, STATUS);
                }
                least("the days of other months", t.faint, &[t.pane, t.card], STATUS);
            }
            let n = night();
            let grounds = [BLACK, n.raised, n.well, n.tile, n.tile_lit, n.menu];
            for text in [n.soft, n.body, n.label] {
                least("the night's text", text, &grounds, TEXT);
            }
            least("the night's dim text", n.dim, &grounds, STATUS);
            // the accent there is the scheme's dark one, whatever the style
            for dark in [true, false] {
                let look = yggdrasil_conf::appearance::Appearance { dark, scheme: s.id, ..Default::default() };
                least("the night's accent", solid(look.accent_on(true)), &[BLACK, n.raised, n.well, n.tile, n.groove, n.picked], LINES);
            }
            least("a chosen window's name", n.soft, &[n.picked], TEXT);
            // what is set off from its ground can be told from it
            for (what, a, b) in [("tile", n.tile, n.well), ("lit", n.tile_lit, n.tile), ("line", n.line, n.raised), ("off", n.off, n.tile)]
            {
                assert_ne!(a, b, "{}: {what}", s.id);
            }
        }
    }

    /// What says something in amber, red or green reads in the usual colours too, in both styles.
    #[test]
    fn the_usual_signals_read_in_both_styles() {
        for (dark, t) in [(true, &DARK), (false, &LIGHT)] {
            for g in [t.shelf_tinted, t.shelf_plain, t.card, t.foot, t.pane] {
                for (c, level) in [(t.warn, STATUS), (t.alert, STATUS), (t.charging, LINES)] {
                    let r = ratio([c.0, c.1, c.2], [g.0, g.1, g.2]);
                    assert!(r >= level, "dark {dark}: {c:?} on {g:?} is {r:.2}:1");
                }
            }
        }
        // high contrast is black in both
        crate::paint::set_access(&yggdrasil_conf::PanelConf { high_contrast: true, ..Default::default() });
        assert_eq!(signals(false).card, DARK.card);
        crate::paint::set_access(&yggdrasil_conf::PanelConf::default());
        assert_eq!(signals(false).card, LIGHT.card);
    }

    #[test]
    fn high_contrast_goes_before_a_scheme() {
        let night_ground = night().raised;
        set_scheme("urushi");
        assert_ne!(night().raised, night_ground);
        let mut c = yggdrasil_conf::PanelConf { high_contrast: true, ..Default::default() };
        crate::paint::set_access(&c);
        assert!(usual() && night().raised == night_ground && of(true).card == DARK.card);
        c.high_contrast = false;
        crate::paint::set_access(&c);
        assert!(!usual() && set_scheme("no-such-scheme") && usual());
    }

    /// The colour that `line` writes as numbers, if it does: `(1, 2, 3, 4)`, `(1, 2, 3, how much)`, or `(1, 2, 3)` where three make
    /// one. Four zeros are nothing (what a surface is cleared with), and so is a place `(0, 0, 0, gap)`. Also `[1, 2, 3]`, but for
    /// black and white, which contrasts are measured with, and `#0a141e`.
    fn colour(line: &str) -> Option<&str> {
        let line = line.split("//").next().unwrap_or_default();
        let hex = line.match_indices('#').find_map(|(at, _)| {
            let word = line[at + 1..].split(|c: char| !c.is_ascii_alphanumeric()).next()?;
            (word.len() == 6 && word.chars().all(|c| c.is_ascii_hexdigit())).then_some(word)
        });
        let numbers = line.match_indices(['(', '[']).find_map(|(at, open)| {
            let inside = line[at + 1..].split(['(', ')', '[', ']']).next()?;
            let parts: Vec<&str> = inside.split(',').map(str::trim).collect();
            let number = |i: usize| parts.get(i).and_then(|n| n.parse::<u8>().ok());
            let rgb = [number(0)?, number(1)?, number(2)?];
            if open == "[" {
                return (parts.len() == 3 && rgb != [0; 3] && rgb != [255; 3]).then_some(inside);
            }
            let seen = parts.get(3).is_some_and(|a| a.is_empty() || a.contains(' ') || number(3).is_some_and(|n| n > 0));
            (parts.len() <= 4 && (rgb != [0; 3] || seen)).then_some(inside)
        });
        numbers.or(hex)
    }

    /// The lines of `text` with their numbers, but for what is only there for tests: an item after `#[cfg(test)]`, up to its last line.
    fn without_tests(text: &str) -> Vec<(usize, &str)> {
        let mut test = false;
        let mut lines = vec![];
        for (i, l) in text.lines().enumerate() {
            let starts = l == "#[cfg(test)]";
            if !test && !starts {
                lines.push((i + 1, l));
            }
            test = starts || test && l != "}" && !(l.ends_with(';') && !l.starts_with([' ', '/', '#']));
        }
        lines
    }

    #[test]
    fn no_other_file_writes_a_colour_as_numbers() {
        assert_eq!(colour("    fill(pix, (255, 255, 255, 30));"), Some("255, 255, 255, 30"));
        assert_eq!(colour("(ColorMode::Theme, true) => (18, 11, 30),"), Some("18, 11, 30"));
        assert_eq!(colour("fill(pix, (255, 255, 255, if on { 40 } else { 20 }));"), Some("255, 255, 255, if on { 40 } else { 20 }"));
        assert_eq!(colour("let dim = (0, 0, 0, (150.0 * fade) as u8);"), Some("0, 0, 0, "));
        assert_eq!(colour("pix.fill(paint::color((0, 0, 0, 0))); // (1, 2, 3)"), None);
        assert_eq!(colour("(Anchor::Left, 0, (0, 0, 0, gap))"), None);
        assert_eq!(colour("let c = [184, 40, 46];"), Some("184, 40, 46"));
        assert_eq!(colour("ratio(c, [255, 255, 255]) >= ratio(c, [0, 0, 0]) && [1, 2, 3, 4].len() == 4"), None);
        assert_eq!(colour(r##"let svg = "<path fill='#b8282e'/>"; // #b8282e"##), Some("b8282e"));
        assert_eq!(colour("#[derive(Default)] // #b8282e"), None);
        let file = "a\n#[cfg(test)]\nuse x;\nb\n#[cfg(test)]\nmod tests {\n    c;\n}\n\nd\n";
        assert_eq!(without_tests(file), [(1, "a"), (4, "b"), (9, ""), (10, "d")]);
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut read = 0;
        for f in [src.clone(), src.join("bin")].iter().flat_map(|dir| std::fs::read_dir(dir).unwrap().flatten()) {
            let name = f.file_name().to_string_lossy().into_owned();
            if name == "tones.rs" || !name.ends_with(".rs") {
                continue;
            }
            let text = std::fs::read_to_string(f.path()).unwrap();
            // high contrast's black and white are paint.rs' own
            let own = |l: &str| name == "paint.rs" && l.starts_with("pub const HC_");
            let found: Vec<String> = without_tests(&text)
                .into_iter()
                .filter(|(_, l)| !own(l))
                .filter_map(|(n, l)| colour(l).map(|c| format!("{n}: ({c})")))
                .collect();
            assert!(found.is_empty(), "{name} writes colours as numbers; name them in tones.rs (numbers that are no colour: give the list a name or a type, as 29u32): {found:?}");
            read += 1;
        }
        assert!(read > 30, "only {read} files were read");
    }
}
