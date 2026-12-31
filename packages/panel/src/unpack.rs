//! One picture at a time is unpacked. A large one takes up to a gigabyte while it is looked at, and several threads read pictures: the
//! wallpaper's, one for each quick choice, the look that goes with it, and the notch's small pictures.
//!
//! Who has the turn keeps it as long as the points are there. A drive that does not answer holds nobody up, nor does a decoder that is
//! at one large picture for long: when nothing was heard of it for a few seconds the turn goes to the next, and then both are there.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long nothing may be heard of who has the turn before others go on.
const SILENT: Duration = Duration::from_secs(5);

struct Turns {
    /// Who has it: a number of its own.
    who: Option<u64>,
    last: u64,
    /// When something was heard of that one: it got its turn, read a piece of its file, or drew a piece of its picture.
    heard: Option<Instant>,
}

static TURNS: Mutex<Turns> = Mutex::new(Turns { who: None, last: 0, heard: None });
static FREE: Condvar = Condvar::new();

fn turns() -> MutexGuard<'static, Turns> {
    TURNS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The right to have a picture unpacked, until it is dropped.
pub struct Turn(u64);

impl Turn {
    /// Waits for it; None when `stop` says that the picture is not wanted any more.
    pub fn wait(stop: &dyn Fn() -> bool) -> Option<Turn> {
        let mut now = turns();
        loop {
            if stop() {
                return None;
            }
            if now.who.is_none() || now.heard.is_some_and(|at| at.elapsed() > SILENT) {
                now.last += 1;
                (now.who, now.heard) = (Some(now.last), Some(Instant::now()));
                return Some(Turn(now.last));
            }
            // (nobody tells of a wish that is over, or of a silence)
            now = FREE.wait_timeout(now, Duration::from_millis(100)).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// `read` waits for a file.
    pub fn reads<T>(&self, read: impl FnOnce() -> T) -> T {
        self.heard();
        let read = read();
        self.heard();
        read
    }

    /// It is still at work.
    pub fn heard(&self) {
        let mut now = turns();
        if now.who == Some(self.0) {
            now.heard = Some(Instant::now());
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut now = turns();
        if now.who == Some(self.0) {
            now.who = None;
            FREE.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    /// (the only test of it: all share the one turn)
    #[test]
    fn one_at_a_time_and_a_dead_drive_holds_nobody_up() {
        let (tell, told) = channel();
        let first = Turn::wait(&|| false).unwrap();
        let next = std::thread::spawn(move || {
            let turn = Turn::wait(&|| false).unwrap();
            tell.send(()).unwrap();
            turn
        });
        assert!(told.recv_timeout(Duration::from_millis(300)).is_err(), "two at a time");
        assert!(Turn::wait(&|| true).is_none(), "who is not wanted any more does not wait");
        drop(first);
        told.recv_timeout(Duration::from_secs(20)).unwrap();
        let second = next.join().unwrap();
        // it waits for its file, and that never comes
        let (go_on, going) = channel::<()>();
        let stuck = std::thread::spawn(move || {
            let _ = second.reads(|| going.recv());
            second
        });
        let start = Instant::now();
        let third = Turn::wait(&|| false).unwrap();
        assert!(start.elapsed() > Duration::from_secs(1), "it had its time");
        // the file comes after all: the turn is somebody else's by now, and stays so
        go_on.send(()).unwrap();
        drop(stuck.join().unwrap());
        assert_eq!(turns().who, Some(third.0));
    }
}
