//! Lighting: what the lights of RGB equipment show (Settings > Peripherals > Lighting), kept in
//! `~/.config/yggdrasil/lighting.conf`. The lighting service (`yggdrasil-lights`, packages/lights) applies it at sign-in, when a
//! device is plugged in and when the file or the desktop's accent colour changes.
//!
//! The file, `key = value` lines (a value that is not understood is left out, so a hand-edited file never breaks anything):
//!
//! ```text
//! match_accent = 1           the lights take the desktop's accent colour (Appearance); 0: the colour below
//! together = 1               one choice for every device; 0: a device with a section of its own shows that
//! effect = static            off, static, spectrum, breathing, wave, reactive, stars, ripple or flame
//! colours = one             one, two or random: how many colours an effect that takes more than one shows (breathing,
//!                            stars: two or random; ripple: random; flame: two, its core and its tips)
//! colour = #7c54d6           any form `parse_colour` reads
//! colour2 = #36b8d6          the second colour, with `colours = two`
//! brightness = 100           0 to 100
//! speed = medium             slow, medium or fast (reactive: how long a key stays lit; stars: how fast they come and go)
//! direction = right          right or left (which way a wave runs)
//! recent = #7c54d6 #ff8800   the colours chosen last, newest first (the picker's "Currently used")
//! [Example Keyboard]         one device, by its name
//! effect = wave              what that device shows instead (the seven keys above)
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The idle watch's record of the lights it switched off for a dimmed screen (yggdrasil-idle, in the state folder): while it
/// is there the lights are meant to be off, and the idle watch puts each brightness back when someone returns.
pub const HELD_OFF: &str = "lights-off";

/// Whether the idle watch holds the lights off now.
pub fn held_off() -> bool {
    held_off_in(&crate::dirs::state())
}

pub fn held_off_in(state_dir: &Path) -> bool {
    state_dir.join(HELD_OFF).is_file()
}

/// The colours remembered for the picker.
pub const RECENT: usize = 8;

/// What a light does. A device shows only the ones it can (the driver says which).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Off,
    Static,
    Spectrum,
    Breathing,
    Wave,
    /// A key lights when it is pressed and fades.
    Reactive,
    /// Lights come and go here and there.
    Stars,
    /// A ring runs outwards from the key pressed.
    Ripple,
    /// Flames flicker upwards (no device has it: the lighting service draws it, frame by frame).
    Flame,
}

impl Effect {
    pub const ALL: [Effect; 9] = [
        Effect::Off,
        Effect::Static,
        Effect::Spectrum,
        Effect::Breathing,
        Effect::Wave,
        Effect::Reactive,
        Effect::Stars,
        Effect::Ripple,
        Effect::Flame,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Effect::Off => "off",
            Effect::Static => "static",
            Effect::Spectrum => "spectrum",
            Effect::Breathing => "breathing",
            Effect::Wave => "wave",
            Effect::Reactive => "reactive",
            Effect::Stars => "stars",
            Effect::Ripple => "ripple",
            Effect::Flame => "flame",
        }
    }

    pub fn parse(s: &str) -> Option<Effect> {
        Effect::ALL.into_iter().find(|e| e.word() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Effect::Off => "Off",
            Effect::Static => "One colour",
            Effect::Spectrum => "Spectrum",
            Effect::Breathing => "Breathing",
            Effect::Wave => "Wave",
            Effect::Reactive => "Reactive",
            Effect::Stars => "Stars",
            Effect::Ripple => "Ripple",
            Effect::Flame => "Flame",
        }
    }

    /// Takes a colour (the others run through all of them).
    pub fn coloured(self) -> bool {
        matches!(self, Effect::Static | Effect::Breathing | Effect::Reactive | Effect::Stars | Effect::Ripple | Effect::Flame)
    }

    /// Has a speed to choose.
    pub fn has_speed(self) -> bool {
        matches!(self, Effect::Reactive | Effect::Stars)
    }

    /// Runs one way or the other.
    pub fn has_direction(self) -> bool {
        self == Effect::Wave
    }

    /// The colours it can show: one (and two, or random ones, where the effect has them); none for an effect that runs
    /// through all colours.
    pub fn colours(self) -> &'static [Colours] {
        match self {
            Effect::Breathing | Effect::Stars => &Colours::ALL,
            Effect::Ripple => &[Colours::One, Colours::Random],
            // two: the core's colour and the tips'
            Effect::Flame => &[Colours::One, Colours::Two],
            Effect::Static | Effect::Reactive => &[Colours::One],
            Effect::Off | Effect::Spectrum | Effect::Wave => &[],
        }
    }
}

