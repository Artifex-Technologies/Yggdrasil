//! The panel's settings and the dock's list are written on a thread of their own, one save after the other in the order they were
//! made: a save goes to the disk and waits for another program's, a sixth of a second at times, and the bar would stand still.
//!
//! The panel does not end before the saves that wait are done: at the end of its loop the `Saver` is dropped, and a SIGTERM (the
//! session ends, the unit is stopped or started again) goes to this thread, which writes what waits and lets the panel die of the
//! signal then, also while the panel's own loop hangs.
//!
//! The kept notifications change often and are long (`Later`): what changes within a second of the first change is one write. Only
//! while one waits does the thread sleep with an end; a flush and both ends of the panel write it at once.

use std::collections::VecDeque;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::event::{eventfd, poll, EventfdFlags, PollFd, PollFlags, Timespec};

type Job = Box<dyn FnOnce() + Send>;
type Write = Box<dyn FnOnce() -> Result<(), String> + Send>;

/// How long after the first change what changes often is written: as much as a crash can lose of it.
const SOON: Duration = Duration::from_secs(1);

/// A write that waits for more changes.
struct Waiting {
    due: Instant,
    what: &'static str,
    write: Write,
    /// Who wants to hear whether it is written.
    tell: Vec<Sender<bool>>,
}

struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    later: Mutex<Option<Waiting>>,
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
        while self.sleep() {
            let end = TERM.load(Ordering::Acquire);
            if end || self.rest() == Some(Duration::ZERO) {
                self.hurry();
            }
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

    /// How long until the write that waits is due. None: none waits, and nothing but a wake ends the sleep.
    fn rest(&self) -> Option<Duration> {
        self.later.lock().unwrap().as_ref().map(|w| w.due.saturating_duration_since(Instant::now()))
    }

    /// Until something wakes the thread or what waits is due; false when it can sleep no more.
    fn sleep(&self) -> bool {
        let rest = self.rest().and_then(|d| Timespec::try_from(d).ok());
        match poll(&mut [PollFd::new(&self.wake, PollFlags::IN)], rest.as_ref()) {
            Ok(0) | Err(rustix::io::Errno::INTR) => true,
            Ok(_) => !matches!(rustix::io::read(&self.wake, &mut [0; 8]), Err(e) if e != rustix::io::Errno::INTR),
            Err(_) => false,
        }
    }

    /// What waits for more changes waits no longer: it is the last of the saves now. (Under the lock: a flush at the same time would
    /// find it in neither place, and the panel would end without it.)
    fn hurry(&self) {
        let mut later = self.later.lock().unwrap();
        if let Some(w) = later.take() {
            self.push(w.what, w.write, w.tell);
        }
    }

    /// An error is said in the panel's log.
    fn push(&self, what: &'static str, write: Write, tell: Vec<Sender<bool>>) {
        self.open.fetch_add(1, Ordering::AcqRel);
        self.jobs.lock().unwrap().push_back(Box::new(move || {
            let done = write();
            tell.iter().for_each(|t| _ = t.send(done.is_ok()));
            if let Err(e) = done {
                eprintln!("yggdrasil-panel: {what} not saved: {e}");
            }
        }));
    }

    fn wake(&self) {
        let _ = rustix::io::write(&self.wake, &ONE.to_ne_bytes());
    }
}

impl Saver {
    /// Starts the thread; it calls `done` after each save.
    pub fn start(done: impl Fn() + Send + 'static) -> Saver {
        let wake = eventfd(0, EventfdFlags::CLOEXEC).expect("an eventfd");
        let queue = Arc::new(Queue { jobs: Default::default(), later: Default::default(), open: AtomicUsize::new(0), wake });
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
        self.queue.push(what, Box::new(job), vec![]);
        self.queue.wake();
    }

    /// For the one file that changes often.
    pub fn later(&self) -> Later {
        Later(self.queue.clone())
    }

    /// Waits until everything that was given is written, what waits for more changes too.
    pub fn flush(&self) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.queue.hurry();
        self.save("", move || tx.send(()).map_err(|e| e.to_string()));
        let _ = rx.recv();
    }

    /// Whether a save is not done yet. Until then the files hold less than the panel knows.
    pub fn open(&self) -> bool {
        self.queue.open.load(Ordering::Acquire) > 0
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Saves the file that changes often: changes that come close together are one write.
pub struct Later(Arc<Queue>);

impl Later {
    /// Writes the file within `SOON`, by the last `write` given until then. `tell` hears whether it is written.
    pub fn save(&self, what: &'static str, tell: Option<Sender<bool>>, write: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let mut later = self.0.later.lock().unwrap();
        let first = later.is_none();
        let soon = || crate::notify::tests_ms("YGGDRASIL_PANEL_SAVE_MS").unwrap_or(SOON);
        let (due, mut all) = later.take().map_or_else(|| (Instant::now() + soon(), vec![]), |w| (w.due, w.tell));
        all.extend(tell);
        *later = Some(Waiting { due, what, write: Box::new(write), tell: all });
        drop(later);
        // (the thread sleeps until it is due already when one waited before)
        if first {
            self.0.wake();
        }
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

    /// Changes that come close together are one write, the last of them, and everybody who asked hears of it. It comes by itself;
    /// while nothing waits, the thread sleeps without an end.
    #[test]
    fn changes_close_together_are_one_write() {
        let (wrote, writes) = std::sync::mpsc::channel();
        let s = Saver::start(|| {});
        let later = s.later();
        assert_eq!(s.queue.rest(), None, "nothing waits");
        // (held up, so that a slow computer makes no second write of it)
        let (go, wait) = std::sync::mpsc::channel::<()>();
        s.save("the first was", move || wait.recv().map_err(|e| e.to_string()));
        let (tell, told) = std::sync::mpsc::channel();
        for i in 0..20 {
            let wrote = wrote.clone();
            later.save("the list was", (i % 10 == 0).then(|| tell.clone()), move || wrote.send(i).map_err(|e| e.to_string()));
        }
        assert!(s.queue.rest().is_some_and(|r| r <= SOON));
        go.send(()).unwrap();
        assert_eq!(writes.recv_timeout(Duration::from_secs(20)), Ok(19), "by itself, the last one");
        assert_eq!((told.recv(), told.recv()), (Ok(true), Ok(true)));
        assert_eq!(s.queue.rest(), None, "no end to the sleep again");
        later.save("the list was", Some(tell), || Err("on purpose".into()));
        s.flush();
        assert_eq!(told.try_recv(), Ok(false), "a flush does not wait for more");
        assert!(writes.try_recv().is_err(), "each once");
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
            s.later().save("the list was", None, slow(f, "the one that waits for more"));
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
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\ntwo\nthe one that waits for more\n");
        std::fs::remove_file(&f).unwrap();
    }
}
