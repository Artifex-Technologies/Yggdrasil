//! The bar's clock wakes the panel once a minute, on the minute, and once a second only while something shows seconds (the
//! calendar, Fylgja, a countdown); and at a moment of Focus (the notification centre's Do not disturb for a while: its end, and
//! while the centre shows its countdown, the countdown's next minute), which needs no timer of its own. It is a timer on the wall clock (timerfd, CLOCK_REALTIME, an absolute time): after a suspend
//! it fires as soon as the computer wakes, and when the clock is set (NTP, Settings) it fires at once (CANCEL_ON_SET), so the
//! bar never shows a stale time. A new time zone (/etc/localtime replaced) is noticed through a watch on /etc.
//!
//! The time shown is read from the timer's own clock (`now`), once a tick, and the timer is armed for the first minute (or
//! second) after the time shown (`next_wake`), each time from the wall clock, so it neither drifts nor skips a minute. time(2) is
//! not used: it reads the kernel's coarse copy of the clock, which moves once a kernel tick, so read just after the timer fired
//! on a whole minute it still gave the second before (on every one of a dozen tries): the bar kept the old minute, and the timer
//! was armed for the next one, a minute late (YGG-489).

use std::os::fd::{AsFd, OwnedFd};

use yggdrasil_conf::dates;

use rustix::time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec};

pub struct Clock {
    fd: OwnedFd,
}

/// The wall clock now, in seconds since 1970: CLOCK_REALTIME itself, the clock the timer runs on, so read after the timer fired
/// it is never before the moment it fired for.
pub fn now() -> i64 {
    rustix::time::clock_gettime(rustix::time::ClockId::Realtime).tv_sec
}

/// The next whole minute (or second) after `shown`, the second the time on screen was read at.
pub fn next_tick(shown: i64, per_second: bool) -> i64 {
    let step = if per_second { 1 } else { 60 };
    (shown.div_euclid(step) + 1) * step
}

/// When the clock fires next: the first whole minute (or second) after the time on screen, or `also` when that comes first. One
/// that has passed fires at once: a time read just before a minute and armed just after it still turns at that minute.
pub fn next_wake(shown: i64, per_second: bool, also: Option<i64>) -> i64 {
    let tick = next_tick(shown, per_second);
    also.map_or(tick, |a| a.min(tick))
}

/// What the clock shows at one moment, all from the one reading: the bar's time, the calendar's time with seconds, the date, and
/// today as (year, month, day).
#[derive(Debug, PartialEq)]
pub struct Shown {
    pub clock: String,
    pub secs: String,
    pub date: String,
    pub today: (i32, u32, u32),
}

impl Shown {
    /// At `t` (seconds since 1970), in the time zone as it is now: 24 hours ("16:41", "16:41:23") or 12 with AM/PM, and the date
    /// with the day of the week, as the region writes it ("Sat Dec 19" or "Sat 19 Dec").
    pub fn at(t: i64, h24: bool) -> Shown {
        Shown::of(&local(t), h24, dates::bar())
    }

    fn of(tm: &libc::tm, h24: bool, date: &str) -> Shown {
        Shown {
            clock: strftime(tm, if h24 { c"%H:%M" } else { c"%-I:%M %p" }),
            secs: strftime(tm, if h24 { c"%H:%M:%S" } else { c"%-I:%M %p" }),
            date: strftime(tm, &std::ffi::CString::new(date).unwrap_or_default()),
            today: (tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32),
        }
    }
}

/// `t` (seconds since 1970) in the local time zone.
fn local(t: i64) -> libc::tm {
    unsafe extern "C" {
        fn tzset();
    }
    let t = t as libc::time_t;
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        // tzset: glibc keeps the zone it first read; this notices a new /etc/localtime (the time zone changed)
        tzset();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}

/// `t` on the wall clock here: the day, and the minute of it.
pub fn local_minute(t: i64) -> ((i32, u32, u32), u32) {
    let tm = local(t);
    ((tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32), (tm.tm_hour * 60 + tm.tm_min) as u32)
}

/// When the wall clock here shows this minute of this day, in seconds since 1970. A time that the clocks skip in spring is the one
/// as much later; of the two when they go back, either.
pub fn at((y, m, d): (i32, u32, u32), minute: u32) -> i64 {
    // SAFETY: tm is plain numbers, all of them set or zero; mktime reads and corrects them
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        (tm.tm_year, tm.tm_mon, tm.tm_mday) = (y - 1900, m as i32 - 1, d as i32);
        (tm.tm_hour, tm.tm_min, tm.tm_isdst) = (minute as i32 / 60, minute as i32 % 60, -1);
        libc::mktime(&mut tm) as i64
    }
}

