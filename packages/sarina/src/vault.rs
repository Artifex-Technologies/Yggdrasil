//! Sarina's notes as the window has them: which there are and how they are linked, and the one that is open. They are asked for once a
//! page wants them, a part at a time (Sarina's docs/CONTRACTS.md, "The notes"): every change has a number, so the first load and
//! what comes later are the same question. Nothing is kept on the disk.

use std::collections::BTreeMap;

use crate::proto::{Note, NoteText, NotesPart, WireError};

/// The note that is open.
#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub path: String,
    /// None until its text came; Err: why there is none
    pub text: Option<Result<NoteText, String>>,
}

/// A note that is being changed here. It is in this window only until it is saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub path: String,
    pub text: String,
    /// the text it began with, and that one's version: only over this it is saved
    was: String,
    version: String,
    /// the file's lines end as Windows writes them; they do so again when it is saved
    crlf: bool,
    /// on its way to Sarina's host
    pub saving: bool,
    /// why it was not saved
    pub failed: Option<String>,
}

impl Draft {
    fn new(path: &str, t: &NoteText) -> Draft {
        let crlf = t.text.contains("\r\n") && t.text.matches('\n').count() == t.text.matches("\r\n").count();
        let was = if crlf { t.text.replace("\r\n", "\n") } else { t.text.clone() };
        Draft { path: path.to_owned(), text: was.clone(), was, version: t.version.clone(), crlf, saving: false, failed: None }
    }

    pub fn changed(&self) -> bool {
        self.text != self.was
    }

