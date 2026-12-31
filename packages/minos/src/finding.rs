//! What is typed to find an action or a folder (palette.rs): how well it fits a name, and the folders below the home folder, which a
//! thread collects meanwhile.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use crate::places;

/// The words of what is typed, in small letters.
pub fn words(typed: &str) -> Vec<String> {
    typed.to_lowercase().split_whitespace().map(String::from).collect()
}

/// How well `words` fit something called `name` in the folder `place` (both in small letters; `place` may be empty), more is better.
/// None: one of them is not in it. A word may leave letters out ("dcmnts"), or name the way to it ("doc/tri").
pub fn fit(words: &[String], name: &str, place: &str) -> Option<u32> {
    let mut sum = 0;
    for w in words {
        sum += word(w, name, place)?;
    }
    let mean = sum / words.len().max(1) as u32;
    Some(mean * 100 + 99 - (name.chars().count() as u32).min(99))
}

fn word(w: &str, name: &str, place: &str) -> Option<u32> {
    let start = |text: &str| text.match_indices(w).any(|(i, _)| text[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric()));
    if name == w {
        Some(9)
    } else if name.starts_with(w) {
        Some(8)
    } else if start(name) {
        Some(7)
    } else if name.contains(w) {
        Some(6)
    } else if place.contains(w) {
        Some(3)
    } else if w.contains('/') {
        way(w, name, place).then_some(5)
    } else if w.chars().count() > 1 && w.chars().next() == name.chars().next() && in_order(w, name) {
        Some(2)
    } else if w.chars().count() > 2 && in_order(w, name) {
        Some(1)
    } else {
        None
    }
}

/// The letters of `w` are in `text`, in their order.
fn in_order(w: &str, text: &str) -> bool {
    let mut text = text.chars();
    w.chars().all(|c| text.any(|t| t == c))
}

/// "doc/tri" for ".../documents/trips": the last part begins the name, and those before it begin folders on the way there.
fn way(w: &str, name: &str, place: &str) -> bool {
    let mut parts = w.split('/').rev();
    let mut above = place.split('/').rev();
    parts.next().is_some_and(|last| name.starts_with(last)) && parts.filter(|p| !p.is_empty()).all(|p| above.any(|a| a.starts_with(p)))
}

/// The folders below one, those nearest to it first. It ends when it is dropped.
pub struct Walk {
    pub rx: Receiver<Vec<PathBuf>>,
    end: Arc<AtomicBool>,
}

/// So many are looked for: a home folder has some thousand, one with source code many more.
const MOST: usize = 30_000;

impl Walk {
    /// Links are not followed, and drives that may take long to answer are left out. `come`: there are some more.
    pub fn start(root: PathBuf, hidden: bool, come: impl Fn() + Send + 'static) -> Walk {
        let (tx, rx) = channel();
        let end = Arc::new(AtomicBool::new(false));
        let ends = end.clone();
        std::thread::spawn(move || {
            use std::os::unix::fs::MetadataExt;
            let drives = places::mountinfo();
            let dev = |p: &std::path::Path| std::fs::symlink_metadata(p).map(|m| m.dev()).ok();
            if places::may_stall_in(&drives, &root) {
                return;
            }
            let own = dev(&root);
            let (mut next, mut some, mut n) = (VecDeque::from([(root, own)]), vec![], 0);
            let mut told = std::time::Instant::now();
            while let Some((dir, on)) = next.pop_front() {
                for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    if ends.load(Ordering::Relaxed) {
                        return;
                    }
                    let name = e.file_name();
                    if (!hidden && name.as_encoded_bytes().starts_with(b".")) || !e.file_type().is_ok_and(|t| t.is_dir()) {
                        continue;
                    }
                    let path = e.path();
                    let its = dev(&path);
                    // another drive begins here
                    if its != on && places::may_stall_in(&drives, &path) {
                        continue;
                    }
                    next.push_back((path.clone(), its));
                    some.push(path);
                    n += 1;
                    if n == MOST {
                        next.clear();
                        break;
                    }
                }
                if !some.is_empty() && (told.elapsed().as_millis() > 150 || next.is_empty()) {
                    told = std::time::Instant::now();
                    if tx.send(std::mem::take(&mut some)).is_err() {
                        return;
                    }
                    come();
                }
            }
        });
        Walk { rx, end }
    }
}

impl Drop for Walk {
    fn drop(&mut self) {
        self.end.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_fits_better_comes_first() {
        let order = |typed: &str| {
            let all = [
                ("trips", "~/documents"),
                ("road trips", "~/pictures"),
                ("2026", "~/documents/trips"),
                ("strips", "~/comics"),
                ("documents", "~"),
                ("doctor", "~/letters"),
            ];
            let words = words(typed);
            let mut fits: Vec<_> = all.iter().filter_map(|(n, p)| Some((fit(&words, n, p)?, *n))).collect();
            fits.sort_by_key(|a| std::cmp::Reverse(a.0));
            fits.into_iter().map(|(_, n)| n).collect::<Vec<_>>()
        };
        assert_eq!(order("trips"), ["trips", "road trips", "strips", "2026"]);
        assert_eq!(order("Doc"), ["doctor", "documents", "2026", "trips"]);
        assert_eq!(order("dcmnts"), ["documents"], "letters left out");
        assert_eq!(order("doc/tri"), ["trips"]);
        assert_eq!(order("trips pict"), ["road trips"], "each word is in it");
        assert_eq!(order("").len(), 6);
        assert!(order("xyz").is_empty() && order("od").is_empty());
    }

    #[test]
    fn the_nearest_folders_come_first_and_links_are_left_out() {
        let d = std::env::temp_dir().join(format!("minos-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for dir in ["a/deep/deeper", "b", ".secret/in"] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        std::fs::write(d.join("file"), "").unwrap();
        std::os::unix::fs::symlink(&d, d.join("b/round")).unwrap();
        let all = |hidden| -> Vec<PathBuf> { Walk::start(d.clone(), hidden, || {}).rx.iter().flatten().collect() };
        let some = all(false);
        assert_eq!(some.len(), 4, "{some:?}");
        assert!(some[..2].contains(&d.join("a")) && some[..2].contains(&d.join("b")));
        assert_eq!(some[2..], [d.join("a/deep"), d.join("a/deep/deeper")]);
        assert_eq!(all(true).len(), 6);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
