//! File tags in Minos: read for a listing and a search, and taken along when a file is copied, moved, renamed or put in the trash.
//! What a tag is and where it is kept is the shared crate's (`packages/tags`, which Saga uses too): on the file itself, or on a
//! drive that cannot hold it in one list by the file's path. The list is only touched where [`keep_in`] was called, which Minos
//! does as it starts: what tests this library reads and writes nothing of the person who runs them.

use std::collections::HashMap;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use yggdrasil_tags::{parse, xattr, Tags, ATTR};

use crate::listing::Entry;

static STORE: OnceLock<Tags> = OnceLock::new();

/// Says once where the known tags and the list are.
pub fn keep_in(tags: Tags) {
    let _ = STORE.set(tags);
}

pub fn store() -> Option<&'static Tags> {
    STORE.get()
}

/// Reads the tags of many files, the list at most once.
#[derive(Default)]
pub struct Reader {
    list: OnceLock<HashMap<PathBuf, Vec<String>>>,
}

impl Reader {
    pub fn tags(&self, path: &Path) -> Vec<String> {
        match xattr::get(path, ATTR) {
            Ok(v) => v.map(|v| parse(&v)).unwrap_or_default(),
            Err(e) if xattr::unsupported(&e) => self.listed(path),
            Err(_) => vec![],
        }
    }

    fn listed(&self, path: &Path) -> Vec<String> {
        let list = self.list.get_or_init(|| store().map(|s| s.fallback_files().into_iter().collect()).unwrap_or_default());
        if list.is_empty() {
            return vec![];
        }
        path.canonicalize().ok().and_then(|p| list.get(&p).cloned()).unwrap_or_default()
    }

    pub fn fill(&self, entries: &mut [Entry]) {
        crate::listing::side_by_side(entries, |e| {
            if e.usage.is_none() {
                e.tags = self.tags(&e.path);
            }
        });
    }
}

/// The copy `to`, just written and still open, gets the tags of the file it was made from, where its drive can hold them. Before it
/// gets its rights: nothing is put on a file that may only be read.
pub(crate) fn onto(from: &File, to: &File) {
    let at = |f: &File| PathBuf::from(format!("/proc/self/fd/{}", f.as_raw_fd()));
    if let Ok(Some(tags)) = xattr::get(&at(from), ATTR) {
        let _ = xattr::set(&at(to), ATTR, &tags);
    }
}

/// The folder `to` was made as a copy of `from`.
pub(crate) fn onto_folder(from: &Path, to: &Path) {
    match xattr::get(from, ATTR) {
        Ok(Some(tags)) if xattr::set(to, ATTR, &tags).is_ok() => {}
        Ok(None) => {}
        _ => copied(from, to),
    }
}

/// `to` is in its place as a copy of `from`: tags that one of the two drives cannot hold go by the list.
pub(crate) fn copied(from: &Path, to: &Path) {
    let Some(store) = store() else { return };
    let cannot = |p: &Path| xattr::get(p, ATTR).is_err_and(|e| xattr::unsupported(&e));
    if cannot(from) || cannot(to) {
        // what had this name before may have left some in the list
        let _ = store.forget(to);
        let _ = store.copy(from, to);
    }
}

/// `from` is `to` now, and nothing of what had that name before is left.
pub(crate) fn moved(from: &Path, to: &Path) {
    if let Some(store) = store() {
        let _ = store.forget(to);
        let _ = store.moved(from, to);
    }
}

/// What was at `path` is gone for good.
pub fn gone(path: &Path) {
    if let Some(store) = store() {
        let _ = store.forget(path);
    }
}

/// What is typed into the search: letters of a name, and tags as `tag:Red` or `tag:"To do"`. A file has to have them all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// In small letters.
    text: String,
    tags: Vec<String>,
    /// `tag:` and nothing after it: files with any tag.
    any: bool,
}

const WORD: &str = "tag:";

impl Query {
    pub fn parse(typed: &str) -> Self {
        let mut q = Query { text: typed.to_lowercase(), ..Self::default() };
        if !q.text.contains(WORD) {
            return q;
        }
        let (all, mut text, mut from) = (std::mem::take(&mut q.text), String::new(), 0);
        while let Some(at) = all[from..].find(WORD).map(|i| from + i) {
            // "vintage: notes" is no tag
            if !(at == 0 || all[..at].ends_with(char::is_whitespace)) {
                text.push_str(&all[from..at + WORD.len()]);
                from = at + WORD.len();
                continue;
            }
            text.push_str(&all[from..at]);
            let rest = &all[at + WORD.len()..];
            let (tag, len) = match rest.strip_prefix('"') {
                Some(quoted) => quoted.find('"').map_or((quoted, rest.len()), |end| (&quoted[..end], end + 2)),
                None => rest.find(char::is_whitespace).map_or((rest, rest.len()), |end| (&rest[..end], end)),
            };
            match tag.trim() {
                "" => q.any = true,
                tag => q.tags.push(tag.into()),
            }
            from = at + WORD.len() + len;
        }
        text.push_str(&all[from..]);
        q.text = text.trim().into();
        q
    }