/// How many colours an effect shows: one, two (a breath in each by turns; stars in either), or random ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Colours {
    #[default]
    One,
    Two,
    Random,
}

impl Colours {
    pub const ALL: [Colours; 3] = [Colours::One, Colours::Two, Colours::Random];

    pub fn word(self) -> &'static str {
        match self {
            Colours::One => "one",
            Colours::Two => "two",
            Colours::Random => "random",
        }
    }

    pub fn parse(s: &str) -> Option<Colours> {
        Colours::ALL.into_iter().find(|c| c.word() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Colours::One => "One",
            Colours::Two => "Two",
            Colours::Random => "Random",
        }
    }
}

/// The second colour until one is chosen: a blue-green beside Labyrinth's purple.
pub const SECOND: [u8; 3] = [0x36, 0xb8, 0xd6];

/// How fast an effect that has a speed runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Speed {
    Slow,
    #[default]
    Medium,
    Fast,
}

impl Speed {
    pub const ALL: [Speed; 3] = [Speed::Slow, Speed::Medium, Speed::Fast];

    pub fn word(self) -> &'static str {
        match self {
            Speed::Slow => "slow",
            Speed::Medium => "medium",
            Speed::Fast => "fast",
        }
    }

    pub fn parse(s: &str) -> Option<Speed> {
        Speed::ALL.into_iter().find(|v| v.word() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Speed::Slow => "Slow",
            Speed::Medium => "Medium",
            Speed::Fast => "Fast",
        }
    }
}

/// What one device, or every device, shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Light {
    pub effect: Effect,
    pub colour: [u8; 3],
    /// One colour, two (`colour2` the second) or random ones, for an effect that has them (`Effect::colours`).
    pub colours: Colours,
    pub colour2: [u8; 3],
    /// 0 to 100.
    pub brightness: u8,
    /// For an effect that has one (`Effect::has_speed`).
    pub speed: Speed,
    /// A wave runs from right to left (`direction = left`); otherwise left to right.
    pub leftwards: bool,
}

impl Light {
    pub fn of(colour: [u8; 3]) -> Light {
        Light {
            effect: Effect::Static,
            colour,
            colours: Colours::One,
            colour2: SECOND,
            brightness: 100,
            speed: Speed::Medium,
            leftwards: false,
        }
    }

    /// The colours shown: the ones chosen where the effect has them, else one.
    pub fn shown_colours(&self) -> Colours {
        if self.effect.colours().contains(&self.colours) {
            self.colours
        } else {
            Colours::One
        }
    }
}

/// Everything in lighting.conf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightingConf {
    pub match_accent: bool,
    pub together: bool,
    /// Every device (and a device without a section of its own).
    pub all: Light,
    /// One device's own, by its name.
    pub devices: BTreeMap<String, Light>,
    /// The colours chosen last, newest first.
    pub recent: Vec<[u8; 3]>,
}

impl Default for LightingConf {
    fn default() -> LightingConf {
        LightingConf {
            match_accent: true,
            together: true,
            all: Light::of(crate::integrations::FALLBACK_ACCENT),
            devices: BTreeMap::new(),
            recent: vec![],
        }
    }
}

