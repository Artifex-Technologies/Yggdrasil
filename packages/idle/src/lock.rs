//! Locking the screen in Yggdrasil's own session: logind asks the session to lock (Super+L, `loginctl lock-session`, the idle timer,
//! or the compositor when the session is locked and its lock screen has gone, whoever had started that one) or the machine is
//! about to sleep, and this starts `yggdrasil-lock` (once; it exits when the right password is typed). In another desktop's session
//! that desktop's own lock screen answers those requests, so this stays out of it.
//!
//! A lock screen lives on when this program ends (its unit's drop-in, yggdrasil-idle-autostart.conf), and another program may
//! have one of its own, so the compositor is asked first (`locker`): while one is there none is started beside it, and a session
//! found locked without one as this program starts gets one at once.

use std::ffi::OsString;
use std::io::BufRead;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use yggdrasil_wm::LockState;

/// How often a locker that ends without the password is started again within `RESTARTS_IN`: one that cannot start does not loop.
/// The compositor asks logind for a lock screen while the session is locked without one, so it is tried again after that too,
/// once each time it asks.
const RESTARTS: usize = 5;
const RESTARTS_IN: Duration = Duration::from_secs(60);

/// A locker younger than this may not have asked for the lock yet; an older one that holds none hangs.
const STARTS_IN: Duration = Duration::from_secs(8);

/// Asks the compositor about the lock (None: no answer; what this program knows of its own lock screen then counts alone).
type Ask = dyn Fn() -> Option<LockState> + Send + Sync;

/// The lock screen this program runs: one at a time, watched by one thread for as long as it runs.
struct Locker {
    /// `yggdrasil-lock`, from the PATH (the tests' is a stand-in)
    program: OsString,
    /// the compositor (a test's stand-in in the tests)
    ask: Box<Ask>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    /// a thread watches it (`watch`)
    watched: bool,
    /// when it was started again, whoever asked for the lock: the limit counts them all
    restarts: Vec<Instant>,
}

struct Running {
    child: Child,
    since: Instant,
    /// it has reported that every screen shows only the lock (its "locked" line)
    locked: Arc<AtomicBool>,
}

impl Locker {
    fn new(program: impl Into<OsString>, ask: Box<Ask>) -> Arc<Locker> {
        Arc::new(Locker { program: program.into(), ask, state: Default::default() })
    }

    /// Lock now, unless a locker is there already: this program's own, or one the compositor knows of. One of its own that runs while
    /// the compositor knows of none hangs (the compositor ends the connection of one that does not answer): it is ended, and the
    /// thread that watches it starts another.
    fn lock_now(self: &Arc<Self>) {
        let mut s = self.state.lock().unwrap();
        let runs = s.running.as_mut().is_some_and(|r| matches!(r.child.try_wait(), Ok(None)));
        if let Some(r) = s.running.as_mut().filter(|_| runs) {
            if r.since.elapsed() > STARTS_IN && (self.ask)() == Some(LockState::Missing) {
                crate::log("the lock screen hangs: it is ended, and another one started");
                r.locked.store(false, Ordering::SeqCst);
                let _ = r.child.kill();
            }
            return;
        }
        if matches!((self.ask)(), Some(LockState::Waiting | LockState::Locked)) {
            return;
        }
        s.running = self.start();
        crate::log(if s.running.is_some() { "locked the screen" } else { "could not start yggdrasil-lock" });
        // the thread that watched one that has just ended watches this one
        if s.running.is_some() && !s.watched {
            s.watched = true;
            let me = self.clone();
            std::thread::spawn(move || me.watch());
        }
    }

