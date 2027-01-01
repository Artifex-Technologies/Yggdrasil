//! What is typed at the login screen: the keyboard's keys through its keymap, with sticky, slow and bounce keys when an account
//! shared them (Settings > Accessibility > "Use these at the login screen too", YGG-689). cage, which shows the login screen,
//! has none of them, so what `yggdrasil_wm::keys` makes of a key happens here, as the desktop's compositor does it for itself.

use std::time::{Duration, Instant};

use xkbcommon::xkb;
use yggdrasil_wm::input::Keys;
use yggdrasil_wm::keys::{kind, name, Steadied, Steady};

/// The keys that turn something on and off: the compositor has turned it round by now, so they are never slow or a tremble.
const LOCKS: std::ops::RangeInclusive<u32> = 0xffe5..=0xffe6; // Caps_Lock and Shift_Lock
const NUM_LOCK: u32 = 0xff7f;

pub struct Typing {
    state: xkb::State,
    /// The modifiers as the compositor told them last (depressed, latched, locked, the layout).
    told: (u32, u32, u32, u32),
    conf: Keys,
    keys: Steadied,
}

/// What came of a key.
#[derive(Debug, PartialEq)]
pub enum Came {
    Nothing,
    /// this key is pressed now
    Pressed(xkb::Keycode),
    /// to be asked for again after this time (`waited`, with this number)
    Later(Duration, u64),
}

impl Typing {
    pub fn new(keymap: &xkb::Keymap, conf: Keys) -> Typing {
        Typing { state: xkb::State::new(keymap), told: (0, 0, 0, 0), conf, keys: Steadied::default() }
    }

    pub fn state(&self) -> &xkb::State {
        &self.state
    }

    /// The compositor's modifiers.
    pub fn told(&mut self, depressed: u32, latched: u32, locked: u32, layout: u32) {
        self.told = (depressed, latched, locked, layout);
        self.with_held();
    }

    /// The state: what the compositor told, and the modifiers held here down as well.
    fn with_held(&mut self) {
        let (mut depressed, latched, locked, layout) = self.told;
        if !self.keys.held().is_empty() {
            let mut held = xkb::State::new(&self.state.get_keymap());
            held.update_mask(0, 0, 0, 0, 0, layout);
            for (code, _) in self.keys.held() {
                held.update_key(xkb::Keycode::new(*code), xkb::KeyDirection::Down);
            }
            depressed |= held.serialize_mods(xkb::STATE_MODS_DEPRESSED);
        }
        self.state.update_mask(depressed, latched, locked, 0, 0, layout);
    }

    /// A key's symbol without modifiers.
    fn plain_symbol(&self, code: u32) -> u32 {
        let layout = self.state.serialize_layout(xkb::STATE_LAYOUT_EFFECTIVE);
        self.state.get_keymap().key_get_syms_by_level(xkb::Keycode::new(code), layout, 0).first().map_or(0, |s| s.raw())
    }

    /// A key of the keyboard (the kernel's code) went down or up.
    pub fn key(&mut self, key: u32, down: bool, now: Instant) -> Came {
        let code = key + 8;
        let sym = self.plain_symbol(code);
        if LOCKS.contains(&sym) || sym == NUM_LOCK {
            return if down { Came::Pressed(code.into()) } else { Came::Nothing };
        }
        match self.keys.steady(&self.conf, code, down, now) {
            Steady::Heard => self.heard(code, down),
            Steady::Not => Came::Nothing,
            Steady::Wait(t, n) => Came::Later(t, n),
        }
    }

    /// The time of a slow key is over: pressed when it was held all the while.
    pub fn waited(&mut self, key: u32, n: u64) -> Came {
        if self.keys.held_long_enough(key + 8, n) {
            self.heard(key + 8, true)
        } else {
            Came::Nothing
        }
    }

    fn heard(&mut self, code: u32, down: bool) -> Came {
        let kind = kind(self.plain_symbol(code));
        let out = self.keys.sticky(self.conf.sticky, code, kind, down);
        self.with_held();
        out.into_iter().find(|(c, down)| *down && *c == code).map_or(Came::Nothing, |_| Came::Pressed(code.into()))
    }

