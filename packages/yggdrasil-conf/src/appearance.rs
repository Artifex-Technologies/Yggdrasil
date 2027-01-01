//! Light or dark, the colour scheme, the accent colour and the icon pack: one small file,
//! `~/.config/yggdrasil/appearance.conf`, that every part of the desktop reads (the panel, the lock screen, the apps, the portal that
//! tells other programs). Settings > Appearance writes it (the style, the scheme and the accent through `ygg-theme apply`).
//!
//! ```text
//! style = dark          # or light
//! scheme = aizome           # the colour scheme (scheme.rs); absent: the usual colours
//! accent = 124,84,214   # r,g,b: the accent in use, a scheme's own too; absent: the operating system's default one
//! style_from = wallpaper    # the panel sets the style, to go with the wallpaper; absent: it was chosen by hand
//! accent_from = wallpaper   # the same for the accent
//! icons = Liki          # the icon pack; absent: Liki
//! cursor = macOS        # the pointer theme (ygg-theme); absent: Yggdrasil's own
//! font = lexend          # the fonts last chosen in Settings > Appearance > Fonts (a note: the choice itself is fontconfig's
//! font_mono = noto-sans-mono   # file, fonts.rs; writing it here tells the panel, which watches this folder, to load them anew)
//! ```
//!
//! Nothing is read from KDE's settings files (2026-11-08): the values that were kept there were moved here.

use crate::scheme::{self, Colours, Rgb, Scheme};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appearance {
    pub dark: bool,
    /// The accent that somebody chose, never the scheme's own; `accent()` is the one in use.
    pub accent: Option<Rgb>,
    /// The chosen scheme's ID (`scheme::of`).
    pub scheme: &'static str,
    /// The style, and the accent, go with the wallpaper: `dark` and `accent` are what they are now.
    pub style_follows: bool,
    pub accent_follows: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance { dark: true, accent: None, scheme: scheme::SCHEMES[0].id, style_follows: false, accent_follows: false }
    }
}

impl Appearance {
    pub fn scheme(&self) -> &'static Scheme {
        scheme::of(self.scheme)
    }

    /// The scheme's colours for the style.
    pub fn colours(&self) -> &'static Colours {
        self.scheme().colours(self.dark)
    }

    /// Whether the accent in use is another one in the other style: a scheme's own is.
    pub fn accent_follows_style(&self) -> bool {
        self.accent.is_none() && !self.scheme().is_usual()
    }

    /// The accent in use: the chosen one, else the scheme's own, else the operating system's default.
    pub fn accent(&self) -> Rgb {
        self.accent_on(self.dark)
    }

    /// The accent for a ground of this style. What is dark whatever the style (the notch, the lock screen, the window switcher) asks
    /// for the dark one: a scheme's light accent is too dark there.
    pub fn accent_on(&self, dark: bool) -> Rgb {
        self.accent.or(self.scheme().colours(dark).accent).unwrap_or_else(crate::integrations::default_accent)
    }
}

pub fn path() -> PathBuf {
    crate::dirs::config().join("appearance.conf")
}

fn rgb(v: &str) -> Option<[u8; 3]> {
    let parts: Vec<u8> = v.trim().trim_matches('"').split(',').filter_map(|x| x.trim().parse().ok()).collect();
    (parts.len() == 3).then(|| [parts[0], parts[1], parts[2]])
}

const HEAD: &str = "# The desktop's look (Settings > Appearance)";

/// What a line says that lets a part of the look go with the wallpaper.
const WALLPAPER: &str = "wallpaper";

/// Reads the `style`, `scheme` and `accent` lines, and where the first and the last come from. An accent that is the scheme's own for
/// this style is none that was chosen (`render` writes it for programs that know no schemes).
pub fn parse(text: &str) -> Appearance {
    let mut a = Appearance::default();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "style" => a.dark = v.trim() != "light",
            "accent" => a.accent = rgb(v),
            "scheme" => a.scheme = scheme::of(v.trim()).id,
            "style_from" => a.style_follows = v.trim() == WALLPAPER,
            "accent_from" => a.accent_follows = v.trim() == WALLPAPER,
            _ => {}
        }
    }
    a.accent = a.accent.filter(|c| a.colours().accent != Some(*c));
    a
}

