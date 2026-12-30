//! Keys for hands that cannot hold or hit once (Settings > Accessibility > Keyboard): what is heard of a keyboard's keys with
//! sticky, slow and bounce keys. The compositor has it between a real keyboard and the seat (accesskeys.rs there, which says
//! what each does), and the login screen, which runs on another compositor, for itself (YGG-689).

use std::time::{Duration, Instant};

use crate::input::Keys;

/// What becomes of a key when bounce and slow keys have seen it.
#[derive(Debug, PartialEq)]
pub enum Steady {
    Heard,
    Not,
    /// heard if it is still down after this time (`held`, with this number)
    Wait(Duration, u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Modifier,
    /// Super: a second press lets it go, which opens the start menu
    Super,
    Other,
}

/// What a key is by its symbol without modifiers (xkb's keysyms). The locks (Caps Lock, Num Lock) stay by themselves already.
pub fn kind(sym: u32) -> Kind {
    match name(sym) {
        Some("Super") => Kind::Super,
        Some(_) => Kind::Modifier,
        None => Kind::Other,
    }
}

/// What a modifier is called on the screen; None for any other key.
pub fn name(sym: u32) -> Option<&'static str> {
    Some(match sym {
        0xffe1 | 0xffe2 => "Shift",
        0xffe3 | 0xffe4 => "Ctrl",
        // Meta is what Alt becomes with Shift on some layouts
        0xffe7..=0xffea => "Alt",
        0xffeb | 0xffec => "Super",
        // ISO_Level3_Shift
        0xfe03 => "AltGr",
        _ => return None,
    })
}

/// A key that is heard: its xkb code, and whether it went down.
pub type Heard = (u32, bool);

#[derive(Default)]
pub struct Steadied {
    serial: u64,
    /// down, but not for long enough yet (slow keys)
    pending: Vec<(u32, u64)>,
    /// presses that were not heard; their releases are not either
    unheard: Vec<u32>,
    let_go: Vec<(u32, Instant)>,

    /// modifiers that are heard as down though their keys are up, and whether they stay (pressed twice)
    held: Vec<(u32, bool)>,
    mods_down: Vec<u32>,
    /// the modifier that went down by itself, with nothing pressed since
    alone: Option<u32>,
    /// a held modifier whose key is down again, and whether another key was pressed meanwhile
    again: Option<(u32, bool)>,
    /// a key was pressed with the held modifiers
    used: bool,
}

impl Steadied {
    /// Nothing is left from when one of them was on.
    pub fn asleep(&self) -> bool {
        self.pending.is_empty() && self.unheard.is_empty() && self.held.is_empty() && self.again.is_none() && self.alone.is_none()
    }

    /// The modifiers held for the next key (false) or until they are pressed again (true), by their keys' codes.
    pub fn held(&self) -> &[(u32, bool)] {
        &self.held
    }

    pub fn steady(&mut self, conf: &Keys, code: u32, down: bool, now: Instant) -> Steady {
        if down {
            if let Some(ms) = conf.bounce {
                let wait = Duration::from_millis(ms.into());
                self.let_go.retain(|(_, t)| now.duration_since(*t) < wait);
                if self.let_go.iter().any(|(c, _)| *c == code) {
                    self.unheard.push(code);
                    return Steady::Not;
                }
            }
            if let Some(ms) = conf.slow {
                self.serial += 1;
                self.pending.retain(|(c, _)| *c != code);
                self.pending.push((code, self.serial));
                return Steady::Wait(Duration::from_millis(ms.into()), self.serial);
            }
            return Steady::Heard;
        }
        self.let_go.retain(|(c, _)| *c != code);
        if conf.bounce.is_some() {
            self.let_go.push((code, now));
        }
        let before = self.pending.len() + self.unheard.len();
        self.pending.retain(|(c, _)| *c != code);
        self.unheard.retain(|c| *c != code);
        if self.pending.len() + self.unheard.len() < before {
            Steady::Not
        } else {
            Steady::Heard
        }
    }

    /// The release of a key whose press was used for something else is not heard.
    pub fn leave_out_release(&mut self, code: u32) {
        self.unheard.push(code);
    }

