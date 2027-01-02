//! What the hardware backend does when a screen's frames keep failing (YGG-381): a failed atomic commit (the GPU or its driver
//! refused the frame) must not leave the screen frozen on its last picture. On 2026-12-07 a failed commit was followed by a
//! frame that never came back from the kernel, and the screen stayed frozen until the power button.
//!
//! Each screen has its own ladder, climbed one step at a time while its frames fail and left at the first frame that goes out:
//! 1. after a failed frame the screen is drawn again at the next refresh, whole, whether anything changed or not;
//! 2. after FAILS_BEFORE_RESET failures in a row, or RESET_AFTER since the first of them, the screen's state is read again from
//!    the kernel and its next frame is drawn whole (`reset`: no modeset, nothing goes dark);
//! 3. failing still MODESET_AFTER[0] after that, the screen is set up anew: its CRTC is cleared and the next frame sets its mode
//!    again, as when a screen is switched off and on (`modeset`); again after MODESET_AFTER[1], then every MODESET_AFTER[2]
//!    for as long as frames fail.
//!
//! A try that waited long for the driver before it failed leaves the screen at rest for many times as long (`Rest`): the whole
//! compositor stands still during such a try, the screens that work with it.
//!
//! A page flip that never comes (the kernel or the GPU hung; a commit could then block the whole compositor) is not retried
//! here at all. Its frame is given up (`Owed`) when the screen is set up again anyway: back from another terminal, after sleep, or
//! switched off. Until then the stuck-flip watchdog (udev.rs, `watch_flips`) says it in the journal and leaves a note for a watcher of
//! its own process (`StuckNote`), which writes down what stands still and tells the person, without waiting on this one.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Failed frames in a row that make the screen's state be read again.
pub const FAILS_BEFORE_RESET: u32 = 3;
/// Or this long since the first failed frame (a commit can take long to fail).
pub const RESET_AFTER: Duration = Duration::from_secs(1);
/// How long frames may keep failing after the reset before the first modeset, then between modesets (the last again and
/// again).
pub const MODESET_AFTER: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(5)];

/// What to do after a failed frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// try again at the next refresh
    Retry,
    /// read the screen's state again; its next frame is drawn whole (no modeset)
    Reset,
    /// set the screen up anew (its mode set again by its next frame)
    Modeset,
}

/// One screen's ladder.
#[derive(Debug, Default)]
pub struct Ladder {
    /// failed frames in a row
    fails: u32,
    /// when the first of them failed
    first: Option<Instant>,
    /// when the last step (the reset or a modeset) was taken, and how many modesets there were
    stepped: Option<Instant>,
    modesets: usize,
}

impl Ladder {
    /// A frame failed at `now`: what to do.
    pub fn failed(&mut self, now: Instant) -> Act {
        self.fails += 1;
        let first = *self.first.get_or_insert(now);
        match self.stepped {
            None if self.fails >= FAILS_BEFORE_RESET || now.saturating_duration_since(first) >= RESET_AFTER => {
                self.stepped = Some(now);
                Act::Reset
            }
            None => Act::Retry,
            Some(at) => {
                let wait = MODESET_AFTER[self.modesets.min(MODESET_AFTER.len() - 1)];
                if now.saturating_duration_since(at) >= wait {
                    self.stepped = Some(now);
                    self.modesets += 1;
                    Act::Modeset
                } else {
                    Act::Retry
                }
            }
        }
    }

    /// A frame went out: the screen works, the ladder starts again from the bottom. True when it had climbed (the screen came
    /// back by a reset or a modeset), to be told.
    pub fn shown(&mut self) -> bool {
        let climbed = self.stepped.is_some();
        *self = Ladder::default();
        climbed
    }

    /// Since when every frame has failed; None while they go out.
    pub fn since(&self) -> Option<Instant> {
        self.first
    }

    /// How many modesets it took so far (for the journal).
    pub fn modesets(&self) -> usize {
        self.modesets
    }
}

