//! The mouse and keyboard settings (Settings > Peripherals): pointer speed, acceleration, scrolling, which side the main button
//! is on, and key repeat; for every mouse, and per mouse. They are kept in `~/.config/yggdrasil/input.conf`, which the
//! compositor reads at every start and on `reload` (`Desk::reload`, which Settings asks for after it saved the file).
//!
//! The file, `key = value` lines (a value that is not understood is left out, so a hand-edited file never breaks the session):
//!
//! ```text
//! sensitivity = -0.25        pointer speed, -1 (slowest) to 1 (fastest); 0 is the mouse's own
//! accel_profile = flat       flat (no acceleration) or adaptive; without it, libinput's default (adaptive)
//! scroll_factor = 1.5        how far a scroll goes, 0.1 to 5 (1: as the mouse says)
//! natural_scroll = 1         the content follows the wheel, as on a touchpad
//! left_handed = 0            the main button on the right
//! repeat_rate = 25           keys a second while one is held, 1 to 100
//! repeat_delay = 600         milliseconds before a held key repeats, 100 to 2000
//! numlock = on               Num Lock after sign-in: on (without it), off, or remember (the state it was left in)
//! sticky_keys = 1            a modifier pressed and let go stays down for the next key (accessibility; so are the next three)
//! slow_keys = 300            milliseconds a key must be held before it counts, 50 to 2000; 0 or without it: off
//! bounce_keys = 300          milliseconds after a key was let go in which it is not heard again, 50 to 2000; 0: off
//! mouse_keys = 1             the number pad moves the pointer while Num Lock is off
//! key.58 = 29                a key that acts as another, by the kernel's numbers (here Caps Lock as Ctrl; 0: does nothing)
//! [example-gaming-mouse]    one mouse, by the compositor's name for it (without the -1, -2 ... of its other parts)
//! sensitivity = -0.5         what that mouse does differently (the pointer keys above)
//! [touchpad]                 every touchpad (and [trackpoint]: every TrackPoint); a device's own section comes first
//! tap_to_click = 1           a tap is a click (two fingers: the right button, three: the middle one)
//! tap_and_drag = 1           a tap and then a touch held drags
//! drag_lock = 0              a drag goes on for a moment after the finger is lifted
//! disable_while_typing = 1   the touchpad does nothing while keys are typed
//! click_method = button_areas   button_areas (the pad's bottom corners are its buttons) or clickfinger (two fingers: right)
//! middle_button_emulation = 0   the left and right buttons pressed together are the middle one
//! scroll_method = two_finger    two_finger, edge, on_button_down (moving while a button is held, a TrackPoint's) or none
//! scroll_button = 274        the button for on_button_down (274: the middle one)
//! ```
//!
//! The touchpad keys go in any section; a touchpad does not take the natural scrolling and scroll factor of every mouse (the
//! top), only its own and [touchpad]'s.
//!
//! The compositor (packages/compositor) reads the file with `parse` here and lists its devices on its control socket's
//! `devices`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::acting::{KEYS, NOTHING};

pub const DEFAULT_REPEAT_RATE: u32 = 25;
pub const DEFAULT_REPEAT_DELAY: u32 = 600;
pub const SPEED: std::ops::RangeInclusive<f64> = -1.0..=1.0;
pub const SCROLL: std::ops::RangeInclusive<f64> = 0.1..=5.0;
pub const REPEAT_RATE: std::ops::RangeInclusive<u32> = 1..=100;
/// Slow and bounce keys: what may be set, and what a switch turned on starts with.
pub const KEY_WAIT: std::ops::RangeInclusive<u32> = 50..=2000;
pub const DEFAULT_KEY_WAIT: u32 = 300;
pub const REPEAT_DELAY: std::ops::RangeInclusive<u32> = 100..=2000;
/// Button codes (BTN_LEFT is 0x110 = 272, BTN_TASK 0x117 = 279; a mouse's extra buttons go a little further).
pub const SCROLL_BUTTON: std::ops::RangeInclusive<u32> = 0x110..=0x15f;
/// The sections for every device of a kind (not one device's name): every touchpad, every TrackPoint.
pub const TOUCHPADS: &str = "touchpad";
pub const TRACKPOINTS: &str = "trackpoint";
/// A mouse's other parts the compositor lists as NAME-1, NAME-2 ...: a mouse's settings are given to these as well.
pub const PARTS: u32 = 9;

