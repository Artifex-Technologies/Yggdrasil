//! The wallpaper slideshow: with it on (the notch's Wallpaper section or Settings > Appearance > Wallpaper, kept in
//! `~/.config/yggdrasil/wallpapers.conf`, `yggdrasil_conf::wallpapers`), the panel puts up another picture from the chosen
//! folders every 5, 15, 30 or 60 minutes or once a day.
//!
//! One timer does it: a wall-clock timerfd (CLOCK_REALTIME, an absolute time) armed for the moment the next picture is due, so
//! a change that came due while the computer slept happens as it wakes, and one that came due while the panel was not running
//! happens as it starts. With the slideshow off there is no timer at all and nothing runs. While a game runs (game time,
//! `yggdrasil-gametime`: the same look through /proc) the change waits, a few minutes at a time, until the game is over.
//!
//! The next picture is drawn at random from those not yet shown in this round, so none comes twice before all were shown.
//! Where the slideshow is (when the picture last changed, what this round has shown) is kept in
//! `~/.local/state/yggdrasil/wallpaper-slideshow`, so a restart neither starts the count again nor repeats pictures.

use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};

use rustix::time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec};

/// During a game the change is put off this long at a time.
pub const GAME_WAIT: i64 = 5 * 60;

/// How long a change waits for folders that do not answer (a network drive). It goes on without them then.
pub const FOLDERS_WAIT: i64 = 10;

/// Where the slideshow is: when the picture last changed (or the slideshow was started), and what this round has shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub last: i64,
    pub shown: Vec<PathBuf>,
}

impl Place {
    pub fn parse(text: &str) -> Place {
        let mut p = Place::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match (k.trim(), v.trim()) {
                ("last", v) => p.last = v.parse().unwrap_or(0),
                ("shown", v) if v.starts_with('/') => p.shown.push(PathBuf::from(v)),
                _ => {}
            }
        }
        p
    }

    pub fn to_text(&self) -> String {
        let mut t = format!("last = {}\n", self.last);
        for s in &self.shown {
            t.push_str(&format!("shown = {}\n", s.display()));
        }
        t
    }

    fn path() -> PathBuf {
        yggdrasil_conf::dirs::state().join("wallpaper-slideshow")
    }

    pub fn load() -> Place {
        std::fs::read_to_string(Self::path()).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self) {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, self.to_text()).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

/// When the next picture is due: `every` minutes after the last change.
pub fn due(last: i64, every: u32) -> i64 {
    last + i64::from(every) * 60
}

/// What the timer's firing at `now` means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fire {
    /// Put up the next picture.
    Change,
    /// Not yet (the clock was set back, or a game runs): wait until then.
    Wait(i64),
}

/// The timer fired at `now` for a picture due at `due`; `game` is whether a game runs.
pub fn on_fire(now: i64, due: i64, game: bool) -> Fire {
    if now < due {
        Fire::Wait(due)
    } else if game {
        Fire::Wait(now + GAME_WAIT)
    } else {
        Fire::Change
    }
}

/// The next picture from `pool`: one this round has not shown (nor the one showing), the `roll`th of those left. Once all were
/// shown a new round starts, which begins with the one showing counted as shown. None when there is no other picture to show.
/// Gives the picture and what the round has shown with it.
pub fn next(pool: &[PathBuf], shown: &[PathBuf], current: Option<&Path>, roll: u64) -> Option<(PathBuf, Vec<PathBuf>)> {
    let showing = |p: &PathBuf| current.is_some_and(|c| c == p.as_path());
    let mut seen: Vec<PathBuf> = shown.iter().filter(|p| pool.contains(p)).cloned().collect();
    let mut left: Vec<&PathBuf> = pool.iter().filter(|p| !seen.contains(p) && !showing(p)).collect();
    if left.is_empty() {
        seen.clear();
        left = pool.iter().filter(|p| !showing(p)).collect();
    }
    if left.is_empty() {
        return None;
    }
    let pick = left[(roll % left.len() as u64) as usize].clone();
    if let Some(c) = current.map(Path::to_path_buf).filter(|c| pool.contains(c) && !seen.contains(c)) {
        seen.push(c);
    }
    seen.push(pick.clone());
    Some((pick, seen))
}

/// A number that differs from one change to the next, for `next`'s pick (no random-number crate for one pick in minutes).
pub fn roll() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Realtime);
    (t.tv_nsec as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (t.tv_sec as u64) ^ u64::from(std::process::id())
}

/// Seconds since 1970.
pub fn now() -> i64 {
    rustix::time::clock_gettime(rustix::time::ClockId::Realtime).tv_sec
}

/// /proc, or the folder YGGDRASIL_PANEL_PROC names instead: the tests' stand-in, so a panel under test never looks at the
/// computer's own programs and drives.
pub fn proc_root() -> PathBuf {
    std::env::var_os("YGGDRASIL_PANEL_PROC").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/proc"))
}

/// The game that runs now, if one does (game time: Steam's game launcher, gamescope, Lutris, or a program named in
/// /etc/yggdrasil/gametime.conf).
pub fn game() -> Option<yggdrasil_gametime::Game> {
    let names = yggdrasil_gametime::game_names(&std::fs::read_to_string(yggdrasil_gametime::CONFIG).unwrap_or_default());
    yggdrasil_gametime::find_game(&proc_root(), &names, std::process::id())
}

/// Whether the program with this number is still there.
pub fn runs(pid: u32) -> bool {
    proc_root().join(pid.to_string()).exists()
}