/// The page flips a screen is still owed for frames that were given up (YGG-789): a flip the driver lost never comes, one that is
/// only late does, and must not count for the frame after it. A flip event does not say whose it is, only when it happened. The
/// kernel takes a new frame once the one before it is done, whose event has its time by then: so a flip from before the waiting
/// frame was handed over is not that frame's. With nothing given up every flip counts, whatever its time says. (After 10 s the
/// kernel waits no longer. A flip that comes after that, with the time it comes at, counts for the frame that waits just then, a
/// refresh early; that frame's own comes next and counts for none. A lock is not answered by such a one: `answers`.)
#[derive(Debug, Default)]
pub struct Owed {
    flips: u32,
    /// a flip was not counted while a frame waited
    aside: bool,
    /// how often such a one was the waiting frame's own after all
    wrong: u32,
    /// the lock whose frame was counted last while something was owed
    lock: Option<u64>,
}

impl Owed {
    /// The frame that waited is given up.
    pub fn give_up(&mut self) {
        *self = Owed { flips: self.flips + 1, ..Owed::default() };
    }

    /// Whether a flip that happened at `at` is that of the frame handed over at `sent` (None: no frame waits).
    pub fn counts(&mut self, at: Duration, sent: Option<Duration>) -> bool {
        if self.flips > 0 && sent.is_none_or(|sent| at < sent) {
            self.flips -= 1;
            self.aside = sent.is_some();
            return false;
        }
        self.aside = false;
        true
    }

    /// Whether the flip just counted shows that the frame made for this lock is on the screen. While something is owed it may be
    /// the late one: then a second such frame answers, which the kernel took only once the first was shown.
    pub fn answers(&mut self, lock: u64) -> bool {
        self.flips == 0 || self.lock.replace(lock) == Some(lock)
    }

    /// A flip was set aside, and the frame that waited then has had no other yet.
    pub fn set_aside(&self) -> bool {
        self.aside
    }

    /// No other came for a while: the one set aside was that frame's own, and the one of the frame given up is still owed. A
    /// driver may give the first flip after a screen was set up again the time of a refresh before that (seen with virtio). When
    /// it happens again its times are of no use, and nothing is expected any more: each frame would be held up.
    pub fn own(&mut self) {
        (self.aside, self.wrong) = (false, self.wrong + 1);
        self.flips = if self.wrong > 1 { 0 } else { self.flips + 1 };
    }
}

/// A failed try that took this long waited for a driver that does not answer: the kernel waits 10 s for a lost flip, NVIDIA's driver
/// 3 s. One that refuses a frame does so at once, and neither a slow computer's drawing nor an ordinary modeset takes as long.
const SLOW: Duration = Duration::from_secs(1);
/// How many times as long as it took the next try waits then: all screens together stand still for a thirtieth of the time.
const REST: u32 = 30;

/// A screen left alone after a try that failed slowly (YGG-789), to draw it or to switch it off.
#[derive(Clone, Copy, Debug)]
pub struct Rest {
    /// when the first of the slow tries in a row began
    pub since: Instant,
    pub until: Instant,
    /// whether the screen was to be dark
    dark: bool,
    /// how long a set-up took that went well: the next frame shows whether the screen works, and it counts with it if not
    set_up: Duration,
}

impl Rest {
    /// The rest after a try that began at `began` and has failed `now`; None when it failed quickly. `before`: the rest it ended.
    /// `set_up`: the screen was set up anew after it, and that went well (a driver that lost a flip and works again takes long
    /// for it too): it is tried once more at once.
    pub fn after(before: Option<Rest>, began: Instant, now: Instant, dark: bool, set_up: bool) -> Option<Rest> {
        let took = now.saturating_duration_since(began) + before.map_or(Duration::ZERO, |r| r.set_up);
        let since = before.map_or(began, |r| r.since);
        let (wait, set_up) = if set_up { (Duration::ZERO, took) } else { (took * REST, Duration::ZERO) };
        (took >= SLOW).then(|| Rest { since, until: now + wait, dark, set_up })
    }

