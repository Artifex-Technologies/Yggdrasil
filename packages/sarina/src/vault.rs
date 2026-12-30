//! Sarina's notes as the window has them: which there are and how they are linked, and the one that is open. They are asked for once a
//! page wants them, a part at a time (Sarina's docs/CONTRACTS.md, "The notes"): every change has a number, so the first load and
//! what comes later are the same question. Nothing is kept on the disk.

use std::collections::BTreeMap;

use crate::proto::{Note, NoteText, NotesPart};

/// The note that is open.
#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub path: String,
    /// None until its text came; Err: why there is none
    pub text: Option<Result<NoteText, String>>,
}

#[derive(Debug, Default)]
pub struct Vault {
    /// a page asked for the notes
    pub wanted: bool,
    pub notes: BTreeMap<String, Note>,
    /// how many the host says there are (more than `notes` while they are read)
    pub total: usize,
    /// they were read to their end at least once
    pub read: bool,
    /// counted up with every change of `notes`
    pub revision: u64,
    /// why they could not be read
    pub error: Option<String>,
    pub open: Option<Open>,
    /// the host's list these are from, and the last number of it that is here
    at: Option<(String, u64)>,
    /// a list that begins anew, until all of it is here: the one before is shown so long
    fresh: Option<BTreeMap<String, Note>>,
    asking: bool,
    /// something changed since the last question
    behind: bool,
}

impl Vault {
    /// What to ask for next, when there is something to ask for and no answer is on its way. After an error only when
    /// something changed since, or somebody asks for it (`changed`).
    pub fn question(&mut self) -> Option<Option<(String, u64)>> {
        if self.asking || !(self.behind || (self.at.is_none() && self.error.is_none())) {
            return None;
        }
        self.asking = true;
        self.behind = false;
        Some(self.at.clone())
    }

    /// The host said that there is more.
    pub fn changed(&mut self) {
        self.behind = true;
    }

    /// The link is gone, and with it the answers on their way. What is here stays: a host that knows its list goes on from there.
    pub fn link_lost(&mut self) {
        self.asking = false;
        self.behind = true;
        if let Some(Open { text: text @ None, .. }) = &mut self.open {
            *text = Some(Err("the connection to Sarina was lost".into()));
        }
    }

    /// A part of the notes came; true when the open note is another one now and has to be read again.
    pub fn take(&mut self, part: NotesPart) -> bool {
        self.asking = false;
        self.error = None;
        if part.reset {
            // (the first load is shown as it comes)
            match self.read {
                true => self.fresh = Some(BTreeMap::new()),
                false => self.notes.clear(),
            }
        }
        let open = self.open.as_ref().map(|o| o.path.as_str());
        let mut again = false;
        let list = self.fresh.as_mut().unwrap_or(&mut self.notes);
        for path in &part.removed {
            list.remove(path);
            again |= open == Some(path);
        }
        for n in part.notes {
            again |= open == Some(&n.path);
            list.insert(n.path.clone(), n);
        }
        self.at = Some((part.index, part.last));
        self.total = part.total.max(0) as usize;
        self.behind |= part.more;
        if !part.more {
            self.read = true;
            if let Some(fresh) = self.fresh.take() {
                again |= open.is_some();
                self.notes = fresh;
            }
        }
        self.revision += 1;
        again
    }

    pub fn failed(&mut self, why: String) {
        self.asking = false;
        self.behind = false;
        self.error = Some(why);
    }

    pub fn opened(&mut self, path: &str) {
        self.open = Some(Open { path: path.to_owned(), text: None });
    }

    /// The text of the note PATH came, or why it did not; of one that is no longer open it is dropped.
    pub fn text(&mut self, path: &str, text: Result<NoteText, String>) {
        if let Some(o) = self.open.as_mut().filter(|o| o.path == path) {
            o.text = Some(text);
        }
    }
}

