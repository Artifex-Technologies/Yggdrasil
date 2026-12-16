//! Presentation timing (YGG-154): when the frame drawn now reaches its screen, when a program's timed commit
//! (wp_commit_timing_v1) is due and when to wake for it, and what a page flip tells a program that asked how its picture was
//! shown (wp_presentation). Pure, so every rule is tested on its own; state/present.rs and the backends use it.
//!
//! Every time here is on CLOCK_MONOTONIC (`App::frame_clock`), the clock wp_presentation names to programs and the one their
//! commit timestamps are on. A screen's backend keeps what it knows of the screen's vblanks with its output (`flipped`), so
//! the rest of the compositor can aim a timed commit at the right one.

use std::cell::Cell;
use std::time::Duration;

use smithay::backend::drm::{DrmEventMetadata, DrmEventTime};
use smithay::desktop::utils::OutputPresentationFeedback;
use smithay::output::Output;
use smithay::reexports::rustix::time::Timespec;
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind;
use smithay::utils::{Monotonic, Time};
use smithay::wayland::commit_timing::{CommitTimerBarrierState, Timestamp};
use smithay::wayland::presentation::Refresh;

/// How far past a vblank a timed commit may still go out with it. It absorbs the jitter of the kernel's flip timestamps; the
/// protocol asks for "not before", so a commit is never shown more than this before its time.
pub const LATCH_SLOP: Duration = Duration::from_micros(500);

/// The longest the commit timer is set for at once: it is set again when it fires, so a timestamp far ahead (or a clock
/// conversion gone wrong) never asks the event loop for a time it cannot hold.
pub const MAX_WAIT: Duration = Duration::from_secs(1);

/// What a screen's backend last told of its vblanks: its last page flip, that flip's sequence number, and whether variable
/// refresh was on. No flip yet (or a backend with no vblanks of its own, the nested one): `last` is None.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Vblanks {
    pub last: Option<Duration>,
    pub seq: u64,
    pub vrr: bool,
}

/// Kept with each output (its user data).
struct Kept(Cell<Vblanks>);

/// A screen's vblanks as its backend last told them.
pub fn vblanks(o: &Output) -> Vblanks {
    o.user_data().get::<Kept>().map(|k| k.0.get()).unwrap_or_default()
}

/// A screen's backend tells of a page flip: at `t`, sequence `seq`, under variable refresh or not.
pub fn flipped(o: &Output, t: Duration, seq: u64, vrr: bool) {
    o.user_data().get_or_insert(|| Kept(Cell::new(Vblanks::default()))).0.set(Vblanks { last: Some(t), seq, vrr });
}

/// One refresh of a screen at its current mode (60 Hz when it has none), to the nanosecond.
pub fn period(o: &Output) -> Duration {
    crate::pacing::period_of(o.current_mode().map_or(60_000, |m| m.refresh))
}

/// The first vblank of the grid `last + k · period` (k ≥ 1) after `t`; a time exactly on the grid gives the one after it.
fn next_on_grid(last: Duration, period: Duration, t: Duration) -> Duration {
    let p = period.as_nanos();
    if p == 0 {
        return t;
    }
    let k = t.saturating_sub(last).as_nanos() / p + 1;
    last.saturating_add(Duration::from_nanos(u64::try_from(k * p).unwrap_or(u64::MAX)))
}

/// When a frame drawn at `now` reaches the screen: the next vblank at a fixed refresh; under variable refresh at once, but
/// not sooner than a refresh after the last flip (the screen's top rate); at once before the first flip.
pub fn frame_target(v: Vblanks, period: Duration, now: Duration) -> Duration {
    match v.last {
        None => now,
        Some(last) if v.vrr => now.max(last.saturating_add(period)),
        Some(last) => next_on_grid(last, period, now),
    }
}

