//! Questions to a drive that can be slow to answer (Proton Drive over a bad line, a network drive): asked on a thread, so that the
//! window goes on meanwhile (YGG-108).

use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// How long the window waits for an answer. A disk gives it well within that, so what hangs on it is there at once.
pub const MOMENT: Duration = Duration::from_millis(150);

/// Runs `job` on a thread and waits for it, `wait` at most: what it said, or where it will say it. `wake` is called after that.
pub fn ask<T: Send + 'static>(
    wait: Duration,
    job: impl FnOnce() -> T + Send + 'static,
    wake: impl FnOnce() + Send + 'static,
) -> Result<T, Receiver<T>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(job());
        wake();
    });
    rx.recv_timeout(wait).map_err(|_| rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_answer_is_there_at_once_and_a_slow_one_comes_in_later() {
        let long = Duration::from_secs(20);
        assert_eq!(ask(long, || 5, || {}).unwrap(), 5);
        let ((go, wait), (woke, woken)) = (channel(), channel());
        let slow = move || {
            wait.recv().unwrap();
            6
        };
        let rx = ask(Duration::from_millis(1), slow, move || woke.send(()).unwrap()).unwrap_err();
        assert!(rx.try_recv().is_err(), "nothing yet");
        go.send(()).unwrap();
        woken.recv_timeout(long).unwrap();
        assert_eq!(rx.try_recv(), Ok(6), "it is there once the window is woken");
    }
}
