//! What a page keeps an eye on (the network, the charger, the drives the log can be saved on), looked at on a thread of its own.
//! The window is woken only when something is new: a page nobody touches and where nothing happens is not drawn again.

use eframe::egui;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

/// Looks made one after the other until this is dropped (a look under way then ends unheard).
pub struct Watching<T> {
    found: Receiver<T>,
    /// Never written to: its end is what stops the thread.
    _end: Sender<()>,
}

impl<T: Clone + Send + 'static> Watching<T> {
    /// `look`s after `first`, and then `every` so long after the look before. What it finds is handed on when it is not the
    /// `same` as what was `known` or handed on last.
    pub fn start(
        ctx: &egui::Context,
        (first, every): (Duration, Duration),
        mut known: Option<T>,
        look: impl Fn() -> T + Send + 'static,
        same: impl Fn(&T, &T) -> bool + Send + 'static,
    ) -> Watching<T> {
        let ((tx, found), (end, ended)) = (channel(), channel::<()>());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut wait = first;
            while ended.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
                wait = every;
                let now = look();
                if known.as_ref().is_some_and(|k| same(k, &now)) {
                    continue;
                }
                known = Some(now.clone());
                if tx.send(now).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Watching { found, _end: end }
    }

    /// The newest look that found something new since the last call.
    pub fn news(&self) -> Option<T> {
        self.found.try_iter().last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Waits (10 s at most) for `done`.
    fn until(what: &str, done: impl Fn() -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(std::time::Instant::now() < end, "waited 10 s: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_window_is_woken_only_for_something_new_and_the_looks_end_with_it() {
        let ctx = egui::Context::default();
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        ctx.set_request_repaint_callback(move |_| {
            w.fetch_add(1, Ordering::SeqCst);
        });
        let (looks, value) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(7)));
        let (l, v) = (looks.clone(), value.clone());
        let look = move || {
            let now = v.load(Ordering::SeqCst);
            l.fetch_add(1, Ordering::SeqCst);
            now
        };
        let ms = Duration::from_millis;
        let watching = Watching::start(&ctx, (Duration::ZERO, ms(1)), Some(7), look, |a, b| a == b);
        until("20 looks", || looks.load(Ordering::SeqCst) > 20);
        assert_eq!((watching.news(), woken.load(Ordering::SeqCst)), (None, 0), "nothing new, nobody woken");
        value.store(8, Ordering::SeqCst);
        until("the news", || woken.load(Ordering::SeqCst) > 0);
        let so_far = looks.load(Ordering::SeqCst);
        until("20 looks more", || looks.load(Ordering::SeqCst) > so_far + 20);
        assert_eq!((watching.news(), woken.load(Ordering::SeqCst)), (Some(8), 1), "said once");
        assert_eq!(watching.news(), None);
        drop(watching);
        // the look the thread held goes with it
        until("the thread's end", || Arc::strong_count(&looks) == 1);
    }
}
