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
//! A page flip that never comes (the kernel or the GPU hung; a commit could then block the whole compositor) is not retried
//! here at all: the stuck-flip watchdog (udev.rs, `watch_flips`) says it in the journal and leaves a note for a watcher of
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

    /// How many modesets it took so far (for the journal).
    pub fn modesets(&self) -> usize {
        self.modesets
    }
}

/// The note a stuck page flip leaves for a watcher of its own process (packages/screenwatch):
/// `$XDG_RUNTIME_DIR/yggdrasil-compositor-stuck`. Its first line is "pid", a tab and this compositor's process number (another
/// session of the same account may write one too), then comes one line a screen whose flip has not come: its name, a tab, and the
/// seconds since its frame was queued. It is written when the stuck-flip watchdog tells of a screen, and when a screen is stuck no
/// longer; with none stuck, and at the compositor's end, it is removed. Writing it touches no GPU, so it works while the kernel's display side hangs.
pub struct StuckNote {
    path: Option<PathBuf>,
    /// the screens it names
    names: Vec<String>,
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
        StuckNote { path, names: vec![] }
    }

    /// No screen is in it.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// `stuck`: each screen whose flip is overdue, with how long. Written whole (beside it and moved into place) when they are
    /// others than it names, or when `again`; not at each flip of a screen that works.
    pub fn keep(&mut self, stuck: &[(String, Duration)], again: bool) {
        if !again && stuck.iter().map(|(name, _)| name).eq(&self.names) {
            return;
        }
        self.names = stuck.iter().map(|(name, _)| name.clone()).collect();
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