    /// The time of a slow key is over: whether it is still down.
    pub fn held_long_enough(&mut self, code: u32, serial: u64) -> bool {
        let before = self.pending.len();
        self.pending.retain(|p| *p != (code, serial));
        self.pending.len() < before
    }

    /// Sticky keys: what is heard of a key.
    pub fn sticky(&mut self, on: bool, code: u32, kind: Kind, down: bool) -> Vec<Heard> {
        match (kind, down) {
            (Kind::Other, true) => {
                self.alone = None;
                if let Some((_, other)) = &mut self.again {
                    *other = true;
                }
                // a second key while the first is still down is typed without them
                let mut out = if self.used { self.let_go_latched() } else { vec![] };
                self.used = !self.held.is_empty();
                out.push((code, true));
                out
            }
            (Kind::Other, false) => {
                let mut out = vec![(code, false)];
                if std::mem::take(&mut self.used) {
                    out.extend(self.let_go_latched());
                }
                out
            }
            (_, true) => {
                let first = self.mods_down.is_empty();
                self.mods_down.push(code);
                self.alone = None;
                if self.held.iter().any(|(c, _)| *c == code) {
                    self.again = Some((code, false));
                    return vec![];
                }
                if on && first {
                    self.alone = Some(code);
                }
                vec![(code, true)]
            }
            (_, false) => {
                self.mods_down.retain(|c| *c != code);
                if self.alone.take_if(|c| *c == code).is_some() && on {
                    self.held.push((code, false));
                    return vec![];
                }
                let again = self.again.take_if(|(c, _)| *c == code);
                if let Some(h) = self.held.iter_mut().find(|(c, _)| *c == code) {
                    if on && again == Some((code, false)) && kind == Kind::Modifier && !h.1 {
                        h.1 = true;
                        return vec![];
                    }
                }
                self.held.retain(|(c, _)| *c != code);
                vec![(code, false)]
            }
        }
    }

    /// The held modifiers that were for one key or click only; one whose key is down waits for its own release.
    pub fn let_go_latched(&mut self) -> Vec<Heard> {
        let down = self.mods_down.clone();
        let (out, stay) = self.held.iter().partition(|(c, locked)| !locked && !down.contains(c));
        self.held = stay;
        Vec::into_iter(out).map(|(c, _)| (c, false)).collect()
    }

