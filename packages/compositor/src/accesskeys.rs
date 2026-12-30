//! Keys for hands that cannot hold, hit once or use a mouse (Settings > Accessibility > Keyboard, YGG-31): sticky, slow and
//! bounce keys and mouse keys, from input.conf (`yggdrasil_wm::input::Keys`). They stand between a real keyboard and the seat,
//! so shortcuts, programs and the lock screen all get what comes out of them. A virtual keyboard (the on-screen one) and
//! `ctl paste` go past them.
//!
//! - **Bounce keys**: a key pressed again within the time after it was let go is a tremble, and is not heard.
//! - **Slow keys**: a key counts once it was held for the time; one let go before is not heard.
//! - **Sticky keys**: Ctrl, Shift, Alt, AltGr or Super pressed and let go by itself stays down for the next key or click; pressed
//!   twice it stays until it is pressed a third time. Super pressed twice opens the start menu, as one press does otherwise. A
//!   modifier held together with another key is an ordinary one. The seat is simply not told that the key was let go, so
//!   programs that look at the keys themselves see the same as those that look at the modifiers.
//! - **Mouse keys**: while Num Lock is off, the number pad's digits move the pointer, faster the longer they are held; 5 clicks,
//!   + clicks twice, 0 holds the button down and . lets it go; / * - choose the left, middle or right button.

use std::time::{Duration, Instant};

use smithay::backend::input::{ButtonState, InputTime, KeyState};
use smithay::input::keyboard::{keysyms, Keycode};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::utils::{Logical, Point};
use yggdrasil_wm::input::Keys;

use crate::state::App;

const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const MIDDLE: u32 = 0x112;
/// How often the pointer moves while a mouse key is held, and how far the press itself moves it.
const STEP: Duration = Duration::from_millis(16);
const NUDGE: f64 = 2.0;

/// What becomes of a key when bounce and slow keys have seen it.
#[derive(Debug, PartialEq)]
enum Steady {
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

/// What a key is by its symbol without modifiers. The locks (Caps Lock, Num Lock) stay by themselves already.
fn kind(sym: u32) -> Kind {
    match sym {
        keysyms::KEY_Super_L | keysyms::KEY_Super_R => Kind::Super,
        keysyms::KEY_Shift_L
        | keysyms::KEY_Shift_R
        | keysyms::KEY_Control_L
        | keysyms::KEY_Control_R
        | keysyms::KEY_Alt_L
        | keysyms::KEY_Alt_R
        | keysyms::KEY_Meta_L
        | keysyms::KEY_Meta_R
        | keysyms::KEY_ISO_Level3_Shift => Kind::Modifier,
        _ => Kind::Other,
    }
}

/// A key the seat is to hear of: its xkb code, and whether it went down.
type Heard = (u32, bool);

#[derive(Default)]
pub struct AccessKeys {
    serial: u64,
    /// down, but not for long enough yet (slow keys)
    pending: Vec<(u32, u64)>,
    /// presses that were not heard; their releases are not either
    unheard: Vec<u32>,
    let_go: Vec<(u32, Instant)>,

    /// modifiers the seat has down though their keys are up, and whether they stay (pressed twice)
    held: Vec<(u32, bool)>,
    mods_down: Vec<u32>,
    /// the modifier that went down by itself, with nothing pressed since
    alone: Option<u32>,
    /// a held modifier whose key is down again, and whether another key was pressed meanwhile
    again: Option<(u32, bool)>,
    /// a key was pressed with the held modifiers
    used: bool,

    /// number pad keys that are mouse keys until they are let go
    pad: Vec<u32>,
    pad_since: Option<Instant>,
    /// the button chosen (None: the left one), and the one held down by 0
    chosen: Option<u32>,
    dragging: Option<u32>,
}

impl AccessKeys {
    /// Nothing is on and nothing is left from when it was: a key goes straight on.
    fn asleep(&self, conf: &Keys) -> bool {
        *conf == Keys::default()
            && self.pending.is_empty()
            && self.unheard.is_empty()
            && self.held.is_empty()
            && self.again.is_none()
            && self.alone.is_none()
            && self.pad.is_empty()
    }