/// What Num Lock is when the session starts (Settings > Keyboard > Num Lock at sign-in).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NumLock {
    /// on, so the number pad types digits (the default)
    #[default]
    On,
    Off,
    /// as it was left: the compositor keeps the state in a small file of the account's state folder when it changes
    Remember,
}

impl NumLock {
    pub fn word(self) -> &'static str {
        match self {
            NumLock::On => "on",
            NumLock::Off => "off",
            NumLock::Remember => "remember",
        }
    }

    pub fn parse(value: &str) -> Option<NumLock> {
        [NumLock::On, NumLock::Off, NumLock::Remember].into_iter().find(|n| n.word() == value)
    }
}

/// Pointer acceleration: libinput's two profiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accel {
    /// The pointer goes as far as the mouse, whatever the speed (most gamers' choice).
    Flat,
    /// Faster movements go further.
    Adaptive,
}

impl Accel {
    pub fn word(self) -> &'static str {
        match self {
            Accel::Flat => "flat",
            Accel::Adaptive => "adaptive",
        }
    }
}

/// How a touchpad clicks: libinput's two click methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickMethod {
    /// the pad's bottom corners are its buttons (a press in the right one is a right click)
    ButtonAreas,
    /// the number of fingers decides: one the left button, two the right, three the middle
    Clickfinger,
}

impl ClickMethod {
    pub fn word(self) -> &'static str {
        match self {
            ClickMethod::ButtonAreas => "button_areas",
            ClickMethod::Clickfinger => "clickfinger",
        }
    }
}

/// How a device scrolls: libinput's scroll methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollMethod {
    TwoFinger,
    Edge,
    /// moving while a button is held (a TrackPoint's middle button)
    OnButtonDown,
    NoScroll,
}

impl ScrollMethod {
    pub fn word(self) -> &'static str {
        match self {
            ScrollMethod::TwoFinger => "two_finger",
            ScrollMethod::Edge => "edge",
            ScrollMethod::OnButtonDown => "on_button_down",
            ScrollMethod::NoScroll => "none",
        }
    }
}

/// The pointer settings; None leaves it to the default (for a single mouse: to the settings for every mouse). The touchpad
/// settings (tap_to_click and those after it) are for touchpads and TrackPoints, read by Yggdrasil's own compositor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pointer {
    pub sensitivity: Option<f64>,
    pub accel: Option<Accel>,
    pub scroll_factor: Option<f64>,
    pub natural_scroll: Option<bool>,
    pub left_handed: Option<bool>,
    pub tap_to_click: Option<bool>,
    pub tap_and_drag: Option<bool>,
    pub drag_lock: Option<bool>,
    pub disable_while_typing: Option<bool>,
    pub click_method: Option<ClickMethod>,
    pub middle_button_emulation: Option<bool>,
    pub scroll_method: Option<ScrollMethod>,
    /// a button code (274: the middle button), for `ScrollMethod::OnButtonDown`
    pub scroll_button: Option<u32>,
}

impl Pointer {
    pub fn is_empty(&self) -> bool {
        *self == Pointer::default()
    }

    /// This mouse's settings over `all`'s: what it does in the end.
    pub fn over(&self, all: &Pointer) -> Pointer {
        Pointer {
            sensitivity: self.sensitivity.or(all.sensitivity),
            accel: self.accel.or(all.accel),
            scroll_factor: self.scroll_factor.or(all.scroll_factor),
            natural_scroll: self.natural_scroll.or(all.natural_scroll),
            left_handed: self.left_handed.or(all.left_handed),
            tap_to_click: self.tap_to_click.or(all.tap_to_click),
            tap_and_drag: self.tap_and_drag.or(all.tap_and_drag),
            drag_lock: self.drag_lock.or(all.drag_lock),
            disable_while_typing: self.disable_while_typing.or(all.disable_while_typing),
            click_method: self.click_method.or(all.click_method),
            middle_button_emulation: self.middle_button_emulation.or(all.middle_button_emulation),
            scroll_method: self.scroll_method.or(all.scroll_method),
            scroll_button: self.scroll_button.or(all.scroll_button),
        }
    }

    /// Only the touchpad settings (a touchpad takes these of every mouse's, not its natural scrolling and scroll factor).
    pub fn touchpad_part(&self) -> Pointer {
        Pointer { natural_scroll: None, scroll_factor: None, ..self.clone() }
    }

