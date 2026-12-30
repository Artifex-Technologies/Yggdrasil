//! When a screen of the lock screen is painted: in step with the compositor, which says when it is ready for a surface's next frame.
//! It says so with the next refresh for one that is seen, and late (once a second) or not at all for one on a screen that is dark. So
//! nothing is painted for a dark screen, all night long: the lock only asks again. What was pressed is painted at once all the same,
//! since the screen lights up with it, and a screen reader is told what was painted, seen or not.

use std::time::{Duration, Instant};

use crate::rain::{FRAME, SLACK};

/// An answer later than this comes from a screen that shows nothing.
const LATE: Duration = Duration::from_millis(500);
/// After this long without an answer the question is asked again, and then after twice as long each time, up to `LOST_MOST` times:
/// a compositor may leave it unanswered for as long as the screen is dark, and answers the last one as it is lit.
const LOST: Duration = Duration::from_secs(3);
const LOST_MOST: u32 = 16;
/// A picture that could not be had is tried again after this.
const AGAIN: Duration = Duration::from_millis(200);

/// What has changed since a screen was painted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Due {
    #[default]
    Nothing,
    /// The wallpaper's light is past: whether the screen is lit is asked, and only then another picture made.
    Light,
    /// The clock, a message, a wallpaper in another light.
    Words,
    /// Something was pressed, or a screen reader waits for it.
    Pressed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Turn {
    Paint,
    /// Ask for the next frame, with nothing painted.
    Ask,
    Wait,
}

#[derive(Default)]
pub struct Pace {
    /// None: nothing was painted in the size the screen has now.
    painted: Option<Instant>,
    /// The question that has no answer yet: when it was asked. The answers to older ones do not count.
    asked: Option<Instant>,
    number: u32,
    /// How many times in a row it was asked for nothing.
    unheard: u32,
    /// The last answer came late.
    dark: bool,
    /// The last question went with a picture.
    pictured: bool,
    /// A picture's answer came late: the screen has just been lit, or this program was busy. One more question tells that it is lit.
    unsure: bool,
}

impl Pace {
    /// The screen has another size: it is painted at once (the compositor waits for that before it says `locked`).
    pub fn resized(&mut self) {
        self.painted = None;
    }

    /// The next frame is asked for, with a new picture or without: the question's number.
    pub fn ask(&mut self, now: Instant, painted: bool) -> u32 {
        if painted {
            self.painted = Some(now);
        }
        (self.pictured, self.unsure) = (painted, false);
        self.unheard = if self.asked.is_some() { self.unheard + 1 } else { 0 };
        self.asked = Some(now);
        self.number = self.number.wrapping_add(1);
        self.number
    }

    /// The compositor's answer. True: the screen is lit.
    pub fn answered(&mut self, number: u32, now: Instant) -> bool {
        if number != self.number {
            return false;
        }
        self.dark = self.asked.take().is_some_and(|t| now - t > LATE);
        // (once: a compositor that answers late all night is not asked all night)
        self.unsure = self.dark && self.pictured;
        !self.dark
    }

    fn lost(&self) -> Duration {
        LOST * 2u32.saturating_pow(self.unheard).min(LOST_MOST)
    }

    /// `moving`: the design has a new picture for every frame.
    pub fn turn(&self, now: Instant, due: Due, moving: bool) -> Turn {
        let Some(painted) = self.painted else { return Turn::Paint };
        let waited = self.asked.map(|t| now - t);
        if due == Due::Pressed && (waited > Some(LATE) || waited.is_none() || self.dark) {
            return Turn::Paint;
        }
        if due == Due::Nothing && !moving {
            return if self.unsure { Turn::Ask } else { Turn::Wait };
        }
        match waited {
            Some(t) if t > self.lost() => Turn::Ask,
            Some(_) => Turn::Wait,
            None if self.dark || due == Due::Light => Turn::Ask,
            None if due == Due::Nothing && now - painted + SLACK < FRAME => Turn::Ask,
            None => Turn::Paint,
        }
    }

    /// When `turn` has to be asked again though the compositor has said nothing, right after it was asked. None: there is no need.
    pub fn next(&self, now: Instant, due: Due, moving: bool) -> Option<Instant> {
        let moment = Duration::from_millis(1);
        let at = match (self.painted, self.asked) {
            (Some(_), _) if due == Due::Nothing && !moving && !self.unsure => return None,
            (Some(_), Some(t)) if due == Due::Pressed => t + LATE + moment,
            (Some(_), Some(t)) => t + self.lost() + moment,
            _ => now,
        };
        Some(if at > now { at } else { now + AGAIN })
    }

    /// The screen is dark: the last answer came late, or none comes.
    pub fn is_dark(&self, now: Instant) -> bool {
        self.dark || self.asked.is_some_and(|t| now.saturating_duration_since(t) > LATE)
    }

