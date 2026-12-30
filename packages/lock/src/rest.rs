//! The lock screen rests with the wallpaper and the clock, and the sign-in comes up when somebody is there: a key, a click, a tap or a
//! swipe. Escape sends it back, and so does half a minute in which nothing is typed. Here is when it does which, how far it is on its way,
//! and a frame of that way. A frame is made of two finished pictures (design.rs, `rest` and `over`), so it costs a copy and no drawing, and
//! how far it is goes by the clock: a frame that comes late leaves some out, and the way takes no longer.

use std::time::{Duration, Instant};

use crate::state::Lock;

/// How long the sign-in takes to come up, and in Zen, where only the field appears.
pub const WAY: Duration = Duration::from_millis(300);
pub const SHORT_WAY: Duration = Duration::from_millis(150);
/// The sign-in goes when nobody has done anything for so long.
pub const IDLE: Duration = Duration::from_secs(30);
/// The second tap of a double tap comes within this time. It was meant to wake the lock screen, and not for a key that came up under it.
const DOUBLE: Duration = Duration::from_millis(400);

/// Whether the sign-in is up. A design without a rest (`Design::rests`) always has it up.
pub struct Watch {
    rests: bool,
    pub up: bool,
    /// When somebody last did something, or an answer came.
    active: Instant,
    /// When the sign-in had to come.
    woken: Option<Instant>,
}

impl Watch {
    pub fn new(rests: bool, now: Instant) -> Watch {
        Watch { rests, up: !rests, active: now, woken: None }
    }

    /// Somebody is there. True: the sign-in was not up, and has to come.
    pub fn somebody(&mut self, now: Instant) -> bool {
        self.active = now;
        let came = !std::mem::replace(&mut self.up, true);
        if came {
            self.woken = Some(now);
        }
        came
    }

    /// A click or a tap is meant for what is under it now.
    pub fn takes_clicks(&self, now: Instant) -> bool {
        self.up && self.woken.is_none_or(|t| now.saturating_duration_since(t) > DOUBLE)
    }

    /// Whether the sign-in may go: never while something is typed, a password is checked or the lock makes somebody wait.
    pub fn may_go(&self, lock: &Lock, checking: bool, now: Instant) -> bool {
        self.rests && self.up && !checking && lock.dots() == 0 && !lock.waiting(now)
    }

    /// When it goes by itself. A message gets the half minute too, and one that makes somebody wait gets it after the wait.
    pub fn goes_at(&self, lock: &Lock, checking: bool) -> Option<Instant> {
        let from = lock.wait_until().map_or(self.active, |t| t.max(self.active));
        self.may_go(lock, checking, from).then(|| from + IDLE)
    }
}

/// How far a screen is on the way between the rest (0) and the sign-in (1).
pub struct Stage {
    from: f32,
    to: f32,
    since: Instant,
    /// For the whole way; less is left of it when it turns round in between.
    long: Duration,
}

impl Stage {
    pub fn standing(up: bool, now: Instant) -> Stage {
        let at = if up { 1.0 } else { 0.0 };
        Stage { from: at, to: at, since: now, long: Duration::ZERO }
    }

    /// Goes there from where it is, the whole way taking `long` (zero: at once).
    pub fn go(&mut self, up: bool, long: Duration, now: Instant) {
        *self = Stage { from: self.along(now), to: if up { 1.0 } else { 0.0 }, since: now, long };
    }

    fn along(&self, now: Instant) -> f32 {
        let left = self.to - self.from;
        let time = self.long.as_secs_f32() * left.abs();
        let gone = now.saturating_duration_since(self.since).as_secs_f32();
        if gone >= time {
            self.to
        } else {
            self.from + left * gone / time
        }
    }

    pub fn moves(&self, now: Instant) -> bool {
        self.along(now) != self.to
    }

    /// Slow at both ends.
    pub fn at(&self, now: Instant) -> f32 {
        let t = self.along(now);
        t * t * (3.0 - 2.0 * t)
    }
}

/// What a frame on the way changes, in points: outside it the two pictures are the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub x: std::ops::Range<usize>,
    pub y: std::ops::Range<usize>,
}

/// How the sign-in comes in there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Fade,
    /// From the right.
    Slide,
}

/// A picture into the compositor's buffer, which has blue first.
pub fn copy(to: &mut [u8], from: &[u8]) {
    for (d, s) in to.as_chunks_mut::<4>().0.iter_mut().zip(from.as_chunks::<4>().0) {
        *d = [s[2], s[1], s[0], s[3]];
    }
}

