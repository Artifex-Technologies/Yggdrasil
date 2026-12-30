//! The lock screen's clock wakes it on each full minute and at no other time: a timer on the wall clock (timerfd), as the panel's
//! (packages/panel/src/clock.rs). After a suspend it fires as soon as the computer wakes, and when the clock is set it fires at once.
//! Another time zone wakes it as well.

use std::os::fd::OwnedFd;

use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use rustix::io::Errno;
use rustix::time::{
    clock_gettime, timerfd_create, timerfd_settime, ClockId, Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec,
};

/// The first full minute after `now`, both in seconds since 1970.
fn next(now: i64) -> i64 {
    // (a clock that a test pretends, packages/daylight/src/screen.rs, tells no timer that it was set: each second then)
    #[cfg(debug_assertions)]
    if std::env::var_os("YGGDRASIL_TEST_TIME").is_some() {
        return now + 1;
    }
    (now.div_euclid(60) + 1) * 60
}

/// A timer that fires at the next full minute; the event loop watches it.
pub fn start() -> std::io::Result<OwnedFd> {
    let fd = timerfd_create(TimerfdClockId::Realtime, TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK)?;
    again(&fd)?;
    Ok(fd)
}

/// It fired: for the minute after this one.
pub fn again(fd: &OwnedFd) -> std::io::Result<()> {
    // (that it fired, or that the clock was set: ECANCELED. Setting it anew takes the first away as well)
    let _ = rustix::io::read(fd, &mut [0u8; 8]);
    let set = || {
        let at = Timespec { tv_sec: next(clock_gettime(ClockId::Realtime).tv_sec), tv_nsec: 0 };
        let when = Itimerspec { it_interval: Timespec { tv_sec: 0, tv_nsec: 0 }, it_value: at };
        timerfd_settime(fd, TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET, &when).map(drop)
    };
    // (the clock was set since the line above: the timer runs, for a minute of the old time)
    match set().or_else(|e| if e == Errno::CANCELED { set() } else { Err(e) }) {
        Err(e) if e != Errno::CANCELED => Err(e.into()),
        _ => Ok(()),
    }
}

/// Another time zone is a new /etc/localtime. That is no news for a timer, so /etc is watched, as the panel does.
pub fn zone() -> std::io::Result<OwnedFd> {
    let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    inotify::add_watch(&fd, "/etc", WatchFlags::CREATE | WatchFlags::MOVED_TO | WatchFlags::DELETE | WatchFlags::ONLYDIR)?;
    Ok(fd)
}

/// What `zone` had to say is read, whatever it was: the time is looked at anew.
pub fn zone_read(fd: &OwnedFd) {
    while rustix::io::read(fd, &mut [0u8; 4096]).is_ok_and(|n| n > 0) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read to its end, whatever was in it, so that the loop sleeps again.
    #[test]
    fn the_watch_for_the_time_zone_sleeps_once_read() {
        let fd = zone().unwrap();
        zone_read(&fd);
        assert_eq!(rustix::io::read(&fd, &mut [0u8; 4096]), Err(Errno::AGAIN));
    }

    #[test]
    fn it_fires_on_the_minute() {
        assert_eq!([0, 59, 60, 61, -1].map(next), [60, 60, 120, 120, 0]);
        let fd = start().unwrap();
        let set = rustix::time::timerfd_gettime(&fd).unwrap();
        assert!((0..=60).contains(&set.it_value.tv_sec) && set.it_interval.tv_sec == 0, "{set:?}");
    }
}