/// `#7c54d6`.
pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// A colour as people write one: `#7C54D6`, `7C54D6`, `#75d` (each digit doubled), `124,84,214`, `124 84 214`,
/// `rgb(124 84 214)`, `rgb(124, 84, 214)`, `hsl(258 62% 59%)` or `hsl(258, 62%, 59%)`. None for anything else.
pub fn parse_colour(text: &str) -> Option<[u8; 3]> {
    let t = text.trim().to_ascii_lowercase();
    let inside = |name: &str| t.strip_prefix(name)?.trim_start().strip_prefix('(')?.strip_suffix(')').map(str::to_string);
    let numbers = |s: &str| -> Option<Vec<f64>> {
        let parts: Vec<&str> = s.split([',', ' ', '/']).filter(|p| !p.is_empty()).collect();
        parts.iter().map(|p| p.trim_end_matches(['%', '°']).trim_end_matches("deg").parse::<f64>().ok().filter(|v| v.is_finite())).collect()
    };
    if let Some(s) = inside("hsl") {
        let n = numbers(&s)?;
        let [h, sat, l] = n.as_slice() else { return None };
        if !(0.0..=100.0).contains(sat) || !(0.0..=100.0).contains(l) {
            return None;
        }
        return Some(hsl(*h, sat / 100.0, l / 100.0));
    }
    let triple = |s: &str| -> Option<[u8; 3]> {
        let n = numbers(s)?;
        let [r, g, b] = n.as_slice() else { return None };
        let part = |v: f64| ((0.0..=255.0).contains(&v) && v.fract() == 0.0).then_some(v as u8);
        Some([part(*r)?, part(*g)?, part(*b)?])
    };
    if let Some(s) = inside("rgb") {
        return triple(&s);
    }
    let digits = t.strip_prefix('#').unwrap_or(&t);
    if digits.chars().all(|c| c.is_ascii_hexdigit()) {
        let d: Vec<u8> = digits.chars().filter_map(|c| c.to_digit(16).map(|v| v as u8)).collect();
        return match d.len() {
            6 => Some([d[0] * 16 + d[1], d[2] * 16 + d[3], d[4] * 16 + d[5]]),
            3 if t.starts_with('#') => Some([d[0] * 17, d[1] * 17, d[2] * 17]),
            _ => None,
        };
    }
    if t.contains([',', ' ']) {
        return triple(&t);
    }
    None
}

/// A colour from its hue (degrees, any turn), saturation and lightness (0 to 1).
pub fn hsl(h: f64, s: f64, l: f64) -> [u8; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let part = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [part(r), part(g), part(b)]
}

/// A device's name as a section's: one line, no brackets, at most 80 characters.
pub fn device_name_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= 80 && !name.chars().any(|c| c.is_control() || c == '[' || c == ']') && name.trim() == name
}

impl LightingConf {
    pub fn parse(text: &str) -> LightingConf {
        let mut c = LightingConf::default();
        // None: the top (every device); Some(None): a section with a name that is refused, its lines skipped
        let mut section: Option<Option<String>> = None;
        for raw in text.lines() {
            // a comment is a line of its own, or what follows " # " (a colour's `#` starts none)
            let mut line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(i) = line.find(" # ") {
                line = line[..i].trim_end();
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = Some(device_name_ok(name).then(|| name.to_string()));
                continue;
            }
            let Some((k, v)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else { continue };
            let light = match &section {
                None => &mut c.all,
                Some(Some(name)) => {
                    let base = c.all;
                    c.devices.entry(name.clone()).or_insert(base)
                }
                Some(None) => continue,
            };
            match k {
                "effect" => {
                    if let Some(e) = Effect::parse(v) {
                        light.effect = e;
                    }
                }
                "colour" | "color" => {
                    if let Some(col) = parse_colour(v) {
                        light.colour = col;
                    }
                }
                "colour2" | "color2" => {
                    if let Some(col) = parse_colour(v) {
                        light.colour2 = col;
                    }
                }
                "colours" | "colors" => {
                    if let Some(c) = Colours::parse(v) {
                        light.colours = c;
                    }
                }
                "brightness" => {
                    if let Ok(b) = v.parse::<f64>() {
                        if b.is_finite() {
                            light.brightness = b.round().clamp(0.0, 100.0) as u8;
                        }
                    }
                }
                "speed" => {
                    if let Some(sp) = Speed::parse(v) {
                        light.speed = sp;
                    }
                }
                "direction" => match v {
                    "left" => light.leftwards = true,
                    "right" => light.leftwards = false,
                    _ => {}
                },
                "match_accent" if section.is_none() => c.match_accent = v != "0",
                "together" if section.is_none() => c.together = v != "0",
                "recent" if section.is_none() => {
                    c.recent = v.split_whitespace().filter_map(parse_colour).take(RECENT).collect();
                }
                _ => {}
            }
        }
        c
    }

    pub fn text(&self) -> String {
        let light = |l: &Light| {
            format!(
                "effect = {}\ncolours = {}\ncolour = {}\ncolour2 = {}\nbrightness = {}\nspeed = {}\ndirection = {}\n",
                l.effect.word(),
                l.colours.word(),
                hex(l.colour),
                hex(l.colour2),
                l.brightness,
                l.speed.word(),
                if l.leftwards { "left" } else { "right" }
            )
        };
        let mut out = String::from("# Settings > Peripherals > Lighting\n");
        out += &format!("match_accent = {}\ntogether = {}\n", self.match_accent as u8, self.together as u8);
        out += &light(&self.all);
        if !self.recent.is_empty() {
            out += &format!("recent = {}\n", self.recent.iter().map(|c| hex(*c)).collect::<Vec<_>>().join(" "));
        }
        for (name, l) in self.devices.iter().filter(|(n, _)| device_name_ok(n)) {
            out += &format!("[{name}]\n{}", light(l));
        }
        out
    }

    pub fn path() -> PathBuf {
        crate::dirs::config().join("lighting.conf")
    }

    pub fn load() -> LightingConf {
        LightingConf::load_from(&LightingConf::path())
    }

    pub fn load_from(path: &Path) -> LightingConf {
        LightingConf::parse(&std::fs::read_to_string(path).unwrap_or_default())
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&LightingConf::path())
    }