    fn whole(&self) -> String {
        if self.crlf {
            self.text.replace('\n', "\r\n")
        } else {
            self.text.clone()
        }
    }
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
    pub draft: Option<Draft>,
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
        // (whether it was saved before is seen when the note is read again: `text`)
        if let Some(d) = self.draft.as_mut().filter(|d| d.saving) {
            d.saving = false;
            d.failed = Some("the connection to Sarina was lost before it was confirmed".into());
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

    /// Another note takes the place of the open one, and a draft goes with that (the window asks before when it has changes).
    pub fn opened(&mut self, path: &str) {
        self.draft = self.draft.take().filter(|d| d.path == path);
        self.open = Some(Open { path: path.to_owned(), text: None });
    }

    /// The text of the note PATH came, or why it did not; of one that is no longer open it is dropped.
    pub fn text(&mut self, path: &str, text: Result<NoteText, String>) {
        if let Some(o) = self.open.as_mut().filter(|o| o.path == path) {
            if let (Some(d), Ok(t)) = (self.draft.as_mut().filter(|d| d.path == path && !d.saving), &text) {
                let now = Draft::new(path, t);
                // what nobody changed here follows the file; and a file that has this very text needs no saving any more
                if !d.changed() || d.text == now.text {
                    *d = now;
                }
            }
            o.text = Some(text);
        }
    }

    /// The text of the open note, when it is here.
    pub fn shown(&self) -> Option<&NoteText> {
        self.open.as_ref()?.text.as_ref()?.as_ref().ok()
    }

    /// Begins to change the open note.
    pub fn edit(&mut self) {
        if let (Some(o), Some(t)) = (&self.open, self.shown().filter(|t| t.editable)) {
            self.draft = Some(Draft::new(&o.path, t));
        }
    }

    pub fn unsaved(&self) -> bool {
        self.draft.as_ref().is_some_and(Draft::changed)
    }

    /// The file has another text now than the one the draft began with.
    pub fn meanwhile(&self) -> bool {
        matches!((&self.draft, self.shown()), (Some(d), Some(t)) if !d.saving && d.changed() && t.version != d.version)
    }

    /// The person saw that the file is another one now, and the draft goes over it all the same.
    pub fn over(&mut self) {
        if let Some(version) = self.shown().map(|t| t.version.clone()) {
            if let Some(d) = &mut self.draft {
                d.version = version;
                d.failed = None;
            }
        }
    }

    /// The draft on its way: its path, the version it goes over, and its text.
    pub fn save(&mut self) -> Option<(String, String, String)> {
        let d = self.draft.as_mut().filter(|d| !d.saving)?;
        d.saving = true;
        d.failed = None;
        Some((d.path.clone(), d.version.clone(), d.whole()))
    }

    /// The draft of the note PATH is saved, and the note is NOW this; or it is not, and why. True when the note has to be read again.
    pub fn saved(&mut self, path: &str, now: Result<NoteText, WireError>) -> bool {
        let Some(d) = self.draft.as_mut().filter(|d| d.path == path) else { return false };
        d.saving = false;
        match now {
            Ok(t) => {
                self.draft = None;
                self.text(path, Ok(t));
                false
            }
            Err(e) if e.code == "conflict" => true,
            Err(e) => {
                d.failed = Some(e.message);
                false
            }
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

    fn text(text: &str, version: &str) -> Result<NoteText, String> {
        Ok(NoteText { text: text.into(), version: version.into(), editable: true, ..NoteText::default() })
    }

    fn editing(was: &str) -> Vault {
        let mut v = Vault::default();
        v.opened("a.md");
        v.text("a.md", text(was, "1"));
        v.edit();
        v
    }

    #[test]
    fn a_draft_is_saved_over_what_it_began_with() {
        let mut v = editing("one\r\ntwo\r\n");
        assert_eq!(v.draft.as_ref().unwrap().text, "one\ntwo\n");
        assert!(!v.unsaved());
        v.draft.as_mut().unwrap().text.push_str("three\n");
        assert!(v.unsaved() && !v.meanwhile());
        assert_eq!(v.save(), Some(("a.md".into(), "1".into(), "one\r\ntwo\r\nthree\r\n".into())), "with the file's own line ends");
        assert_eq!(v.save(), None, "once");
        assert!(!v.saved("a.md", text("one\r\ntwo\r\nthree\r\n", "2").map_err(|_| unreachable!())));
        assert_eq!((v.draft.as_ref(), v.shown().unwrap().version.as_str()), (None, "2"));
        // line ends of both kinds stay as they are
        assert_eq!(editing("a\r\nb\n").draft.unwrap().text, "a\r\nb\n");
        // what the host would not take is not begun
        let mut v = Vault::default();
        v.opened("a.md");
        v.text("a.md", Ok(NoteText { text: "x".into(), ..NoteText::default() }));
        v.edit();
        assert_eq!(v.draft, None);
    }

    /// Sarina wrote into the note meanwhile: nothing of either text is lost, and only the person says which one stays.
    #[test]
    fn a_note_that_changed_meanwhile_is_never_saved_over_unasked() {
        let mut v = editing("old");
        v.text("a.md", text("hers", "2"));
        assert_eq!(v.draft.as_ref().unwrap().text, "hers", "nothing was changed here yet: the new text is taken");
        v.draft.as_mut().unwrap().text = "mine".into();
        v.text("a.md", text("hers too", "3"));
        assert!(v.meanwhile() && v.draft.as_ref().unwrap().text == "mine");
        assert_eq!(v.save().unwrap().1, "2", "still over the old one, which the host refuses");
        let refused = |code: &str| WireError { code: code.into(), message: "why".into() };
        assert!(v.saved("a.md", Err(refused("conflict"))), "the note is read again");
        assert!(v.meanwhile() && v.draft.as_ref().unwrap().failed.is_none());
        v.over();
        assert!(!v.meanwhile());
        assert_eq!(v.save().unwrap().1, "3");
        assert!(!v.saved("a.md", Err(refused("refused"))));
        assert_eq!(v.draft.as_ref().unwrap().failed.as_deref(), Some("why"));
        assert_eq!(v.draft.as_ref().unwrap().text, "mine", "a refused text is still here");
    }

    #[test]
    fn a_link_lost_while_saving_loses_no_text() {
        let mut v = editing("old");
        v.draft.as_mut().unwrap().text = "mine".into();
        v.save();
        v.link_lost();
        assert!(v.unsaved() && v.draft.as_ref().unwrap().failed.is_some());
        // it had been saved after all: the note is read again and has this text
        v.text("a.md", text("mine", "2"));
        let d = v.draft.as_ref().unwrap();
        assert!(!d.changed() && d.failed.is_none());
        // the note is gone: the text stays
        v.draft.as_mut().unwrap().text = "more".into();
        v.text("a.md", Err("no such note".into()));
        assert!(v.unsaved() && !v.meanwhile());
        v.opened("b.md");
        assert_eq!(v.draft, None);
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