    /// Takes one `key = value` line of the file (a key that is not a pointer setting is skipped; a value not understood unsets it).
    fn set(&mut self, key: &str, value: &str) {
        match key {
            "sensitivity" => self.sensitivity = number(value, SPEED),
            "scroll_factor" => self.scroll_factor = number(value, SCROLL),
            "accel_profile" => {
                self.accel = match value {
                    "flat" => Some(Accel::Flat),
                    "adaptive" => Some(Accel::Adaptive),
                    _ => None,
                }
            }
            "natural_scroll" => self.natural_scroll = yes_no(value),
            "left_handed" => self.left_handed = yes_no(value),
            "tap_to_click" => self.tap_to_click = yes_no(value),
            "tap_and_drag" => self.tap_and_drag = yes_no(value),
            "drag_lock" => self.drag_lock = yes_no(value),
            "disable_while_typing" => self.disable_while_typing = yes_no(value),
            "middle_button_emulation" => self.middle_button_emulation = yes_no(value),
            "click_method" => {
                self.click_method = match value {
                    "button_areas" => Some(ClickMethod::ButtonAreas),
                    "clickfinger" => Some(ClickMethod::Clickfinger),
                    _ => None,
                }
            }
            "scroll_method" => {
                self.scroll_method = match value {
                    "two_finger" => Some(ScrollMethod::TwoFinger),
                    "edge" => Some(ScrollMethod::Edge),
                    "on_button_down" => Some(ScrollMethod::OnButtonDown),
                    "none" => Some(ScrollMethod::NoScroll),
                    _ => None,
                }
            }
            "scroll_button" => self.scroll_button = value.parse::<u32>().ok().filter(|b| SCROLL_BUTTON.contains(b)),
            _ => {}
        }
    }

    fn lines(&self, out: &mut String) {
        if let Some(v) = self.sensitivity {
            out.push_str(&format!("sensitivity = {}\n", short(v)));
        }
        if let Some(a) = self.accel {
            out.push_str(&format!("accel_profile = {}\n", a.word()));
        }
        if let Some(v) = self.scroll_factor {
            out.push_str(&format!("scroll_factor = {}\n", short(v)));
        }
        if let Some(b) = self.natural_scroll {
            out.push_str(&format!("natural_scroll = {}\n", b as u8));
        }
        if let Some(b) = self.left_handed {
            out.push_str(&format!("left_handed = {}\n", b as u8));
        }
        for (key, v) in [
            ("tap_to_click", self.tap_to_click),
            ("tap_and_drag", self.tap_and_drag),
            ("drag_lock", self.drag_lock),
            ("disable_while_typing", self.disable_while_typing),
        ] {
            if let Some(b) = v {
                out.push_str(&format!("{key} = {}\n", b as u8));
            }
        }
        if let Some(m) = self.click_method {
            out.push_str(&format!("click_method = {}\n", m.word()));
        }
        if let Some(b) = self.middle_button_emulation {
            out.push_str(&format!("middle_button_emulation = {}\n", b as u8));
        }
        if let Some(m) = self.scroll_method {
            out.push_str(&format!("scroll_method = {}\n", m.word()));
        }
        if let Some(b) = self.scroll_button {
            out.push_str(&format!("scroll_button = {b}\n"));
        }
    }
}

/// Keys for hands that cannot hold, hit once or use a mouse (Settings > Accessibility > Keyboard).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    pub sticky: bool,
    /// milliseconds (`KEY_WAIT`); None: off
    pub slow: Option<u32>,
    pub bounce: Option<u32>,
    pub mouse: bool,
}

/// Everything in input.conf.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputConf {
    /// Every mouse.
    pub all: Pointer,
    pub repeat_rate: Option<u32>,
    pub repeat_delay: Option<u32>,
    /// None: on
    pub numlock: Option<NumLock>,
    pub keys: Keys,
    /// Keys that act as another one, or do nothing (acting.rs).
    pub acting: BTreeMap<u32, u32>,
    /// One mouse's own settings, by its name (`group_name`).
    pub devices: BTreeMap<String, Pointer>,
}

/// A name the compositor gives an input device that may go into the file as it is: lower-case letters,
/// digits and `-_.:+()`, at most 128.
pub fn device_name_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_.:+()".contains(c))
}