    /// What the modifiers held for the next key say on the screen: "Shift for the next key", "Shift stays on".
    pub fn held(&self) -> Option<String> {
        let named = |stay: bool| {
            let names: Vec<_> = self.keys.held().iter().filter(|h| h.1 == stay).filter_map(|h| name(self.plain_symbol(h.0))).collect();
            (!names.is_empty()).then(|| names.join(" + "))
        };
        let parts = [named(true).map(|n| format!("{n} stays on")), named(false).map(|n| format!("{n} for the next key"))];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT: u32 = 42;
    const A: u32 = 30;
    const B: u32 = 48;

    fn typing(conf: Keys) -> Typing {
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        Typing::new(&xkb::Keymap::new_from_names(&ctx, "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).expect("the keymap"), conf)
    }

    /// Keys pressed and let go as the compositor tells them: the key, then the modifiers it changed; what they type.
    fn taps(t: &mut Typing, keys: &[u32]) -> String {
        let mut out = String::new();
        for &k in keys {
            for down in [true, false] {
                if let Came::Pressed(c) = t.key(k, down, Instant::now()) {
                    out += &t.state().key_get_utf8(c);
                }
                if k == SHIFT {
                    t.told(down.into(), 0, 0, 0);
                }
            }
        }
        out
    }

    #[test]
    fn a_shift_pressed_by_itself_is_for_the_next_key() {
        let mut t = typing(Keys { sticky: true, ..Keys::default() });
        assert_eq!(taps(&mut t, &[A, SHIFT]), "a");
        assert_eq!(t.held().as_deref(), Some("Shift for the next key"));
        assert_eq!(taps(&mut t, &[A, B]), "Ab");
        assert_eq!(t.held(), None);
        // pressed twice it stays, and a third time lets it go
        assert_eq!(taps(&mut t, &[SHIFT, SHIFT, A, B]), "AB");
        assert_eq!(t.held().as_deref(), Some("Shift stays on"));
        assert_eq!(taps(&mut t, &[SHIFT, A]), "a");
        // without them it is gone with the finger
        assert_eq!(taps(&mut typing(Keys::default()), &[SHIFT, A]), "a");
    }

    #[test]
    fn a_shift_held_with_a_key_is_an_ordinary_one() {
        let mut t = typing(Keys { sticky: true, ..Keys::default() });
        assert!(matches!(t.key(SHIFT, true, Instant::now()), Came::Pressed(_)));
        t.told(1, 0, 0, 0);
        assert_eq!(taps(&mut t, &[A, B]), "AB");
        t.key(SHIFT, false, Instant::now());
        t.told(0, 0, 0, 0);
        assert_eq!((taps(&mut t, &[A]).as_str(), t.held()), ("a", None));
    }

    #[test]
    fn a_brush_and_a_tremble_type_nothing() {
        let mut t = typing(Keys { slow: Some(300), ..Keys::default() });
        let now = Instant::now();
        let Came::Later(wait, n) = t.key(A, true, now) else { panic!() };
        assert_eq!(wait, Duration::from_millis(300));
        assert_eq!(t.key(A, false, now), Came::Nothing);
        assert_eq!(t.waited(A, n), Came::Nothing, "let go too soon");
        let Came::Later(_, n) = t.key(A, true, now) else { panic!() };
        assert_eq!(t.waited(A, n), Came::Pressed((A + 8).into()));
        // Num Lock and Caps Lock have turned round by now
        assert!([69, 58].iter().all(|k| matches!(t.key(*k, true, now), Came::Pressed(_))));

        let mut t = typing(Keys { bounce: Some(300), ..Keys::default() });
        let at = |ms| now + Duration::from_millis(ms);
        assert!(matches!(t.key(A, true, at(0)), Came::Pressed(_)));
        t.key(A, false, at(50));
        assert_eq!(t.key(A, true, at(100)), Came::Nothing);
        t.key(A, false, at(120));
        assert!(matches!(t.key(A, true, at(500)), Came::Pressed(_)));
    }
}