fn strftime(tm: &libc::tm, fmt: &std::ffi::CStr) -> String {
    let mut buf = [0u8; 64];
    let n = unsafe { libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), fmt.as_ptr(), tm) };
    String::from_utf8_lossy(&buf[..n]).to_string()
}

impl Clock {
    pub fn new() -> std::io::Result<Clock> {
        let fd = rustix::time::timerfd_create(TimerfdClockId::Realtime, TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK)?;
        Ok(Clock { fd })
    }

    /// A second handle to the timer, for the event loop to watch.
    pub fn poll_fd(&self) -> std::io::Result<OwnedFd> {
        self.fd.as_fd().try_clone_to_owned()
    }

    /// Fire once at `at` (seconds since 1970, on the wall clock; at once when it has passed), or as soon as the clock is set.
    pub fn arm(&self, at: i64) {
        let spec = Itimerspec { it_interval: Timespec { tv_sec: 0, tv_nsec: 0 }, it_value: Timespec { tv_sec: at, tv_nsec: 0 } };
        let _ = rustix::time::timerfd_settime(&self.fd, TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET, &spec);
    }

    /// Takes the expiry (or the news that the clock was set: ECANCELED), so the timer is not ready again until it is armed.
    pub fn read(&self) {
        let mut buf = [0u8; 8];
        let _ = rustix::io::read(&self.fd, &mut buf);
    }
}

/// A watch on /etc for the time zone being replaced (timedatectl swaps the /etc/localtime link). Only the folder's own entries
/// changing wakes it, which at idle never happens.
pub fn zone_watch() -> std::io::Result<OwnedFd> {
    zone_watch_in(std::path::Path::new("/etc"))
}