    /// What was painted is on a screen that is lit, and nothing is on its way there.
    pub fn is_seen(&self) -> bool {
        self.painted.is_some() && self.asked.is_none() && !self.dark
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen that the compositor answers for after `answer`, for `time` long, looked at every millisecond: when it was painted.
    fn run(pace: &mut Pace, from: Instant, time: u64, answer: Duration, moving: bool, due: impl Fn(u64) -> Due) -> Vec<u64> {
        // (what was asked for before this is answered too)
        let (mut painted, mut left, mut out) = (vec![], Due::Nothing, pace.asked.map(|t| (pace.number, t)));
        for ms in 0..time {
            let now = from + Duration::from_millis(ms);
            if let Some((n, _)) = out.filter(|(_, t)| now - *t >= answer) {
                pace.answered(n, now);
                out = None;
            }
            left = left.max(due(ms));
            match pace.turn(now, left, moving) {
                Turn::Paint => {
                    painted.push(ms);
                    left = Due::Nothing;
                    out = Some((pace.ask(now, true), now));
                }
                Turn::Ask => out = Some((pace.ask(now, false), now)),
                Turn::Wait => {}
            }
        }
        painted
    }

    #[test]
    fn a_moving_design_keeps_the_screensavers_pace_and_stops_on_a_dark_screen() {
        let (mut pace, t) = (Pace::default(), Instant::now());
        let nothing = |_| Due::Nothing;
        // 180 Hz: every third refresh. 60 Hz: every one
        let n = run(&mut pace, t, 1000, Duration::from_micros(5_500), true, nothing).len();
        assert!((50..=62).contains(&n), "{n} frames in a second at 180 Hz");
        let n = run(&mut pace, t + Duration::from_secs(1), 1000, Duration::from_millis(16), true, nothing).len();
        assert!((55..=62).contains(&n), "{n} frames in a second at 60 Hz");
        // dark: the frame that was on its way, and no other all night
        let (t, second) = (t + Duration::from_secs(2), Duration::from_secs(1));
        let n = run(&mut pace, t, 60_000, second, true, nothing);
        assert!(n.len() <= 2 && n.iter().all(|&ms| ms < 1100), "{n:?}");
        // the clock's words do not count there either
        let t = t + Duration::from_secs(60);
        assert!(run(&mut pace, t, 60_000, second, true, |ms| if ms % 1000 == 0 { Due::Words } else { Due::Nothing }).is_empty());
        // lit again: it goes on with the second frame
        let n = run(&mut pace, t + Duration::from_secs(60), 1000, Duration::from_millis(16), true, nothing);
        assert!(n[0] < 40 && n.len() > 50, "{n:?}");
    }

    #[test]
    fn a_still_design_is_painted_as_its_words_change() {
        let (mut pace, t) = (Pace::default(), Instant::now());
        let words = |ms| if ms == 0 || ms == 400 { Due::Words } else { Due::Nothing };
        assert_eq!(run(&mut pace, t, 1000, Duration::from_millis(16), false, words), [0, 400]);
        // the screen goes dark: once more, then nothing until it is lit
        let words = |ms| if ms % 10_000 == 0 { Due::Words } else { Due::Nothing };
        let t = t + Duration::from_secs(1);
        assert_eq!(run(&mut pace, t, 60_000, Duration::from_secs(1), false, words), [0]);
        let t = t + Duration::from_secs(60);
        assert_eq!(run(&mut pace, t, 1000, Duration::from_millis(16), false, words), [16], "the clock is right at once");
    }

    #[test]
    fn what_was_pressed_is_painted_on_a_dark_screen_too() {
        for moving in [false, true] {
            let (mut pace, t) = (Pace::default(), Instant::now());
            run(&mut pace, t, 5000, Duration::from_secs(1), moving, |_| Due::Nothing);
            let pressed = |ms| if ms == 300 { Due::Pressed } else { Due::Nothing };
            assert_eq!(run(&mut pace, t + Duration::from_secs(5), 5000, Duration::from_secs(1), moving, pressed), [300], "{moving}");
        }
        // (on one that is lit, in step)
        let (mut pace, t) = (Pace::default(), Instant::now());
        pace.ask(t, true);
        assert_eq!(pace.turn(t + Duration::from_millis(4), Due::Pressed, false), Turn::Wait);
        // (it has just gone dark: the answer is late, and nobody knows yet that it will be)
        assert_eq!(pace.turn(t + Duration::from_millis(600), Due::Pressed, false), Turn::Paint);
        assert_eq!(pace.turn(t + Duration::from_millis(600), Due::Words, true), Turn::Wait);
    }

    /// The slack is for a design that moves: a word that changed right after a picture does not wait for the next frame.
    #[test]
    fn words_are_painted_with_the_answer() {
        let (mut pace, t) = (Pace::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        let n = pace.ask(t, true);
        pace.answered(n, at(5));
        assert_eq!([Due::Words, Due::Nothing].map(|due| pace.turn(at(6), due, true)), [Turn::Paint, Turn::Ask]);
    }

    #[test]
    fn an_answer_that_never_comes_is_asked_for_again_and_an_old_one_does_not_count() {
        let (mut pace, t) = (Pace::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        let first = pace.ask(t, true);
        assert_eq!(pace.turn(at(2900), Due::Words, false), Turn::Wait);
        assert_eq!(pace.turn(at(3100), Due::Words, false), Turn::Ask);
        let second = pace.ask(at(3100), false);
        pace.answered(first, at(3101));
        assert_eq!(pace.turn(at(3102), Due::Words, false), Turn::Wait, "the old one");
        pace.answered(second, at(3110));
        assert_eq!(pace.turn(at(3111), Due::Words, false), Turn::Paint);
    }

    /// A compositor that says nothing for a dark screen is hardly asked in the night, and what is due is painted as the screen is lit.
    #[test]
    fn a_dark_screen_without_answers_is_left_alone() {
        let (mut pace, t) = (Pace::default(), Instant::now());
        pace.ask(t, true);
        let (mut now, mut asked) = (t, 0);
        while now < t + Duration::from_secs(3600) {
            now = pace.next(now, Due::Words, false).unwrap();
            assert_eq!(pace.turn(now, Due::Words, false), Turn::Ask);
            pace.ask(now, false);
            asked += 1;
        }
        assert!(asked < 90 && pace.is_dark(now + LATE * 2), "{asked} times in an hour");
        let lit = now + Duration::from_secs(20);
        assert!(!pace.answered(pace.number, lit), "late");
        assert_eq!(pace.turn(lit, Due::Words, false), Turn::Ask);
        pace.ask(lit, false);
        assert!(pace.answered(pace.number, lit + Duration::from_millis(16)));
        assert_eq!(pace.turn(lit + Duration::from_millis(16), Due::Words, false), Turn::Paint);
        assert_eq!(pace.lost(), LOST, "from the start again");
    }

    /// Painted in the dark, and lit later: the lock screen knows that it is seen without waiting for the next minute.
    #[test]
    fn a_picture_answered_late_is_asked_about_once_more() {
        let (mut pace, t) = (Pace::default(), Instant::now());
        pace.ask(t, true);
        assert_eq!(pace.next(t, Due::Nothing, false), None);
        let lit = t + Duration::from_secs(20);
        assert!(!pace.answered(pace.number, lit) && !pace.is_seen());
        assert!(pace.next(lit, Due::Nothing, false).is_some());
        assert_eq!(pace.turn(lit, Due::Nothing, false), Turn::Ask);
        pace.ask(lit, false);
        assert_eq!(pace.next(lit, Due::Nothing, false), None);
        let mut again = Pace { ..pace };
        assert!(pace.answered(pace.number, lit + Duration::from_millis(16)) && pace.is_seen());
        // late again: that is all
        assert!(!again.answered(again.number, lit + Duration::from_secs(1)));
        assert_eq!((again.turn(lit, Due::Nothing, false), again.next(lit, Due::Nothing, false)), (Turn::Wait, None));
    }

    /// Another light of the wallpaper is made for a screen that is lit: until one says so, it is only asked.
    #[test]
    fn a_light_that_is_past_paints_nothing_by_itself() {
        let (mut pace, t) = (Pace::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        let n = pace.ask(t, true);
        assert!(pace.answered(n, at(5)));
        assert_eq!(pace.turn(at(6), Due::Light, false), Turn::Ask);
        let n = pace.ask(at(6), false);
        assert_eq!(pace.turn(at(7), Due::Light, false), Turn::Wait);
        assert!(!pace.answered(n - 1, at(8)), "an older question's");
        // the screen is dark: the answer comes late, or with the light
        assert!(!pace.answered(n, at(1006)));
        assert_eq!(pace.turn(at(1007), Due::Light, false), Turn::Ask);
        let n = pace.ask(at(1007), false);
        assert!(pace.answered(n, at(1012)));
    }

    #[test]
    fn another_size_is_painted_at_once() {
        let (mut pace, t) = (Pace::default(), Instant::now());
        pace.ask(t, true);
        pace.resized();
        assert_eq!(pace.turn(t, Due::Nothing, false), Turn::Paint);
    }

    /// The loop sleeps until something is due: with nothing to paint there is no time to wake at, and what `turn` does by itself it
    /// does at the time told here.
    #[test]
    fn it_says_when_it_has_to_be_asked_again() {
        let (mut pace, t) = (Pace::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        assert!(pace.next(t, Due::Nothing, false).is_some_and(|n| n > t), "no picture yet");
        let n = pace.ask(t, true);
        assert_eq!(pace.next(at(1), Due::Nothing, false), None, "at rest");
        for (due, moving) in [(Due::Pressed, false), (Due::Words, false), (Due::Light, false), (Due::Nothing, true)] {
            let next = pace.next(at(1), due, moving).unwrap();
            assert_eq!(pace.turn(next - Duration::from_millis(2), due, moving), Turn::Wait, "{due:?}");
            assert_ne!(pace.turn(next, due, moving), Turn::Wait, "{due:?}");
        }
        pace.answered(n, at(16));
        assert!(pace.is_seen());
        assert_eq!(pace.next(at(17), Due::Nothing, false), None);
        // (a picture that could not be had, whenever that was asked for)
        assert!(pace.next(at(17), Due::Words, false).is_some_and(|n| n > at(17) && n < at(300)));
        pace.ask(at(18), true);
        assert!(pace.next(at(9000), Due::Pressed, false).is_some_and(|n| n > at(9000)));
    }
}
