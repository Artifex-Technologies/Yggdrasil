//! What was done to files, so that Ctrl+Z takes it back and Ctrl+Shift+Z does it again (YGG-703).
//!
//! Each step keeps the way to its other side: what was moved goes back to its place, what was copied or made goes to the trash, and
//! what was deleted comes out of it. Going a way gives the way back, so doing it again is the same thing once more. Nothing is
//! deleted and nothing is replaced on the way unless the user is asked first.
//!
//! All windows share the steps: they are in a file in the session's runtime folder, which is gone after signing out. Nothing about
//! anybody's files is written to a disk for this.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use yggdrasil_trash::Bin;

use crate::fileops::{self, items_word, there, Placed};
use crate::names::Renamed;
use crate::places;

/// How many steps are kept.
const STEPS: usize = 50;
/// How many files or folders are remembered, of one step and of all together: the file with them is in the computer's memory.
pub const MOST: usize = 50_000;

/// A path as text, or as its bytes when it is not UTF-8.
mod path {
    use super::*;
    use serde::{Deserializer, Serializer};
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    pub enum Raw {
        Text(String),
        Bytes(Vec<u8>),
    }

    impl From<&PathBuf> for Raw {
        fn from(p: &PathBuf) -> Self {
            p.to_str().map_or_else(|| Raw::Bytes(p.as_os_str().as_bytes().to_vec()), |t| Raw::Text(t.into()))
        }
    }

    impl From<Raw> for PathBuf {
        fn from(raw: Raw) -> Self {
            match raw {
                Raw::Text(t) => t.into(),
                Raw::Bytes(b) => OsString::from_vec(b).into(),
            }
        }
    }

    pub fn serialize<S: Serializer>(p: &PathBuf, s: S) -> Result<S::Ok, S::Error> {
        Raw::from(p).serialize(s)
    }

    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<PathBuf, D::Error> {
        Raw::deserialize(d).map(Into::into)
    }
}

/// The same for several.
mod paths {
    use super::path::Raw;
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(all: &[PathBuf], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(all.iter().map(Raw::from))
    }

    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
        Ok(Vec::<Raw>::deserialize(d)?.into_iter().map(Into::into).collect())
    }
}

/// Where something is, and where it is to go.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    #[serde(with = "path")]
    pub from: PathBuf,
    #[serde(with = "path")]
    pub to: PathBuf,
}

/// Something in a trash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binned {
    /// Where it is there.
    #[serde(with = "path")]
    pub item: PathBuf,
    /// Its record. Another thing can have its name in the trash by now, but not the record too.
    pub record: String,
    /// Where it was.
    #[serde(with = "path")]
    pub place: PathBuf,
    /// Another step has it out of the trash now. When that one puts it in again, it has another name there ([`Journal::end`]).
    pub out: bool,
}

/// How a step gets to its other side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Way {
    /// And the folders that were made for it when it went the other way: they go again when nothing is left in them.
    Move(Vec<Pair>, #[serde(with = "paths")] Vec<PathBuf>),
    /// New names within their folders, in this order; they can change places among themselves (names.rs).
    Names(Vec<Pair>),
    Trash(#[serde(with = "paths")] Vec<PathBuf>),
    Restore(Vec<Binned>),
    /// There is none: why.
    Never(String),
}

impl Way {
    /// How many files and folders it is about.
    pub fn count(&self) -> usize {
        match self {
            Way::Move(all, _) | Way::Names(all) => all.len(),
            Way::Trash(all) => all.len(),
            Way::Restore(all) => all.len(),
            Way::Never(_) => 0,
        }
    }

    /// The folders it takes things from and brings them to.
    fn folders(&self) -> Vec<&Path> {
        let mut all: Vec<&Path> = match self {
            Way::Move(all, _) | Way::Names(all) => all.iter().flat_map(|p| [p.from.parent(), p.to.parent()]).flatten().collect(),
            Way::Trash(all) => all.iter().filter_map(|p| p.parent()).collect(),
            Way::Restore(all) => all.iter().flat_map(|b| [b.item.parent(), b.place.parent()]).flatten().collect(),
            Way::Never(_) => vec![],
        };
        all.sort();
        all.dedup();
        all
    }
}

/// Something that was done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub id: u64,
    /// "notes.txt moved to Documents"
    pub what: String,
    /// When, in seconds since 1970.
    pub at: u64,
    /// It is taken back, and can be done again.
    pub undone: bool,
    pub way: Way,
    /// What stays as it is when it is taken back.
    pub stays: Option<String>,
    /// Where the drives it is about were mounted.
    #[serde(with = "paths")]
    drives: Vec<PathBuf>,
    /// The window (its process) that is taking it back or doing it again.
    busy: Option<u32>,
}

/// Something done, before it is a [`Step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deed {
    pub what: String,
    pub way: Way,
    pub stays: Option<String>,
    /// What it took out of a trash.
    pub out: Vec<PathBuf>,
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned()
}

/// The one thing by its name, or how many.
fn named<'a>(mut all: impl ExactSizeIterator<Item = &'a PathBuf>) -> String {
    match (all.len(), all.next()) {
        (1, Some(one)) => name(one),
        (n, _) => items_word(n),
    }
}

