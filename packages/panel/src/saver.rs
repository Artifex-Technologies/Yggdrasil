//! The panel's settings and the dock's list are written on a thread of their own, one save after the other in the order they were
//! made: a save goes to the disk and waits for another program's, a sixth of a second at times, and the bar would stand still.
//!
//! The panel does not end before the saves that wait are done: at the end of its loop the `Saver` is dropped, and a SIGTERM (the
//! session ends, the unit is stopped or started again) goes to this thread, which writes what waits and lets the panel die of the
//! signal then, also while the panel's own loop hangs.

use std::collections::VecDeque;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rustix::event::{eventfd, EventfdFlags};

type Job = Box<dyn FnOnce() + Send>;

struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    /// The saves that are not on the disk yet, the one being written among them.
    open: AtomicUsize,
    /// Written to when there is a save, and by SIGTERM (which can take no lock): the thread sleeps on it.
    wake: OwnedFd,
}

pub struct Saver {
    queue: Arc<Queue>,
    /// The files that changed while saves were open, to be read once the last one is done.
    pub changed: Vec<String>,
}

/// For the signal's handler: the queue's `wake`, and that a signal came.
static WAKE: AtomicI32 = AtomicI32::new(-1);
static TERM: AtomicBool = AtomicBool::new(false);
static ONE: u64 = 1;

extern "C" fn terminated(_: libc::c_int) {
    TERM.store(true, Ordering::Release);
    // SAFETY: write is async-signal-safe; errno is put back for the code that was interrupted
    unsafe {
        let errno = *libc::__errno_location();
        libc::write(WAKE.load(Ordering::Acquire), (&raw const ONE).cast(), 8);
        *libc::__errno_location() = errno;
    }
}

impl Queue {
    /// Sleeps until there is something, does it, and sleeps again.
    fn work(&self, done: impl Fn()) {
        let mut n = [0; 8];
        while !matches!(rustix::io::read(&self.wake, &mut n), Err(e) if e != rustix::io::Errno::INTR) {
            let end = TERM.load(Ordering::Acquire);
            while let Some(job) = self.next() {
                job();
                self.open.fetch_sub(1, Ordering::AcqRel);
                done();
            }
            if end {
                // SAFETY: the signal's usual effect again, and then the signal: the panel ends as it did without the handler
                unsafe {
                    libc::signal(libc::SIGTERM, libc::SIG_DFL);
                    libc::raise(libc::SIGTERM);
                }
            }
        }
    }

    fn next(&self) -> Option<Job> {
        self.jobs.lock().unwrap().pop_front()
    }
}

impl Saver {
    /// Starts the thread; it calls `done` after each save.
    pub fn start(done: impl Fn() + Send + 'static) -> Saver {
        let wake = eventfd(0, EventfdFlags::CLOEXEC).expect("an eventfd");
        let queue = Arc::new(Queue { jobs: Default::default(), open: AtomicUsize::new(0), wake });
        let q = queue.clone();
        std::thread::spawn(move || q.work(done));
        Saver { queue, changed: vec![] }
    }

    /// From now on a SIGTERM ends the panel after the saves that wait. (A program started by the panel does not inherit this.)
    pub fn before_a_signal_ends_us(&self) {
        WAKE.store(self.queue.wake.as_raw_fd(), Ordering::Release);
        // SAFETY: the handler only does what a handler may; system calls it interrupts go on (SA_RESTART)
        unsafe {
            let mut a: libc::sigaction = std::mem::zeroed();
            a.sa_sigaction = terminated as extern "C" fn(libc::c_int) as usize;
            a.sa_flags = libc::SA_RESTART;
            libc::sigaction(libc::SIGTERM, &a, std::ptr::null_mut());
        }
    }

    /// Writes `what` after all that was given before. An error is said in the panel's log.
    pub fn save(&self, what: &'static str, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.queue.open.fetch_add(1, Ordering::AcqRel);
        self.queue.jobs.lock().unwrap().push_back(Box::new(move || {
            if let Err(e) = job() {
                eprintln!("yggdrasil-panel: {what} not saved: {e}");
            }
        }));
        let _ = rustix::io::write(&self.queue.wake, &ONE.to_ne_bytes());
    }

    /// Whether a save is not done yet. Until then the files hold less than the panel knows.
    pub fn open(&self) -> bool {
        self.queue.open.load(Ordering::Acquire) > 0
    }
}

/// Waits until everything that was given is written.
impl Drop for Saver {
    fn drop(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.save("", move || tx.send(()).map_err(|e| e.to_string()));
        let _ = rx.recv();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Duration;

    /// A save that takes a while, as on a slow disk, and adds a line.
    fn slow(f: &Path, line: &'static str) -> impl FnOnce() -> Result<(), String> + Send + 'static {
        let f = f.to_path_buf();
        move || {
            std::thread::sleep(Duration::from_millis(100));
            let old = std::fs::read_to_string(&f).unwrap_or_default();
            std::fs::write(&f, old + line + "\n").map_err(|e| e.to_string())
        }
    }

    /// The giver does not wait, the saves are done in order, also after one that failed, and the last one is there when the panel
    /// goes on to its end.
    #[test]
    fn saves_are_done_in_order_and_the_last_one_before_the_end() {
        let f = std::env::temp_dir().join(format!("ygg-panel-saver-{}", std::process::id()));
        let _ = std::fs::remove_file(&f);
        let (tx, rx) = std::sync::mpsc::channel();
        let s = Saver::start(move || {
            let _ = tx.send(());
        });
        assert!(!s.open());
        let (go, wait) = std::sync::mpsc::channel::<()>();
        s.save("the first was", move || wait.recv().map_err(|e| e.to_string()));
        s.save("the second was", slow(&f, "one"));
        s.save("this one was", || Err("on purpose".into()));
        s.save("the last was", slow(&f, "two"));
        assert!(s.open() && !f.exists(), "none is done, and here it went on");
        go.send(()).unwrap();
        drop(s);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\ntwo\n");
        assert!(rx.iter().take(4).count() == 4, "told of each");
        std::fs::remove_file(&f).unwrap();
    }

    /// A SIGTERM right after two saves were given, while the main thread hangs: both are written, then the signal ends the
    /// program as it always did. (The program is this test in a process of its own.)
    #[test]
    fn a_sigterm_waits_for_the_saves_and_for_nothing_else() {
        const CHILD: &str = "YGG_PANEL_SAVER_TERM";
        if let Some(f) = std::env::var_os(CHILD) {
            let f = Path::new(&f);
            let s = Saver::start(|| {});
            s.before_a_signal_ends_us();
            s.save("the first was", slow(f, "one"));
            s.save("the last was", slow(f, "two"));
            // SAFETY: a signal to this process
            unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
            std::thread::sleep(Duration::from_secs(60));
            std::process::exit(3);
        }
        let f = std::env::temp_dir().join(format!("ygg-panel-term-{}", std::process::id()));
        let _ = std::fs::remove_file(&f);
        let ended = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "saver::tests::a_sigterm_waits_for_the_saves_and_for_nothing_else"])
            .env(CHILD, &f)
            .output()
            .unwrap();
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&ended.status), Some(libc::SIGTERM), "{ended:?}");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\ntwo\n");
        std::fs::remove_file(&f).unwrap();
    }
}
