//! Typing that was meant for another window. A box opens when a program asks, often while somebody types elsewhere: its field
//! would take the rest of the word, and Enter would send that as a wrong password (a few of those lock the account) or say yes
//! to a pairing nobody read about. So a box listens once nobody has typed for a moment; Escape works at once. The same when the
//! keyboard comes back to it: the window above may have closed by itself. Only a paste counts then, as from a password manager.

use std::time::{Duration, Instant};

use eframe::egui::{Event, ImeEvent, Key};

/// The moment: a little longer than the gap between two keys of slow typing (0.6 s at 20 words a minute).
pub const PAUSE: Duration = Duration::from_millis(700);

#[derive(Default)]
pub struct Early {
    /// When the box got the keyboard, or a later key was left out.
    since: Option<Instant>,
    focused: bool,
    /// It listened before, and the keyboard has just come back from another window: keys wait for the pause once more.
    back: bool,
    /// Clicks count, and keys but for `back`.
    pub listens: bool,
    /// Letters were left out and none was taken since: the field says so.
    pub left_out: bool,
}

impl Early {
    /// Takes what was typed too early out of a frame's events, before anything is drawn with them. Without anything to answer
    /// (`asks`: the last password is being checked) every key is too early, and the next field waits for the end of that word
    /// as well. Says how long the pause still lasts: a frame has to come then, since a key counts from the first frame on that
    /// comes after the pause and brings none (one may have been pressed while the last frame was still being drawn).
    pub fn sift(&mut self, now: Instant, focused: bool, asks: bool, events: &mut Vec<Event>) -> Option<Duration> {
        if focused != self.focused {
            self.focused = focused;
            self.since = focused.then_some(now);
            self.back = focused && self.listens;
        }
        let pastes = self.listens && asks;
        let early = |e: &Event| typed(e) && !(pastes && matches!(e, Event::Paste(_)));
        if (self.back || !pastes) && events.iter().any(early) {
            self.left_out |= events.iter().any(|e| early(e) && letters(e));
            events.retain(|e| !early(e));
            self.listens &= asks;
            self.since = Some(now);
        }
        self.left_out &= !events.iter().any(letters);
        if pastes && !self.back {
            return None;
        }
        let left = PAUSE.saturating_sub(now.duration_since(self.since?));
        self.listens |= left.is_zero();
        self.back &= !left.is_zero();
        (self.back || !self.listens).then_some(left)
    }
}

/// What a key brings, but for Escape. (Letting go of one brings nothing.)
fn typed(e: &Event) -> bool {
    letters(e) || matches!(e, Event::Key { key, pressed: true, .. } if *key != Key::Escape)
}