fn zone_watch_in(etc: &std::path::Path) -> std::io::Result<OwnedFd> {
    use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
    let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    inotify::add_watch(&fd, etc, WatchFlags::CREATE | WatchFlags::MOVED_TO | WatchFlags::DELETE | WatchFlags::ONLYDIR)?;
    Ok(fd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_land_on_the_minute_or_the_second() {
        // 23 s past a minute
        let t = 1_794_501_683;
        assert_eq!(next_tick(t, false), 1_794_501_720, "the next whole minute");
        assert_eq!(next_tick(t, true), t + 1, "the next whole second");
        assert_eq!(next_tick(1_794_501_720, false), 1_794_501_780, "on the minute: the one after");
        // Focus's end (or its countdown's next minute) before the next minute: then; after it: the minute first
        assert_eq!(next_wake(t, false, Some(t + 10)), t + 10);
        assert_eq!(next_wake(t, false, Some(t + 3600)), 1_794_501_720);
        assert_eq!(next_wake(t, true, Some(t + 10)), t + 1, "seconds shown: each second still");
        assert_eq!(next_wake(t, false, Some(t - 5)), t - 5, "an end passed: at once");
        assert_eq!(next_wake(t, false, None), 1_794_501_720);
    }

    /// The finding's case: the time on screen was read a second before the minute (time(2) lagging the timer, or a reading taken
    /// just before the minute and the timer armed just after it). The timer is armed for that minute, which has passed, so it
    /// fires at once and the bar turns; armed from the time of arming instead, it waited for the minute after, a minute late.
    #[test]
    fn a_time_read_just_before_the_minute_still_turns_at_it() {
        let minute = 1_794_501_720;
        assert_eq!(next_wake(minute - 1, false, None), minute, "the minute the time on screen has not reached");
        assert_eq!(next_wake(minute - 1, true, None), minute);
        assert_eq!(next_wake(minute, false, None), minute + 60, "shown at the minute: the one after");
    }

    /// A day of minutes, each woken and read up to two seconds late (a busy computer): every wake is the minute after the last,
    /// so nothing drifts or is skipped. After a suspend or the clock set back: the first whole minute after the time read then.
    #[test]
    fn the_minutes_never_drift_or_skip() {
        let start = 1_794_501_720;
        let mut at = next_wake(start - 37, false, None);
        assert_eq!(at, start);
        for i in 1..=1440 {
            let next = next_wake(at + i % 3, false, None);
            assert_eq!(next, at + 60, "the minute after the last one, however late the last was read");
            at = next;
        }
        assert_eq!(at, start + 1440 * 60, "a day later, still on the minute");
        assert_eq!(next_wake(at + 3 * 3600 + 17, false, None), at + 3 * 3600 + 60, "after three hours' suspend");
        assert_eq!(next_wake(at - 3600 + 5, false, None), at - 3600 + 60, "the clock set an hour back");
        // and every second while seconds are shown
        let mut at = next_wake(start + 5, true, None);
        for _ in 0..120 {
            let next = next_wake(at, true, None);
            assert_eq!(next, at + 1);
            at = next;
        }
    }

    /// The bar's text turns at the whole minute and holds through it.
    #[test]
    fn the_text_shown_turns_on_the_minute() {
        let minute = 1_794_501_720;
        for h24 in [true, false] {
            let at = Shown::at(minute, h24);
            assert_ne!(at.clock, Shown::at(minute - 1, h24).clock, "a new minute at the minute");
            assert_eq!(at.clock, Shown::at(minute + 59, h24).clock, "the same through it");
            assert_ne!(at.clock, Shown::at(minute + 60, h24).clock);
        }
        let s = Shown::at(minute + 23, true);
        assert_eq!(s.secs.len(), 8, "hh:mm:ss: {}", s.secs);
        assert!(s.secs.starts_with(&s.clock) && s.secs.ends_with(":23"), "{} {}", s.clock, s.secs);
        assert!(!s.date.is_empty());
    }

    /// The bar writes the date as the region does.
    #[test]
    fn the_date_has_the_month_first_or_the_day() {
        // (noon in most places: the same day)
        let tm = local(1_798_804_800);
        let date = |pattern| Shown::of(&tm, true, pattern).date;
        assert_eq!((date("%a %b %-d"), date("%a %-d %b")), ("Fri Jan 1".into(), "Fri 1 Jan".into()));
        assert_eq!(Shown::at(1_798_804_800, true).date, if dates::month_first() { "Fri Jan 1" } else { "Fri 1 Jan" });
    }

    /// The timer, armed for the next second and read with `now` as the bar reads it: it fires on the second, and the time read
    /// then is that second, not the one before (time(2) gave the one before on every try, which kept the bar a minute behind).
    #[test]
    fn the_timer_fires_on_the_second_and_the_time_read_is_that_second() {
        let c = Clock::new().unwrap();
        let mut pfd = [rustix::event::PollFd::new(&c.fd, rustix::event::PollFlags::IN)];
        for _ in 0..3 {
            let at = next_wake(now(), true, None);
            c.arm(at);
            let start = std::time::Instant::now();
            let n = rustix::event::poll(&mut pfd, Some(&Timespec { tv_sec: 2, tv_nsec: 0 })).unwrap();
            assert_eq!(n, 1, "it fired");
            assert!(start.elapsed() <= std::time::Duration::from_millis(1100));
            let read = now();
            let precise = rustix::time::clock_gettime(rustix::time::ClockId::Realtime);
            assert!(precise.tv_nsec < 100_000_000, "on a whole second ({} ns past it)", precise.tv_nsec);
            assert!(read >= at, "the time read after it fired ({read}) is the second it fired for ({at})");
            c.read();
            let n = rustix::event::poll(&mut pfd, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })).unwrap();
            assert_eq!(n, 0, "read: not ready again until armed");
        }
        // a minute that passed before it was armed (the time on screen read just before it): at once
        c.arm(next_wake(now() - 60, false, None));
        let n = rustix::event::poll(&mut pfd, Some(&Timespec { tv_sec: 0, tv_nsec: 200_000_000 })).unwrap();
        assert_eq!(n, 1, "a moment passed fires at once");
        c.read();
    }

    #[test]
    fn a_new_time_zone_is_noticed_and_a_file_written_in_place_is_not() {
        use rustix::fs::inotify::Reader;
        let etc = std::env::temp_dir().join(format!("ygg-clock-etc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&etc);
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::write(etc.join("hostname"), "a\n").unwrap();
        let fd = zone_watch_in(&etc).unwrap();
        let names = |fd: &OwnedFd| {
            let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 1024];
            let mut r = Reader::new(fd, &mut buf);
            let mut v = vec![];
            while let Ok(e) = r.next() {
                v.extend(e.file_name().map(|n| n.to_string_lossy().into_owned()));
            }
            v
        };
        std::fs::write(etc.join("hostname"), "b\n").unwrap();
        assert!(names(&fd).is_empty(), "a file written in place wakes nothing");
        // as timedatectl does: a new link beside, renamed over /etc/localtime
        std::os::unix::fs::symlink("/usr/share/zoneinfo/Europe/Paris", etc.join(".localtime.tmp")).unwrap();
        std::fs::rename(etc.join(".localtime.tmp"), etc.join("localtime")).unwrap();
        assert!(names(&fd).contains(&"localtime".to_string()));
        let _ = std::fs::remove_dir_all(&etc);
    }
}
