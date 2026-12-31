//! The small pictures of the gallery (YGG-366): read from the photos by up to six threads at the size they are shown in. What was
//! asked for last is made first, and what has scrolled away before its turn is not made at all. The threads end when nothing is
//! asked for: at rest there is none.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

/// A picture as it is on the disk now, at one size: a photo that has changed since is another one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub bytes: u64,
    /// Its longer side is at most this.
    pub px: u32,
}

/// A picture made small; four bytes for each pixel.
pub struct Small {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

type Read = dyn Fn(&Path, u32) -> Option<Small> + Send + Sync;

struct Shared {
    queue: Mutex<Queue>,
    read: Box<Read>,
    /// Told after each picture.
    tell: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Queue {
    wanted: Vec<Key>,
    at_work: HashSet<Key>,
    threads: usize,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Maker {
    shared: Arc<Shared>,
    out: Sender<(Key, Option<Small>)>,
    made: Receiver<(Key, Option<Small>)>,
    most: usize,
}

impl Maker {
    pub fn new(tell: impl Fn() + Send + Sync + 'static) -> Maker {
        // half of the processors: the window and what else runs go on
        let most = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 6);
        Maker::with(most, crate::preview::small, tell)
    }

    fn with(
        most: usize,
        read: impl Fn(&Path, u32) -> Option<Small> + Send + Sync + 'static,
        tell: impl Fn() + Send + Sync + 'static,
    ) -> Maker {
        let (out, made) = channel();
        Maker { shared: Arc::new(Shared { queue: Default::default(), read: Box::new(read), tell: Box::new(tell) }), out, made, most }
    }

    /// These are to be made, the first of them first, and none that was asked for before.
    pub fn want(&self, keys: Vec<Key>) {
        let mut q = self.shared.queue();
        q.wanted = keys.into_iter().filter(|k| !q.at_work.contains(k)).collect();
        q.wanted.reverse();
        for _ in q.threads..self.most.min(q.threads + q.wanted.len()) {
            let (shared, out) = (self.shared.clone(), self.out.clone());
            if std::thread::Builder::new().name("small-pictures".into()).spawn(move || work(&shared, &out)).is_ok() {
                q.threads += 1;
            }
        }
    }

    /// What has been made since; None: it is no picture that can be read.
    pub fn made(&self) -> impl Iterator<Item = (Key, Option<Small>)> + '_ {
        self.made.try_iter()
    }

    #[cfg(test)]
    fn threads(&self) -> usize {
        self.shared.queue().threads
    }
}

fn work(shared: &Shared, out: &Sender<(Key, Option<Small>)>) {
    loop {
        let key = {
            let mut q = shared.queue();
            let Some(key) = q.wanted.pop() else {
                q.threads -= 1;
                return;
            };
            q.at_work.insert(key.clone());
            key
        };
        // (a file made to break its reader is one that cannot be read)
        let read = std::panic::AssertUnwindSafe(|| (shared.read)(&key.path, key.px));
        let small = std::panic::catch_unwind(read).unwrap_or(None);
        let _ = out.send((key.clone(), small));
        shared.queue().at_work.remove(&key);
        (shared.tell)();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn key(n: u32) -> Key {
        Key { path: format!("/{n}").into(), modified: None, bytes: 0, px: n }
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let since = Instant::now();
        while !done() {
            assert!(since.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn what_scrolled_away_is_not_made_and_the_threads_end() {
        // the first one waits until the others have been asked for and given up again
        let (go, wait) = channel::<()>();
        let wait = Mutex::new(wait);
        let read = move |_: &Path, px: u32| {
            if px == 1 {
                wait.lock().unwrap().recv().unwrap();
            }
            assert_ne!(px, 6, "the reader breaks");
            (px != 5).then(|| Small { size: [1, 1], rgba: vec![px as u8; 4] })
        };
        let m = Maker::with(1, read, || {});
        m.want(vec![key(1)]);
        until("it is at work", || m.shared.queue().at_work.contains(&key(1)));
        m.want((1..=4).map(key).collect());
        m.want(vec![key(1), key(5), key(6), key(3)]);
        go.send(()).unwrap();
        let mut got = vec![];
        until("all four", || {
            got.extend(m.made().map(|(k, s)| (k.px, s.map(|s| s.rgba[0]))));
            got.len() >= 4
        });
        assert_eq!(got, [(1, Some(1)), (5, None), (6, None), (3, Some(3))], "each once, in the order asked for, 2 and 4 not");
        until("no thread at rest", || m.threads() == 0);
        m.want(vec![key(2)]);
        until("made when asked again", || m.made().any(|(k, _)| k.px == 2));
    }
}