/// The paths of the notes that the vault tool NAME says it found, read or wrote, in its answer OUTPUT (Sarina's vault/tools.rs): a hit
/// begins with `Folder/Name.md  (Title)`, a note that was read with its path alone, and one that was written is `Saved Folder/Name.md.`.
pub fn named(name: &str, output: &str) -> Vec<String> {
    let path = |s: &str| s.ends_with(".md").then(|| s.to_owned());
    match name {
        "vault_search" => output.lines().filter(|l| !l.starts_with(' ')).filter_map(|l| path(l.split_once("  (")?.0)).collect(),
        "vault_read" => {
            let first = output.lines().next().unwrap_or("");
            path(first.split_once(" (from character").map_or(first, |x| x.0)).into_iter().collect()
        }
        "vault_write" => ["Saved ", "Updated "]
            .iter()
            .filter_map(|said| output.strip_prefix(said))
            .filter_map(|rest| rest.find(".md.").and_then(|at| path(&rest[..at + 3])))
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(reset: bool, last: u64, more: bool, notes: &[&str], removed: &[&str]) -> NotesPart {
        let note = |p: &&str| Note { path: p.to_string(), ..Note::default() };
        NotesPart {
            index: "a".into(),
            reset,
            last,
            more,
            total: 3,
            notes: notes.iter().map(note).collect(),
            removed: removed.iter().map(|p| p.to_string()).collect(),
        }
    }

    fn paths(v: &Vault) -> Vec<&str> {
        v.notes.keys().map(String::as_str).collect()
    }

    #[test]
    fn it_asks_once_for_each_part_and_then_only_after_a_change() {
        let mut v = Vault::default();
        assert_eq!(v.question(), Some(None));
        assert_eq!(v.question(), None, "one question at a time");
        v.take(part(true, 2, true, &["a.md", "b.md"], &[]));
        assert_eq!((paths(&v), v.read), (vec!["a.md", "b.md"], false), "what is there is shown while the rest comes");
        assert_eq!(v.question(), Some(Some(("a".into(), 2))));
        // (a change while the answer is on its way is asked for after it)
        v.changed();
        assert_eq!(v.question(), None);
        v.take(part(false, 3, false, &["c.md"], &[]));
        assert_eq!((paths(&v), v.read), (vec!["a.md", "b.md", "c.md"], true));
        assert_eq!(v.question(), Some(Some(("a".into(), 3))));
        v.take(part(false, 4, false, &[], &["b.md"]));
        assert_eq!(paths(&v), ["a.md", "c.md"]);
        assert_eq!(v.question(), None);
        // after a lost link it goes on from where it was
        v.link_lost();
        assert_eq!(v.question(), Some(Some(("a".into(), 4))));
    }

    /// A host that began anew sends everything again: what is shown stays until all of it is here.
    #[test]
    fn a_new_list_takes_the_place_of_the_old_one_when_it_is_whole() {
        let mut v = Vault::default();
        v.question();
        v.take(part(true, 2, false, &["a.md", "b.md"], &[]));
        v.opened("a.md");
        v.changed();
        v.question();
        assert!(!v.take(part(true, 1, true, &["c.md"], &[])));
        assert_eq!(paths(&v), ["a.md", "b.md"]);
        v.question();
        assert!(v.take(part(false, 2, false, &["d.md"], &[])), "the open note is asked for again");
        assert_eq!(paths(&v), ["c.md", "d.md"]);
    }

    #[test]
    fn after_an_error_it_asks_only_when_told_to() {
        let mut v = Vault::default();
        v.question();
        v.failed("no such folder".into());
        assert_eq!(v.question(), None);
        v.changed();
        assert_eq!(v.question(), Some(None));
        v.take(part(true, 1, false, &["a.md"], &[]));
        assert_eq!(v.error, None);
    }

    #[test]
    fn a_text_that_comes_too_late_is_dropped() {
        let mut v = Vault::default();
        v.opened("a.md");
        v.opened("b.md");
        v.text("a.md", Ok(NoteText { text: "of a".into(), ..NoteText::default() }));
        assert_eq!(v.open, Some(Open { path: "b.md".into(), text: None }));
        v.link_lost();
        assert!(matches!(&v.open.as_ref().unwrap().text, Some(Err(_))), "and does not wait for ever");
    }

    /// The answers as Sarina's vault/tools.rs writes them.
    #[test]
    fn the_notes_a_tool_names_are_found_in_its_answer() {
        let hits =
            "Guides/Second disk (big).md  (Second disk (big))  [keywords]\n  see Guides/Other.md  (x)\nHome.md  (Home)  [linked]\n  Home\n\
                    (A hit shows only the start of a note: read it with vault_read before you say what it contains.)";
        assert_eq!(named("vault_search", hits), ["Guides/Second disk (big).md", "Home.md"]);
        assert!(named("vault_search", "No notes matched.").is_empty());
        assert_eq!(named("vault_read", "A/b.md\n\ntext\nC/d.md\n"), ["A/b.md"]);
        assert_eq!(named("vault_read", "A/b.md (from character 6000)\n\ntext"), ["A/b.md"]);
        assert_eq!(named("vault_write", "Saved A/b.md. Linked C/d.md (the notes that exist)."), ["A/b.md"]);
        assert_eq!(named("vault_write", "Updated A/b.md."), ["A/b.md"]);
        assert!(named("vault_write", "not saved: a key").is_empty());
        assert!(named("bash", "A/b.md").is_empty());
    }
}