fn letters(e: &Event) -> bool {
    match e {
        Event::Text(_) | Event::Paste(_) => true,
        Event::Ime(ImeEvent::Preedit { text, .. } | ImeEvent::Commit(text)) => !text.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Modifiers;

    /// A box whose frames come at the times a test gives, in milliseconds.
    struct Frames {
        early: Early,
        start: Instant,
        focused: bool,
        asks: bool,
    }

    fn frames() -> Frames {
        Frames { early: Early::default(), start: Instant::now(), focused: true, asks: true }
    }

    impl Frames {
        /// How many of the events the box takes.
        fn at(&mut self, ms: u64, events: &[Event]) -> usize {
            let mut e = events.to_vec();
            self.early.sift(self.start + Duration::from_millis(ms), self.focused, self.asks, &mut e);
            e.len()
        }
    }

    fn key(key: Key) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }
    fn a() -> [Event; 2] {
        [key(Key::A), Event::Text("a".into())]
    }

    #[test]
    fn the_rest_of_a_word_and_its_enter_are_left_out() {
        let mut f = frames();
        assert_eq!(f.at(0, &[]), 0);
        assert!(!f.early.left_out, "nothing was typed yet");
        for ms in [100, 300, 900, 1500] {
            assert_eq!(f.at(ms, &a()), 0, "{ms} ms");
        }
        assert_eq!(f.at(1600, &[key(Key::Enter)]), 0);
        // the pause begins with the last key: a frame comes at its end, and only then a key counts
        let mut none = vec![];
        let left = f.early.sift(f.start + Duration::from_millis(2290), true, true, &mut none);
        assert_eq!(left, Some(Duration::from_millis(10)));
        assert!(!f.early.listens);
        assert_eq!(f.at(2300, &[]), 0);
        assert!(f.early.listens && f.early.left_out);
        assert_eq!(f.at(2310, &a()), 2);
        assert!(!f.early.left_out, "what is typed now is taken");
        assert_eq!(f.at(2320, &[key(Key::Enter)]), 1);
    }

    #[test]
    fn a_key_pressed_while_the_last_frame_was_drawn_is_too_early() {
        let mut f = frames();
        f.at(0, &[]);
        assert_eq!(f.at(3000, &a()), 0, "a slow computer's first frame took three seconds");
        f.at(3700, &[]);
        assert_eq!(f.at(3800, &a()), 2);
    }

    #[test]
    fn every_kind_of_typing_is_left_out_and_escape_is_not() {
        let mut f = frames();
        let composed = ImeEvent::Preedit { text: "e".into(), active_range_chars: None };
        for e in [Event::Paste("secret".into()), Event::Ime(composed), Event::Ime(ImeEvent::Commit("é".into())), key(Key::Backspace)] {
            assert_eq!(f.at(0, std::slice::from_ref(&e)), 0, "{e:?}");
        }
        let up = Event::Key { key: Key::A, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE };
        assert_eq!(f.at(10, &[key(Key::Escape), up, Event::PointerGone]), 3);
    }

    #[test]
    fn a_field_that_comes_while_somebody_types_waits_too() {
        let mut f = frames();
        f.at(0, &[]);
        f.at(700, &[]);
        assert_eq!(f.at(800, &[key(Key::Enter)]), 1, "the first password is sent");
        // it is being checked: nothing to type into, and Enter held down goes on
        f.asks = false;
        assert_eq!(f.at(2700, &[key(Key::Enter)]), 0);
        f.asks = true;
        assert_eq!(f.at(2800, &[key(Key::Enter)]), 0, "it does not send an empty second one");
        f.at(3500, &[]);
        assert_eq!(f.at(3600, &a()), 2);
        // nobody typed meanwhile: the next field takes the first key
        f.asks = false;
        f.at(4000, &[]);
        f.asks = true;
        assert_eq!(f.at(5000, &a()), 2);
    }

    /// The window above closes by itself while somebody types into it: the rest of that word comes here.
    #[test]
    fn the_keys_for_a_window_that_closed_are_left_out_and_clicks_are_not() {
        let mut f = frames();
        f.at(0, &[]);
        f.at(700, &[]);
        f.focused = false;
        f.at(1000, &[]);
        f.focused = true;
        assert_eq!(f.at(5000, &a()), 0);
        assert!(f.early.listens && f.early.left_out, "a click counts, and the field says that letters were left out");
        assert_eq!(f.at(5600, &[key(Key::Enter)]), 0);
        assert_eq!(f.at(5650, &[key(Key::Escape)]), 1);
        let left = f.early.sift(f.start + Duration::from_millis(6200), true, true, &mut vec![]);
        assert_eq!(left, Some(Duration::from_millis(100)), "a frame comes at the end of the pause");
        f.at(6300, &[]);
        assert_eq!(f.at(6310, &a()), 2);
        assert_eq!(f.at(6320, &[key(Key::Enter)]), 1);
        // while the last password is checked a paste is too early as well
        f.asks = false;
        f.focused = false;
        f.at(7000, &[]);
        f.focused = true;
        assert_eq!(f.at(8000, &[Event::Paste("secret".into())]), 0);
        f.asks = true;
        assert_eq!(f.at(8100, &a()), 0);
    }

    #[test]
    fn the_pause_is_one_with_the_keyboard() {
        let mut f = frames();
        f.at(0, &[]);
        f.focused = false;
        f.at(300, &[]);
        f.at(900, &[]);
        f.focused = true;
        f.at(1000, &[]);
        assert_eq!(f.at(1100, &a()), 0, "back at the box in the middle of a word");
        f.at(1800, &[]);
        assert!(f.early.listens);
        // a look into a password manager and back: a paste counts at once
        f.focused = false;
        f.at(2000, &[]);
        f.focused = true;
        assert_eq!(f.at(4000, &[Event::Paste("secret".into())]), 1);
        assert!(!f.early.left_out);
        // a box that is never told it has the keyboard is no trap
        let mut f = frames();
        f.focused = false;
        f.at(0, &[]);
        assert_eq!(f.at(1000, &a()), 0);
        f.at(1700, &[]);
        assert_eq!(f.at(1800, &a()), 2);
    }
}
