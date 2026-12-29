//! Several fingers on a touchpad (YGG-644): libinput tells swipes, pinches and holds. Three fingers moved up open the start menu
//! and three moved down close it (Settings > Mouse, panel.conf's `start_swipe`); every other one goes to the program under the
//! pointer, if it asked for them (zwp_pointer_gestures_v1: a browser's back and forward, zooming a picture).
//!
//! What a gesture is for is settled when it begins: a program never sees half of one, and with the switch off, on the lock screen
//! or with no panel that listens (control.rs) three fingers are the program's too.

use smithay::backend::input::InputTime;
use smithay::input::pointer::{
    GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent,
    GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent,
};
use smithay::utils::{Logical, Point, SERIAL_COUNTER};

use crate::state::App;

/// How far three fingers go before it counts, in libinput's units (about as many pixels as the pointer would move).
const FAR: f64 = 60.0;

/// The swipe going on now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Swipe {
    /// none, or one that a program gets
    #[default]
    Theirs,
    /// the desktop's own: how far it went
    Ours(f64, f64),
    /// it has done what it does, or went sideways: the rest of it does nothing
    Spent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Up,
    Down,
}

impl Swipe {
    /// The fingers went on by (`dx`, `dy`): the way, once, when they are far enough and went up or down rather than sideways.
    fn went(&mut self, dx: f64, dy: f64) -> Option<Way> {
        let Swipe::Ours(x, y) = *self else { return None };
        let (x, y) = (x + dx, y + dy);
        *self = Swipe::Ours(x, y);
        if x.abs().max(y.abs()) < FAR {
            return None;
        }
        *self = Swipe::Spent;
        (y.abs() > x.abs()).then_some(if y < 0.0 { Way::Up } else { Way::Down })
    }
}

impl App {
    pub fn swipe_begin(&mut self, fingers: u32, time: InputTime) {
        self.input_seen();
        if self.pointer_in_the_dark() {
            self.swipe = Swipe::Spent;
            return self.light_screens();
        }
        if fingers == 3 && self.start_swipe && self.panel_hears && !self.locked {
            self.swipe = Swipe::Ours(0.0, 0.0);
            return;
        }
        self.swipe = Swipe::Theirs;
        let serial = SERIAL_COUNTER.next_serial();
        self.pointer.clone().gesture_swipe_begin(self, &GestureSwipeBeginEvent { serial, time, fingers });
    }

    pub fn swipe_update(&mut self, delta: Point<f64, Logical>, time: InputTime) {
        self.input_seen();
        if self.swipe == Swipe::Theirs {
            return self.pointer.clone().gesture_swipe_update(self, &GestureSwipeUpdateEvent { time, delta });
        }
        if let Some(way) = self.swipe.went(delta.x, delta.y).filter(|_| !self.locked) {
            self.tell_panel(match way {
                Way::Up => "start-open",
                Way::Down => "start-close",
            });
        }
    }

    pub fn swipe_end(&mut self, cancelled: bool, time: InputTime) {
        self.input_seen();
        if std::mem::take(&mut self.swipe) == Swipe::Theirs {
            let serial = SERIAL_COUNTER.next_serial();
            self.pointer.clone().gesture_swipe_end(self, &GestureSwipeEndEvent { serial, time, cancelled });
        }
    }

    pub fn pinch_begin(&mut self, fingers: u32, time: InputTime) {
        self.input_seen();
        let serial = SERIAL_COUNTER.next_serial();
        self.pointer.clone().gesture_pinch_begin(self, &GesturePinchBeginEvent { serial, time, fingers });
    }

    pub fn pinch_update(&mut self, delta: Point<f64, Logical>, scale: f64, rotation: f64, time: InputTime) {
        self.input_seen();
        self.pointer.clone().gesture_pinch_update(self, &GesturePinchUpdateEvent { time, delta, scale, rotation });
    }

    pub fn pinch_end(&mut self, cancelled: bool, time: InputTime) {
        self.input_seen();
        let serial = SERIAL_COUNTER.next_serial();
        self.pointer.clone().gesture_pinch_end(self, &GesturePinchEndEvent { serial, time, cancelled });
    }

    pub fn hold_begin(&mut self, fingers: u32, time: InputTime) {
        self.input_seen();
        let serial = SERIAL_COUNTER.next_serial();
        self.pointer.clone().gesture_hold_begin(self, &GestureHoldBeginEvent { serial, time, fingers });
    }

    pub fn hold_end(&mut self, cancelled: bool, time: InputTime) {
        self.input_seen();
        let serial = SERIAL_COUNTER.next_serial();
        self.pointer.clone().gesture_hold_end(self, &GestureHoldEndEvent { serial, time, cancelled });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swipe_counts_once_when_it_is_far_enough_and_not_sideways() {
        let all = |steps: &[(f64, f64)]| {
            let mut s = Swipe::Ours(0.0, 0.0);
            steps.iter().filter_map(|(x, y)| s.went(*x, *y)).collect::<Vec<_>>()
        };
        assert_eq!(all(&[(2.0, -30.0), (3.0, -31.0), (0.0, -200.0), (0.0, 400.0)]), [Way::Up], "once, whatever comes after");
        assert_eq!(all(&[(0.0, 70.0)]), [Way::Down]);
        assert_eq!(all(&[(0.0, -59.0)]), []);
        assert_eq!(all(&[(-61.0, -20.0), (0.0, -200.0)]), [], "sideways");
        assert_eq!(Swipe::Theirs.went(0.0, -200.0), None);
    }
}
