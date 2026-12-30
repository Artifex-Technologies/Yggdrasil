//! Recursive search that runs on a background thread and streams results.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use crate::tagged::{Query, Reader};

pub struct Found {
    pub path: PathBuf,
    /// What the drive says of it, and its tags: asked here, not in the window's thread.
    pub meta: std::fs::Metadata,
    pub tags: Vec<String>,
}

pub struct Search {
    pub rx: Receiver<Found>,
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
}

/// Marks the search finished however its thread ends.
struct Finish(Arc<AtomicBool>);

impl Drop for Finish {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Search {
    /// Start walking `root`, sending every path that `query` is about: a part of its
    /// name in either case, tags ([`Query`]). Stops after `limit` hits. Does not follow symlinks.
    pub fn start(root: PathBuf, query: String, show_hidden: bool, limit: usize, on_hit: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let done = Arc::new(AtomicBool::new(false));
        let finish = Finish(done.clone());
        std::thread::spawn(move || {
            let _finish = finish;
            let (q, reader) = (Query::parse(&query), Reader::default());
            let mut stack = vec![root];
            let mut hits = 0;
            while let Some(dir) = stack.pop() {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if !show_hidden && name.starts_with('.') {
                        continue;
                    }
                    let Ok(ft) = e.file_type() else { continue };
                    let path = e.path();
                    let tags = if q.name_fits(&name) { Some(reader.tags(&path)).filter(|t| q.tags_fit(t)) } else { None };
                    if let Some(tags) = tags {
                        // a link that leads nowhere is no hit to show
                        if std::fs::metadata(&path).is_ok_and(|meta| tx.send(Found { path: path.clone(), meta, tags }).is_err()) {
                            return;
                        }
                        on_hit();
                        hits += 1;
                        if hits >= limit {
                            return;
                        }
                    }
                    if ft.is_dir() {
                        stack.push(path);
                    }
                }
            }
        });
        Self { rx, cancel, done }
    }

    /// The walk has looked everywhere it was going to (results may still be waiting in `rx`).
    pub fn finished(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub fn display_relative(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn finds_nested_matches_and_respects_hidden() {
        let d = std::env::temp_dir().join(format!("lf-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::create_dir_all(d.join(".hid")).unwrap();
        std::fs::write(d.join("a/b/Song One.flac"), "").unwrap();
        std::fs::write(d.join(".hid/song two.flac"), "").unwrap();
        std::fs::write(d.join("other.txt"), "").unwrap();

        let collect = |hidden| {
            let s = Search::start(d.clone(), "song".into(), hidden, 100, || {});
            let mut v = vec![];
            while let Ok(f) = s.rx.recv_timeout(Duration::from_secs(2)) {
                v.push(f.path);
            }
            v.sort();
            v
        };
        assert_eq!(collect(false), vec![d.join("a/b/Song One.flac")]);
        assert_eq!(collect(true).len(), 2);
    }
}