    fn start(&self) -> Option<Running> {
        let mut child = Command::new(&self.program).stdin(Stdio::null()).stdout(Stdio::piped()).spawn().ok()?;
        let locked = Arc::new(AtomicBool::new(false));
        if let Some(out) = child.stdout.take() {
            let locked = locked.clone();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if line.trim() == "locked" {
                        locked.store(true, Ordering::SeqCst);
                    }
                }
            });
        }
        Some(Running { child, since: Instant::now(), locked })
    }

    /// The screens show only the lock: the running locker has reported it, or the compositor says so, whoever's the locker is.
    fn locked(&self) -> bool {
        let reported = self.state.lock().unwrap().running.as_ref().is_some_and(|r| r.locked.load(Ordering::SeqCst));
        reported || (self.ask)() == Some(LockState::Locked)
    }

    /// Locks, then waits (at most 3 s, inside logind's limit) until the locker reports the screen is locked, so the machine never
    /// sleeps, and wakes, with the desktop showing. The compositor confirms the lock once every screen that is on has shown it,
    /// after a second at most.
    fn lock_before_sleep(self: &Arc<Self>) {
        let until = Instant::now() + Duration::from_secs(3);
        self.lock_now();
        while !self.locked() {
            if Instant::now() >= until {
                crate::log("the lock screen did not confirm in time; letting the machine sleep anyway");
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Waits for the locker. It ends with 0 only after the right password; ending any other way (a crash) would leave the session
    /// locked with no lock screen to unlock it, so it is started again (the compositor lets a new locker take over from a dead
    /// one), `RESTARTS` times a minute at most.
    fn watch(&self) {
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let mut s = self.state.lock().unwrap();
            match s.running.as_mut().map(|r| r.child.try_wait()) {
                Some(Ok(None)) => continue,
                Some(Ok(Some(status))) if status.success() => s.running = None, // unlocked
                Some(_) => {
                    s.restarts.retain(|t| t.elapsed() < RESTARTS_IN);
                    if s.restarts.len() >= RESTARTS {
                        crate::log("the lock screen keeps ending without a password; not starting it again until asked");
                        s.running = None;
                    } else {
                        s.restarts.push(Instant::now());
                        std::thread::sleep(Duration::from_millis(300));
                        s.running = self.start();
                        crate::log(if s.running.is_some() {
                            "the lock screen ended without the password: started it again"
                        } else {
                            "could not start yggdrasil-lock again"
                        });
                    }
                }
                None => {}
            }
            if s.running.is_none() {
                s.watched = false;
                return;
            }
        }
    }
}

/// Asks logind to hold sleep back until we let go (a "delay" lock: logind waits at most InhibitDelayMaxSec, 5 s by default).
fn inhibit_sleep(mgr: &zbus::blocking::Proxy) -> Option<zbus::zvariant::OwnedFd> {
    mgr.call("Inhibit", &("sleep", "Yggdrasil", "Lock the screen before sleeping", "delay")).ok()
}

/// Listens for logind's Lock signal for this session and for the machine going to sleep. Runs on its own thread; returns at once.
pub fn spawn() {
    if !yggdrasil_conf::own_session() {
        return;
    }
    std::thread::spawn(|| {
        let ask = || yggdrasil_wm::Desk::detect()?.locker();
        let locker = Locker::new("yggdrasil-lock", Box::new(ask));
        // the lock screen of an earlier run went with it or after it: nobody can unlock the session before there is another
        if ask() == Some(LockState::Missing) {
            crate::log("lock: the session is locked and has no lock screen");
            locker.lock_now();
        }
        let Ok(sys) = zbus::blocking::Connection::system() else { return };
        let Ok(mgr) =
            zbus::blocking::Proxy::new(&sys, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager")
        else {
            return;
        };
        let id = std::env::var("XDG_SESSION_ID").unwrap_or_default();
        let session: Option<zbus::zvariant::OwnedObjectPath> = if id.is_empty() {
            mgr.call("GetSessionByPID", &(std::process::id(),)).ok()
        } else {
            mgr.call("GetSession", &(id.as_str(),)).ok()
        };
        // the machine is about to sleep: lock first, so it wakes up locked
        {
            let (sys2, locker) = (sys.clone(), locker.clone());
            std::thread::spawn(move || {
                let Ok(m) = zbus::blocking::Proxy::new(
                    &sys2,
                    "org.freedesktop.login1",
                    "/org/freedesktop/login1",
                    "org.freedesktop.login1.Manager",
                ) else {
                    return;
                };
                let Ok(sigs) = m.receive_signal("PrepareForSleep") else { return };
                let mut hold = inhibit_sleep(&m);
                if hold.is_none() {
                    crate::log("lock: logind would not hold sleep back; the screen may lock only after sleep starts");
                }
                for s in sigs {
                    if s.body().deserialize::<bool>().unwrap_or(false) {
                        locker.lock_before_sleep();
                        // the screens off before the session is frozen: a hibernation image takes a minute to write
                        crate::screens_for_sleep(false);
                        hold = None; // let go: now it may sleep
                    } else {
                        crate::screens_for_sleep(true); // woke up: the lock screen in view
                        if hold.is_none() {
                            hold = inhibit_sleep(&m); // hold the next sleep back too
                        }
                    }
                }
                drop(hold);
            });
        }
        let Some(path) = session else {
            crate::log("lock: cannot tell which login session this is; Super+L and the idle lock will not work");
            return;
        };
        let Ok(sess) = zbus::blocking::Proxy::new(&sys, "org.freedesktop.login1", path.as_str(), "org.freedesktop.login1.Session") else {
            return;
        };
        let Ok(sigs) = sess.receive_signal("Lock") else { return };
        crate::log("lock: Yggdrasil's own session, yggdrasil-lock answers lock requests");
        for _ in sigs {
            locker.lock_now();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A stand-in for yggdrasil-lock: a script that writes a line down each time it starts, then does `then`.
    struct StandIn {
        dir: PathBuf,
    }

    impl StandIn {
        fn new(name: &str, then: &str) -> StandIn {
            let dir = std::env::temp_dir().join(format!("ygg-idle-lock-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let starts = dir.join("starts");
            std::fs::write(dir.join("lock"), format!("#!/bin/sh\necho started >> '{}'\n{then}\n", starts.display())).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.join("lock"), std::fs::Permissions::from_mode(0o755)).unwrap();
            StandIn { dir }
        }

        fn locker(&self, ask: impl Fn() -> Option<LockState> + Send + Sync + 'static) -> Arc<Locker> {
            Locker::new(self.dir.join("lock"), Box::new(ask))
        }

        fn starts(&self) -> usize {
            std::fs::read_to_string(self.dir.join("starts")).unwrap_or_default().lines().count()
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn wait(what: &str, secs: u64, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !done() {
            assert!(Instant::now() < end, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// End the running stand-in as a crash does (a process of this test's own).
    fn crash(l: &Locker) {
        let mut s = l.state.lock().unwrap();
        let r = s.running.as_mut().unwrap();
        r.child.kill().unwrap();
        // ended, and not told to anyone yet
        while matches!(r.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Asked again and again (Super+L, the idle timer, the compositor), one locker runs: the living one, or a new one in place of
    /// one that has just died, with the one thread that watched that one (before, each start had a thread of its own, and each
    /// counted its own restarts).
    #[test]
    fn one_locker_and_one_thread_watching_it() {
        let stand_in = StandIn::new("one", "echo locked\nexec sleep 60");
        let l = stand_in.locker(|| None);
        l.lock_before_sleep();
        assert!(l.locked(), "it waited for the locker's word");
        for _ in 0..5 {
            l.lock_now();
        }
        assert_eq!(stand_in.starts(), 1, "none beside a living one");
        // it dies, and the lock is asked for before the watching thread has seen that
        for n in 2..5 {
            crash(&l);
            l.lock_now();
            wait("the new one's word", 5, || l.locked());
            assert_eq!(stand_in.starts(), n);
        }
        assert_eq!(Arc::strong_count(&l), 2, "this test and one watching thread");
        // unlocked: nothing is started again
        {
            let mut s = l.state.lock().unwrap();
            let r = s.running.as_mut().unwrap();
            r.child.kill().unwrap();
            r.child.wait().unwrap();
            // (the right password: the locker ends with 0)
            r.child = Command::new("true").spawn().unwrap();
        }
        wait("the watching thread ends", 5, || Arc::strong_count(&l) == 1);
        assert_eq!(stand_in.starts(), 4);
        assert!(!l.locked());
    }

    /// A lock screen the compositor knows of (one an earlier run of this program had started, or another program's) is the only
    /// one, and its word counts before a sleep as this program's own does. With none there, one is started.
    #[test]
    fn none_is_started_beside_a_lock_screen_of_somebody_elses() {
        let stand_in = StandIn::new("else", "echo locked\nexec sleep 60");
        let says = Arc::new(Mutex::new(LockState::Waiting));
        let l = stand_in.locker({
            let says = says.clone();
            move || Some(*says.lock().unwrap())
        });
        l.lock_now();
        assert!(!l.locked(), "not every screen has shown it");
        // the last screen shows it while the sleep waits
        let shown = std::thread::spawn({
            let says = says.clone();
            move || {
                std::thread::sleep(Duration::from_millis(300));
                *says.lock().unwrap() = LockState::Locked;
            }
        });
        l.lock_before_sleep();
        assert!(l.locked(), "it waited for the compositor's word");
        shown.join().unwrap();
        assert_eq!((stand_in.starts(), Arc::strong_count(&l)), (0, 1), "none was started, nor a thread to watch one");
        *says.lock().unwrap() = LockState::Missing;
        l.lock_before_sleep();
        assert!(l.locked(), "its own now");
        assert_eq!(stand_in.starts(), 1);
        l.state.lock().unwrap().running.as_mut().unwrap().child.kill().unwrap();
    }

    /// A locker that ends at once every time is started again five times in the minute; asked for again (the compositor does, less
    /// and less often), it is tried once each time, not five times more.
    #[test]
    fn a_locker_that_cannot_run_is_not_started_over_and_over() {
        let stand_in = StandIn::new("over", "exit 1");
        let l = stand_in.locker(|| None);
        l.lock_now();
        wait("it gives up", 20, || Arc::strong_count(&l) == 1);
        assert_eq!(stand_in.starts(), 1 + RESTARTS);
        for n in 1..=2 {
            l.lock_now();
            wait("it gives up again", 5, || Arc::strong_count(&l) == 1);
            assert_eq!(stand_in.starts(), 1 + RESTARTS + n, "tried once more");
        }
    }
}
