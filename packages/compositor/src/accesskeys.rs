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
use smithay::input::keyboard::xkb::{keysym_get_name, keysym_to_utf8, Keysym};
use smithay::input::keyboard::Keycode;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::utils::{Logical, Point};
use yggdrasil_wm::input::Keys;
use yggdrasil_wm::keys::{kind, name, Heard, Steadied, Steady};

use crate::state::App;

const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const MIDDLE: u32 = 0x112;
/// How often the pointer moves while a mouse key is held, and how far the press itself moves it.
const STEP: Duration = Duration::from_millis(16);
const NUDGE: f64 = 2.0;

#[derive(Default)]
pub struct AccessKeys {
    keys: Steadied,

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
        *conf == Keys::default() && self.keys.asleep() && self.pad.is_empty()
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
        match self.access.keys.steady(&conf, n, down, Instant::now()) {
            Steady::Heard => self.steady_key(n, down, time),
            // not a key to anybody, but somebody is there
            Steady::Not => self.input_seen(),
            Steady::Wait(wait, serial) => {
                self.input_seen();
                let _ = self.loop_handle.insert_source(Timer::from_duration(wait), move |_, _, app| {
                    if app.access.keys.held_long_enough(n, serial) {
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
        let kind = kind(self.plain_symbol(code));
        let heard = self.access.keys.sticky(self.input.keys.sticky, code, kind, down);
        self.hear(heard, time);
    }

    /// A key's symbol without modifiers.
    fn plain_symbol(&mut self, code: u32) -> u32 {
        let keyboard = self.keyboard.clone();
        keyboard.with_xkb_state(self, |c| {
            let xkb = c.xkb().lock().unwrap_or_else(|e| e.into_inner());
            let layout = xkb.active_layout();
            xkb.raw_syms_for_key_in_layout(code.into(), layout).first().map(|s| s.raw()).unwrap_or(0)
        })
    }

    /// What a key (the kernel's number) types on the layout in use, or its symbol's name.
    pub fn key_types(&mut self, key: u32) -> String {
        let sym = Keysym::new(self.plain_symbol(key + 8));
        match keysym_to_utf8(sym).trim_end_matches('\0') {
            t if t.trim().is_empty() || t.chars().any(char::is_control) => keysym_get_name(sym),
            t => t.to_uppercase(),
        }
    }

    fn hear(&mut self, keys: Vec<Heard>, time: InputTime) {
        for (code, down) in keys {
            self.key_heard(code.into(), if down { KeyState::Pressed } else { KeyState::Released }, time);
        }
        self.show_held();
    }

    /// The sign on the screen says which modifiers are held (switcher.rs, `HeldSign`), and goes with the last of them.
    fn show_held(&mut self) {
        let held = self.access.keys.held().to_vec();
        if held.is_empty() && self.held_sign.is_none() {
            return;
        }
        let keys: Vec<(&'static str, bool)> =
            held.into_iter().filter_map(|(code, stays)| Some((name(self.plain_symbol(code))?, stays))).collect();
        if self.held_sign.as_ref().map(|s| s.keys.as_slice()).unwrap_or_default() != keys {
            self.held_sign = (!keys.is_empty()).then(|| crate::switcher::HeldSign::new(keys));
            self.wake();
        }
    }

    /// A click was made: the modifiers held for it go.
    pub fn sticky_clicked(&mut self, time: InputTime) {
        let heard = self.access.keys.let_go_latched();
        self.hear(heard, time);
    }

    /// input.conf was read again: what was turned off lets go of what it held.
    pub fn access_keys_set(&mut self) {
        let time = InputTime::now();
        if !self.input.keys.sticky {
            let heard = self.access.keys.let_go_all();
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
                    self.access.keys.leave_out_release(code);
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

    #[test]
    fn mouse_keys_begin_slowly() {
        assert_eq!(speed(Duration::ZERO), 60.0);
        assert_eq!(speed(Duration::from_millis(300)), 60.0);
        assert!(speed(Duration::from_millis(900)) > 400.0);
        assert_eq!(speed(Duration::from_secs(9)), 1000.0);
        assert!(way(76).is_none() && way(72) == Some((0.0, -1.0)));
    }
}