    /// Written beside and renamed, so a reader never sees half a file.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(err)?;
        }
        let tmp = path.with_extension("conf.new");
        std::fs::write(&tmp, self.text()).map_err(err)?;
        std::fs::rename(&tmp, path).map_err(err)
    }

    /// What a device shows: its own section when devices are set one by one, else what every device shows; in the desktop's
    /// accent colour (`accent`) while the lights follow it (a second colour stays the one chosen).
    pub fn light_for(&self, device: &str, accent: [u8; 3]) -> Light {
        let mut l = if self.together { self.all } else { self.devices.get(device).copied().unwrap_or(self.all) };
        if self.match_accent {
            l.colour = accent;
        }
        l
    }

    /// A colour was chosen: it leads the remembered ones (each once).
    pub fn remember(&mut self, colour: [u8; 3]) {
        self.recent.retain(|c| *c != colour);
        self.recent.insert(0, colour);
        self.recent.truncate(RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_read_as_people_write_them() {
        let purple = Some([0x7c, 0x54, 0xd6]);
        for s in ["#7C54D6", "7c54d6", " #7c54d6 ", "124,84,214", "124, 84, 214", "124 84 214", "rgb(124 84 214)", "RGB(124, 84, 214)"] {
            assert_eq!(parse_colour(s), purple, "{s}");
        }
        assert_eq!(parse_colour("hsl(258 62% 59%)"), Some([125, 86, 215]), "hsl, to the nearest step (worked out by hand)");
        assert_eq!(parse_colour("hsl(258, 62%, 59%)"), Some([125, 86, 215]));
        assert_eq!(parse_colour("hsl(0 100% 50%)"), Some([255, 0, 0]));
        assert_eq!(parse_colour("hsl(120deg 100% 25%)"), Some([0, 128, 0]));
        assert_eq!(parse_colour("hsl(-120 100% 50%)"), Some([0, 0, 255]), "a hue may go round");
        assert_eq!(parse_colour("#fff"), Some([255, 255, 255]));
        assert_eq!(parse_colour("#f80"), Some([255, 136, 0]));
        assert_eq!(parse_colour("000000"), Some([0, 0, 0]));
        assert_eq!(parse_colour("123456"), Some([0x12, 0x34, 0x56]), "six digits are a hex colour");
        for bad in [
            "",
            "purple",
            "#12345",
            "#1234567",
            "256,0,0",
            "1,2",
            "1,2,3,4",
            "rgb(1 2)",
            "hsl(10 120% 50%)",
            "12.5,0,0",
            "#gg0000",
            "fff",
            "rgb(-1 0 0)",
        ] {
            assert_eq!(parse_colour(bad), None, "{bad}");
        }
        assert_eq!(hex([0x7c, 0x54, 0xd6]), "#7c54d6");
    }

    #[test]
    fn the_file_is_read_and_written_and_bad_values_are_left_out() {
        let c = LightingConf::parse("");
        assert_eq!(c, LightingConf::default());
        assert!(c.match_accent && c.together && c.all.effect == Effect::Static && c.all.brightness == 100);
        let c = LightingConf::parse(
            "# mine\nmatch_accent = 0\ntogether = 0\neffect = wave # as on the old keyboard\ncolour = #ff8800\nbrightness = 40\nrecent = #ff8800 nonsense #7c54d6\n\
             [Example Keyboard]\neffect = breathing\ncolour = rgb(0 128 255)\n[Bad]Name]\neffect = off\n[Example Mouse]\nbrightness = 250\neffect = disco\n",
        );
        assert!(!c.match_accent && !c.together);
        assert_eq!(c.all, Light { effect: Effect::Wave, brightness: 40, ..Light::of([255, 136, 0]) });
        assert_eq!(c.recent, [[255, 136, 0], [0x7c, 0x54, 0xd6]]);
        assert_eq!(c.devices["Example Keyboard"], Light { effect: Effect::Breathing, brightness: 40, ..Light::of([0, 128, 255]) });
        assert_eq!(
            c.devices["Example Mouse"],
            Light { effect: Effect::Wave, ..Light::of([255, 136, 0]) },
            "clamped; the unknown effect skipped"
        );
        assert_eq!(c.devices.len(), 2, "a name that is no name is skipped with its lines");
        assert_eq!(LightingConf::parse(&c.text()), c, "Settings writing the file back keeps it");
    }

    #[test]
    fn every_effect_its_speed_and_a_waves_direction_are_kept() {
        for e in Effect::ALL {
            assert_eq!(Effect::parse(e.word()), Some(e));
            assert!(!e.label().is_empty());
        }
        assert!(Effect::Reactive.coloured() && Effect::Stars.coloured() && Effect::Ripple.coloured() && !Effect::Wave.coloured());
        assert!(Effect::Reactive.has_speed() && Effect::Stars.has_speed() && !Effect::Ripple.has_speed() && !Effect::Static.has_speed());
        assert!(Effect::Wave.has_direction() && !Effect::Spectrum.has_direction());
        let c = LightingConf::parse(
            "effect = reactive\nspeed = fast\ndirection = left\n[Example Keyboard]\neffect = stars\nspeed = slow\ndirection = right\n",
        );
        assert_eq!(
            c.all,
            Light { effect: Effect::Reactive, speed: Speed::Fast, leftwards: true, ..Light::of(crate::integrations::FALLBACK_ACCENT) }
        );
        assert_eq!(c.devices["Example Keyboard"], Light { effect: Effect::Stars, speed: Speed::Slow, leftwards: false, ..c.all });
        assert_eq!(LightingConf::parse(&c.text()), c);
        // a file from before these keys, and values that are none: medium, left to right
        let old = LightingConf::parse("effect = wave\nspeed = warp\ndirection = up\n");
        assert_eq!((old.all.speed, old.all.leftwards), (Speed::Medium, false));
    }

    #[test]
    fn two_colours_and_random_ones_are_kept_where_the_effect_has_them() {
        for c in Colours::ALL {
            assert_eq!(Colours::parse(c.word()), Some(c));
            assert!(!c.label().is_empty());
        }
        assert_eq!(Effect::Breathing.colours(), Colours::ALL);
        assert_eq!(Effect::Stars.colours(), Colours::ALL);
        assert_eq!(Effect::Ripple.colours(), [Colours::One, Colours::Random], "OpenRazer's ripple: one colour or random ones");
        assert_eq!(Effect::Reactive.colours(), [Colours::One]);
        assert_eq!(Effect::Flame.colours(), [Colours::One, Colours::Two], "a flame's core and its tips");
        assert_eq!(LightingConf::parse("effect = flame\n").all.effect, Effect::Flame);
        assert!(Effect::Wave.colours().is_empty() && Effect::Spectrum.colours().is_empty() && Effect::Off.colours().is_empty());
        for e in Effect::ALL {
            assert_eq!(e.coloured(), !e.colours().is_empty(), "{e:?}");
        }
        let c = LightingConf::parse(
            "effect = breathing\ncolours = two\ncolour = #ff0000\ncolour2 = rgb(0 0 255)\n[Example Mouse]\neffect = stars\ncolours = random\n[Example Pad]\ncolors = many\ncolor2 = nonsense\n",
        );
        assert_eq!((c.all.colours, c.all.colour, c.all.colour2), (Colours::Two, [255, 0, 0], [0, 0, 255]));
        assert_eq!(c.devices["Example Mouse"], Light { effect: Effect::Stars, colours: Colours::Random, ..c.all });
        assert_eq!(c.devices["Example Pad"], c.all, "a word that is none, a colour that is none: left out");
        assert_eq!(LightingConf::parse(&c.text()), c, "kept when written back");
        // the colours shown: the ones chosen where the effect has them
        assert_eq!(c.all.shown_colours(), Colours::Two);
        assert_eq!(Light { effect: Effect::Ripple, ..c.all }.shown_colours(), Colours::One, "a ripple has no second colour");
        assert_eq!(Light { effect: Effect::Static, colours: Colours::Random, ..c.all }.shown_colours(), Colours::One);
        // a file from before: one colour, the second one the default
        let old = LightingConf::parse("effect = breathing\ncolour = #ff0000\n");
        assert_eq!((old.all.colours, old.all.colour2), (Colours::One, SECOND));
        // following the desktop's colour: the first is the accent, the second stays mine
        let mut c = c;
        c.match_accent = true;
        let l = c.light_for("Example Keyboard", [1, 2, 3]);
        assert_eq!((l.colour, l.colour2, l.colours), ([1, 2, 3], [0, 0, 255], Colours::Two));
    }

    #[test]
    fn the_idle_watchs_record_says_the_lights_are_held_off() {
        let d = std::env::temp_dir().join(format!("ygg-lights-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(!held_off_in(&d), "no folder");
        std::fs::create_dir_all(&d).unwrap();
        assert!(!held_off_in(&d), "no record");
        std::fs::write(d.join(HELD_OFF), "razer\tEXAMPLE\tbrightness\t80\n").unwrap();
        assert!(held_off_in(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn what_a_device_shows() {
        let accent = [1, 2, 3];
        let mut c = LightingConf { all: Light { effect: Effect::Breathing, brightness: 60, ..Light::of([9, 9, 9]) }, ..Default::default() };
        c.devices.insert("Example Mouse".into(), Light { effect: Effect::Wave, brightness: 20, ..Light::of([7, 7, 7]) });
        // together, following the desktop: every device the same, in the accent colour
        assert_eq!(c.light_for("Example Mouse", accent), Light { effect: Effect::Breathing, brightness: 60, ..Light::of(accent) });
        c.match_accent = false;
        assert_eq!(c.light_for("Example Mouse", accent).colour, [9, 9, 9], "a colour of my own");
        c.together = false;
        assert_eq!(c.light_for("Example Mouse", accent), Light { effect: Effect::Wave, brightness: 20, ..Light::of([7, 7, 7]) });
        assert_eq!(c.light_for("Example Keyboard", accent), c.all, "a device without a choice of its own");
        c.match_accent = true;
        assert_eq!(c.light_for("Example Mouse", accent).colour, accent);
    }

    #[test]
    fn the_last_colours_are_remembered_once_each_newest_first() {
        let mut c = LightingConf::default();
        for i in 0..10u8 {
            c.remember([i, 0, 0]);
        }
        c.remember([5, 0, 0]);
        assert_eq!(c.recent.len(), RECENT);
        assert_eq!(c.recent[0], [5, 0, 0]);
        assert_eq!(c.recent.iter().filter(|x| **x == [5, 0, 0]).count(), 1);
    }
}