    /// What to type for the files that have the tag `name`.
    pub fn of_tag(name: &str) -> String {
        if name.contains(char::is_whitespace) {
            format!("{WORD}\"{name}\"")
        } else {
            format!("{WORD}{name}")
        }
    }

    /// Whether a file's tags have to be known for an answer.
    pub fn asks_for_tags(&self) -> bool {
        self.any || !self.tags.is_empty()
    }

    pub fn name_fits(&self, name: &str) -> bool {
        self.text.is_empty() || name.to_lowercase().contains(&self.text)
    }

    pub fn tags_fit(&self, tags: &[String]) -> bool {
        (!self.any || !tags.is_empty()) && self.tags.iter().all(|t| tags.iter().any(|has| has.to_lowercase() == *t))
    }

    pub fn fits(&self, name: &str, tags: &[String]) -> bool {
        self.name_fits(name) && self.tags_fit(tags)
    }
}

/// Every file and folder under `root` that has the tag `name`, hidden ones too, for a tag that gets another name or goes.
pub fn with_tag(root: &Path, name: &str, stop: &AtomicBool) -> Vec<PathBuf> {
    let (reader, low, mut out, mut left) = (Reader::default(), name.to_lowercase(), vec![], vec![root.to_path_buf()]);
    while let Some(dir) = left.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let (path, Ok(kind)) = (e.path(), e.file_type()) else { continue };
            // the file a link leads to is found where it is
            if !kind.is_symlink() && reader.tags(&path).iter().any(|t| t.to_lowercase() == low) {
                out.push(path.clone());
            }
            if kind.is_dir() {
                left.push(path);
            }
        }
    }
    out
}

/// The tags that `files` have, for a menu: each once, and whether all of them have it.
pub fn shared<'a>(files: impl Iterator<Item = &'a [String]>) -> Vec<(String, bool)> {
    let (mut seen, mut n) = (Vec::<(String, usize)>::new(), 0);
    for tags in files {
        n += 1;
        for t in tags {
            match seen.iter_mut().find(|(s, _)| s.to_lowercase() == t.to_lowercase()) {
                Some((_, count)) => *count += 1,
                None => seen.push((t.clone(), 1)),
            }
        }
    }
    seen.into_iter().map(|(t, count)| (t, count == n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_is_a_name_and_tags() {
        let q = |typed: &str| {
            let q = Query::parse(typed);
            (q.text, q.tags.join("|"), q.any)
        };
        let is = |text: &str, tags: &str, any| (text.to_string(), tags.to_string(), any);
        assert_eq!(q("My  Plan"), is("my  plan", "", false));
        assert_eq!(q("tag:Red"), is("", "red", false));
        assert_eq!(q("bill TAG:\"To do\" tag:Work"), is("bill", "to do|work", false));
        assert_eq!(q("tag:red bill 2026"), is("bill 2026", "red", false));
        assert_eq!(q("tag:"), is("", "", true));
        assert_eq!(q("tag:\"to d"), is("", "to d", false));
        assert_eq!(q("vintage: car tag:x"), is("vintage: car", "x", false));
        assert_eq!(q("été tag:été"), is("été", "été", false));
        for name in ["Red", "To do"] {
            assert_eq!(q(&Query::of_tag(name)), is("", &name.to_lowercase(), false));
        }
    }

    #[test]
    fn a_file_has_to_have_all_that_was_asked_for() {
        let tags = |t: &[&str]| t.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let q = Query::parse("plan tag:red tag:work");
        assert!(q.asks_for_tags() && q.fits("My Plan.txt", &tags(&["Work", "Red"])));
        assert!(!q.fits("My Plan.txt", &tags(&["Red"])) && !q.fits("list.txt", &tags(&["Work", "Red"])));
        assert!(Query::parse("tag:").fits("a", &tags(&["x"])) && !Query::parse("tag:").fits("a", &[]));
        assert!(!Query::parse("red").asks_for_tags() && Query::parse("").fits("a", &[]));
        // no part of a tag's name: "work" is not "homework"
        assert!(!Query::parse("tag:work").fits("a", &tags(&["Homework"])));
    }

    #[test]
    fn a_menu_says_which_tags_all_of_the_chosen_have() {
        let of = |t: &[&str]| t.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let files = [of(&["Red", "Work"]), of(&["work"]), of(&["Work", "Home"])];
        let shared = shared(files.iter().map(|f| f.as_slice()));
        assert_eq!(shared, [("Red".into(), false), ("Work".into(), true), ("Home".into(), false)]);
    }
}