/// The mouse a device belongs to: the compositor names a device's parts NAME, NAME-1, NAME-2 ... (a mouse is often a pointer
/// and a keyboard for its extra buttons).
pub fn group_name(name: &str) -> &str {
    match name.rsplit_once('-') {
        Some((base, n)) if !base.is_empty() && !n.is_empty() && n.len() <= 2 && n.chars().all(|c| c.is_ascii_digit()) => base,
        _ => name,
    }
}

/// A name to show for a device name: "example-gaming-mouse" is "Example Gaming Mouse".
pub fn pretty(name: &str) -> String {
    group_name(name)
        .split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn number(v: &str, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
    v.parse::<f64>().ok().filter(|x| x.is_finite()).map(|x| x.clamp(*range.start(), *range.end()))
}

fn whole(v: &str, range: std::ops::RangeInclusive<u32>) -> Option<u32> {
    v.parse::<u32>().ok().map(|x| x.clamp(*range.start(), *range.end()))
}

fn yes_no(v: &str) -> Option<bool> {
    match v {
        "1" | "yes" | "true" | "on" => Some(true),
        "0" | "no" | "false" | "off" => Some(false),
        _ => None,
    }
}

/// A number as short as it can be written (two decimals at most): 0.5, -0.25, 1.
fn short(v: f64) -> String {
    let s = format!("{:.2}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod keys_tests {
    use super::*;

    #[test]
    fn the_accessibility_keys_are_kept_in_the_file() {
        let keys = Keys { sticky: true, slow: Some(300), bounce: Some(150), mouse: true };
        let c = InputConf { keys, numlock: Some(NumLock::Off), ..Default::default() };
        assert_eq!(InputConf::parse(&c.text()), c);
        assert!(!InputConf::default().text().contains("_keys"));
        let c = InputConf::parse("sticky_keys = perhaps\nslow_keys = 0\nbounce_keys = 9999\n[some-mouse]\nmouse_keys = 1\n");
        assert_eq!(c.keys, Keys { bounce: Some(2000), ..Keys::default() });
    }

    #[test]
    fn keys_that_act_as_another_are_kept_in_the_file() {
        let c = InputConf { acting: BTreeMap::from([(58, 29), (99, 0)]), ..Default::default() };
        assert!(c.text().contains("key.58 = 29\nkey.99 = 0\n"));
        assert_eq!(InputConf::parse(&c.text()), c);
        assert_eq!(InputConf::parse("key.0 = 1\nkey.x = 1\nkey.58 = Ctrl\nkey.9999 = 1\nkey.1 = -1\n"), InputConf::default());
    }
}

impl InputConf {
    pub fn parse(text: &str) -> InputConf {
        let mut c = InputConf::default();
        let mut device: Option<String> = None;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                let name = name.trim();
                // a section whose name is refused: its lines are skipped (not taken as every mouse's)
                device = Some(if device_name_ok(name) { name.to_string() } else { String::new() });
                if let Some(d) = device.as_ref().filter(|d| !d.is_empty()) {
                    c.devices.entry(d.clone()).or_default();
                }
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match (&device, k) {
                (None, "repeat_rate") => c.repeat_rate = whole(v, REPEAT_RATE),
                (None, "repeat_delay") => c.repeat_delay = whole(v, REPEAT_DELAY),
                (None, "numlock") => c.numlock = NumLock::parse(v),
                (None, "sticky_keys") => c.keys.sticky = yes_no(v).unwrap_or(false),
                (None, "mouse_keys") => c.keys.mouse = yes_no(v).unwrap_or(false),
                (None, "slow_keys") => c.keys.slow = whole(v, KEY_WAIT).filter(|_| v != "0"),
                (None, "bounce_keys") => c.keys.bounce = whole(v, KEY_WAIT).filter(|_| v != "0"),
                (None, _) => match k.strip_prefix("key.") {
                    Some(key) => {
                        let number = |n: &str| n.parse().ok().filter(|n| KEYS.contains(n) || *n == NOTHING);
                        if let (Some(key), Some(to)) = (number(key).filter(|k| *k != NOTHING), number(v)) {
                            c.acting.insert(key, to);
                        }
                    }
                    None => c.all.set(k, v),
                },
                (Some(d), _) => {
                    if let Some(p) = c.devices.get_mut(d) {
                        p.set(k, v);
                    }
                }
            }
        }
        c.devices.retain(|_, p| !p.is_empty());
        c
    }

    pub fn text(&self) -> String {
        let mut out = String::from(
            "# Written by Settings > Peripherals; read by Yggdrasil's session at every start and reload.\n# The form is in Yggdrasil's packages/wm/src/input.rs.\n",
        );
        self.all.lines(&mut out);
        if let Some(r) = self.repeat_rate {
            out.push_str(&format!("repeat_rate = {r}\n"));
        }
        if let Some(d) = self.repeat_delay {
            out.push_str(&format!("repeat_delay = {d}\n"));
        }
        if let Some(n) = self.numlock {
            out.push_str(&format!("numlock = {}\n", n.word()));
        }
        for (key, on) in [("sticky_keys", self.keys.sticky), ("mouse_keys", self.keys.mouse)] {
            if on {
                out.push_str(&format!("{key} = 1\n"));
            }
        }
        for (key, ms) in [("slow_keys", self.keys.slow), ("bounce_keys", self.keys.bounce)] {
            if let Some(ms) = ms {
                out.push_str(&format!("{key} = {ms}\n"));
            }
        }
        for (key, to) in &self.acting {
            out.push_str(&format!("key.{key} = {to}\n"));
        }
        for (name, p) in self.devices.iter().filter(|(n, p)| device_name_ok(n) && !p.is_empty()) {
            out.push_str(&format!("\n[{name}]\n"));
            p.lines(&mut out);
        }
        out
    }

    /// The file: ~/.config/yggdrasil/input.conf.
    pub fn path() -> PathBuf {
        yggdrasil_conf::dirs::config().join("input.conf")
    }

    pub fn load() -> InputConf {
        InputConf::load_from(&InputConf::path())
    }

    /// Nothing there (or unreadable) is no settings.
    pub fn load_from(path: &Path) -> InputConf {
        std::fs::read_to_string(path).map(|t| InputConf::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&InputConf::path())
    }

    /// Written next to the file and renamed over it, so the session never reads half a file.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(err)?;
        }
        let tmp = path.with_extension("conf.new");
        std::fs::write(&tmp, self.text()).map_err(err)?;
        std::fs::rename(&tmp, path).map_err(err)
    }
}