impl Deed {
    fn new(what: String, way: Way) -> Self {
        // a way with only a part of it would leave the rest behind without a word
        let way = if way.count() > MOST { Way::Never(format!("it affects more than {MOST} files and folders")) } else { way };
        Self { what, way, stays: None, out: vec![] }
    }

    /// A copy or a move into the folder `dest` that ended so. None when it changed nothing.
    pub fn transfer(mv: bool, dest: &Path, done: &[(PathBuf, PathBuf)], placed: &[Placed]) -> Option<Self> {
        if placed.is_empty() {
            return None;
        }
        // Cancel can end it before the first of them was all there
        let what = if done.is_empty() { named(placed.iter().map(|p| &p.src)) } else { named(done.iter().map(|(src, _)| src)) };
        let what = format!("{what} {} to {}", if mv { "moved" } else { "copied" }, name(dest));
        let gone = placed.iter().filter(|p| p.replaced).count();
        if mv {
            // nothing is moved into a trash: what came out of one is deleted again
            let binned = placed.iter().all(|p| fileops::trash_of(&p.src).is_some());
            let way = if binned { Way::Trash(placed.iter().map(|p| p.dst.clone()).collect()) } else { way_back(placed, vec![]) };
            let mut deed = Self::new(what, way);
            deed.out = if binned { placed.iter().map(|p| p.src.clone()).collect() } else { vec![] };
            deed.stays = (gone > 0)
                .then(|| format!("{} {} replaced and can't be restored", items_word(gone), if gone == 1 { "was" } else { "were" }));
            return Some(deed);
        }
        // without the copy that replaced another neither would be there
        let new: Vec<PathBuf> = placed.iter().filter(|p| !p.replaced).map(|p| p.dst.clone()).collect();
        if new.is_empty() {
            return Some(Self::new(what, Way::Never("what was replaced is gone".into())));
        }
        let mut deed = Self::new(what, Way::Trash(new));
        deed.stays = (gone > 0).then(|| match gone {
            1 => "1 item that replaced another was kept".into(),
            n => format!("{} that replaced others were kept", items_word(n)),
        });
        Some(deed)
    }

    /// What has another name now; the first `asked` of them are what the user renamed, the others are drawings of these. None when
    /// nothing was.
    pub fn renamed(done: &[Pair], asked: usize) -> Option<Self> {
        let what = match done {
            [] => return None,
            [one, ..] if asked == 1 => format!("{} renamed to {}", name(&one.from), name(&one.to)),
            _ => format!("{} renamed", items_word(asked)),
        };
        let back = Renamed::back(done);
        Some(Self::new(what, if back.len() == 1 { Way::Move(back, vec![]) } else { Way::Names(back) }))
    }

    /// A new file or folder, or what came out of an archive.
    pub fn made(what: &str, new: Vec<PathBuf>) -> Option<Self> {
        (!new.is_empty()).then(|| Self::new(format!("{} {what}", named(new.iter())), Way::Trash(new)))
    }

    pub fn trashed(items: Vec<Binned>) -> Option<Self> {
        let places: Vec<&PathBuf> = items.iter().map(|b| &b.place).collect();
        (!items.is_empty()).then(|| Self::new(format!("{} deleted", named(places.into_iter())), Way::Restore(items.clone())))
    }

    /// The `items` of a trash are `back` where they were.
    pub fn restored(back: Vec<PathBuf>, trash: &str, items: Vec<PathBuf>) -> Option<Self> {
        let what = format!("{} restored from the {trash}", named(back.iter()));
        (!back.is_empty()).then(|| Self { out: items, ..Self::new(what, Way::Trash(back)) })
    }

    /// `n` things that no trash has.
    pub fn deleted_for_good(n: usize) -> Option<Self> {
        (n > 0).then(|| Self::new(format!("{} permanently deleted", items_word(n)), Way::Never("no copy was kept".into())))
    }
}

/// Which of the two is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Undo,
    Redo,
}

/// Why nothing is taken back or done again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum No {
    /// There is nothing.
    Nothing,
    /// A window is still at one.
    Busy(String),
    /// This drive is not there now. The step stays.
    Gone { what: String, drive: String },
    /// It has no way. It is off the list now, so that the one before it can be reached.
    Never { what: String, why: String },
}

/// What was done, for all windows: a file, or without a runtime folder this window's own memory. A copy is the same one.
#[derive(Clone, Default)]
pub struct Journal {
    file: Option<PathBuf>,
    own: Arc<Mutex<Vec<Step>>>,
}

/// The steps, nobody else at them until it is dropped.
struct Held<'a> {
    steps: Vec<Step>,
    journal: &'a Journal,
    own: Option<MutexGuard<'a, Vec<Step>>>,
    _lock: Option<File>,
}

impl Held<'_> {
    fn save(mut self) {
        let mut left = MOST;
        // the oldest go first
        let keep = self.steps.iter().rev().take(STEPS).take_while(|s| left.checked_sub(s.way.count()).map(|l| left = l).is_some()).count();
        self.steps.drain(..self.steps.len() - keep);
        match (&mut self.own, &self.journal.file) {
            (Some(own), _) => **own = std::mem::take(&mut self.steps),
            (None, Some(file)) => {
                if let Err(e) = write(file, &self.steps) {
                    // old steps would be taken for the last ones
                    eprintln!("minos: what was done cannot be kept: {e}");
                    let _ = std::fs::remove_file(file);
                }
            }
            (None, None) => {}
        }
    }
}

