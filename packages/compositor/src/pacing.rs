//! Frame pacing (YGG-151): when a screen's next vblank comes, whether a screen that just drew a frame with no change may draw
//! again yet, and which screen a window straddling two takes its frame rate from. Pure: no Wayland or DRM types, so every rule
//! is tested on its own; the backends (udev.rs, headless.rs) and frames.rs use it.
//!
//! - **The vblank grid**: at a fixed refresh a screen's frames go out on the grid `last flip + k · period`; the next one after
//!   now is where a frame queued now would go out at the earliest. Under variable refresh, or before the first flip, there
//!   is no grid: a refresh from now.
//! - **The hold**: a pass that drew nothing new (a program committed without changing anything, input that moved nothing on
//!   this screen) holds the screen until its next vblank, so a program that commits in a loop does not spin the compositor.
//!   The hold never keeps back what a game is waiting for: the full screen window's next commit draws at once (unless the
//!   held pass was that window's own empty commit, which would otherwise spin), and a hold that input or a setting caused
//!   lets any program's commit through.
//! - **The late moment** (`Late`): at a fixed refresh, under a full screen window, a change that is not that window's own waits
//!   until shortly before the vblank it goes out at anyway, so its flip does not stand in the way of a game's frame.
//! - **A window on two screens** follows one of them steadily (`steady_switch`): the one that shows at least twice as much
//!   of it, else the faster one, decided the same way from either side so it never flips between them on every frame.

use std::time::{Duration, Instant};

/// One refresh of a screen whose mode runs at `refresh_mhz` (Smithay's `Mode::refresh`, in millihertz), to the nanosecond:
/// 16 683 350 ns at 59.94 Hz. A rate under 1 Hz (a mode that gives none) counts as 1 Hz.
pub fn period_of(refresh_mhz: i32) -> Duration {
    let mhz = refresh_mhz.max(1000) as u64;
    Duration::from_nanos(1_000_000_000_000 / mhz)
}

/// The screen's next vblank after `now`: on the grid of its `last_flip` at a fixed refresh (a time exactly on the grid gives
/// the one after it), `now + period` under variable refresh (`vrr`) or before its first flip.
pub fn next_vblank(last_flip: Option<Instant>, period: Duration, now: Instant, vrr: bool) -> Instant {
    let p = period.as_nanos();
    match last_flip {
        Some(flip) if !vrr && p > 0 => {
            let k = now.saturating_duration_since(flip).as_nanos() / p + 1;
            flip + Duration::from_nanos(u64::try_from(k * p).unwrap_or(u64::MAX))
        }
        _ => now + period,
    }
}

/// A screen held after a pass that drew nothing new: until its next vblank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hold {
    pub until: Instant,
    /// a program's commit made that pass (it holds the next commits too); false: input or a setting did, and any commit
    /// draws at once
    pub strict: bool,
    /// that pass took the full screen window's own commit (its next commit is held as well: an empty commit in a loop)
    pub by_game: bool,
}

/// Whether a screen that is to be drawn waits: Some(until when) when its `hold` still holds, None when it draws now. It draws
/// now when there is no hold or it ran out; when the full screen window has a commit not drawn yet (`game_pending`) and
/// the hold was not that window's own empty commit; and when the hold came from input or a setting and a program's commit
/// made the screen dirty since (`commit_dirty`).
pub fn held(hold: Option<Hold>, now: Instant, commit_dirty: bool, game_pending: bool) -> Option<Instant> {
    let h = hold?;
    if h.until <= now || (game_pending && !h.by_game) || (!h.strict && commit_dirty) {
        return None;
    }
    Some(h.until)
}

/// How long before its vblank a frame kept for it is drawn, to begin with, beside the time the screen takes to draw (`Late` doubles it
/// where that is too late): long enough for the GPU to finish it, and short enough that few of a game's frames come after it.
const LATE: Duration = Duration::from_millis(2);

/// How long after its last flip a screen's vblanks are still known well enough to draw right before one: 0.1 ms off after a second
/// with a clock that is off by a ten-thousandth. A screen that stood still for longer draws at once.
const GRID_KEPT: Duration = Duration::from_secs(1);

/// A queued flip cannot be taken back: one that carries only the pointer keeps a game's frame that comes after it waiting for a
/// whole refresh (YGG-445). So a change that is not the game's own is kept until `margin` before the vblank it would go out at
/// anyway: the late moment, and that vblank. None: there is nothing to wait for (the moment is over, or the vblanks are not known),
/// it is drawn now.
fn late_moment(last_flip: Option<Instant>, period: Duration, margin: Duration, now: Instant) -> Option<(Instant, Instant)> {
    let flip = last_flip.filter(|f| now.saturating_duration_since(*f) <= GRID_KEPT)?;
    let vblank = next_vblank(Some(flip), period, now, false);
    Some((vblank.checked_sub(margin)?, vblank)).filter(|(at, _)| *at > now)
}