    /// Whether the screen is still left alone. Not when it is to be lit now and was to be dark, or the other way round: somebody
    /// wants something of it.
    pub fn holds(&self, now: Instant, dark: bool) -> bool {
        now < self.until && dark == self.dark
    }
}

/// How long a screen may show nothing new, its flip overdue or its frames refused, before it counts as standing still.
pub const STUCK_AFTER: Duration = Duration::from_secs(2);

/// Since when a screen stands still, for the note: `flip`, when the frame was queued whose flip is overdue; `rest`, when the first of
/// its slow tries began; `fails`, since when the driver has refused its frames (YGG-871: at once, so that it never rests), once that is
/// longer than STUCK_AFTER. Fewer failures are what the ladder's first steps are for.
pub fn stands_still(flip: Option<Instant>, rest: Option<Instant>, fails: Option<Instant>, now: Instant) -> Option<Instant> {
    let fails = fails.filter(|since| now.saturating_duration_since(*since) >= STUCK_AFTER);
    [flip, rest, fails].into_iter().flatten().min()
}

/// The note that a screen which stands still leaves for a watcher of its own process (packages/screenwatch):
/// `$XDG_RUNTIME_DIR/yggdrasil-compositor-stuck`. Its first line is "pid", a tab and this compositor's process number (another
/// session of the same account may write one too), then comes one line for each such screen (`stands_still`): its name, a tab, and
/// for how many seconds. It is written when a screen begins to stand still or does so no longer, and every 10 s meanwhile (a watcher
/// takes an old note for one that nobody keeps); with none, and at the compositor's end, it is removed. Writing it touches no
/// GPU, so it works while the kernel's display side hangs.
pub struct StuckNote {
    path: Option<PathBuf>,
    /// the screens it names
    names: Vec<String>,
    /// when it was written
    at: Option<Instant>,
}

impl StuckNote {
    /// The note of this compositor. One left by a compositor that runs no more goes.
    pub fn new() -> StuckNote {
        let run = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty());
        StuckNote::at(run.map(|d| PathBuf::from(d).join("yggdrasil-compositor-stuck")))
    }

    fn at(path: Option<PathBuf>) -> StuckNote {
        if let Some(p) = &path {
            if !writer(p).is_some_and(|pid| pid != std::process::id() && is_compositor(pid)) {
                let _ = std::fs::remove_file(p);
            }
        }
        StuckNote { path, names: vec![], at: None }
    }

    /// No screen is in it.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// How long ago it was written.
    pub fn age(&self, now: Instant) -> Duration {
        self.at.map_or(Duration::MAX, |at| now.saturating_duration_since(at))
    }

    /// `stuck`: each screen that stands still, with how long. Written whole (beside it and moved into place) when they are
    /// others than it names, or when `again`; not at each flip of a screen that works.
    pub fn keep(&mut self, stuck: &[(String, Duration)], again: bool) {
        if !again && stuck.iter().map(|(name, _)| name).eq(&self.names) {
            return;
        }
        self.names = stuck.iter().map(|(name, _)| name.clone()).collect();
        self.at = Some(Instant::now());
        let Some(path) = &self.path else { return };
        if let Err(e) = write_note(path, stuck) {
            eprintln!("yggdrasil-compositor: the stuck-flip note {} was not written: {e}", path.display());
        }
    }
}

fn write_note(path: &Path, stuck: &[(String, Duration)]) -> std::io::Result<()> {
    let me = std::process::id();
    if stuck.is_empty() {
        if writer(path) != Some(me) {
            return Ok(()); // another session's by now, or gone
        }
        return std::fs::remove_file(path);
    }
    let lines: String = stuck.iter().map(|(name, waited)| format!("{name}\t{:.1}\n", waited.as_secs_f64())).collect();
    let tmp = path.with_extension(format!("{me}.new"));
    std::fs::write(&tmp, format!("pid\t{me}\n{lines}"))?;
    std::fs::rename(&tmp, path)
}

