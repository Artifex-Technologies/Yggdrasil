//! What the compositor keeps on the disk while it runs (the windows' places, Num Lock's state) is written by a thread of its own.
//! A busy disk lets a write or a rename wait for seconds (an update, a big copy), and the main loop draws every frame and answers
//! every key: it never waits for one (YGG-464).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// The files to be written: the newest text of each, one entry a file, so nothing piles up behind a disk that stands still.
#[derive(Default)]
struct Jobs {
    waiting: Vec<(PathBuf, String)>,
    /// the thread runs (it starts with the first file and stays)
    runs: bool,
    /// it is writing one now
    writing: bool,
}

#[derive(Default)]
pub struct Kept(Arc<(Mutex<Jobs>, Condvar)>);

impl Kept {
    /// Has `text` written to `file`, whole (beside it first, then renamed over it), and returns at once. A text for the same file
    /// that was not begun yet is dropped for this one. A failure is told in the log: neither file is worth stopping for.
    pub fn write(&self, file: PathBuf, text: String) {
        let mut jobs = self.0 .0.lock().unwrap();
        jobs.waiting.retain(|(f, _)| *f != file);
        jobs.waiting.push((file, text));
        if !jobs.runs {
            let shared = self.0.clone();
            match std::thread::Builder::new().name("kept files".into()).spawn(move || work(&shared)) {
                Ok(_) => jobs.runs = true,
                // (tried again with the next one)
                Err(e) => eprintln!("yggdrasil-compositor: no thread to write files: {e}"),
            }
        }
        self.0 .1.notify_all();
    }

    /// The session ends: what waits is written first, unless the disk takes longer than `at_most`.
    pub fn finish(&self, at_most: Duration) {
        let jobs = self.0 .0.lock().unwrap();
        let busy = |j: &mut Jobs| j.runs && (j.writing || !j.waiting.is_empty());
        let (_jobs, late) = self.0 .1.wait_timeout_while(jobs, at_most, busy).unwrap();
        if late.timed_out() {
            eprintln!("yggdrasil-compositor: the disk is too busy: the windows' places or Num Lock's state may not be kept");
        }
    }
}

fn work((jobs, changed): &(Mutex<Jobs>, Condvar)) {
    let mut now = jobs.lock().unwrap();
    loop {
        now = changed.wait_while(now, |j| j.waiting.is_empty()).unwrap();
        let (file, text) = now.waiting.remove(0);
        now.writing = true;
        drop(now);
        if let Err(e) = whole(&file, &text) {
            eprintln!("yggdrasil-compositor: {} could not be written: {e}", file.display());
        }
        now = jobs.lock().unwrap();
        now.writing = false;
        changed.notify_all();
    }
}

fn whole(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut beside = file.as_os_str().to_owned();
    beside.push(".tmp");
    std::fs::write(&beside, text)?;
    std::fs::rename(&beside, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ygg-kept-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn the_newest_text_is_there_in_the_end() {
        let d = folder("newest");
        let kept = Kept::default();
        kept.finish(Duration::from_secs(5)); // (nothing to write: at once)
        for n in 0..200 {
            kept.write(d.join("state/a"), format!("a{n}"));
            kept.write(d.join("state/b"), format!("b{n}"));
        }
        kept.finish(Duration::from_secs(20));
        assert_eq!(std::fs::read_to_string(d.join("state/a")).unwrap(), "a199");
        assert_eq!(std::fs::read_to_string(d.join("state/b")).unwrap(), "b199");
        assert_eq!(std::fs::read_dir(d.join("state")).unwrap().count(), 2, "nothing is left beside them");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file that cannot be written (a folder in its place) does not keep the next one back.
    #[test]
    fn one_that_fails_is_passed_over() {
        let d = folder("fails");
        std::fs::create_dir_all(d.join("a/inside")).unwrap();
        let kept = Kept::default();
        kept.write(d.join("a"), "text".into());
        kept.write(d.join("b"), "text".into());
        kept.finish(Duration::from_secs(20));
        assert!(d.join("a/inside").is_dir());
        assert_eq!(std::fs::read_to_string(d.join("b")).unwrap(), "text");
        std::fs::remove_dir_all(d).unwrap();
    }
}