fn write(file: &Path, steps: &[Step]) -> io::Result<()> {
    use std::io::Write;
    let new = file.with_extension("new");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
    f.write_all(&serde_json::to_vec(steps)?)?;
    std::fs::rename(&new, file)
}

/// Whether the Minos `pid` still runs.
fn alive(pid: u32) -> bool {
    pid == std::process::id() || std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "minos")
}

impl Step {
    fn is_busy(&self) -> bool {
        self.busy.is_some_and(alive)
    }
}

/// The last thing done, or the first one taken back: where it is.
pub fn next(steps: &[Step], side: Side) -> Option<usize> {
    match side {
        Side::Undo => steps.iter().rposition(|s| !s.undone),
        Side::Redo => steps.iter().position(|s| s.undone),
    }
}

/// The steps that know one of these `items` of a trash hear that it is out of it.
fn went_out(steps: &mut [Step], items: &[PathBuf]) {
    if items.is_empty() {
        return;
    }
    let items: HashSet<&PathBuf> = items.iter().collect();
    for way in steps.iter_mut().map(|s| &mut s.way) {
        if let Way::Restore(all) = way {
            all.iter_mut().filter(|b| items.contains(&b.item)).for_each(|b| b.out = true);
        }
    }
}

/// What was out went into the trash again, as `new`: the steps that know it find it there.
fn came_in(steps: &mut [Step], new: &[Binned]) {
    let new: HashMap<&PathBuf, &Binned> = new.iter().map(|b| (&b.place, b)).collect();
    for way in steps.iter_mut().map(|s| &mut s.way) {
        if let Way::Restore(all) = way {
            for b in all.iter_mut().filter(|b| b.out) {
                if let Some(is) = new.get(&b.place) {
                    *b = (*is).clone();
                }
            }
        }
    }
}

impl Journal {
    /// The one all windows of this session share.
    pub fn shared() -> Self {
        Self::at(std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("minos")))
    }

    /// In the folder `dir`, which is made when it is missing.
    pub fn at(dir: Option<PathBuf>) -> Self {
        let made = dir.filter(|d| std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d).is_ok());
        Self { file: made.map(|d| d.join("done.json")), own: Default::default() }
    }

    fn held(&self) -> Held<'_> {
        if let Some(file) = &self.file {
            let lock = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(file.with_extension("lock"));
            if let Ok(lock) = lock.and_then(|l| l.lock().map(|()| l)) {
                return Held { steps: self.steps(), journal: self, own: None, _lock: Some(lock) };
            }
        }
        let own = self.own.lock().unwrap_or_else(|e| e.into_inner());
        Held { steps: own.clone(), journal: self, own: Some(own), _lock: None }
    }

    /// All steps, the oldest first.
    pub fn steps(&self) -> Vec<Step> {
        match &self.file {
            Some(file) => std::fs::read(file).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default(),
            None => self.own.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        }
    }

    /// Another one after a change by any window.
    pub fn version(&self) -> (u64, u64, i64) {
        match &self.file {
            Some(file) => std::fs::metadata(file).map_or((0, 0, 0), |m| (m.ino(), m.len(), m.mtime_nsec())),
            None => {
                let own = self.own.lock().unwrap_or_else(|e| e.into_inner());
                (own.last().map_or(0, |s| s.id), own.len() as u64, own.iter().filter(|s| s.undone).count() as i64)
            }
        }
    }

    /// Something was done. What was taken back before it cannot be done again any more.
    pub fn add(&self, deed: impl Into<Option<Deed>>) {
        let Some(Deed { what, way, stays, out }) = deed.into() else { return };
        let mounts = places::mountinfo();
        let mut drives: Vec<PathBuf> = way.folders().into_iter().filter_map(|d| places::mount_of(&mounts, d)).map(|m| m.point).collect();
        drives.sort();
        drives.dedup();
        let mut held = self.held();
        held.steps.retain(|s| !s.undone || s.is_busy());
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        // by the time, so that none is used again: another window can still show a step that is gone
        let id = held.steps.iter().map(|s| s.id + 1).max().unwrap_or(0).max(now.as_micros() as u64);
        let at = now.as_secs();
        went_out(&mut held.steps, &out);
        held.steps.push(Step { id, what, at, undone: false, way, stays, drives, busy: None });
        held.save();
    }

    /// The step to take back or to do again now, which no other window gets until [`Journal::end`] or [`Journal::keep`].
    pub fn begin(&self, side: Side) -> Result<Step, No> {
        let mut held = self.held();
        if let Some(s) = held.steps.iter().find(|s| s.is_busy()) {
            return Err(No::Busy(s.what.clone()));
        }
        let i = next(&held.steps, side).ok_or(No::Nothing)?;
        let step = &mut held.steps[i];
        if let Way::Never(why) = &step.way {
            let no = No::Never { what: step.what.clone(), why: why.clone() };
            held.steps.remove(i);
            held.save();
            return Err(no);
        }
        let mounts = places::mountinfo();
        // its folder is still there without it, on the drive below
        if let Some(gone) = step.drives.iter().find(|d| places::mount_of(&mounts, d).is_none_or(|m| m.point != **d)) {
            return Err(No::Gone { what: step.what.clone(), drive: places::drive_name(gone) });
        }
        step.busy = Some(std::process::id());
        let step = step.clone();
        held.save();
        Ok(step)
    }

    /// It is on its other side now, and `back` is the way back. None: there is nothing left of it, and it is off the list.
    pub fn end(&self, id: u64, back: Option<Way>) {
        let mut held = self.held();
        let Some(i) = held.steps.iter().position(|s| s.id == id) else { return };
        if let (Some(_), Way::Restore(all)) = (&back, &held.steps[i].way) {
            let out: Vec<PathBuf> = all.iter().map(|b| b.item.clone()).collect();
            went_out(&mut held.steps, &out);
        }
        if let Some(Way::Restore(new)) = &back {
            came_in(&mut held.steps, new);
        }
        // something else was done meanwhile: it is too late to do this one again
        let late = held.steps[i + 1..].iter().any(|s| !s.undone);
        let step = &mut held.steps[i];
        match back {
            Some(way) if !late || step.undone => (step.way, step.undone, step.busy) = (way, !step.undone, None),
            _ => drop(held.steps.remove(i)),
        }
        held.save();
    }

    /// Nothing came of it: it is as it was.
    pub fn keep(&self, id: u64) {
        let mut held = self.held();
        if let Some(s) = held.steps.iter_mut().find(|s| s.id == id) {
            s.busy = None;
        }
        held.save();
    }
}