/// When to draw so that a commit timed for `deadline` goes out at the first vblank at or after it (less `LATCH_SLOP`): one
/// refresh before that vblank at a fixed refresh (a time at or before the last flip means at once); at the deadline under
/// variable refresh, where a frame goes out as soon as it is drawn, and on a screen with no flip yet.
pub fn wake_for(v: Vblanks, period: Duration, deadline: Duration) -> Duration {
    let aim = deadline.saturating_sub(LATCH_SLOP);
    match v.last {
        Some(last) if !v.vrr && !period.is_zero() => {
            let p = period.as_nanos();
            let after = aim.saturating_sub(last).as_nanos();
            // the first vblank at or after `aim` is last + k·p; the frame for it is drawn from the one before
            let k = after.div_ceil(p).max(1);
            last.saturating_add(Duration::from_nanos(u64::try_from((k - 1) * p).unwrap_or(u64::MAX)))
        }
        _ => aim,
    }
}

/// A commit timestamp as a time on CLOCK_MONOTONIC, or None when it is not a time at all (seconds below zero, nanoseconds
/// outside 0..1e9): a program may send any 96 bits, and Smithay keeps them as they came. Built by hand, never through
/// Duration::new or Time's own conversion, which panic (or debug-assert) on such values. An invalid one counts as due now.
pub fn deadline_of(ts: Timestamp) -> Option<Duration> {
    let tp: Timespec = Time::<Monotonic>::from(ts).into();
    let secs = u64::try_from(tp.tv_sec).ok()?;
    let nanos = u32::try_from(tp.tv_nsec).ok().filter(|n| *n < 1_000_000_000)?;
    Some(Duration::from_secs(secs).saturating_add(Duration::from_nanos(nanos.into())))
}

/// A time on CLOCK_MONOTONIC as Smithay's timestamp, to release timed commits up to it.
fn timestamp(t: Duration) -> Timestamp {
    Timestamp::from(Time::<Monotonic>::from(Timespec {
        tv_sec: i64::try_from(t.as_secs()).unwrap_or(i64::MAX),
        tv_nsec: t.subsec_nanos().into(),
    }))
}

/// Releases a surface's timed commits that are due by `until` (an invalid timestamp is due at once), oldest first. Returns
/// whether any was released, and the deadline of the next one still waiting.
pub fn release_due(b: &mut CommitTimerBarrierState, until: Duration) -> (bool, Option<Duration>) {
    let mut released = false;
    while let Some(ts) = b.next_deadline() {
        match deadline_of(ts) {
            Some(d) if d > until => return (released, Some(d)),
            // every commit up to `until`, this one among them
            Some(_) => released |= b.signal_until(timestamp(until)),
            // exactly this one: Smithay orders timestamps by their raw seconds and nanoseconds
            None => released |= b.signal_until(ts),
        }
    }
    (released, None)
}

/// How long the commit timer waits for `deadline`, from `now`: at once when it is past, never more than `MAX_WAIT`.
pub fn timer_delay(deadline: Duration, now: Duration) -> Duration {
    deadline.saturating_sub(now).min(MAX_WAIT)
}

/// When a page flip happened and how that is known: the kernel's CLOCK_MONOTONIC time of it (the vblank, read from the
/// hardware), never later than `now`; else (a realtime or zero timestamp, or none) `now`, and only that it was at a vblank.
pub fn flip_time(meta: Option<&DrmEventMetadata>, now: Duration) -> (Duration, Kind) {
    match meta.map(|m| m.time) {
        Some(DrmEventTime::Monotonic(t)) if !t.is_zero() => (t.min(now), Kind::Vsync | Kind::HwClock | Kind::HwCompletion),
        _ => (now, Kind::Vsync),
    }
}

/// The refresh a program is told: variable (the screen's top rate) while variable refresh is on, fixed otherwise.
pub fn refresh_kind(vrr: bool, period: Duration) -> Refresh {
    match vrr {
        true => Refresh::Variable(period),
        false => Refresh::Fixed(period),
    }
}

/// A frame's feedback answered: shown at `t` (CLOCK_MONOTONIC) at refresh `refresh`, vblank `seq`, known as `kind` says.
pub fn present(feedback: Vec<OutputPresentationFeedback>, t: Duration, refresh: Refresh, seq: u64, kind: Kind) {
    for mut f in feedback {
        f.presented::<_, Monotonic>(t, refresh, seq, kind);
    }
}

