//! What the panel asks the compositor and tells it to do, off the thread that draws: one that is busy may take seconds to answer. The
//! thread that hears what the compositor says by itself (status.rs) asks as well, one thing after the other, for a compositor that
//! does not answer says nothing either. The bar goes on with what it knew, and what the answer changes is done when it comes.

use std::os::fd::{BorrowedFd, OwnedFd};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::event::{eventfd, poll, EventfdFlags, PollFd, PollFlags, Timespec};

/// How long an answer may take: nothing waits for it.
pub const PATIENCE: Duration = Duration::from_secs(60);

type Job = Box<dyn FnOnce() + Send>;
/// What an answer does, on the thread that draws.
pub type Then<S> = Box<dyn FnOnce(&mut S) + Send>;

/// The side that asks. `S`: what an answer is given to.
pub struct Asks<S> {
    jobs: Sender<Job>,
    wake: Arc<OwnedFd>,
    answers: calloop::channel::Sender<Then<S>>,
}

/// The thread's side.
pub struct Asked {
    jobs: Receiver<Job>,
    wake: Arc<OwnedFd>,
}

pub fn pair<S>(answers: calloop::channel::Sender<Then<S>>) -> (Asks<S>, Asked) {
    let (tx, jobs) = channel();
    let wake = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).expect("an eventfd"));
    (Asks { jobs: tx, wake: wake.clone(), answers }, Asked { jobs, wake })
}

impl<S: 'static> Asks<S> {
    /// Has `question` asked, and `then` done with its answer.
    pub fn ask<A: Send + 'static>(&self, question: impl FnOnce() -> A + Send + 'static, then: impl FnOnce(&mut S, A) + Send + 'static) {
        let answers = self.answers.clone();
        self.tell(move || {
            let answer = question();
            let _ = answers.send(Box::new(move |s| then(s, answer)));
        });
    }

    /// Has the compositor told something, after all that was asked before.
    pub fn tell(&self, what: impl FnOnce() + Send + 'static) {
        if self.jobs.send(Box::new(what)).is_ok() {
            let _ = rustix::io::write(&self.wake, &1u64.to_ne_bytes());
        }
    }
}

impl Asked {
    /// Asks what there is to ask until `heard` can be read (true) or the time is over (false; None: it never is).
    pub fn until(&self, heard: Option<BorrowedFd>, time: Option<Duration>) -> bool {
        let end = time.map(|t| Instant::now() + t);
        loop {
            self.jobs.try_iter().for_each(|job| job());
            let left = end.map(|e| e.saturating_duration_since(Instant::now()));
            let mut fds = vec![PollFd::new(&self.wake, PollFlags::IN)];
            fds.extend(heard.as_ref().map(|h| PollFd::new(h, PollFlags::IN)));
            let _ = poll(&mut fds, left.and_then(|l| Timespec::try_from(l).ok()).as_ref());
            // (an end or an error of it is read as well)
            if fds.get(1).is_some_and(|f| !f.revents().is_empty()) {
                return true;
            }
            if left.is_some_and(|l| l.is_zero()) {
                return false;
            }
            let _ = rustix::io::read(&self.wake, &mut [0; 8]);
        }
    }
}

/// A question that comes up again and again: it is on its way once at most.
#[derive(Default)]
pub struct Turn {
    out: bool,
    again: bool,
}

impl Turn {
    /// Whether it is to be asked now. While it is on its way it is not, and `back` tells of that.
    pub fn go(&mut self) -> bool {
        self.again = self.out;
        !std::mem::replace(&mut self.out, true)
    }

    /// The answer came. True: it is out of date, for `go` or `late` was called since.
    pub fn back(&mut self) -> bool {
        self.out = false;
        std::mem::take(&mut self.again)
    }

    /// What it was asked about has changed; an answer that is on its way is out of date.
    pub fn late(&mut self) {
        self.again = self.out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    /// Who asks goes on at once, also while an answer takes its time; the answers come in the order of the questions, and what the
    /// compositor says by itself is heard between them.
    #[test]
    fn who_asks_does_not_wait() {
        let (tx, rx) = calloop::channel::channel::<Then<Vec<u32>>>();
        let (asks, asked) = pair(tx);
        let (go, wait) = channel::<()>();
        let (mut says, hears) = std::os::unix::net::UnixStream::pair().unwrap();
        let (heard, ears) = channel();
        std::thread::spawn(move || {
            while asked.until(Some(hears.as_fd()), None) {
                let mut b = [0; 1];
                std::io::Read::read_exact(&mut &hears, &mut b).unwrap();
                heard.send(b[0]).unwrap();
            }
        });
        asks.ask(move || wait.recv().is_ok(), |all, came| all.push(came as u32));
        asks.ask(|| 2, |all, n| all.push(n));
        let mut all = vec![];
        assert!(rx.try_recv().is_err(), "the first is not answered yet, and here it went on");
        go.send(()).unwrap();
        (rx.recv().unwrap())(&mut all);
        (rx.recv().unwrap())(&mut all);
        assert_eq!(all, [1, 2]);
        std::io::Write::write_all(&mut says, b"x").unwrap();
        assert_eq!(ears.recv_timeout(Duration::from_secs(20)), Ok(b'x'));
        asks.ask(|| 3, |all, n| all.push(n));
        (rx.recv().unwrap())(&mut all);
        assert_eq!(all, [1, 2, 3], "asked while it listens");
    }

    #[test]
    fn a_wait_ends_and_what_is_asked_meanwhile_does_not_cut_it_short() {
        let (tx, rx) = calloop::channel::channel::<Then<u32>>();
        let (asks, asked) = pair(tx);
        asks.ask(|| 1, |n, one| *n += one);
        let from = Instant::now();
        assert!(!asked.until(None, Some(Duration::from_millis(50))));
        assert!(from.elapsed() >= Duration::from_millis(50));
        let mut n = 0;
        (rx.try_recv().unwrap())(&mut n);
        assert_eq!(n, 1);
    }

    #[test]
    fn a_question_is_on_its_way_once() {
        let mut t = Turn::default();
        t.late();
        assert!(t.go() && !t.back(), "asked, and the answer counts");
        assert!(t.go() && !t.go() && !t.go());
        assert!(t.back(), "asked for again meanwhile");
        assert!(t.go());
        t.late();
        assert!(t.back() && t.go() && !t.back());
    }
}