/// The margin after a frame drawn at the late moment: doubled when the frame missed its vblank (a slow GPU, or one that draws in
/// software), up to a whole refresh, which is no waiting at all; else a little less again, back to `LATE` over some ten thousand
/// frames (each time it is too short again costs a refresh).
fn next_margin(margin: Duration, missed: bool, period: Duration) -> Duration {
    match missed {
        true => (margin * 2).min(period),
        false => margin - margin.saturating_sub(LATE) / 16_384,
    }
}

/// A screen's frames at a fixed refresh while a full screen window covers it: the game's own at once, anything else (the pointer, a
/// notification, a panel) with the game's next one, or by itself at the late moment before the next vblank (`late_moment`). So it
/// is shown at the vblank it would be shown at anyway, whether the game draws or not; one that misses it has the next drawn earlier.
#[derive(Debug)]
pub struct Late {
    margin: Duration,
    /// how long drawing the screen takes, the slowest of late: what it does before the GPU goes on by itself, or all of it in software
    draws: Duration,
    /// the late moment waited for, and its vblank
    waits: Option<(Instant, Instant)>,
    /// the vblank of a frame drawn at the late moment, until its flip
    meant: Option<Instant>,
}

impl Default for Late {
    fn default() -> Self {
        Late { margin: LATE, draws: Duration::ZERO, waits: None, meant: None }
    }
}

impl Late {
    /// Until when the screen's frame waits; None: it is drawn now. `full`: a full screen window covers the screen, its refresh is
    /// fixed and nothing wants it at once; `game`: that window committed since the screen was last drawn.
    pub fn wait(&mut self, full: bool, game: bool, last_flip: Option<Instant>, period: Duration, now: Instant) -> Option<Instant> {
        // (one drawn at its late moment that changed nothing had no flip: the next flip is not that one's)
        self.meant = None;
        if !full {
            // (how late is not too late stays known)
            self.waits = None;
            return None;
        }
        // (one that has waited goes, also when its timer was late: it must not wait again)
        let due = self.waits.is_some_and(|(at, _)| at <= now);
        self.waits = match game || due {
            true => {
                self.meant = self.waits.filter(|(_, vblank)| due && now < *vblank).map(|w| w.1);
                None
            }
            false => late_moment(last_flip, period, self.margin + self.draws, now),
        };
        self.waits.map(|w| w.0)
    }

    /// The screen's frame took this long to draw. One slow one is forgotten over some hundred frames.
    pub fn drew(&mut self, took: Duration) {
        self.draws = took.max(self.draws - self.draws / 64);
    }

    /// The screen's frame flipped.
    pub fn flipped(&mut self, at: Instant, period: Duration) {
        if let Some(vblank) = self.meant.take() {
            self.margin = next_margin(self.margin, at > vblank + period / 2, period);
        }
    }
}

