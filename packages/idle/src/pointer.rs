//! The pointer, hidden while the screen is dimmed or black. It is drawn above everything (its own plane), so the covers never darken
//! it: the compositor hides an unmoved pointer once it has been still this long (its idle-pointer timeout), and it has been still for
//! the whole idle time already.
//!
//! A thread of its own asks and tells the compositor: one that is busy may take seconds to answer, and the covers fade meanwhile.

use std::sync::mpsc::{channel, Receiver, Sender};

use yggdrasil_wm::Desk;

/// The value the compositor's idle-pointer timeout has while the pointer is hidden. Seeing it at the start means that an earlier run
/// ended with the pointer hidden, so it is put back to 0 (the default: never hide).
const HIDDEN: f32 = 0.25;

/// Told whether the pointer is to be hidden.
pub fn spawn() -> Sender<bool> {
    let (tx, rx) = channel();
    if let Err(e) = std::thread::Builder::new().name("pointer".into()).spawn(move || worker(rx)) {
        crate::log(&format!("the pointer stays on a dimmed screen: {e}"));
    }
    tx
}

fn worker(rx: Receiver<bool>) {
    let timeout = || Desk::detect()?.pointer_timeout();
    let set = |secs: f32| {
        if let Some(d) = Desk::detect() {
            d.set_pointer_timeout(secs);
        }
    };
    if timeout() == Some(HIDDEN) {
        set(0.0);
    }
    // the timeout as it was before, to put back
    let mut was = None;
    while let Ok(mut hide) = rx.recv() {
        // (what was asked for while the compositor kept silent: only the last of it counts)
        while let Ok(next) = rx.try_recv() {
            hide = next;
        }
        if !hide {
            if let Some(secs) = was.take() {
                set(secs);
            }
        } else if was.is_none() {
            was = timeout().map(|secs| if secs == HIDDEN { 0.0 } else { secs });
            if was.is_some() {
                set(HIDDEN);
            }
        }
    }
}