/// An input device the compositor has.
#[derive(Clone, Debug, PartialEq)]
pub struct InputDevice {
    pub name: String,
    pub kind: DeviceKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Pointer,
    Keyboard,
}

/// The mice to offer settings for: one per mouse (its parts together), by name, without touchpads (they have their own
/// settings) and without names that may not go into the file.
pub fn mice(devices: &[InputDevice]) -> Vec<String> {
    let mut v: Vec<String> = devices
        .iter()
        .filter(|d| d.kind == DeviceKind::Pointer && !d.name.contains("touchpad"))
        .map(|d| group_name(&d.name).to_string())
        .filter(|n| device_name_ok(n))
        .collect();
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_read_and_written_back_the_same() {
        let text = "sensitivity = -0.25\naccel_profile = flat\nscroll_factor = 1.5\nnatural_scroll = 1\nleft_handed = no\n\
                    repeat_rate = 30\nrepeat_delay = 400\nnumlock = remember\n\n[example-gaming-mouse]\nsensitivity = -0.5\naccel_profile = adaptive\n";
        let c = InputConf::parse(text);
        assert_eq!(c.all.sensitivity, Some(-0.25));
        assert_eq!(c.all.accel, Some(Accel::Flat));
        assert_eq!((c.all.natural_scroll, c.all.left_handed), (Some(true), Some(false)));
        assert_eq!((c.repeat_rate, c.repeat_delay), (Some(30), Some(400)));
        assert_eq!(c.numlock, Some(NumLock::Remember));
        assert_eq!(InputConf::parse("numlock = maybe\n").numlock, None, "a word not understood leaves the default");
        let m = &c.devices["example-gaming-mouse"];
        assert_eq!((m.sensitivity, m.accel, m.scroll_factor), (Some(-0.5), Some(Accel::Adaptive), None));
        assert_eq!(m.over(&c.all).scroll_factor, Some(1.5), "what a mouse does not set comes from every mouse's");
        assert_eq!(InputConf::parse(&c.text()), c);
        assert!(c.text().contains("\n[example-gaming-mouse]\nsensitivity = -0.5\naccel_profile = adaptive\n"));
    }

    #[test]
    fn the_touchpad_keys_are_read_and_written_back() {
        let text = "natural_scroll = 0\n[touchpad]\ntap_to_click = 0\ntap_and_drag = yes\ndrag_lock = 1\ndisable_while_typing = off\n\
                    click_method = clickfinger\nmiddle_button_emulation = 1\nscroll_method = edge\nnatural_scroll = 1\n\
                    [trackpoint]\nsensitivity = 0.4\nscroll_method = on_button_down\nscroll_button = 274\n\
                    [odd-pad]\nclick_method = corners\nscroll_method = sideways\nscroll_button = 3\n";
        let c = InputConf::parse(text);
        let t = &c.devices[TOUCHPADS];
        assert_eq!(
            (t.tap_to_click, t.tap_and_drag, t.drag_lock, t.disable_while_typing),
            (Some(false), Some(true), Some(true), Some(false))
        );
        assert_eq!(
            (t.click_method, t.middle_button_emulation, t.scroll_method),
            (Some(ClickMethod::Clickfinger), Some(true), Some(ScrollMethod::Edge))
        );
        let p = &c.devices[TRACKPOINTS];
        assert_eq!((p.sensitivity, p.scroll_method, p.scroll_button), (Some(0.4), Some(ScrollMethod::OnButtonDown), Some(274)));
        assert!(!c.devices.contains_key("odd-pad"), "words not understood (and a button code out of range) are left out");
        assert_eq!(InputConf::parse(&c.text()), c, "Settings writing the file back keeps them");
        let top = Pointer { natural_scroll: Some(true), scroll_factor: Some(2.0), sensitivity: Some(0.5), ..Default::default() };
        assert_eq!(
            top.touchpad_part(),
            Pointer { sensitivity: Some(0.5), ..Default::default() },
            "a mouse's scrolling is not a touchpad's"
        );
    }

    #[test]
    fn what_is_not_understood_is_left_out() {
        let c = InputConf::parse(
            "sensitivity = 7\nscroll_factor = nan\naccel_profile = fast\nrepeat_rate = 0\nrepeat_delay = 99999\nleft_handed = maybe\n\
             [Bad Name\"]\nsensitivity = 0.5\n[ok-mouse]\nrepeat_rate = 5\nwhatever = 1\n[empty]\n",
        );
        assert_eq!(c.all.sensitivity, Some(1.0), "clamped to the range");
        assert_eq!((c.all.scroll_factor, c.all.accel, c.all.left_handed), (None, None, None));
        assert_eq!((c.repeat_rate, c.repeat_delay), (Some(1), Some(2000)));
        assert!(c.devices.is_empty(), "a refused name's lines are skipped; key repeat is for every keyboard; empty sections go");
    }

    #[test]
    fn a_mouses_parts_are_one_mouse() {
        assert_eq!(group_name("example-gaming-mouse-2"), "example-gaming-mouse");
        assert_eq!(group_name("example-gaming-mouse"), "example-gaming-mouse");
        assert_eq!(group_name("logitech-g502-hero-gaming-mouse"), "logitech-g502-hero-gaming-mouse");
        assert_eq!(pretty("example-gaming-mouse-1"), "Example Gaming Mouse");
        let d = |n: &str, kind| InputDevice { name: n.into(), kind };
        let list = [
            d("example-mouse", DeviceKind::Pointer),
            d("example-mouse-2", DeviceKind::Pointer),
            d("example-mouse-1", DeviceKind::Keyboard),
            d("example-touchpad", DeviceKind::Pointer),
            d("example-keyboard", DeviceKind::Keyboard),
        ];
        assert_eq!(mice(&list), ["example-mouse"]);
    }

    #[test]
    fn saved_into_a_folder_of_its_own() {
        let d = std::env::temp_dir().join(format!("ygg-wm-input-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("yggdrasil/input.conf");
        assert_eq!(InputConf::load_from(&p), InputConf::default(), "no file: no settings");
        let mut c = InputConf { repeat_delay: Some(300), ..Default::default() };
        c.devices.insert("example-mouse".into(), Pointer { natural_scroll: Some(true), ..Default::default() });
        c.save_to(&p).unwrap();
        assert_eq!(InputConf::load_from(&p), c);
        assert!(!p.with_extension("conf.new").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
