//! The panel's fixed colours, each named by what it is for, in one table: no other file of this crate writes a colour as numbers
//! (`no_other_file_writes_a_colour_as_numbers` reads them all). What follows the accent is in `paint` (`accent`, `accent_light`,
//! `accent_pale`, `select`, `letter_tile`), and what high contrast draws instead are `paint::HC_*`.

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
    /// A window that asks blinks in it, unless the operating system's branding names a colour (`shell::ask_colour`).
    pub highlight: Rgba,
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
    faint: (96, 96, 110, 255),
    highlight: (255, 140, 50, 255),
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
    dim: (110, 110, 126, 255),
    dim_note: (100, 100, 115, 255),
    dim_month: (96, 96, 112, 255),
    dim_tray: (130, 130, 146, 255),
    faint: (170, 170, 182, 255),
    highlight: (234, 108, 16, 255),
};

/// The dark style's colours, or the light one's.
pub fn of(dark: bool) -> &'static Tones {
    if dark {
        &DARK
    } else {
        &LIGHT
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

pub fn night() -> &'static Night {
    &NIGHT
}

/// Colours that say something, the same in both styles.
pub struct Status {
    /// Something is wrong: the ground of an urgent notification's dot and of a close button, a line of text, an add-on's alert.
    pub red: Rgba,
    pub red_text: Rgba,
    pub alert: Rgba,
    pub warn: Rgba,
    /// The battery takes charge, and the bolt on it.
    pub charging: Rgba,
    pub bolt: Rgba,
    /// The second and the third gauge beside the one in the accent.
    pub gauge_2: Rgba,
    pub gauge_3: Rgba,
}

const STATUS: Status = Status {
    red: (232, 84, 84, 255),
    red_text: (232, 120, 120, 255),
    alert: (240, 96, 96, 255),
    warn: (232, 176, 72, 255),
    charging: (52, 199, 89, 255),
    bolt: (20, 20, 24, 255),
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

    /// Every text of the table can be read on every ground it is written on: words at 4.5:1 or more, dim ones at 3.6:1.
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
                reads(dim, ground, 3.6);
            }
        }
        let n = night();
        for ground in [BLACK, n.raised, n.well, n.tile, n.menu] {
            for text in [WHITE, n.soft, n.body, n.label, n.dim] {
                reads(text, ground, 4.5);
            }
        }
        // what they say: a battery that takes charge is green, an alert red, a warning amber
        let (s, green) = (status(), |c: Rgba| c.1 > c.0 && c.1 > c.2);
        assert!(green(s.charging) && [s.red, s.red_text, s.alert].iter().all(|c| c.0 > 200 && c.1 < 130 && c.2 < 130));
        assert!(s.warn.0 > s.warn.1 && s.warn.1 > 150 && s.warn.2 < 100);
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