/// The process number in a note.
fn writer(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.lines().next()?.strip_prefix("pid\t")?.parse().ok()
}

fn is_compositor(pid: u32) -> bool {
    // (the kernel keeps 15 letters of a program's name)
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|n| n.trim_end() == "yggdrasil-compo")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake screen whose commits fail `fails` times in a row, one try a refresh (16 ms), climbing the ladder: the steps taken
    /// and when (ms after the first failure), until a frame goes out.
    fn climb(fails: u32, every: Duration) -> (Vec<(u128, Act)>, bool) {
        let start = Instant::now();
        let mut l = Ladder::default();
        let mut steps = vec![];
        for i in 0..fails {
            let now = start + every * i;
            match l.failed(now) {
                Act::Retry => {}
                a => steps.push((now.duration_since(start).as_millis(), a)),
            }
        }
        (steps, l.shown())
    }

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_screen_whose_tries_fail_slowly_is_left_alone_most_of_the_time() {
        let (start, s) = (Instant::now(), Duration::from_secs);
        assert!(Rest::after(None, start, start + Duration::from_millis(400), false, false).is_none(), "refused at once: tried on as ever");
        // a minute on a driver that lets each try wait 10 s: one try, not six
        let (mut now, mut rest, mut stood) = (start, None::<Rest>, Duration::ZERO);
        while now < start + s(3100) {
            if rest.is_some_and(|r| r.holds(now, false)) {
                now += s(1);
                continue;
            }
            let began = now;
            now += s(10);
            stood += s(10);
            rest = Rest::after(rest, began, now, false, false);
            assert_eq!(rest.unwrap().since, start, "it stands still since the first");
        }
        assert_eq!(stood, s(100), "of 3100 s");
        // wanted dark instead, it is tried at once
        let rest = Rest::after(None, start, start + s(10), false, false).unwrap();
        assert!(rest.holds(start + s(11), false) && !rest.holds(start + s(11), true) && !rest.holds(start + s(310), false));
        // set up anew, slowly but well: the next frame goes out at once, and if it fails, however quickly, the set-up counts
        let rest = Rest::after(None, start, start + s(20), false, true).unwrap();
        assert!(!rest.holds(start + s(20), false));
        let rest = Rest::after(Some(rest), start + s(20), start + s(20), false, false).unwrap();
        assert!(rest.since == start && rest.holds(start + s(619), false) && !rest.holds(start + s(620), false));
    }

    #[test]
    fn with_nothing_given_up_every_flip_counts() {
        let mut o = Owed::default();
        // (whatever a driver's time says)
        assert!(o.counts(ms(5), Some(ms(10))) && o.counts(ms(20), Some(ms(10))) && o.counts(ms(5), None));
    }

    #[test]
    fn a_late_flip_of_a_frame_given_up_does_not_count_for_the_next() {
        let mut o = Owed::default();
        o.give_up();
        assert!(!o.counts(ms(900), Some(ms(1000))), "from before the frame that waits");
        assert!(o.counts(ms(1016), Some(ms(1000))), "that one's own");
        // one that comes while no frame waits, and one that comes after many good ones
        o.give_up();
        assert!(!o.counts(ms(1100), None));
        o.give_up();
        assert!((0..100).all(|n| o.counts(ms(2016 + n * 16), Some(ms(2000 + n * 16)))));
        assert!(!o.counts(ms(3600), Some(ms(3601))));
        // it came: nothing is owed any more
        assert!(o.counts(ms(3600), Some(ms(3601))));
    }

    #[test]
    fn two_frames_given_up_are_two_flips_owed() {
        let mut o = Owed::default();
        o.give_up();
        o.give_up();
        assert!(!o.counts(ms(10), Some(ms(50))) && !o.counts(ms(20), Some(ms(50))) && o.counts(ms(60), Some(ms(50))));
    }

    #[test]
    fn a_flip_set_aside_is_known_until_the_frame_has_its_own() {
        let mut o = Owed::default();
        o.give_up();
        assert!(!o.counts(ms(9), Some(ms(10))) && o.set_aside());
        assert!(o.counts(ms(26), Some(ms(10))) && !o.set_aside());
        // nothing waited: nothing was set aside
        o.give_up();
        assert!(!o.counts(ms(70), None) && !o.set_aside());
        // that frame is given up as well: whichever of the two came, one flip is owed
        o.give_up();
        assert!(!o.counts(ms(79), Some(ms(80))));
        o.give_up();
        assert!(!o.counts(ms(89), Some(ms(90))) && o.counts(ms(106), Some(ms(90))) && o.counts(ms(110), Some(ms(120))));
    }

    #[test]
    fn a_lock_is_answered_by_its_second_frame_while_a_flip_is_owed() {
        let ms = Duration::from_millis;
        let mut o = Owed::default();
        assert!(o.answers(1), "nothing is owed");
        o.give_up();
        // the late flip comes with the time of now while the lock's frame waits, then that frame's own, then the second one's
        assert!(o.counts(ms(105), Some(ms(100))) && !o.answers(2));
        assert!(!o.counts(ms(110), Some(ms(120))));
        assert!(o.counts(ms(130), Some(ms(120))) && o.answers(2));
        // one that never comes: each lock takes a frame more, and no frame after that is held up
        o.give_up();
        assert_eq!([3, 3, 3, 4, 4].map(|lock| o.answers(lock)), [false, true, true, false, true]);
    }

    #[test]
    fn a_flip_that_was_the_frames_own_after_all_leaves_the_other_one_owed() {
        let mut o = Owed::default();
        o.give_up();
        assert!(!o.counts(ms(9), Some(ms(10))));
        o.own();
        assert!(o.counts(ms(510), Some(ms(10))) && !o.set_aside());
        // the late one comes at last, in the middle of good ones
        assert!(o.counts(ms(526), Some(ms(511))) && !o.counts(ms(526), Some(ms(530))) && o.counts(ms(543), Some(ms(530))));
        // a driver whose times are of no use: it is held up twice, not at every frame from then on
        o.give_up();
        for n in 1..=2 {
            assert!(!o.counts(ms(n * 1000 - 1), Some(ms(n * 1000))), "{n}");
            o.own();
        }
        assert!((3..100).all(|n| o.counts(ms(n * 1000 - 1), Some(ms(n * 1000)))));
    }

    #[test]
    fn two_failed_frames_are_only_tried_again() {
        let (steps, climbed) = climb(2, Duration::from_millis(16));
        assert!(steps.is_empty(), "{steps:?}");
        assert!(!climbed, "nothing to tell when the next frame goes out");
    }

    #[test]
    fn three_failed_frames_in_a_row_read_the_state_again_and_the_screen_recovers() {
        let (steps, climbed) = climb(3, Duration::from_millis(16));
        assert_eq!(steps, [(32, Act::Reset)]);
        assert!(climbed, "the frame after the reset went out: told");
    }

    #[test]
    fn a_second_of_failures_reads_the_state_again_even_with_few_frames() {
        // a screen that changes rarely: two tries, 1.2 s apart
        let (steps, _) = climb(2, Duration::from_millis(1200));
        assert_eq!(steps, [(1200, Act::Reset)]);
    }

    #[test]
    fn failures_after_the_reset_set_the_mode_again_with_waits_of_1_2_and_5_s() {
        // 20 s of failures at 60 Hz
        let (steps, climbed) = climb(1250, Duration::from_millis(16));
        let at: Vec<u128> = steps.iter().map(|(t, _)| *t).collect();
        assert_eq!(steps[0].1, Act::Reset);
        assert!(steps[1..].iter().all(|(_, a)| *a == Act::Modeset), "{steps:?}");
        // the reset at 32 ms, then a modeset 1 s later, 2 s after that, then every 5 s (each at the first try past its time)
        assert_eq!(at, [32, 1040, 3040, 8048, 13056, 18064]);
        assert!(climbed);
    }

    #[test]
    fn a_frame_that_goes_out_starts_the_ladder_again() {
        let start = Instant::now();
        let mut l = Ladder::default();
        let t = |ms: u64| start + Duration::from_millis(ms);
        assert_eq!([l.failed(t(0)), l.failed(t(16)), l.failed(t(32))], [Act::Retry, Act::Retry, Act::Reset]);
        assert!(l.shown());
        // a new spell of failures is counted from nothing: no modeset for an old reset
        assert_eq!([l.failed(t(5000)), l.failed(t(5016)), l.failed(t(5032))], [Act::Retry, Act::Retry, Act::Reset]);
        assert_eq!(l.modesets(), 0);
    }

    #[test]
    fn a_screen_whose_frames_are_refused_stands_still_after_two_seconds() {
        let start = Instant::now();
        let t = |ms: u64| start + Duration::from_millis(ms);
        // refused at once, at every refresh; the steps of the ladder in between change nothing
        let mut l = Ladder::default();
        assert_eq!(l.since(), None);
        let mut named = None;
        for ms in (0..5000).step_by(16) {
            l.failed(t(ms));
            if stands_still(None, None, l.since(), t(ms)).is_some() {
                named.get_or_insert(ms);
            }
        }
        assert_eq!((named, l.since()), (Some(2000), Some(t(0))));
        assert!(l.modesets() > 0);
        l.shown();
        assert_eq!(stands_still(None, None, l.since(), t(5000)), None, "a frame went out");
        // the other two count as they always did, and the earliest says how long
        assert_eq!(stands_still(Some(t(4000)), None, None, t(4100)), Some(t(4000)));
        assert_eq!(stands_still(None, Some(t(4000)), Some(t(1000)), t(5000)), Some(t(1000)));
        assert_eq!(stands_still(None, Some(t(4000)), Some(t(4500)), t(5000)), Some(t(4000)));
    }

    #[test]
    fn the_stuck_note_names_the_screens_and_goes_when_none_is_stuck() {
        let dir = std::env::temp_dir().join(format!("ygg-stuck-note-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yggdrasil-compositor-stuck");
        let read = || std::fs::read_to_string(&path).ok();
        let me = std::process::id();
        let two = |a: f64, b: f64| [("DP-1".to_string(), Duration::from_secs_f64(a)), ("HDMI-A-1".to_string(), Duration::from_secs_f64(b))];

        // what a compositor that was killed left goes at the start (no process has the number 0; one from before said none)
        for old in ["pid\t0\nDP-1\t12.0\n", "DP-1\t12.0\n"] {
            std::fs::write(&path, old).unwrap();
            assert!(StuckNote::at(Some(path.clone())).is_empty());
            assert_eq!(read(), None);
        }

        let mut note = StuckNote::at(Some(path.clone()));
        note.keep(&two(2.1, 12.0), true);
        let first = format!("pid\t{me}\nDP-1\t2.1\nHDMI-A-1\t12.0\n");
        assert_eq!(read().as_ref(), Some(&first));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "written beside it and moved into place");
        // a flip of a third screen changes nothing in it; the watchdog's next word does, and a screen that works again
        note.keep(&two(2.2, 12.1), false);
        assert_eq!(read().as_ref(), Some(&first));
        note.keep(&two(12.1, 22.0), true);
        assert_eq!(read(), Some(format!("pid\t{me}\nDP-1\t12.1\nHDMI-A-1\t22.0\n")));
        note.keep(&two(13.0, 23.0)[1..], false);
        assert_eq!(read(), Some(format!("pid\t{me}\nHDMI-A-1\t23.0\n")));
        note.keep(&[], false);
        assert_eq!(read(), None);

        // another session's stays
        note.keep(&two(2.0, 2.0), true);
        std::fs::write(&path, "pid\t1\nDP-9\t2.0\n").unwrap();
        note.keep(&[], false);
        assert_eq!(read().as_deref(), Some("pid\t1\nDP-9\t2.0\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