    fn steady(&mut self, conf: &Keys, code: u32, down: bool, now: Instant) -> Steady {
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

    /// The time of a slow key is over: whether it is still down.
    fn held_long_enough(&mut self, code: u32, serial: u64) -> bool {
        let before = self.pending.len();
        self.pending.retain(|p| *p != (code, serial));
        self.pending.len() < before
    }

    /// Sticky keys: what the seat hears of a key.
    fn sticky(&mut self, on: bool, code: u32, kind: Kind, down: bool) -> Vec<Heard> {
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
    fn let_go_latched(&mut self) -> Vec<Heard> {
        let down = self.mods_down.clone();
        let (out, stay) = self.held.iter().partition(|(c, locked)| !locked && !down.contains(c));
        self.held = stay;
        Vec::into_iter(out).map(|(c, _)| (c, false)).collect()
    }

    /// Sticky keys were turned off: every modifier that is not down on a keyboard.
    fn let_go_all(&mut self) -> Vec<Heard> {
        self.held.iter_mut().for_each(|h| h.1 = false);
        self.alone = None;
        self.let_go_latched()
    }
}

/// Where a number pad key moves the pointer (the kernel's key codes).
fn way(key: u32) -> Option<(f64, f64)> {
    let (x, y) = match key {
        71 => (-1, -1),
        72 => (0, -1),
        73 => (1, -1),
        75 => (-1, 0),
        77 => (1, 0),
        79 => (-1, 1),
        80 => (0, 1),
        81 => (1, 1),
        _ => return None,
    };
    Some((x.into(), y.into()))
}

/// The number pad's other mouse keys: 5, +, 0, . and / * -.
const PAD: [u32; 7] = [76, 78, 82, 83, 98, 55, 74];

/// Points a second after a mouse key was held for `t`: slow enough at first to hit something small.
fn speed(t: Duration) -> f64 {
    60.0 + ((t.as_secs_f64() - 0.3) / 1.2).clamp(0.0, 1.0) * 940.0
}

impl App {
    /// A real keyboard's key, on its way to the seat (`App::key`).
    pub fn key_in(&mut self, code: Keycode, state: KeyState, time: InputTime) {
        let conf = self.input.keys;
        if self.access.asleep(&conf) {
            return self.key_heard(code, state, time);
        }
        let (n, down) = (u32::from(code), state == KeyState::Pressed);
        match self.access.steady(&conf, n, down, Instant::now()) {
            Steady::Heard => self.steady_key(n, down, time),
            // not a key to anybody, but somebody is there
            Steady::Not => self.input_seen(),
            Steady::Wait(wait, serial) => {
                self.input_seen();
                let _ = self.loop_handle.insert_source(Timer::from_duration(wait), move |_, _, app| {
                    if app.access.held_long_enough(n, serial) {
                        app.steady_key(n, true, InputTime::now());
                    }
                    TimeoutAction::Drop
                });
            }
        }
    }

    fn steady_key(&mut self, code: u32, down: bool, time: InputTime) {
        if self.mouse_key(code, down, time) {
            return self.input_seen();
        }
        let keyboard = self.keyboard.clone();
        let sym = keyboard.with_xkb_state(self, |c| {
            let xkb = c.xkb().lock().unwrap_or_else(|e| e.into_inner());
            let layout = xkb.active_layout();
            xkb.raw_syms_for_key_in_layout(code.into(), layout).first().map(|s| s.raw()).unwrap_or(0)
        });
        let heard = self.access.sticky(self.input.keys.sticky, code, kind(sym), down);
        self.hear(heard, time);
    }

    fn hear(&mut self, keys: Vec<Heard>, time: InputTime) {
        for (code, down) in keys {
            self.key_heard(code.into(), if down { KeyState::Pressed } else { KeyState::Released }, time);
        }
    }

    /// A click was made: the modifiers held for it go.
    pub fn sticky_clicked(&mut self, time: InputTime) {
        let heard = self.access.let_go_latched();
        self.hear(heard, time);
    }

    /// input.conf was read again: what was turned off lets go of what it held.
    pub fn access_keys_set(&mut self) {
        let time = InputTime::now();
        if !self.input.keys.sticky {
            let heard = self.access.let_go_all();
            self.hear(heard, time);
        }
        if !self.input.keys.mouse {
            self.access.pad.clear();
            if let Some(b) = self.access.dragging.take() {
                self.button(b, ButtonState::Released, time);
            }
        }
    }

    /// Whether a key is a mouse key now; if so it did its work.
    fn mouse_key(&mut self, code: u32, down: bool, time: InputTime) -> bool {
        let key = code.wrapping_sub(8);
        let button = self.access.chosen.unwrap_or(LEFT);
        if !down {
            let Some(i) = self.access.pad.iter().position(|k| *k == key) else { return false };
            self.access.pad.remove(i);
            if key == 76 && self.access.dragging != Some(button) {
                self.button(button, ButtonState::Released, time);
            }
            return true;
        }
        if !self.input.keys.mouse || way(key).is_none() && !PAD.contains(&key) || self.keyboard.modifier_state().num_lock {
            return false;
        }
        let moving = self.access.pad.iter().any(|k| way(*k).is_some());
        self.access.pad.push(key);
        match key {
            // (a button that 0 holds is let go by a click, as by .)
            76 | 83 if self.access.dragging.is_some() => {
                if let Some(b) = self.access.dragging.take() {
                    self.button(b, ButtonState::Released, time);
                }
                if key == 76 {
                    self.access.pad.pop();
                    self.access.unheard.push(code);
                }
            }
            76 => self.button(button, ButtonState::Pressed, time),
            78 => {
                for state in [ButtonState::Pressed, ButtonState::Released, ButtonState::Pressed, ButtonState::Released] {
                    self.button(button, state, time);
                }
            }
            82 if self.access.dragging.is_none() => {
                self.access.dragging = Some(button);
                self.button(button, ButtonState::Pressed, time);
            }
            98 => self.access.chosen = Some(LEFT),
            55 => self.access.chosen = Some(MIDDLE),
            74 => self.access.chosen = Some(RIGHT),
            _ => {}
        }
        if let Some((x, y)) = way(key) {
            self.nudge((x * NUDGE, y * NUDGE), time);
            if !moving {
                self.access.pad_since = Some(Instant::now());
                let mut last = Instant::now();
                let _ = self.loop_handle.insert_source(Timer::from_duration(STEP), move |_, _, app| {
                    let (x, y) = app.access.pad.iter().filter_map(|k| way(*k)).fold((0.0, 0.0), |a, w| (a.0 + w.0, a.1 + w.1));
                    if !app.access.pad.iter().any(|k| way(*k).is_some()) {
                        return TimeoutAction::Drop;
                    }
                    let now = Instant::now();
                    let far = speed(app.access.pad_since.map(|t| now - t).unwrap_or_default()) * (now - last).as_secs_f64().min(0.1);
                    last = now;
                    let len = f64::hypot(x, y);
                    if len > 0.0 {
                        app.nudge((x / len * far, y / len * far), InputTime::now());
                    }
                    TimeoutAction::ToDuration(STEP)
                });
            }
        }
        true
    }

    fn nudge(&mut self, by: (f64, f64), time: InputTime) {
        let by: Point<f64, Logical> = by.into();
        self.pointer_moved_by(by, by, time);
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

    /// Presses ("+") and releases ("-") through sticky keys; what the seat heard.
    fn run(a: &mut AccessKeys, keys: &[(u32, bool)]) -> Vec<Heard> {
        keys.iter().flat_map(|(c, d)| a.sticky(true, *c, kind_of(*c), *d)).collect()
    }

    fn tap(c: u32) -> [(u32, bool); 2] {
        [(c, true), (c, false)]
    }

    #[test]
    fn a_modifier_pressed_alone_is_held_for_one_key() {
        let mut a = AccessKeys::default();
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
        let mut a = AccessKeys::default();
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
        let mut a = AccessKeys::default();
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
        let mut a = AccessKeys::default();
        run(&mut a, &[tap(CTRL), tap(CTRL)].concat());
        run(&mut a, &tap(SHIFT));
        run(&mut a, &[(SHIFT, true)]);
        assert_eq!(a.let_go_all(), [(CTRL, false)]);
        assert_eq!(a.sticky(false, SHIFT, Kind::Modifier, false), [(SHIFT, false)]);
        assert!(a.held.is_empty() && a.asleep(&Keys::default()));
        assert_eq!(a.sticky(false, SHIFT, Kind::Modifier, true), [(SHIFT, true)]);
        assert_eq!(a.sticky(false, SHIFT, Kind::Modifier, false), [(SHIFT, false)]);
    }

    #[test]
    fn a_tremble_and_a_brush_are_not_heard() {
        let (mut a, t) = (AccessKeys::default(), Instant::now());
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

        let mut a = AccessKeys::default();
        let slow = Keys { slow: Some(300), ..Keys::default() };
        let Steady::Wait(wait, first) = a.steady(&slow, A, true, at(0)) else { panic!() };
        assert_eq!(wait, Duration::from_millis(300));
        assert_eq!(a.steady(&slow, A, false, at(100)), Steady::Not);
        let Steady::Wait(_, second) = a.steady(&slow, A, true, at(200)) else { panic!() };
        assert!(!a.held_long_enough(A, first), "the time of the press before says nothing of this one");
        assert!(a.held_long_enough(A, second));
        assert_eq!(a.steady(&slow, A, false, at(600)), Steady::Heard);
    }

    #[test]
    fn mouse_keys_begin_slowly() {
        assert_eq!(speed(Duration::ZERO), 60.0);
        assert_eq!(speed(Duration::from_millis(300)), 60.0);
        assert!(speed(Duration::from_millis(900)) > 400.0);
        assert_eq!(speed(Duration::from_secs(9)), 1000.0);
        assert!(way(76).is_none() && way(72) == Some((0.0, -1.0)));
    }
}