fn load_from(own: &Path) -> Appearance {
    parse(&crate::conffile::text(own))
}

/// The current choice (cheap: one small file read).
pub fn load() -> Appearance {
    load_from(&path())
}

/// What can go with the wallpaper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Style,
    Accent,
}

/// Lets a part of the look go with the wallpaper from now on (Settings' Match wallpaper). The panel hears of the line and does the rest.
pub fn follow_wallpaper(part: Part) -> std::io::Result<()> {
    crate::conffile::change(&path(), |old| follow_in(old, part))
}

fn follow_in(old: &[u8], part: Part) -> Vec<u8> {
    let key = match part {
        Part::Style => "style_from",
        Part::Accent => "accent_from",
    };
    crate::conffile::set(old, HEAD, &[(key, WALLPAPER.into())], |k| k)
}

/// The icon pack chosen in Settings > Appearance > Icons (`icons = NAME`); None when none was chosen (Liki is used then).
pub fn parse_icons(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some((k, v)) = line.split_once('=') {
            let v = v.trim();
            if k.trim() == "icons" && !v.is_empty() && !v.contains('/') && !v.starts_with('.') {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// The icon pack in use (see `parse_icons`).
pub fn icon_pack() -> Option<String> {
    parse_icons(&crate::conffile::text(&path()))
}

/// Whether the apps draw their windows on the processor and not on the graphics card (Settings > Displays; `drawing = software`).
pub fn software_drawing() -> bool {
    software_in(&crate::conffile::text(&path()))
}

fn software_in(text: &str) -> bool {
    let mut lines = text.lines().rev().filter_map(|l| l.split('#').next()?.split_once('='));
    lines.find(|(k, _)| k.trim() == "drawing").is_some_and(|(_, v)| v.trim() == "software")
}

/// The switch for it. The apps that are open keep what they have.
pub fn set_software_drawing(on: bool) -> std::io::Result<()> {
    crate::conffile::change(&path(), |old| drawing_in(old, on))
}

fn drawing_in(old: &[u8], on: bool) -> Vec<u8> {
    crate::conffile::set(old, HEAD, &[("drawing", if on { "software" } else { "automatic" }.into())], |k| k)
}

/// Notes the fonts chosen in Settings > Appearance > Fonts (ids from fonts::SANS and fonts::MONO only), so the panel takes
/// them up at once.
pub fn note_fonts(sans: &str, mono: &str) -> std::io::Result<()> {
    if crate::fonts::sans(sans).is_none() || crate::fonts::mono(mono).is_none() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not one of the fonts"));
    }
    crate::conffile::change(&path(), |old| fonts_in(old, sans, mono))
}

fn fonts_in(old: &[u8], sans: &str, mono: &str) -> Vec<u8> {
    crate::conffile::set(old, HEAD, &[("font", sans.into()), ("font_mono", mono.into())], |k| k)
}

/// Choose the icon pack (Settings > Appearance > Icons).
pub fn set_icon_pack(id: &str) -> std::io::Result<()> {
    if id.is_empty() || id.contains('/') || id.starts_with('.') || id.contains('\n') {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not an icon pack name"));
    }
    crate::conffile::change(&path(), |old| icons_in(old, id))
}

fn icons_in(old: &[u8], id: &str) -> Vec<u8> {
    crate::conffile::set(old, HEAD, &[("icons", id.into())], |k| k)
}

/// The file's text for these values: `style`, `scheme`, `accent` and where they come from written anew, every other line of the old
/// text (the icon pack, the pointer theme ygg-theme keeps here, comments) kept as it was. The usual scheme has no line, nor has its
/// accent when nobody chose one. Another scheme's own accent is written: a program that knows no schemes reads the accent in use there.
pub fn render(a: &Appearance, old: &str) -> String {
    let mut text = format!("style = {}\n", if a.dark { "dark" } else { "light" });
    if !a.scheme().is_usual() {
        text.push_str(&format!("scheme = {}\n", a.scheme));
    }
    if let Some([r, g, b]) = a.accent.or(a.colours().accent) {
        text.push_str(&format!("accent = {r},{g},{b}\n"));
    }
    for (key, _) in [("style_from", a.style_follows), ("accent_from", a.accent_follows)].iter().filter(|(_, follows)| *follows) {
        text.push_str(&format!("{key} = {WALLPAPER}\n"));
    }
    for line in old.lines() {
        let key = line.split('#').next().unwrap_or("").split_once('=').map(|(k, _)| k.trim());
        if !matches!(key, Some("style" | "scheme" | "accent" | "style_from" | "accent_from")) && !line.trim().is_empty() {
            text.push_str(line);
            text.push('\n');
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_keeps_other_lines() {
        let a = Appearance { dark: false, accent: Some([1, 2, 3]), ..Appearance::default() };
        assert_eq!(render(&a, "style = dark\naccent = 9,9,9\ncursor = macOS\n"), "style = light\naccent = 1,2,3\ncursor = macOS\n");
        assert_eq!(render(&Appearance::default(), ""), "style = dark\n");
        let ai = Appearance { scheme: "aizome", ..Appearance::default() };
        assert_eq!(
            render(&ai, "scheme = momiji\naccent = 9,9,9\nicons = Liki\n"),
            "style = dark\nscheme = aizome\naccent = 0,163,175\nicons = Liki\n"
        );
        assert_eq!(render(&Appearance::default(), "scheme = momiji\n"), "style = dark\n", "the usual one has no line");
    }

    /// A chosen accent goes before the scheme's, and that before the operating system's.
    #[test]
    fn the_accent_in_use() {
        let own = |dark| scheme::of("aizome").colours(dark).accent.unwrap();
        let ai = parse("scheme = aizome\n");
        assert_eq!((ai.scheme, ai.accent, ai.accent()), ("aizome", None, own(true)));
        let light = parse("scheme = aizome\nstyle = light\n");
        assert_eq!((light.accent(), light.colours().page), (own(false), scheme::of("aizome").colours(false).page));
        assert_ne!(own(true), own(false));
        let follows = |text: &str| parse(text).accent_follows_style();
        assert!(follows("scheme = aizome\n") && !follows("scheme = aizome\naccent = 1,2,3\n") && !follows(""));
        assert_eq!(parse("accent = 1,2,3\nscheme = aizome\n").accent(), [1, 2, 3]);
        // its own accent in the file is still the scheme's: in the other style it is the other one
        for text in ["scheme = aizome\naccent = 0,163,175\n", "scheme = aizome\n"] {
            assert_eq!(parse(text), ai, "{text:?}");
            assert_eq!(render(&Appearance { dark: false, ..parse(text) }, ""), "style = light\nscheme = aizome\naccent = 22,94,131\n");
        }
        assert_eq!(parse("accent = 0,163,175\n").accent, Some([0, 163, 175]), "the same colour, chosen in the usual scheme");
        // the one of the other style is a choice like any other: Settings offers two such colours
        for (dark, scheme, picked) in [(false, "urushi", [235, 97, 1]), (true, "momiji", [183, 40, 46])] {
            let a = Appearance { dark, scheme, accent: Some(picked), ..Appearance::default() };
            assert_eq!(scheme::of(scheme).colours(!dark).accent, a.accent);
            assert_eq!(parse(&render(&a, "")), a);
        }
        // what is dark in both styles
        assert_eq!((light.accent_on(true), light.accent_on(false)), (own(true), own(false)));
        assert_eq!(parse("scheme = aizome\nstyle = light\naccent = 1,2,3\n").accent_on(true), [1, 2, 3]);
        assert_eq!(parse("scheme = no-such-one\n"), Appearance::default());
        assert_eq!(Appearance::default().accent(), crate::integrations::default_accent());
    }

    #[test]
    fn reads_its_own_file() {
        let light = Appearance { dark: false, ..Appearance::default() };
        assert_eq!(parse("style = light\naccent = 10, 20, 30\n"), Appearance { accent: Some([10, 20, 30]), ..light });
        assert_eq!(parse("# nothing\n"), Appearance::default());
        assert_eq!(parse("accent = 300,0,0\n").accent, None, "out of range");

        let d = std::env::temp_dir().join(format!("ygg-appearance-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let own = d.join("appearance.conf");
        std::fs::write(d.join("kdeglobals"), "[General]\nColorScheme=YggdrasilLight\nAccentColor=1,2,3\n").unwrap();
        assert_eq!(load_from(&own), Appearance::default(), "no file: the defaults, whatever KDE's file says");
        std::fs::write(&own, "style = light\n").unwrap();
        assert_eq!(load_from(&own), light);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Which of the two go with the wallpaper stands on lines of its own, beside the values in force.
    #[test]
    fn what_goes_with_the_wallpaper_is_a_line_of_its_own() {
        let both = "style = light\naccent = 1,2,3\nstyle_from = wallpaper\naccent_from = wallpaper\n";
        let a = parse(both);
        assert_eq!(
            a,
            Appearance { dark: false, accent: Some([1, 2, 3]), style_follows: true, accent_follows: true, ..Appearance::default() }
        );
        assert_eq!(render(&a, &format!("{both}icons = Liki\n")), format!("{both}icons = Liki\n"));
        assert_eq!(render(&Appearance { style_follows: false, ..a }, both), "style = light\naccent = 1,2,3\naccent_from = wallpaper\n");
        for other in ["style = light\n", "style_from =\naccent_from = sun\n", "# style_from = wallpaper\n"] {
            let a = parse(other);
            assert!(!a.style_follows && !a.accent_follows, "{other:?}");
        }
        // one is chosen: nothing else in the file is another
        let old = "# mine\nstyle = light\nscheme = aizome\naccent = 22,94,131\nglow = 3\n";
        let new = String::from_utf8(follow_in(old.as_bytes(), Part::Accent)).unwrap();
        assert_eq!(new, format!("{old}accent_from = wallpaper\n"));
        assert_eq!(String::from_utf8(follow_in(new.as_bytes(), Part::Accent)).unwrap(), new);
        assert!(parse(&String::from_utf8(follow_in(b"", Part::Style)).unwrap()).style_follows);
        // whoever writes the other lines leaves these
        for text in [icons_in(both.as_bytes(), "Liki"), fonts_in(both.as_bytes(), "lexend", "noto-sans-mono")] {
            assert!(text.starts_with(both.as_bytes()), "{text:?}");
        }
    }

    #[test]
    fn the_apps_draw_on_the_processor_only_when_the_line_says_so() {
        for text in ["", "drawing = automatic\n", "# drawing = software\n", "drawing = software\ndrawing = automatic\n", "drawing = soft\n"]
        {
            assert!(!software_in(text), "{text:?}");
        }
        assert!(software_in("style = light\ndrawing = software # the card flickers\n"));
        let on = drawing_in(b"style = light\nicons = Liki\n", true);
        assert_eq!(on, b"style = light\nicons = Liki\ndrawing = software\n");
        assert_eq!(drawing_in(&on, false), b"style = light\nicons = Liki\ndrawing = automatic\n");
        // whoever writes the other lines leaves it
        assert!(software_in(&render(&Appearance::default(), std::str::from_utf8(&on).unwrap())));
    }

    #[test]
    fn icon_pack_line() {
        assert_eq!(parse_icons("style = dark\nicons = Papirus-Dark\n").as_deref(), Some("Papirus-Dark"));
        assert_eq!(parse_icons("style = dark\n"), None);
        assert_eq!(parse_icons("icons = ../etc\n"), None, "a name, not a path");
        // each of them writes its own lines, and leaves all others as they are, also one that is no text
        let old = b"style = dark\nicons = Old\n\n# mine: caf\xe9\nfont = opendyslexic\naccent = 1,2,3\n";
        let icons = b"style = dark\nicons = Liki\n\n# mine: caf\xe9\nfont = opendyslexic\naccent = 1,2,3\n";
        assert_eq!(icons_in(old, "Liki"), icons);
        let fonts = b"style = dark\nicons = Old\n\n# mine: caf\xe9\nfont = lexend\naccent = 1,2,3\nfont_mono = noto-sans-mono\n";
        assert_eq!(fonts_in(old, "lexend", "noto-sans-mono"), fonts);
        assert_eq!(icons_in(b"", "Liki"), format!("{HEAD}\nicons = Liki\n").as_bytes());
        // the style and accent writer keeps the note
        assert!(render(&Appearance::default(), "font = lexend\n").contains("font = lexend\n"));
        let a = Appearance { accent: Some([1, 2, 3]), ..Appearance::default() };
        assert_eq!(render(&a, "icons = Liki\n"), "style = dark\naccent = 1,2,3\nicons = Liki\n", "a style change keeps the pack");
    }
}