/// Whether a window whose frames follow a screen (`current`) switches to another one it was just drawn on (`next`): the area
/// of it each shows, in pixels, and each screen's rate in millihertz. It switches when the next screen shows at least twice
/// as much of it, or when the next one is faster and the current one does not show twice as much. Asked from either side
/// the answer agrees, so a window never flips between two screens (Smithay's own compare switches to the faster screen
/// whatever the areas, and back to the larger area, every frame). A screen that shows none of it is never switched to.
pub fn steady_switch(current_area: usize, current_mhz: i32, next_area: usize, next_mhz: i32) -> bool {
    next_area > 0 && (next_area >= current_area.saturating_mul(2) || (next_mhz > current_mhz && current_area < next_area.saturating_mul(2)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_period_is_one_refresh_to_the_nanosecond() {
        assert_eq!(period_of(60_000), Duration::from_nanos(16_666_666));
        assert_eq!(period_of(59_951), Duration::from_nanos(16_680_288));
        assert_eq!(period_of(143_970), Duration::from_nanos(6_945_891));
        // a mode with no rate (0 or less) counts as 1 Hz
        assert_eq!(period_of(0), Duration::from_secs(1));
        assert_eq!(period_of(-5), Duration::from_secs(1));
    }

    #[test]
    fn the_next_vblank_is_on_the_last_flips_grid() {
        let t0 = Instant::now();
        let p = Duration::from_millis(10);
        // between two vblanks: the next one
        assert_eq!(next_vblank(Some(t0), p, t0 + Duration::from_millis(13), false), t0 + Duration::from_millis(20));
        // exactly on one: the one after it
        assert_eq!(next_vblank(Some(t0), p, t0 + Duration::from_millis(20), false), t0 + Duration::from_millis(30));
        // right at the flip
        assert_eq!(next_vblank(Some(t0), p, t0, false), t0 + p);
        // after a long idle: still on the grid
        assert_eq!(next_vblank(Some(t0), p, t0 + Duration::from_millis(123_456), false), t0 + Duration::from_millis(123_460));
        // a flip time a little after now (clock conversion): one refresh after it
        assert_eq!(next_vblank(Some(t0 + Duration::from_micros(5)), p, t0, false), t0 + Duration::from_micros(5) + p);
        // no flip yet, or variable refresh: a refresh from now
        let now = t0 + Duration::from_millis(13);
        assert_eq!(next_vblank(None, p, now, false), now + p);
        assert_eq!(next_vblank(Some(t0), p, now, true), now + p);
        // a zero period (never from period_of) does not divide by zero
        assert_eq!(next_vblank(Some(t0), Duration::ZERO, now, false), now);
    }

    #[test]
    fn a_hold_keeps_back_only_what_does_not_matter_to_a_game() {
        let now = Instant::now();
        let until = now + Duration::from_millis(5);
        let hold = |strict, by_game| Some(Hold { until, strict, by_game });
        // no hold, or one that ran out: draw now
        assert_eq!(held(None, now, true, false), None);
        assert_eq!(held(hold(true, false), until, false, false), None);
        assert_eq!(held(hold(true, false), until + Duration::from_millis(1), false, false), None);
        // a strict hold (a program's empty commit) holds commits and other wake-ups
        assert_eq!(held(hold(true, false), now, true, false), Some(until));
        assert_eq!(held(hold(true, false), now, false, false), Some(until));
        // ... but not the full screen window's new commit
        assert_eq!(held(hold(true, false), now, true, true), None);
        // unless the hold was that window's own empty commit (it would spin)
        assert_eq!(held(hold(true, true), now, true, true), Some(until));
        // a hold from input or a setting holds other wake-ups but lets any commit through
        assert_eq!(held(hold(false, false), now, false, false), Some(until));
        assert_eq!(held(hold(false, false), now, true, false), None);
        assert_eq!(held(hold(false, false), now, false, true), None);
    }

    #[test]
    fn a_change_waits_until_shortly_before_the_vblank_it_goes_out_at() {
        let t0 = Instant::now();
        let us = |n: u64| t0 + Duration::from_micros(n);
        let p = Duration::from_millis(10);
        let moment = |flip, now| late_moment(flip, p, LATE, now);
        assert_eq!(moment(Some(t0), us(1_000)), Some((us(8_000), us(10_000))));
        assert_eq!(moment(Some(t0), us(23_000)), Some((us(28_000), us(30_000))), "a refresh that showed nothing new between");
        // right after a flip: nearly a whole refresh, never more
        assert_eq!(moment(Some(t0), t0), Some((us(8_000), us(10_000))));
        // the moment is there, or over
        assert_eq!(moment(Some(t0), us(8_000)), None);
        assert_eq!(moment(Some(t0), us(9_500)), None);
        // no flip yet, and one so long ago that the vblanks are not known well any more
        assert_eq!(moment(None, us(1_000)), None);
        assert_eq!(moment(Some(t0), us(1_001_000)), None);
        // a margin of a whole refresh, and a refresh shorter than the margin: no waiting
        assert_eq!(late_moment(Some(t0), p, p, us(1)), None);
        assert_eq!(late_moment(Some(t0), Duration::from_millis(2), LATE, us(1)), None);
    }

    #[test]
    fn a_frame_drawn_too_late_is_drawn_earlier_from_then_on() {
        let p = Duration::from_millis(10);
        let twice = next_margin(LATE, true, p);
        assert_eq!(twice, LATE * 2);
        assert_eq!(next_margin(p, true, p), p, "never more than a refresh");
        assert_eq!(next_margin(LATE, false, p), LATE);
        let after = |n: usize| (0..n).fold(twice, |m, _| next_margin(m, false, p));
        assert!(after(1_000) > LATE * 19 / 10, "kept for long");
        assert!(after(100_000) < LATE * 11 / 10, "one stall is forgotten: {:?}", after(100_000));
    }

    #[test]
    fn only_under_a_full_screen_window_a_change_waits_and_only_once() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let p = Duration::from_millis(10);
        let mut l = Late::default();
        assert_eq!(l.wait(false, false, Some(t0), p, ms(1)), None, "nothing in full screen: at once");
        assert_eq!(l.wait(true, true, Some(t0), p, ms(1)), None, "the game's frame: at once");
        assert_eq!(l.wait(true, false, Some(t0), p, ms(1)), Some(ms(8)));
        assert_eq!(l.wait(true, false, Some(t0), p, ms(5)), Some(ms(8)), "more of it waits for the same moment");
        assert_eq!(l.wait(true, true, Some(t0), p, ms(6)), None, "and goes out with the game's frame");
        // the timer fires: drawn, and on time
        assert_eq!(l.wait(true, false, Some(ms(10)), p, ms(11)), Some(ms(18)));
        assert_eq!(l.wait(true, false, Some(ms(10)), p, ms(18)), None);
        l.flipped(ms(20), p);
        assert_eq!(l.margin, LATE);
        // the next one misses its vblank: from then on earlier
        assert_eq!(l.wait(true, false, Some(ms(20)), p, ms(21)), Some(ms(28)));
        assert_eq!(l.wait(true, false, Some(ms(20)), p, ms(28)), None);
        l.flipped(ms(40), p);
        assert_eq!(l.wait(true, false, Some(ms(40)), p, ms(41)), Some(ms(46)));
        // a computer so busy that the timer fires after the vblank: drawn then, it does not wait for another one
        assert_eq!(l.wait(true, false, Some(ms(40)), p, ms(53)), None);
        l.flipped(ms(60), p);
        assert_eq!(l.margin, LATE * 2, "which says nothing about the margin");
        // drawn at the late moment with nothing new on it (a hidden pointer moved): no flip, and the next one, of a change that
        // came too late to wait, is not taken for it
        assert_eq!(l.wait(true, false, Some(ms(60)), p, ms(61)), Some(ms(66)));
        assert_eq!(l.wait(true, false, Some(ms(60)), p, ms(66)), None);
        assert_eq!(l.wait(true, false, Some(ms(60)), p, ms(77)), None);
        l.flipped(ms(80), p);
        assert_eq!(l.margin, LATE * 2, "nothing was late");
        // out of full screen everything is drawn at once; what was learned is known still
        assert_eq!(l.wait(false, false, Some(ms(60)), p, ms(61)), None);
        assert_eq!(l.wait(true, false, Some(ms(60)), p, ms(61)), Some(ms(66)));
    }

    #[test]
    fn a_screen_that_is_slow_to_draw_is_drawn_earlier_from_the_first_frame_on() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let p = Duration::from_millis(10);
        let mut l = Late::default();
        l.drew(Duration::from_millis(3));
        assert_eq!(l.wait(true, false, Some(t0), p, ms(1)), Some(ms(5)), "3 ms to draw it and 2 to spare");
        // one that takes most of a refresh is not kept at all
        l.drew(Duration::from_millis(9));
        assert_eq!(l.wait(false, false, Some(t0), p, ms(1)), None);
        assert_eq!(l.wait(true, false, Some(t0), p, ms(1)), None);
        // one stall is forgotten
        (0..600).for_each(|_| l.drew(Duration::from_millis(1)));
        assert_eq!(l.wait(true, false, Some(t0), p, ms(1)), Some(ms(7)));
    }

    /// A screen at 60 Hz as draw_all and draw see it (one frame on its way at most, flipping at a vblank), for a second in steps of
    /// 0.1 ms: the mouse moves every millisecond, and a full screen game commits at `game` (ms). The commit and the flip of each of
    /// its frames, and each flip, in ms.
    fn a_second(full: bool, game: &[f64]) -> (Vec<(f64, f64)>, Vec<f64>) {
        let (t0, p) = (Instant::now(), period_of(60_000));
        let ms = |t: Instant| (t - t0).as_secs_f64() * 1000.0;
        let (mut late, mut last_flip, mut dirty) = (Late::default(), t0, false);
        // the flip on its way, with the game's commit it carries; the one not drawn yet
        let mut queued: Option<(Instant, Option<f64>)> = None;
        let mut fresh: Option<f64> = None;
        let mut commits = game.iter().copied().peekable();
        let (mut frames, mut flips) = (vec![], vec![]);
        for i in 0..10_000u32 {
            let now = t0 + Duration::from_micros(100) * i;
            if let Some((at, carries)) = queued.filter(|(at, _)| *at <= now) {
                frames.extend(carries.map(|c| (c, ms(at))));
                flips.push(ms(at));
                late.flipped(at, p);
                (queued, last_flip) = (None, at);
            }
            dirty |= i % 10 == 0;
            while let Some(c) = commits.next_if(|c| *c <= ms(now)) {
                (fresh, dirty) = (Some(c), true);
            }
            if dirty && queued.is_none() && late.wait(full, fresh.is_some(), Some(last_flip), p, now).is_none() {
                queued = Some((next_vblank(Some(last_flip), p, now, false), fresh.take()));
                dirty = false;
            }
        }
        (frames, flips)
    }

    #[test]
    fn the_pointer_does_not_stand_in_the_way_of_a_games_frame() {
        // about 47 frames a second: they come at every moment between two vblanks
        let game: Vec<f64> = (0..46).map(|i| 3.0 + f64::from(i) * 21.3).collect();
        let refresh = 1000.0 / 60.0;
        // (the ones a flip drawn at the late moment is before: nothing takes that one back)
        let in_time = |c: f64| refresh - c % refresh > LATE.as_secs_f64() * 1000.0 + 0.2;
        let (frames, flips) = a_second(true, &game);
        assert_eq!(frames.len(), game.len());
        for (commit, flip) in frames.iter().filter(|(c, _)| in_time(*c)) {
            assert!(flip - commit < refresh, "committed at {commit:.1}, shown at {flip:.1}");
        }
        assert!(frames.iter().filter(|(c, _)| in_time(*c)).count() > 35);
        // the pointer still moves at every refresh
        assert!(flips.windows(2).all(|f| f[1] - f[0] < refresh * 1.01), "{flips:?}");
        // drawn at once it takes the vblank from nearly all of them
        let (frames, _) = a_second(false, &game);
        assert!(frames.iter().filter(|(c, f)| f - c > refresh).count() > 35, "{frames:?}");
    }

    #[test]
    fn the_pointer_goes_on_when_the_game_stops_drawing() {
        let (frames, flips) = a_second(true, &[3.0, 20.0]);
        assert_eq!(frames.len(), 2);
        assert!(flips.len() >= 58, "one at every refresh: {}", flips.len());
        assert!(flips.windows(2).all(|f| f[1] - f[0] < 1010.0 / 60.0), "{flips:?}");
    }

    /// Renders on two screens in turn, each asking whether the window switches to it, as Smithay's PrimaryScanoutOutput does
    /// with the areas each screen really shows: where it ends up after `rounds` turns, and how often it switched.
    fn settle(areas: [usize; 2], rates: [i32; 2], first: usize, rounds: usize) -> (usize, usize) {
        let mut on = first;
        let mut switches = 0;
        for i in 0..rounds {
            let next = (first + 1 + i) % 2;
            if next != on && steady_switch(areas[on], rates[on], areas[next], rates[next]) {
                on = next;
                switches += 1;
            }
        }
        (on, switches)
    }

    #[test]
    fn a_window_on_two_screens_settles_on_one() {
        for &(a, b) in &[(100, 100), (200, 100), (100, 200), (300, 100), (100, 300), (75, 25), (25, 75), (1, 0), (0, 1)] {
            for &rates in &[[30_000, 60_000], [60_000, 30_000], [60_000, 60_000]] {
                for first in 0..2 {
                    let (on, switches) = settle([a, b], rates, first, 20);
                    assert!(switches <= 1, "{a}/{b} at {rates:?} from {first}: {switches} switches");
                    // it never ends on a screen that shows none of it
                    assert!([a, b][on] > 0, "{a}/{b} at {rates:?} from {first} ended on {on}");
                    // and it ends where the same window started on the other screen ends (one answer, not two), except in a
                    // tie (as fast, neither showing twice as much), where it stays where it was
                    let tie = rates[0] == rates[1] && a < 2 * b && b < 2 * a;
                    if !tie {
                        assert_eq!(on, settle([a, b], rates, 1 - first, 20).0, "{a}/{b} at {rates:?}");
                    } else {
                        assert_eq!((on, switches), (first, 0), "{a}/{b} at {rates:?} from {first}");
                    }
                }
            }
        }
        // half and half: the faster screen; three quarters on the slower one: the slower one
        assert_eq!(settle([100, 100], [30_000, 60_000], 0, 4).0, 1);
        assert_eq!(settle([75, 25], [30_000, 60_000], 1, 4).0, 0);
        assert_eq!(settle([75, 25], [30_000, 60_000], 0, 4).0, 0);
    }
}