/// The feedback of passes that drew nothing, answered at the vblank `t` of the screen `o` they would have gone out at:
/// `kind` is Vsync on the hardware backend, nothing on the others.
pub fn present_held(o: &Output, feedback: Vec<OutputPresentationFeedback>, t: Duration, kind: Kind) {
    if feedback.is_empty() {
        return;
    }
    let (v, p) = (vblanks(o), period(o));
    present(feedback, t, refresh_kind(v.vrr, p), seq_at(v, p, t), kind);
}

/// The sequence number of the vblank at `t`, a pass that drew nothing shows at: the last flip's, counted on by the refreshes
/// since it (rounded to the nearest).
pub fn seq_at(v: Vblanks, period: Duration, t: Duration) -> u64 {
    match v.last {
        Some(last) if !period.is_zero() => {
            let p = period.as_nanos();
            let k = (t.saturating_sub(last).as_nanos() + p / 2) / p;
            v.seq.saturating_add(u64::try_from(k).unwrap_or(u64::MAX))
        }
        _ => v.seq,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Duration = Duration::from_nanos(16_666_666);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn fixed(last: Duration) -> Vblanks {
        Vblanks { last: Some(last), seq: 100, vrr: false }
    }

    #[test]
    fn a_refresh_is_to_the_nanosecond() {
        assert_eq!(crate::pacing::period_of(60_000), P);
    }

    #[test]
    fn a_frame_drawn_now_reaches_the_next_vblank_at_a_fixed_refresh() {
        let last = ms(1000);
        // within the first refresh: the next vblank
        assert_eq!(frame_target(fixed(last), P, last + ms(3)), last + P);
        // after missed refreshes: still on the grid
        assert_eq!(frame_target(fixed(last), P, last + ms(40)), last + 3 * P);
        // exactly on a vblank: the one after it
        assert_eq!(frame_target(fixed(last), P, last + 2 * P), last + 3 * P);
        // under variable refresh: at once, but not sooner than a refresh after the last flip
        let vrr = Vblanks { vrr: true, ..fixed(last) };
        assert_eq!(frame_target(vrr, P, last + ms(3)), last + P);
        assert_eq!(frame_target(vrr, P, last + ms(40)), last + ms(40));
        // no flip yet: at once
        assert_eq!(frame_target(Vblanks::default(), P, ms(7)), ms(7));
    }

    #[test]
    fn a_timed_commit_wakes_the_screen_one_refresh_before_its_vblank() {
        let last = ms(1000);
        // due 50 ms on: the first vblank at or after it is last + 4P (66.7 ms; 3P is 2 ns short of 50), so draw from 3P
        let w = wake_for(fixed(last), P, last + ms(50) + LATCH_SLOP);
        assert_eq!(w, last + 3 * P);
        // the frame drawn then goes out at the vblank the commit asked for, and the commit is due by it
        let target = frame_target(fixed(last), P, w);
        assert!(target + LATCH_SLOP >= last + ms(50) + LATCH_SLOP && target - P < last + ms(50));
        // exactly on a vblank: that vblank, drawn from the one before
        assert_eq!(wake_for(fixed(last), P, last + 3 * P + LATCH_SLOP), last + 2 * P);
        // due before the next vblank (or already past): at once, from the last flip
        assert_eq!(wake_for(fixed(last), P, last + ms(5)), last);
        assert_eq!(wake_for(fixed(last), P, ms(10)), last);
        // under variable refresh, or with no flip yet: at the deadline (less the slop)
        let vrr = Vblanks { vrr: true, ..fixed(last) };
        assert_eq!(wake_for(vrr, P, last + ms(50)), last + ms(50) - LATCH_SLOP);
        assert_eq!(wake_for(Vblanks::default(), P, ms(50)), ms(50) - LATCH_SLOP);
    }

    #[test]
    fn a_commit_due_within_the_slop_goes_out_with_the_vblank_and_half_a_refresh_late_does_not() {
        let last = ms(1000);
        let target = frame_target(fixed(last), P, last + ms(1));
        let mut b = CommitTimerBarrierState::default();
        let _early = b.register(timestamp(target + Duration::from_micros(100)));
        let _late = b.register(timestamp(target + P / 2));
        let (released, next) = release_due(&mut b, target + LATCH_SLOP);
        assert!(released);
        assert_eq!(next, Some(target + P / 2));
    }

    #[test]
    fn a_timestamp_that_is_not_a_time_is_due_at_once() {
        let raw = |tv_sec: i64, tv_nsec: i64| Timestamp::from(Time::<Monotonic>::from(Timespec { tv_sec, tv_nsec }));
        assert_eq!(deadline_of(raw(12, 345)), Some(Duration::new(12, 345)));
        assert_eq!(deadline_of(raw(0, 999_999_999)), Some(Duration::new(0, 999_999_999)));
        // what a program sends as 0xffffffff in every field
        assert_eq!(deadline_of(raw(-1, 0xffff_ffff)), None);
        assert_eq!(deadline_of(raw(-1, 0)), None);
        assert_eq!(deadline_of(raw(5, 1_000_000_000)), None);
        assert_eq!(deadline_of(raw(5, -1)), None);
        // each is released by the first release, whatever its raw value orders as
        let mut b = CommitTimerBarrierState::default();
        let _a = b.register(raw(-1, 0xffff_ffff));
        let _b = b.register(raw(5, 1_000_000_000));
        let _c = b.register(raw(i64::MAX, 0xffff_ffff));
        assert_eq!(release_due(&mut b, ms(10)), (true, None));
        // a valid one far ahead waits (the timer looks again each MAX_WAIT)
        let ten_years = Duration::from_secs(10 * 365 * 24 * 3600);
        let _d = b.register(timestamp(ten_years));
        assert_eq!(release_due(&mut b, ms(20)), (false, Some(ten_years)));
    }

    #[test]
    fn the_commit_timer_waits_at_most_a_second() {
        assert_eq!(timer_delay(ms(1500), ms(1000)), ms(500));
        assert_eq!(timer_delay(ms(900), ms(1000)), Duration::ZERO);
        assert_eq!(timer_delay(Duration::MAX, ms(1000)), MAX_WAIT);
    }

    #[test]
    fn a_flip_is_timed_by_the_kernels_clock_when_it_gives_one() {
        let now = ms(5000);
        let meta = |time| DrmEventMetadata { time, sequence: 7 };
        let all = Kind::Vsync | Kind::HwClock | Kind::HwCompletion;
        assert_eq!(flip_time(Some(&meta(DrmEventTime::Monotonic(ms(4990)))), now), (ms(4990), all));
        // a time after now (clock conversion) is now
        assert_eq!(flip_time(Some(&meta(DrmEventTime::Monotonic(ms(5010)))), now), (ms(5010).min(now), all));
        // zero, realtime or none: now, and only that it was at a vblank
        assert_eq!(flip_time(Some(&meta(DrmEventTime::Monotonic(Duration::ZERO))), now), (now, Kind::Vsync));
        assert_eq!(flip_time(Some(&meta(DrmEventTime::Realtime(std::time::SystemTime::now()))), now), (now, Kind::Vsync));
        assert_eq!(flip_time(None, now), (now, Kind::Vsync));
    }

    #[test]
    fn variable_refresh_is_told_as_variable() {
        assert_eq!(refresh_kind(true, P), Refresh::Variable(P));
        assert_eq!(refresh_kind(false, P), Refresh::Fixed(P));
    }

    #[test]
    fn a_pass_that_drew_nothing_counts_the_vblanks_since_the_last_flip() {
        let last = ms(1000);
        assert_eq!(seq_at(fixed(last), P, last + 3 * P), 103);
        assert_eq!(seq_at(fixed(last), P, last + 3 * P - Duration::from_micros(200)), 103);
        assert_eq!(seq_at(fixed(last), P, last), 100);
        assert_eq!(seq_at(Vblanks::default(), P, ms(50)), 0);
    }
}
