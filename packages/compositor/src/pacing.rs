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
        // a mode with no rate (0 or less) counts as 1 Hz, as the old refresh_of did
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