    /// Sticky keys were turned off: every modifier that is not down on a keyboard.
    pub fn let_go_all(&mut self) -> Vec<Heard> {
        self.held.iter_mut().for_each(|h| h.1 = false);
        self.alone = None;
        self.let_go_latched()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: u32 = 37;
    const SHIFT: u32 = 50;
    const SUPER: u32 = 133;
    const A: u32 = 38;
    const B: u32 = 56;

    fn kind_of(code: u32) -> Kind {
        match code {
            CTRL | SHIFT => Kind::Modifier,
            SUPER => Kind::Super,
            _ => Kind::Other,
        }
    }

    /// Presses ("+") and releases ("-") through sticky keys; what was heard.
    fn run(a: &mut Steadied, keys: &[(u32, bool)]) -> Vec<Heard> {
        keys.iter().flat_map(|(c, d)| a.sticky(true, *c, kind_of(*c), *d)).collect()
    }

    fn tap(c: u32) -> [(u32, bool); 2] {
        [(c, true), (c, false)]
    }

    #[test]
    fn a_modifier_pressed_alone_is_held_for_one_key() {
        let mut a = Steadied::default();
        assert_eq!(run(&mut a, &[tap(CTRL), tap(SHIFT)].concat()), [(CTRL, true), (SHIFT, true)]);
        assert_eq!(run(&mut a, &tap(A)), [(A, true), (A, false), (CTRL, false), (SHIFT, false)]);
        assert_eq!(run(&mut a, &tap(B)), tap(B));
        // two keys that overlap: only the first is typed with it
        run(&mut a, &tap(SHIFT));
        let got = run(&mut a, &[(A, true), (B, true), (A, false), (B, false)]);
        assert_eq!(got, [(A, true), (SHIFT, false), (B, true), (A, false), (B, false)]);
    }

    #[test]
    fn pressed_twice_it_stays_and_a_third_time_lets_it_go() {
        let mut a = Steadied::default();
        assert_eq!(run(&mut a, &[tap(SHIFT), tap(SHIFT)].concat()), [(SHIFT, true)]);
        assert_eq!(run(&mut a, &[tap(A), tap(B)].concat()), [tap(A), tap(B)].concat());
        assert_eq!(a.let_go_latched(), [], "a click leaves it too");
        assert_eq!(run(&mut a, &tap(SHIFT)), [(SHIFT, false)]);
        assert_eq!(run(&mut a, &tap(A)), tap(A));
        // Super does not stay: its second press ends as a tap of it, which opens the start menu
        assert_eq!(run(&mut a, &tap(SUPER)), [(SUPER, true)]);
        assert_eq!(run(&mut a, &tap(SUPER)), [(SUPER, false)]);
    }

    #[test]
    fn held_with_another_key_a_modifier_is_an_ordinary_one() {
        let mut a = Steadied::default();
        let chord = [(CTRL, true), (A, true), (A, false), (CTRL, false)];
        assert_eq!(run(&mut a, &chord), chord);
        let two = [(CTRL, true), (SHIFT, true), (SHIFT, false), (CTRL, false)];
        assert_eq!(run(&mut a, &two), two);
        // also one that was held by a press before
        run(&mut a, &tap(CTRL));
        assert_eq!(run(&mut a, &chord), chord[1..]);
        assert!(a.held.is_empty());
    }

    #[test]
    fn turned_off_it_lets_go_but_not_of_a_key_that_is_down() {
        let mut a = Steadied::default();
        run(&mut a, &[tap(CTRL), tap(CTRL)].concat());
        run(&mut a, &tap(SHIFT));
        run(&mut a, &[(SHIFT, true)]);
        assert_eq!(a.let_go_all(), [(CTRL, false)]);
        assert_eq!(a.sticky(false, SHIFT, Kind::Modifier, false), [(SHIFT, false)]);
        assert!(a.held.is_empty() && a.asleep());
        assert_eq!(a.sticky(false, SHIFT, Kind::Modifier, true), [(SHIFT, true)]);
        assert_eq!(a.sticky(false, SHIFT, Kind::Modifier, false), [(SHIFT, false)]);
    }

    #[test]
    fn a_tremble_and_a_brush_are_not_heard() {
        let (mut a, t) = (Steadied::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        let bounce = Keys { bounce: Some(300), ..Keys::default() };
        assert_eq!(a.steady(&bounce, A, true, at(0)), Steady::Heard);
        assert_eq!(a.steady(&bounce, A, false, at(50)), Steady::Heard);
        assert_eq!(a.steady(&bounce, A, true, at(100)), Steady::Not);
        assert_eq!(a.steady(&bounce, B, true, at(110)), Steady::Heard, "another key is no tremble");
        assert_eq!(a.steady(&bounce, A, false, at(150)), Steady::Not);
        assert_eq!(a.steady(&bounce, A, true, at(440)), Steady::Not, "the time starts at each release");
        assert_eq!(a.steady(&bounce, A, false, at(450)), Steady::Not);
        assert_eq!(a.steady(&bounce, A, true, at(751)), Steady::Heard);

        let mut a = Steadied::default();
        let slow = Keys { slow: Some(300), ..Keys::default() };
        let Steady::Wait(wait, first) = a.steady(&slow, A, true, at(0)) else { panic!() };
        assert_eq!(wait, Duration::from_millis(300));
        assert_eq!(a.steady(&slow, A, false, at(100)), Steady::Not);
        let Steady::Wait(_, second) = a.steady(&slow, A, true, at(200)) else { panic!() };
        assert!(!a.held_long_enough(A, first), "the time of the press before says nothing of this one");
        assert!(a.held_long_enough(A, second));
        assert_eq!(a.steady(&slow, A, false, at(600)), Steady::Heard);
    }
}