/// What became of things that were to come out of the trash again.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Back {
    /// Where they are now.
    pub back: Vec<PathBuf>,
    /// Something else has the place of these: they are still in the trash.
    pub taken: Vec<Pair>,
    pub failed: Vec<String>,
}

/// Puts `items` back where they were.
pub fn restore(items: &[Binned]) -> Back {
    let mut out = Back::default();
    for group in items.chunk_by(|a, b| a.item.parent() == b.item.parent()) {
        let Some(root) = fileops::trash_of(&group[0].item) else {
            out.failed.extend(group.iter().map(|b| format!("{} is no longer in the trash", name(&b.place))));
            continue;
        };
        let bin = Bin::at(&root);
        let mut go = vec![];
        for b in group {
            let id = b.item.file_name().unwrap_or_default();
            if !bin.as_ref().is_ok_and(|bin| bin.record(id).is_ok_and(|r| r == b.record)) {
                out.failed.push(format!("{} is no longer in the trash", name(&b.place)));
            } else if there(&b.place).is_ok_and(|p| p.is_some()) {
                out.taken.push(Pair { from: b.item.clone(), to: b.place.clone() });
            } else {
                go.push(b.item.clone());
            }
        }
        if !go.is_empty() {
            let r = fileops::restore_from_trash(&root, &go);
            out.failed.extend(r.not_written());
            out.back.extend(r.back);
            out.failed.extend(r.failed);
        }
    }
    out
}

/// The way back from a move that put things so, and `made` these folders for them.
fn way_back(placed: &[Placed], made: Vec<PathBuf>) -> Way {
    Way::Move(placed.iter().map(|p| Pair { from: p.dst.clone(), to: p.src.clone() }).collect(), made)
}

impl Step {
    /// The way back when a move ended this step: what came out of the trash (`back` did so before) goes there again. None when
    /// nothing went.
    pub fn moved(&self, back: Vec<PathBuf>, placed: &[Placed], made: Vec<PathBuf>) -> Option<Way> {
        let way = match &self.way {
            Way::Restore(_) => Way::Trash(back.into_iter().chain(placed.iter().map(|p| p.dst.clone())).collect()),
            _ => way_back(placed, made),
        };
        (way.count() > 0).then(|| Deed::new(String::new(), way).way)
    }
}

/// The status line after a step was taken back or done again; `problems`: what did not go.
pub fn status(step: &Step, side: Side, problems: &[String]) -> String {
    let mut parts = vec![format!("{}: {}", if side == Side::Undo { "Undone" } else { "Redone" }, step.what)];
    parts.extend(step.stays.iter().filter(|_| side == Side::Undo).cloned());
    parts.extend(trouble(problems));
    parts.join("; ")
}

/// The same when nothing of it went.
pub fn status_not(step: &Step, side: Side, problems: &[String]) -> String {
    let mut parts = vec![format!("{}: {}", if side == Side::Undo { "Couldn't undo" } else { "Couldn't redo" }, step.what)];
    parts.extend(trouble(problems));
    parts.join("; ")
}

/// The first of `problems`, and how many there are.
pub fn trouble(problems: &[String]) -> Option<String> {
    match problems {
        [] => None,
        [one] => Some(one.clone()),
        [first, ..] => Some(format!("{} failed: {first}", problems.len())),
    }
}