/// Whether a game runs now.
pub fn game_running() -> bool {
    game().is_some()
}

/// The slideshow's one timer: fires once at the time it was set to, on the wall clock (after a suspend as soon as the computer
/// wakes; at once when the clock is set, so a new time is taken up).
pub struct Timer {
    fd: OwnedFd,
}

impl Timer {
    pub fn new() -> std::io::Result<Timer> {
        Ok(Timer { fd: rustix::time::timerfd_create(TimerfdClockId::Realtime, TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK)? })
    }

    /// A second handle to the timer, for the event loop to watch.
    pub fn poll_fd(&self) -> std::io::Result<OwnedFd> {
        self.fd.as_fd().try_clone_to_owned()
    }

    /// Fire once at `at` (seconds since 1970); a time already past fires at once.
    pub fn arm(&self, at: i64) {
        let spec = Itimerspec { it_interval: Timespec { tv_sec: 0, tv_nsec: 0 }, it_value: Timespec { tv_sec: at.max(1), tv_nsec: 0 } };
        let _ = rustix::time::timerfd_settime(&self.fd, TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET, &spec);
    }
}

/// Takes the timer's expiry, so it is not ready again until it is armed.
pub fn take(timer: &OwnedFd) {
    let _ = rustix::io::read(timer, &mut [0u8; 8]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pics(n: usize) -> Vec<PathBuf> {
        (0..n).map(|i| PathBuf::from(format!("/w/{i}.png"))).collect()
    }

    /// Every picture comes once before any comes again, whatever the rolls, and never the one showing twice in a row.
    #[test]
    fn no_picture_comes_twice_before_all_were_shown() {
        let pool = pics(5);
        for seed in [0u64, 1, 7, 12345, u64::MAX] {
            let mut current = pool[2].clone();
            let mut shown: Vec<PathBuf> = vec![];
            let mut order = vec![current.clone()];
            for i in 0..12u64 {
                let (pick, seen) = next(&pool, &shown, Some(&current), seed.wrapping_mul(31).wrapping_add(i * 17)).unwrap();
                assert_ne!(pick, current, "a change shows another picture");
                current = pick;
                shown = seen;
                order.push(current.clone());
            }
            // a round is the one showing as it starts and four changes: all five pictures, each once
            for round in [&order[0..5], &order[4..9], &order[8..13]] {
                let mut r = round.to_vec();
                r.sort();
                r.dedup();
                assert_eq!(r.len(), 5, "seed {seed}: {order:?}");
            }
        }
    }

    #[test]
    fn the_next_picture_is_picked_from_those_left() {
        let pool = pics(4);
        let (pick, seen) = next(&pool, &[pool[0].clone(), pool[1].clone()], Some(&pool[1]), 0).unwrap();
        assert!(pick == pool[2] || pick == pool[3]);
        assert_eq!(seen.len(), 3, "the round so far and the pick");
        // a picture shown that is no longer on offer (its folder was removed) does not count
        let (_, seen) = next(&pool, &[PathBuf::from("/gone.png")], None, 0).unwrap();
        assert_eq!(seen.len(), 1);
        // one picture only, and it is showing: nothing to change to; none at all: nothing either
        assert_eq!(next(&pool[..1], &[], Some(&pool[0]), 3), None);
        assert_eq!(next(&[], &[], None, 3), None);
        // the picture showing is not one of the pool's (chosen by hand from another folder): any of the pool may come
        assert!(next(&pool[..1], &[], Some(Path::new("/elsewhere.png")), 3).is_some());
    }

    /// The timing, against a made-up clock: due `every` minutes after the last change, put off during a game, and a timer that
    /// fired early (the clock was set back) waits for the time due.
    #[test]
    fn a_picture_changes_at_the_time_chosen_and_waits_during_a_game() {
        let last = 1_800_000_000;
        assert_eq!(due(last, 15), last + 900);
        assert_eq!(due(last, 1440), last + 86_400, "once a day");
        let at = due(last, 15);
        assert_eq!(on_fire(at, at, false), Fire::Change);
        assert_eq!(on_fire(at + 3600, at, false), Fire::Change, "after a sleep: at once");
        assert_eq!(on_fire(at - 60, at, false), Fire::Wait(at), "early: not yet");
        assert_eq!(on_fire(at, at, true), Fire::Wait(at + GAME_WAIT), "a game: a few minutes later");
        assert_eq!(on_fire(at + GAME_WAIT, at, false), Fire::Change, "the game is over");
    }

    #[test]
    fn the_place_round_trips() {
        let p = Place { last: 1_800_000_123, shown: pics(3) };
        assert_eq!(Place::parse(&p.to_text()), p);
        assert_eq!(Place::parse("last = x\nshown = relative.png\njunk\n"), Place::default());
    }

    /// The timer fires once at the time it is set to, and not again until it is set again.
    #[test]
    fn the_timer_fires_once_at_its_time() {
        let t = Timer::new().unwrap();
        let ready = |t: &Timer| {
            let mut fds = [rustix::event::PollFd::new(&t.fd, rustix::event::PollFlags::IN)];
            rustix::event::poll(&mut fds, Some(&rustix::time::Timespec { tv_sec: 0, tv_nsec: 0 })).unwrap_or(0) > 0
        };
        assert!(!ready(&t), "not armed: never");
        t.arm(now() + 3600);
        assert!(!ready(&t), "an hour from now: not yet");
        t.arm(now() - 5);
        assert!(ready(&t), "a time already past: at once");
        take(&t.fd);
        assert!(!ready(&t), "once");
    }
}
