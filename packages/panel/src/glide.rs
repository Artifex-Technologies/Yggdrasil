//! The dock or taskbar that hides slides out from its edge and back into it, about a fifth of a second each way. Only the surface's
//! distance from the edge changes: its picture is not drawn again for it, and nothing runs once it has arrived. With Reduce motion
//! or calm mode it is there and gone at once.

use std::time::{Duration, Instant};

/// All the way, out or back.
pub const LENGTH: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug)]
pub struct Glide {
    /// When its first picture was put up: until then it has not begun (drawing the first one can take as long as the whole way).
    since: Option<Instant>,
    /// How far out it was at the start: 0 behind the edge, 1 in its place.
    from: f32,
    /// Out, or back.
    pub out: bool,
}

impl Glide {
    pub fn out() -> Glide {
        Glide { since: None, from: 0.0, out: true }
    }

    /// The other way, from where it is at `now`. (It is on the screen already, so it begins at once.)
    pub fn turned(at: Option<Glide>, out: bool, now: Instant) -> Glide {
        Glide { since: Some(now), from: at.map_or(1.0, |g| g.share(now)), out }
    }

    pub fn begin(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }

    /// When it has arrived; None before it has begun.
    pub fn end(&self) -> Option<Instant> {
        let way = if self.out { 1.0 - self.from } else { self.from };
        self.since.map(|s| s + LENGTH.mul_f32(way.clamp(0.0, 1.0)))
    }

    pub fn done(&self, now: Instant) -> bool {
        self.end().is_some_and(|e| now >= e)
    }

    /// How far out it is.
    pub fn share(&self, now: Instant) -> f32 {
        let to = if self.out { 1.0 } else { 0.0 };
        let (Some(since), Some(end)) = (self.since, self.end()) else { return self.from };
        if now >= end {
            return to;
        }
        let t = now.saturating_duration_since(since).as_secs_f32() / (end - since).as_secs_f32();
        self.from + (to - self.from) * (1.0 - (1.0 - t).powi(3))
    }
}

/// The distance from the edge at `share` of the way out, for something `thick` that stands `gap` away from it: wholly behind the
/// edge at 0.
pub fn margin(thick: i32, gap: i32, share: f32) -> i32 {
    gap - ((thick + gap) as f32 * (1.0 - share)).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn it_waits_for_its_first_picture_and_arrives() {
        let t = Instant::now();
        let mut g = Glide::out();
        assert_eq!((g.share(t + 500 * MS), g.done(t + 500 * MS), g.end()), (0.0, false, None));
        g.begin(t);
        g.begin(t + 90 * MS); // (the second picture does not start it anew)
        assert_eq!(g.end(), Some(t + LENGTH));
        let on_the_way: Vec<f32> = (0..=10).map(|i| g.share(t + i * 20 * MS)).collect();
        assert!(on_the_way.windows(2).all(|w| w[0] < w[1]), "{on_the_way:?}");
        assert_eq!((on_the_way[0], on_the_way[10], g.done(t + LENGTH)), (0.0, 1.0, true));
    }

    #[test]
    fn it_turns_round_where_it_is() {
        let t = Instant::now();
        let mut g = Glide::out();
        g.begin(t);
        let then = t + 50 * MS;
        let back = Glide::turned(Some(g), false, then);
        assert_eq!(back.share(then), g.share(then), "no jump");
        assert!(back.end().unwrap() < then + LENGTH, "a shorter way takes less time");
        assert_eq!(back.share(then + LENGTH), 0.0);
        // from its place, all the way back
        let back = Glide::turned(None, false, t);
        assert_eq!((back.share(t), back.end(), back.share(t + LENGTH)), (1.0, Some(t + LENGTH), 0.0));
    }

    #[test]
    fn behind_the_edge_and_in_its_place() {
        assert_eq!((margin(48, 0, 0.0), margin(48, 0, 0.5), margin(48, 0, 1.0)), (-48, -24, 0));
        assert_eq!((margin(60, 8, 0.0), margin(60, 8, 1.0)), (-60, 8));
    }
}