/// The frame `at` (0 to 1) from picture `a` to picture `b`, both `width` wide, in `part` of the compositor's buffer.
pub fn frame(to: &mut [u8], (a, b): (&[u8], &[u8]), width: usize, part: &Part, way: Way, at: f32) {
    let much = (at * 256.0).round() as u32;
    // (what `b` has already covered, from the right)
    let covered = (part.x.len() as f32 * at).round() as usize;
    for y in part.y.clone() {
        let row = |from: usize, to: usize| (y * width + from) * 4..(y * width + to) * 4;
        let (x0, x1) = (part.x.start, part.x.end);
        match way {
            Way::Slide => {
                copy(&mut to[row(x0, x1 - covered)], &a[row(x0, x1 - covered)]);
                copy(&mut to[row(x1 - covered, x1)], &b[row(x0, x0 + covered)]);
            }
            Way::Fade => {
                // (two of a point's four values at once, which a processor does for many points at a time)
                let two = |a: u32, b: u32| (((a & 0xff00ff) * (256 - much) + (b & 0xff00ff) * much) >> 8) & 0xff00ff;
                let (a, b) = (a[row(x0, x1)].as_chunks::<4>().0, b[row(x0, x1)].as_chunks::<4>().0);
                for ((d, a), b) in to[row(x0, x1)].as_chunks_mut::<4>().0.iter_mut().zip(a).zip(b) {
                    let (a, b) = (u32::from_le_bytes(*a), u32::from_le_bytes(*b));
                    let (red_blue, green_alpha) = (two(a, b), two(a >> 8, b >> 8));
                    *d = (red_blue.rotate_left(16) | green_alpha << 8).to_le_bytes();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Key;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn the_sign_in_comes_with_somebody_and_goes_when_nobody_types() {
        let t = Instant::now();
        let (mut w, mut lock) = (Watch::new(true, t), Lock::default());
        assert!(!w.up && w.goes_at(&lock, false).is_none() && !w.may_go(&lock, false, t), "at rest there is nothing to wait for");
        assert!(w.somebody(t));
        assert!(!w.somebody(t + ms(500)), "it is up already");
        assert_eq!(w.goes_at(&lock, false), Some(t + ms(500) + IDLE));
        // never with something typed, nor during a check
        lock.key(Key::Char('a'), t);
        assert!(w.goes_at(&lock, false).is_none() && !w.may_go(&lock, false, t));
        lock.key(Key::Backspace, t);
        assert!(w.may_go(&lock, false, t));
        assert!(w.goes_at(&lock, true).is_none() && !w.may_go(&lock, true, t));
        // nor before a wait is over and what it says could be read
        (0..5).for_each(|_| lock.result(false, t));
        let over = lock.wait_until().unwrap();
        assert!(over > t && !w.may_go(&lock, false, t) && w.may_go(&lock, false, over));
        w.somebody(t);
        assert_eq!(w.goes_at(&lock, false), Some(over + IDLE));
        // the designs that stay as they are
        let w = Watch::new(false, t);
        assert!(w.up && w.goes_at(&Lock::default(), false).is_none() && !w.may_go(&Lock::default(), false, t));
    }

    #[test]
    fn a_double_tap_wakes_it_and_presses_nothing() {
        let t = Instant::now();
        let mut w = Watch::new(true, t);
        assert!(!w.takes_clicks(t), "at rest there is nothing to press");
        assert!(w.somebody(t) && !w.takes_clicks(t + ms(250)) && !w.somebody(t + ms(250)));
        assert!(w.takes_clicks(t + ms(401)));
        assert!(Watch::new(false, t).takes_clicks(t));
    }

    #[test]
    fn it_goes_by_the_clock_and_turns_round_where_it_is() {
        let t = Instant::now();
        let mut s = Stage::standing(false, t);
        assert!(s.at(t + ms(9)) == 0.0 && !s.moves(t));
        s.go(true, ms(300), t);
        assert!(s.moves(t) && s.at(t) == 0.0 && s.at(t + ms(150)) == 0.5);
        // (a frame that is late: there)
        assert!(s.at(t + ms(300)) == 1.0 && !s.moves(t + ms(300)) && s.at(t + ms(5000)) == 1.0);
        // back from a third of the way takes a third of the time
        s.go(false, ms(300), t + ms(100));
        let there = Stage { from: 0.0, to: 1.0, since: t, long: ms(300) }.at(t + ms(100));
        assert!((s.at(t + ms(100)) - there).abs() < 0.001 && s.moves(t + ms(190)) && !s.moves(t + ms(201)));
        // Reduce motion
        s.go(true, Duration::ZERO, t);
        assert!(s.at(t) == 1.0 && !s.moves(t));
    }

    /// Two pictures 4 wide and 2 high: each frame is between them inside the part, and nothing else is written.
    #[test]
    fn a_frame_lies_between_two_pictures() {
        let point = |v: u8| [v, v + 1, v + 2, 255];
        let (a, b): (Vec<u8>, Vec<u8>) = ((0..8).flat_map(|i| point(i * 10)).collect(), (0..8).flat_map(|i| point(100 + i * 10)).collect());
        let part = Part { x: 1..4, y: 1..2 };
        let made = |way, at| {
            let mut to = vec![7u8; 32];
            frame(&mut to, (&a, &b), 4, &part, way, at);
            assert!(to[..20].iter().all(|v| *v == 7), "outside the part");
            to[20..].as_chunks::<4>().0.iter().map(|p| (p[2], p[1], p[0], p[3])).collect::<Vec<_>>()
        };
        let of = |v: [u8; 3]| v.map(|v| (v, v + 1, v + 2, 255)).to_vec();
        for way in [Way::Fade, Way::Slide] {
            assert_eq!((made(way, 0.0), made(way, 1.0)), (of([50, 60, 70]), of([150, 160, 170])));
        }
        assert_eq!(made(Way::Fade, 0.5), of([100, 110, 120]));
        // (its left edge comes first)
        assert_eq!(made(Way::Slide, 0.34), of([50, 60, 150]));
        assert_eq!(made(Way::Slide, 0.67), of([50, 150, 160]));
    }
}