impl No {
    /// The status line for it.
    pub fn said(&self, side: Side) -> String {
        let (word, done) = if side == Side::Undo { ("undo", "undone") } else { ("redo", "redone") };
        match self {
            No::Nothing => format!("There's nothing to {word}"),
            No::Busy(what) => format!("Still in progress: {what}"),
            No::Gone { what, drive } => format!("{what}: can't be {done} while {drive} isn't connected"),
            No::Never { what, why } => format!("{what}: can't be {done} because {why}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fileops::{put_back_at, transfer, Decision, Outcome, Progress};
    use crate::flush::Drives;
    use std::fs::{create_dir_all, exists, read_to_string, write};
    use std::os::unix::ffi::OsStrExt;

    struct Tmp(PathBuf);

    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("minos-undo-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            create_dir_all(&p).unwrap();
            Self(p)
        }

        fn at(&self, p: &str) -> PathBuf {
            self.0.join(p)
        }

        /// A file with these words.
        fn file(&self, p: &str, text: &str) -> PathBuf {
            let p = self.at(p);
            create_dir_all(p.parent().unwrap()).unwrap();
            write(&p, text).unwrap();
            p
        }

        fn journal(&self) -> Journal {
            Journal::at(Some(self.at("run/minos")))
        }

        /// Every file under it and its words.
        fn files(&self, dir: &str) -> Vec<(String, String)> {
            fn look(top: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
                for e in std::fs::read_dir(dir).unwrap().flatten() {
                    let name = e.path().strip_prefix(top).unwrap().to_str().unwrap().to_string();
                    if e.path().is_dir() {
                        out.push((name + "/", String::new()));
                        look(top, &e.path(), out);
                    } else {
                        out.push((name, read_to_string(e.path()).unwrap()));
                    }
                }
            }
            let mut out = vec![];
            look(&self.at(dir), &self.at(dir), &mut out);
            out.sort();
            out
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn deed(what: &str, n: usize) -> Deed {
        Deed::new(what.into(), Way::Trash(vec!["/x/y".into(); n]))
    }

    fn whats(j: &Journal) -> Vec<(String, bool)> {
        j.steps().into_iter().map(|s| (s.what, s.undone)).collect()
    }

    fn put(ways: &[Pair], answer: Option<Decision>) -> (Outcome, usize) {
        let mut asked = 0;
        let ask = &mut |_: &Path, _: &Path| {
            asked += 1;
            answer
        };
        let out = put_back_at(ways, &[], ask, &Progress::default(), Arc::new(Drives));
        (out, asked)
    }

    fn moved(srcs: &[PathBuf], dest: &Path, answer: Option<Decision>) -> Outcome {
        transfer(srcs, dest, true, &mut |_, _| answer, &Progress::default(), Arc::new(Drives))
    }

    fn ways(way: Way) -> Vec<Pair> {
        let Way::Move(ways, _) = way else { panic!("{way:?}") };
        ways
    }

    #[test]
    fn all_windows_have_the_same_steps_one_at_a_time() {
        let t = Tmp::new("shared");
        let (one, two) = (t.journal(), t.journal());
        assert_eq!(one.begin(Side::Undo), Err(No::Nothing));
        one.add(deed("a", 1));
        let before = one.version();
        two.add(deed("b", 1));
        assert_ne!(one.version(), before, "the other window hears of it");
        assert_eq!(whats(&one), [("a".into(), false), ("b".into(), false)]);

        let step = one.begin(Side::Undo).unwrap();
        assert_eq!(step.what, "b");
        assert_eq!(two.begin(Side::Undo), Err(No::Busy("b".into())), "not the one before it meanwhile");
        one.end(step.id, Some(Way::Restore(vec![])));
        assert_eq!(whats(&two), [("a".into(), false), ("b".into(), true)]);
        let step = two.begin(Side::Redo).unwrap();
        assert_eq!((step.what.as_str(), step.way), ("b", Way::Restore(vec![])), "it goes the way it was given back");
        two.keep(step.id);
        assert_eq!(whats(&one), [("a".into(), false), ("b".into(), true)], "nothing came of it");

        // both taken back, the first one is done again first
        let step = one.begin(Side::Undo).unwrap();
        one.end(step.id, Some(Way::Trash(vec![])));
        assert_eq!(one.begin(Side::Undo), Err(No::Nothing));
        let step = one.begin(Side::Redo).unwrap();
        assert_eq!(step.what, "a");
        one.end(step.id, Some(Way::Trash(vec![])));
        // something new: b cannot be done again any more
        let b = one.steps()[1].id;
        two.add(deed("c", 1));
        one.end(b, None);
        assert_eq!(whats(&one), [("a".into(), false), ("c".into(), false)]);
        assert_eq!(one.begin(Side::Redo), Err(No::Nothing));

        let mode = |p: &str| std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(t.at(p)).unwrap().permissions()) & 0o777;
        assert_eq!((mode("run/minos"), mode("run/minos/done.json")), (0o700, 0o600), "nobody else reads the names of the files");
    }

    #[test]
    fn a_window_that_ended_in_the_middle_holds_nobody_up() {
        let t = Tmp::new("dead");
        let j = t.journal();
        j.add(deed("a", 1));
        let mut held = j.held();
        // (process 1 runs, but is no Minos)
        held.steps[0].busy = Some(1);
        held.save();
        assert_eq!(j.begin(Side::Undo).unwrap().what, "a");
    }

    #[test]
    fn what_is_done_while_a_step_goes_back_makes_it_too_late_to_do_that_again() {
        let j = Journal::at(None);
        j.add(deed("a", 1));
        let step = j.begin(Side::Undo).unwrap();
        j.add(deed("b", 1));
        j.end(step.id, Some(Way::Restore(vec![])));
        assert_eq!(whats(&j), [("b".into(), false)]);
        // done again meanwhile: it can be taken back, after the later one
        let step = j.begin(Side::Undo).unwrap();
        j.end(step.id, Some(Way::Restore(vec![])));
        let step = j.begin(Side::Redo).unwrap();
        j.add(deed("c", 1));
        j.end(step.id, Some(Way::Trash(vec![])));
        assert_eq!(whats(&j), [("b".into(), false), ("c".into(), false)]);
    }

    #[test]
    fn it_does_not_grow_without_end() {
        let j = Journal::at(None);
        (0..STEPS + 5).for_each(|i| j.add(deed(&i.to_string(), 1)));
        assert_eq!((whats(&j).len(), whats(&j)[0].0.as_str()), (STEPS, "5"), "the oldest went");
        j.add(deed("many", MOST));
        assert_eq!(whats(&j).len(), 1);
        j.add(deed("more", 1));
        assert_eq!(whats(&j), [("more".into(), false)]);
        // one that is too much for it says so, and does not hide what was before it
        j.add(Deed::made("made", vec!["/x".into(); MOST + 1]));
        let no = j.begin(Side::Undo).unwrap_err();
        assert_eq!(
            no.said(Side::Undo),
            "50001 items made: can't be undone because it affects more than 50000 files and folders",
            "a part of it only would leave the rest behind"
        );
        assert_eq!(j.begin(Side::Undo).unwrap().what, "more");
    }

    #[test]
    fn a_name_that_is_no_text_comes_back_as_it_was() {
        let t = Tmp::new("bytes");
        let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/x/caf\xe9.txt"));
        t.journal().add(Deed::renamed(&[Pair { from: odd.clone(), to: "/x/b".into() }], 1).unwrap());
        t.journal().add(Deed::made("made", vec![odd.clone()]));
        t.journal().add(Deed::trashed(vec![Binned { item: odd.clone(), record: "r".into(), place: odd.clone(), out: false }]));
        let steps = t.journal().steps();
        assert_eq!(steps[0].way, Way::Move(vec![Pair { from: "/x/b".into(), to: odd.clone() }], vec![]));
        assert_eq!(steps[1].way, Way::Trash(vec![odd.clone()]));
        assert_eq!(steps[2].way, Way::Restore(vec![Binned { item: odd.clone(), record: "r".into(), place: odd, out: false }]));
        // half a file is no reason to stop, nor is one of a later Minos
        write(t.at("run/minos/done.json"), "[{\"id\":1,").unwrap();
        assert_eq!(t.journal().steps(), []);
        t.journal().add(deed("a", 1));
        assert_eq!(whats(&t.journal()), [("a".into(), false)]);
    }

    #[test]
    fn a_step_waits_for_its_drive() {
        let j = Journal::at(None);
        j.add(deed("a", 1));
        assert_eq!(j.steps()[0].drives.len(), 1, "it knows the drive");
        let mut held = j.held();
        held.steps[0].drives = vec!["/run/media/someone/STICK".into()];
        held.save();
        let no = j.begin(Side::Undo).unwrap_err();
        assert_eq!(no.said(Side::Undo), "a: can't be undone while STICK isn't connected");
        assert_eq!(whats(&j), [("a".into(), false)], "it can when that is back");
    }

    #[test]
    fn what_no_trash_has_says_so_once_and_the_one_before_it_can_be_reached() {
        let j = Journal::at(None);
        j.add(deed("a", 1));
        j.add(Deed::deleted_for_good(2));
        assert_eq!(
            j.begin(Side::Undo).unwrap_err().said(Side::Undo),
            "2 items permanently deleted: can't be undone because no copy was kept"
        );
        assert_eq!(j.begin(Side::Undo).unwrap().what, "a");
    }

    /// A folder moved to where one of its name is goes into that. Taken back, only what came goes, and what was there stays.
    #[test]
    fn a_folder_that_was_merged_comes_apart_again() {
        let t = Tmp::new("merge");
        for (f, text) in
            [("from/trip/a.txt", "a"), ("from/trip/deep/b.txt", "b"), ("from/trip/same/c.txt", "c"), ("from/trip/same/e.txt", "new")]
        {
            t.file(f, text);
        }
        t.file("to/trip/mine.txt", "mine");
        t.file("to/trip/same/d.txt", "d");
        t.file("to/trip/same/e.txt", "old one");
        let (from, to) = (t.files("from"), t.files("to"));
        let out = moved(&[t.at("from/trip")], &t.at("to"), Some(Decision::Replace));
        assert!(!exists(t.at("from/trip")).unwrap());
        let deed = Deed::transfer(true, &t.at("to"), &out.done, &out.placed).unwrap();
        assert_eq!((deed.what.as_str(), deed.stays.as_deref()), ("trip moved to to", Some("1 item was replaced and can't be restored")));
        let (back, asked) = put(&ways(deed.way), None);
        assert_eq!((back.stats.errors.as_slice(), asked, back.stopped), (&[][..], 0, false));
        assert_eq!(t.files("from"), from, "all of it is back, folders too");
        let left: Vec<_> = to.into_iter().filter(|(n, _)| n != "trip/same/e.txt").collect();
        assert_eq!(t.files("to"), left, "what was there stays; what was replaced is gone, as it was said");

        // and again
        let (again, asked) = put(&ways(way_back(&back.placed, vec![])), None);
        assert_eq!((again.stats.errors.as_slice(), asked), (&[][..], 0));
        assert_eq!(read_to_string(t.at("to/trip/same/e.txt")).unwrap(), "new");
        assert_eq!(read_to_string(t.at("to/trip/deep/b.txt")).unwrap(), "b");
    }

    #[test]
    fn a_place_that_was_taken_meanwhile_is_asked_about() {
        let t = Tmp::new("taken");
        let (src, dst) = (t.file("from/a.txt", "a"), t.at("to/a.txt"));
        create_dir_all(t.at("to")).unwrap();
        let out = moved(std::slice::from_ref(&src), &t.at("to"), None);
        let back = ways(way_back(&out.placed, vec![]));
        assert_eq!(back, [Pair { from: dst.clone(), to: src.clone() }]);
        t.file("from/a.txt", "another one");
        let read = |p: &Path| read_to_string(p).unwrap();

        // Stop, and Skip: both stay where they are
        let (out, asked) = put(&back, None);
        assert_eq!((asked, out.stopped, out.placed.len()), (1, true, 0));
        let (out, asked) = put(&back, Some(Decision::Skip));
        assert_eq!((asked, out.stats.skipped, out.placed.len()), (1, 1, 0));
        assert_eq!((read(&src), read(&dst)), ("another one".into(), "a".into()));
        // both kept: the way on from there is from its new name
        let (out, _) = put(&back, Some(Decision::KeepBoth));
        let new = t.at("from/a (2).txt");
        assert_eq!((read(&src), read(&new)), ("another one".into(), "a".into()));
        assert_eq!(way_back(&out.placed, vec![]), Way::Move(vec![Pair { from: new, to: dst.clone() }], vec![]));

        // it is not there any more
        let (out, asked) = put(&back, None);
        assert_eq!((asked, out.gone, out.placed.len()), (0, 1, 0));
        assert_eq!(out.stats.errors.len(), 1);
    }

    #[test]
    fn a_folder_that_is_gone_is_made_again_on_the_way_back() {
        let t = Tmp::new("folder");
        let src = t.file("from/deep/a.txt", "a");
        create_dir_all(t.at("to")).unwrap();
        let out = moved(std::slice::from_ref(&src), &t.at("to"), None);
        std::fs::remove_dir_all(t.at("from")).unwrap();
        let (out, _) = put(&ways(way_back(&out.placed, vec![])), None);
        assert_eq!((out.stats.errors.as_slice(), read_to_string(&src).unwrap()), (&[][..], "a".into()));
        assert_eq!(out.made, [t.at("from/deep"), t.at("from")]);
        // gone the other way again it leaves none of them, but for one that somebody else uses by now
        let again = |out: &Outcome| {
            let ways = ways(way_back(&out.placed, vec![]));
            put_back_at(&ways, &out.made, &mut |_, _| None, &Progress::default(), Arc::new(Drives))
        };
        let there = again(&out);
        assert_eq!(t.files(""), [("to/".into(), String::new()), ("to/a.txt".into(), "a".into())]);
        let out = again(&there);
        t.file("from/other.txt", "other");
        again(&out);
        assert!(!exists(t.at("from/deep")).unwrap() && exists(t.at("from/other.txt")).unwrap());
        std::fs::remove_dir_all(t.at("from")).unwrap();
        t.file("from/deep/a.txt", "a");
        // a folder does not go into itself that way
        let (dir, inside) = (t.at("from"), t.at("from/deep/more/from"));
        let (out, _) = put(&[Pair { from: dir.clone(), to: inside }], None);
        assert_eq!((out.placed.len(), out.stats.errors.len()), (0, 1));
        assert_eq!(t.files("from"), [("deep/".into(), String::new()), ("deep/a.txt".into(), "a".into())], "and nothing was made in it");
    }

    #[test]
    fn across_drives_it_goes_there_and_back() {
        use std::os::unix::fs::MetadataExt;
        let t = Tmp::new("far");
        let far = PathBuf::from("/dev/shm").join(t.0.file_name().unwrap());
        let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
        if create_dir_all(&far).is_err() || dev(&far) == dev(&t.0) {
            return eprintln!("skipped: /dev/shm is no second file system");
        }
        let far = Tmp(far);
        t.file("trip/a.txt", "a");
        t.file("trip/deep/b.txt", "b");
        let one = t.file("one.txt", "one");
        let was = t.files("");
        let out = moved(&[t.at("trip"), one], &far.0, None);
        assert_eq!((out.stats.errors.as_slice(), out.placed.len()), (&[][..], 2), "a new folder counts once, with all in it");
        assert_eq!(t.files(""), []);
        let (out, asked) = put(&ways(way_back(&out.placed, vec![])), None);
        assert_eq!((out.stats.errors.as_slice(), asked), (&[][..], 0));
        assert_eq!((t.files(""), far.files("")), (was, vec![]));
    }

    #[test]
    fn a_copy_is_taken_back_without_what_was_there() {
        let t = Tmp::new("copy");
        let srcs = [t.file("from/a.txt", "a"), t.file("from/b.txt", "b")];
        t.file("to/b.txt", "another b");
        let copy = |srcs: &[PathBuf], to: &str| {
            let out = transfer(srcs, &t.at(to), false, &mut |_, _| Some(Decision::Replace), &Progress::default(), Arc::new(Drives));
            Deed::transfer(false, &t.at(to), &out.done, &out.placed)
        };
        let both = copy(&srcs, "to").unwrap();
        assert_eq!(both.what, "2 items copied to to");
        assert_eq!(both.way, Way::Trash(vec![t.at("to/a.txt")]), "without the second one neither b would be left");
        assert_eq!(both.stays.as_deref(), Some("1 item that replaced another was kept"));
        assert_eq!(copy(&srcs, "to"), None, "the same files are there: nothing was done");
        assert_eq!(copy(&srcs[..1], "from").unwrap().way, Way::Trash(vec![t.at("from/a (2).txt")]));
        t.file("to/a.txt", "changed");
        assert_eq!(copy(&srcs[..1], "to").unwrap().way, Way::Never("what was replaced is gone".into()));
    }

    /// Deleted, restored by hand, and both taken back: each time it goes into the trash it has another name or date there.
    #[test]
    fn a_step_finds_what_another_one_put_into_the_trash_again() {
        let j = Journal::at(None);
        let bin = |n: u32| Binned { item: format!("/t/files/{n}").into(), record: n.to_string(), place: "/h/a".into(), out: false };
        let ways = |j: &Journal| j.steps().into_iter().map(|s| s.way).collect::<Vec<_>>();
        let go = |side, back: Way| {
            let step = j.begin(side).unwrap();
            j.end(step.id, Some(back));
            step.way
        };
        let there = || Way::Trash(vec!["/h/a".into()]);
        // an older one of the same place, which is nobody's business
        j.add(Deed::trashed(vec![bin(9)]));
        j.add(Deed::trashed(vec![bin(1)]));
        j.add(Deed::restored(vec!["/h/a".into()], "Trash", vec!["/t/files/1".into()]));
        go(Side::Undo, Way::Restore(vec![bin(2)]));
        assert_eq!(ways(&j), [9, 2, 2].map(|n| Way::Restore(vec![bin(n)])), "the first step finds it");
        assert_eq!(go(Side::Undo, there()), Way::Restore(vec![bin(2)]));
        go(Side::Redo, Way::Restore(vec![bin(3)]));
        assert_eq!(ways(&j), [9, 3, 3].map(|n| Way::Restore(vec![bin(n)])), "and so does the second");
        assert_eq!(go(Side::Redo, there()), Way::Restore(vec![bin(3)]));
        go(Side::Undo, Way::Restore(vec![bin(4)]));
        assert_eq!(go(Side::Undo, there()), Way::Restore(vec![bin(4)]));
        assert_eq!(j.begin(Side::Undo).unwrap().way, Way::Restore(vec![bin(9)]));
    }

    /// Nothing is ever moved into a trash, so what was dragged out of one is deleted again.
    #[test]
    fn what_was_moved_out_of_a_trash_is_deleted_again() {
        // SAFETY: always succeeds
        let item = PathBuf::from(format!("/m/stick/.Trash-{}/files/a", unsafe { libc::geteuid() }));
        assert!(fileops::trash_of(&item).is_some());
        let placed = [Placed { src: item.clone(), dst: "/h/a".into(), replaced: false }];
        let deed = Deed::transfer(true, Path::new("/h"), &[(item.clone(), "/h/a".into())], &placed).unwrap();
        assert_eq!((deed.way, deed.out), (Way::Trash(vec!["/h/a".into()]), vec![item]));
    }

    /// What was in the trash and has its place taken moves out of it when the user says how; doing that again deletes it again.
    #[test]
    fn a_step_that_ended_with_a_move_knows_its_way_back() {
        let step = |way| Step { id: 1, what: "x".into(), at: 0, undone: false, way, stays: None, drives: vec![], busy: None };
        let placed = [Placed { src: "/t/files/b".into(), dst: "/h/b (2)".into(), replaced: false }];
        let trash = step(Way::Restore(vec![]));
        assert_eq!(trash.moved(vec!["/h/a".into()], &placed, vec![]), Some(Way::Trash(vec!["/h/a".into(), "/h/b (2)".into()])));
        assert_eq!(trash.moved(vec![], &[], vec![]), None);
        let mv = step(Way::Move(vec![], vec![]));
        assert_eq!(
            mv.moved(vec![], &placed, vec!["/t/files".into()]),
            Some(Way::Move(vec![Pair { from: "/h/b (2)".into(), to: "/t/files/b".into() }], vec!["/t/files".into()]))
        );
    }
}
