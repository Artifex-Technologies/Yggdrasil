//! File operations: copy, move, rename, new folder, and putting back what is in the trash (trash.rs puts it there).

use std::collections::{HashSet, VecDeque};
use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::cloud;
use crate::drives;
use crate::flush::{self, Drive, Kind, What};
use crate::hidden;
use crate::notes;
use crate::places;
use crate::tagged;
use crate::undo::{self, Pair};

// emptying the trash and removing for good: shared with Settings' Free up space
pub(crate) use yggdrasil_trash::dir::remove_tree;
use yggdrasil_trash::dir::{digest, no_such_step, why, Dir, Reads, SMALL};
use yggdrasil_trash::turn::{Turn, PATIENCE};
use yggdrasil_trash::{beside, drive_top, Bin, Claim};
pub use yggdrasil_trash::{delete_for_good, delete_from_trash, empty_trash, empty_trash_seen, refused, trash_items, Asked, Emptied, Work};

/// `name`, then `name (2)`, `name (3)` ... in `dir`, without end.
pub fn candidates<'a>(dir: &'a Path, name: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    std::iter::once(dir.join(name)).chain((2u64..).map(move |n| dir.join(format!("{stem} ({n}){ext}"))))
}

/// What is at `p`: a file, a folder, or a link (one that points nowhere is there too; `exists` would follow it and call the name
/// free). None when nothing is. A drive that cannot tell is an error, and never a free name.
pub(crate) fn there(p: &Path) -> io::Result<Option<Metadata>> {
    match std::fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// What has the name of `p` but for its capitals, in a cloud that has one file for both. The drive calls such a name free, and what gets
/// it goes over that one in the cloud.
pub(crate) fn other_capitals(p: &Path) -> io::Result<Option<PathBuf>> {
    if folds(folder(p)) {
        like(p)
    } else {
        Ok(None)
    }
}

/// Whether the folder `dir` is in such a cloud.
pub(crate) fn folds(dir: &Path) -> bool {
    #[cfg(test)]
    if tests::FOLDS.get() {
        return true;
    }
    drives::fold(&yggdrasil_conf::dirs::state(), &places::mountinfo(), dir)
}

/// Something else in the folder of `p` that has its name but for the capitals, when nothing has the name as it is.
fn like(p: &Path) -> io::Result<Option<PathBuf>> {
    if there(p)?.is_some() {
        return Ok(None);
    }
    let (dir, name) = (folder(p), any_case(Path::new(p.file_name().unwrap_or_default())));
    let names = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        names => names?,
    };
    for e in names {
        let other = e?.file_name();
        if any_case(Path::new(&other)) == name {
            return Ok(Some(dir.join(other)));
        }
    }
    Ok(None)
}

/// The folder that the name `p` is in.
fn folder(p: &Path) -> &Path {
    p.parent().unwrap_or(Path::new("/"))
}

/// Makes something new at `p` in a turn: another Minos may have looked just now, and be about to put something there.
fn make_new<T>(prog: &Progress, p: &Path, make: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    let _turn = prog.turn_for(p)?;
    make(p)
}

/// Makes the folder `dir`, and those it is in, where they are missing. Whether it was.
pub(crate) fn make_dirs(prog: &Progress, dir: &Path) -> io::Result<bool> {
    if dir.is_dir() {
        return Ok(false);
    }
    if let Some(up) = dir.parent() {
        make_dirs(prog, up)?;
    }
    match make_new(prog, dir, |p| std::fs::create_dir(p)) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(false),
        r => r.map(|()| true),
    }
}

/// `name`, or `name (2)`, `name (3)` ... if something already exists in `dir`. By the time it is used it can be taken: what makes
/// something there has to fail then.
pub fn unique_path(dir: &Path, name: &str) -> io::Result<PathBuf> {
    free_now(candidates(dir, name))
}

/// The first of `names` that nothing has now.
pub(crate) fn free_now(names: impl Iterator<Item = PathBuf>) -> io::Result<PathBuf> {
    for p in names {
        if there(&p)?.is_none() && other_capitals(&p)?.is_none() {
            return Ok(p);
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Makes something new at the first of `names` that is free. `make` fails with `AlreadyExists` where something is.
fn first_free(names: impl Iterator<Item = PathBuf>, make: impl Fn(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
    for p in names {
        if other_capitals(&p)?.is_some() {
            continue;
        }
        match make(&p) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            r => return r.map(|()| p),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Moves `from` to the first of `names` that is free, and never over anything ([`rename_no_replace`]): which one.
pub(crate) fn move_to_first_free(from: &Path, names: impl Iterator<Item = PathBuf>) -> io::Result<PathBuf> {
    first_free(names, |to| rename_no_replace(from, to))
}

/// The same for something unpacked: into `dir` as `name`, or `name (2)`, `name (3)` ...
pub(crate) fn move_unpacked(prog: &Progress, from: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    first_free(candidates(dir, name), |to| rename_in(&prog.turn(dir)?, from, to))
}

/// Moves `from` into `dir` as `name`, or `name (2)`, `name (3)` ... when that is taken, and says where it went.
pub fn move_to_free_name(from: &Path, dir: &Path, name: &str) -> io::Result<PathBuf> {
    move_to_first_free(from, candidates(dir, name))
}

/// Makes a new folder in `dir`, called `name` or `name (2)`, `name (3)` ...
pub(crate) fn make_folder(prog: &Progress, dir: &Path, name: &str) -> io::Result<PathBuf> {
    first_free(candidates(dir, name), |p| make_new(prog, p, |p| std::fs::create_dir(p)))
}

/// The rights that a copy gets, which has `now`: those of the original. What lets a program run as its owner goes only with that
/// owner, and a folder keeps the group that the place it is in gives to everything.
fn rights(from: &Metadata, now: &Metadata) -> std::fs::Permissions {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let own = (from.uid(), from.gid()) == (now.uid(), now.gid());
    let kept = if own { 0o7777 } else { 0o1777 };
    let given = if now.is_dir() { now.mode() & 0o2000 } else { 0 };
    std::fs::Permissions::from_mode(from.mode() & kept | given)
}

/// A drive or filesystem root ("/", "C:\\") has no parent and must never be moved, copied or renamed:
/// moving one would copy a whole disk and then delete it.
fn refuse_root(p: &Path) -> io::Result<()> {
    if p.parent().is_none() || p.as_os_str().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a whole drive can't be moved, copied, or renamed"));
    }
    Ok(())
}

/// How far a transfer has got, written by the worker (and a counting thread) and read by the window that shows it.
#[derive(Default)]
pub struct Progress {
    pub total_bytes: AtomicU64,
    pub total_files: AtomicU64,
    pub done_bytes: AtomicU64,
    pub done_files: AtomicU64,
    /// Whole folders that were moved in one step. How many files are in them nobody knows: the count may have come too late.
    pub done_folders: AtomicU64,
    /// The counting of everything to copy is still going, so the totals are not final.
    pub scanning: AtomicBool,
    /// Set by the Cancel button; the transfer stops at the next chunk.
    pub cancel: AtomicBool,
    /// Everything is copied, and the last of it is being written to the drive.
    pub writing: AtomicBool,
    /// The drive is not waited for any longer ([`Progress::stop`]).
    pub give_up: AtomicBool,
    /// It waits for the turn on a drive that another job has, and has for a while ([`Progress::turn`]).
    waiting: AtomicBool,
    /// It waited for one in vain: nothing more is begun.
    busy: AtomicBool,
    pub current: Mutex<String>,
    /// Every file the worker has reached and what became of it (the transfer panel's list).
    pub log: Mutex<FileLog>,
    /// Heimdall's file guard unpacks it, and checks what came out before it is done (set by `archive`).
    pub checked: AtomicBool,
    /// An extraction that Heimdall's file guard refused: why (for a window to explain; set by `archive`).
    pub refused: Mutex<Option<crate::archive::Refusal>>,
    /// The files of an extraction that the virus scanner did not check in full, by where they were put (set by `archive`).
    pub unscanned: Mutex<Vec<PathBuf>>,
    /// What the file guard did not unpack of what was asked for, by the path in the archive, and why (set by `archive`).
    pub left_out: Mutex<Vec<(String, String)>>,
    /// What an extraction made (set by `archive`): the new folder it went into, or each item that came out.
    pub unpacked: Mutex<Vec<PathBuf>>,
}

/// What is said while the drive is written to.
pub const WRITING: &str = "Writing to the drive…";
/// What is said while another job has the turn on the drive.
const WAITING: &str = "Waiting for another task on this drive…";
/// What is said of something that a drive was not waited for.
pub const UNWRITTEN: &str = "Might not be written to the drive yet";
/// The same in the status line, after what it is about.
pub const EJECT_FIRST: &str = "might not be written yet, so eject the drive before you unplug it";

/// What became of one file (or folder) of a transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileState {
    /// Being copied now: `FileEntry::done` bytes of `FileEntry::size`.
    Copying,
    /// Copied, but not known to be on the drive yet: it is not done, and the original of a move is still there.
    Writing,
    /// Put in place (it was not there before).
    Done,
    /// Put over the one that was there, as asked.
    Replaced,
    /// Put beside the one that was there, under a numbered name.
    KeptBoth,
    /// Left alone because you said so.
    Skipped,
    /// Left alone because the same file was already there.
    Same,
    /// Unpacked from an archive, but the virus scanner did not check all of it.
    PartlyScanned,
    /// Heimdall's file guard did not unpack it from the archive: what is said of that.
    LeftOut(String),
    /// Cancel stopped it halfway (the half-written copy was removed).
    Stopped,
    /// Put on a drive that was not waited for: it may not be on it yet.
    Unwritten,
    /// The same for a move: its original was not removed.
    Kept,
    /// It could not be copied or moved: why.
    Failed(String),
}

impl FileState {
    /// The short reason line under the file's name.
    pub fn reason(&self) -> &str {
        match self {
            FileState::Copying => "Copying",
            FileState::Writing => WRITING,
            FileState::Done => "Done",
            FileState::Replaced => "Replaced the existing item",
            FileState::KeptBoth => "Kept both. The new one has a number in its name.",
            FileState::Skipped => "Skipped",
            FileState::Same => "Already there",
            FileState::PartlyScanned => "Extracted, but not fully scanned for viruses",
            FileState::Stopped => "Stopped",
            FileState::Unwritten => UNWRITTEN,
            FileState::Kept => "Copied, and the original is still there",
            FileState::LeftOut(why) | FileState::Failed(why) => why,
        }
    }
}

/// One line of the transfer panel: a file the worker reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// Its name, ready to draw.
    pub name: String,
    /// Where it comes from.
    pub src: PathBuf,
    /// Where it was going.
    pub dst: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    /// Bytes written so far (while it is being copied).
    pub done: u64,
    pub state: FileState,
}

/// How many lines of each kind a transfer keeps (the files done before them are only counted).
pub const LOG_CAP: usize = 5000;

/// How many of what comes next a transfer tells of each folder it is in.
pub const AHEAD: usize = 100;

/// Something a transfer has not reached yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// What comes next in one folder (or of the items asked for), the next one first: never more than [`AHEAD`].
#[derive(Default, Debug)]
pub struct Level {
    pub next: VecDeque<Waiting>,
    /// More comes after these.
    pub more: bool,
}

/// One line of the transfer panel.
#[derive(Debug, PartialEq, Eq)]
pub enum Line<'a> {
    File(&'a FileEntry),
    Waiting(&'a Waiting),
    /// More comes than is listed.
    More,
}

/// The files a transfer has reached, newest last. A copy of millions of files keeps only the last [`LOG_CAP`] (and every
/// failure up to [`LOG_CAP`] of them, however long ago it happened), with a count of the rest.
#[derive(Default, Debug)]
pub struct FileLog {
    /// The newest files that did not fail, oldest first.
    pub recent: VecDeque<FileEntry>,
    /// The files that failed, oldest first.
    pub failed: Vec<FileEntry>,
    /// Lines no longer kept (older files that did not fail, and failures past the cap).
    pub dropped: u64,
    /// All failures, also those past the cap.
    pub failures: u64,
    /// How many were skipped and how many were already there (all of them, not only those kept).
    pub skipped: u64,
    pub same: u64,
    /// The files of an extraction that the virus scanner did not check in full (all of them, not only those kept).
    pub unscanned: u64,
    /// What the file guard did not unpack of it (all of that).
    pub left_out: u64,
    /// What it has not reached yet: of the items asked for, then of each folder it is in, the innermost last.
    pub ahead: Vec<Level>,
}

impl FileLog {
    /// Lines kept: failures and the others.
    pub fn len(&self) -> usize {
        self.failed.len() + self.recent.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[cfg(test)]
    pub(crate) fn waiting_now(&self) -> usize {
        self.waiting().0
    }

    /// How many of what waits are listed, the innermost folder's first, and whether more comes than those.
    fn waiting(&self) -> (usize, bool) {
        let all: usize = self.ahead.iter().map(|l| l.next.len()).sum();
        (all.min(AHEAD), all > AHEAD || self.ahead.iter().any(|l| l.more))
    }

    /// How many lines the panel has for it.
    pub fn lines(&self) -> usize {
        let (waiting, more) = self.waiting();
        self.len() + waiting + usize::from(more)
    }

    /// The `i`th line of the panel: the failures (newest first), the file reached last, what comes next in its order, and then the
    /// files before that one, newest first.
    pub fn line(&self, i: usize) -> Option<Line<'_>> {
        let (waiting, more) = self.waiting();
        let first = self.failed.len() + usize::from(!self.recent.is_empty());
        if i < first {
            return self.row(i).map(Line::File);
        }
        if i < first + waiting {
            return self.ahead.iter().rev().flat_map(|l| &l.next).nth(i - first).map(Line::Waiting);
        }
        if more && i == first + waiting {
            return Some(Line::More);
        }
        self.row(i - waiting - usize::from(more)).map(Line::File)
    }

    /// The `i`th file as the panel lists them: the failures first (newest first), then the others, newest first.
    pub fn row(&self, i: usize) -> Option<&FileEntry> {
        let nf = self.failed.len();
        if i < nf {
            return self.failed.get(nf - 1 - i);
        }
        let j = i - nf;
        let nr = self.recent.len();
        if j < nr {
            self.recent.get(nr - 1 - j)
        } else {
            None
        }
    }

    fn push(&mut self, e: FileEntry) {
        if self.recent.len() >= LOG_CAP {
            self.recent.pop_front();
            self.dropped += 1;
        }
        self.recent.push_back(e);
    }

    /// The newest line ends in `state` (a failure moves to the failures).
    fn finish_last(&mut self, src: &Path, state: FileState) {
        match &state {
            FileState::Skipped => self.skipped += 1,
            FileState::Same => self.same += 1,
            _ => {}
        }
        let last_is_it = self.recent.back().is_some_and(|e| e.src == src && e.state == FileState::Copying);
        if let FileState::Failed(_) = state {
            let line = if last_is_it { self.recent.pop_back() } else { None };
            self.fail(line, src, state);
        } else if last_is_it {
            if let Some(e) = self.recent.back_mut() {
                if !matches!(state, FileState::Stopped) {
                    e.done = e.size;
                }
                e.state = state;
            }
        }
    }

    /// The lines of copies that waited for the drive end: what became of each, in the order they were made.
    fn settle(&mut self, ends: Vec<(PathBuf, FileState)>) {
        let mut failed = vec![];
        let mut at = self.recent.len();
        for (src, state) in ends.into_iter().rev() {
            // in front of the one found before it; a line that is not kept any more is not found
            let line = (0..at).rev().find(|i| self.recent[*i].state == FileState::Writing && self.recent[*i].src == src);
            at = line.unwrap_or(at);
            if matches!(state, FileState::Failed(_)) {
                failed.push((line.and_then(|i| self.recent.remove(i)), src, state));
            } else if let Some(i) = line {
                self.recent[i].state = state;
            }
        }
        for (line, src, state) in failed.into_iter().rev() {
            self.fail(line, &src, state);
        }
    }

    /// `line` joins the failures; one is made for `src` when there is none.
    fn fail(&mut self, line: Option<FileEntry>, src: &Path, state: FileState) {
        self.failures += 1;
        if self.failed.len() >= LOG_CAP {
            self.dropped += 1;
            return;
        }
        let mut e = line.unwrap_or_else(|| FileEntry {
            name: name_of(src),
            src: src.to_path_buf(),
            dst: PathBuf::new(),
            is_dir: false,
            size: 0,
            done: 0,
            state: FileState::Copying,
        });
        e.state = state;
        self.failed.push(e);
    }
}

/// Goes through `rest` and tells the panel what comes next of it, up to [`AHEAD`] at a time.
struct Ahead<'a, I: Iterator<Item = io::Result<Waiting>>> {
    rest: std::iter::Peekable<I>,
    held: VecDeque<I::Item>,
    prog: &'a Progress,
}

impl<'a, I: Iterator<Item = io::Result<Waiting>>> Ahead<'a, I> {
    fn new(prog: &'a Progress, rest: I) -> Self {
        let mut rest = rest.peekable();
        let held: VecDeque<_> = rest.by_ref().take(AHEAD).collect();
        let next = held.iter().filter_map(|w| w.as_ref().ok()).cloned().collect();
        let more = rest.peek().is_some();
        if let Ok(mut log) = prog.log.lock() {
            log.ahead.push(Level { next, more });
        }
        Ahead { rest, held, prog }
    }
}

impl<I: Iterator<Item = io::Result<Waiting>>> Iterator for Ahead<'_, I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<I::Item> {
        let now = self.held.pop_front()?;
        let one_more = self.rest.next();
        let more = self.rest.peek().is_some();
        if let Ok(mut log) = self.prog.log.lock() {
            if let Some(level) = log.ahead.last_mut() {
                if now.is_ok() {
                    level.next.pop_front();
                }
                level.next.extend(one_more.iter().filter_map(|w| w.as_ref().ok()).cloned());
                level.more = more;
            }
        }
        self.held.extend(one_more);
        Some(now)
    }
}

impl<I: Iterator<Item = io::Result<Waiting>>> Drop for Ahead<'_, I> {
    fn drop(&mut self) {
        if let Ok(mut log) = self.prog.log.lock() {
            log.ahead.pop();
        }
    }
}

pub fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

impl Progress {
    /// Cancel: nothing more is copied, and what is copied already is still written to the drive, so that a move is a whole one up
    /// to there. Asked again, or while that is all that is left, the drive is not waited for: what a move copied keeps its
    /// original.
    pub fn stop(&self) {
        if self.cancel.swap(true, Ordering::Relaxed) || self.writing.load(Ordering::Relaxed) {
            self.give_up.store(true, Ordering::Relaxed);
        }
    }
    /// What there is to say while it only waits, for its turn or for the drive to write.
    pub fn waits(&self) -> Option<&'static str> {
        let on = |flag: &AtomicBool, said| flag.load(Ordering::Relaxed).then_some(said);
        on(&self.waiting, WAITING).or_else(|| on(&self.writing, WRITING))
    }
    /// The turn on the drive of the folder `dir`. Cancel ends the waiting for it; after Cancel, when only what is copied already is
    /// finished, the second one does. Whoever waited in vain waits for nothing more, and the transfer ends: the first time the
    /// error is why (`ResourceBusy`), then only that it ended (`Interrupted`).
    fn turn(&self, dir: &Path) -> io::Result<Turn> {
        let (ending, ended) = (self.cancelled(), self.busy.load(Ordering::Relaxed));
        #[cfg(not(test))]
        let patience = PATIENCE;
        #[cfg(test)]
        let patience = tests::PATIENCE.get().unwrap_or(PATIENCE);
        let turn = Turn::wait(dir, patience, &mut |waited| {
            self.waiting.store(waited >= Duration::from_secs(2), Ordering::Relaxed);
            !self.give_up.load(Ordering::Relaxed) && (ending || !self.cancelled())
        });
        self.waiting.store(false, Ordering::Relaxed);
        match turn {
            Err(e) if matches!(e.kind(), io::ErrorKind::ResourceBusy | io::ErrorKind::Interrupted) => {
                self.busy.store(true, Ordering::Relaxed);
                self.give_up.store(true, Ordering::Relaxed);
                Err(if ended { cancelled() } else { e })
            }
            r => r,
        }
    }
    /// The turn that something done at the name `p` needs: none in a hidden place of this run, where nobody else comes.
    fn turn_for(&self, p: &Path) -> io::Result<Option<Turn>> {
        if hidden::mine(p) {
            return Ok(None);
        }
        self.turn(folder(p)).map(Some)
    }
    /// The same to take back what was not finished: that waits a moment for the others even when nobody waits for the drive.
    fn turn_to_clear(&self, p: &Path) -> io::Result<Option<Turn>> {
        match self.turn_for(p) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Turn::wait(folder(p), Duration::from_secs(1), &mut |_| true).map(Some),
            r => r,
        }
    }
    fn add(&self, bytes: u64) {
        self.done_bytes.fetch_add(bytes, Ordering::Relaxed);
    }
    fn file_done(&self) {
        self.done_files.fetch_add(1, Ordering::Relaxed);
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    fn at(&self, p: &Path) {
        if let Ok(mut c) = self.current.lock() {
            *c = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        }
    }
    /// A file (or folder) reached: its line, as being copied.
    pub(crate) fn begin(&self, src: &Path, dst: &Path, is_dir: bool, size: u64) {
        if let Ok(mut log) = self.log.lock() {
            log.push(FileEntry {
                name: name_of(src),
                src: src.to_path_buf(),
                dst: dst.to_path_buf(),
                is_dir,
                size,
                done: 0,
                state: FileState::Copying,
            });
        }
    }
    /// How far the file being copied is.
    pub(crate) fn copied(&self, src: &Path, bytes: u64) {
        if let Ok(mut log) = self.log.lock() {
            if let Some(e) = log.recent.back_mut().filter(|e| e.src == src) {
                e.done = bytes;
            }
        }
    }
    /// The line for `src` ends: what became of it.
    pub(crate) fn end(&self, src: &Path, state: FileState) {
        if let Ok(mut log) = self.log.lock() {
            log.finish_last(src, state);
        }
    }
    /// The lines of what waited for the drive end.
    fn settle(&self, ends: Vec<(PathBuf, FileState)>) {
        if let Ok(mut log) = self.log.lock() {
            log.settle(ends);
        }
    }
    /// The line for `src` ends with `err`: stopped (cancelled) or failed with the reason.
    fn end_err(&self, src: &Path, err: &io::Error) {
        let state = if err.kind() == io::ErrorKind::Interrupted { FileState::Stopped } else { FileState::Failed(reason(err)) };
        self.end(src, state);
    }
}

/// An error as a person reads it: "Permission denied", without "(os error 13)".
pub fn reason(err: &io::Error) -> String {
    let s = err.to_string();
    match s.find(" (os error") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// Count the files and bytes under `srcs` into `prog`, so the window can show a percentage.
pub fn scan(srcs: &[PathBuf], prog: &Progress) {
    prog.scanning.store(true, Ordering::Relaxed);
    let mut stack: Vec<PathBuf> = srcs.to_vec();
    while let Some(p) = stack.pop() {
        if prog.cancelled() {
            break;
        }
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if m.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                stack.extend(rd.flatten().map(|e| e.path()));
            }
        } else {
            prog.total_files.fetch_add(1, Ordering::Relaxed);
            prog.total_bytes.fetch_add(m.len(), Ordering::Relaxed);
        }
    }
    prog.scanning.store(false, Ordering::Relaxed);
}

/// What to do with a file that is already at the destination.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    /// Put the new one over it.
    Replace,
    /// Leave the one that is there.
    Skip,
    /// Keep both: the new one gets a number, `name (2)`.
    KeepBoth,
}

/// What a transfer did.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Stats {
    /// Files (or whole folders, when they could simply be moved) put in place that were not there before.
    pub copied: usize,
    pub replaced: usize,
    pub kept_both: usize,
    /// Left alone because you said so.
    pub skipped: usize,
    /// Left alone because the same file (size and time) was already there.
    pub same: usize,
    /// Put on a drive that was not waited for ([`FileState::Unwritten`]).
    pub unwritten: usize,
    /// The same for a move, whose originals are still there ([`FileState::Kept`]).
    pub kept: usize,
    pub errors: Vec<String>,
}

/// How a transfer ended.
#[derive(Default, Debug)]
pub struct Outcome {
    pub stats: Stats,
    /// Each item that was reached, and where it went.
    pub done: Vec<(PathBuf, PathBuf)>,
    /// What is new at its place, to take it back ([`crate::undo`]): of a new folder only the folder. No more than [`undo::MOST`]
    /// and one.
    pub placed: Vec<Placed>,
    /// How many of the things to put back were not there any more ([`put_back_at`]).
    pub gone: usize,
    /// The folders that were missing on the way there and were made, the deepest first ([`put_back_at`]).
    pub made: Vec<PathBuf>,
    /// It ended early: Cancel, Stop in a question, or a drive that did not take what was written to it.
    pub stopped: bool,
}

/// Something that a transfer put in a place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub src: PathBuf,
    pub dst: PathBuf,
    /// It took the place of another file, which is gone.
    pub replaced: bool,
}

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "canceled")
}

/// The same time, as closely as every drive keeps one: FAT counts in steps of two seconds.
fn near(a: SystemTime, b: SystemTime) -> bool {
    a.duration_since(b).unwrap_or_else(|e| e.duration()).as_secs() <= 2
}

/// The time a copy has until it is known to be on the drive: a little off its original's, so that one that never got there, and may
/// have holes, does not pass for the same file ([`identical`]).
fn unsure(original: SystemTime) -> Option<SystemTime> {
    original.checked_add(Duration::from_secs(10))
}

/// Same size and the same modified time ([`near`]). Small files are then compared byte for byte too,
/// so two different edits made close together are never mistaken for one file.
fn identical(src: &Path, dst: &Path, a: &Metadata, b: &Metadata) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if !matches!((a.modified(), b.modified()), (Ok(x), Ok(y)) if near(x, y)) {
        return false;
    }
    if a.len() <= 1 << 20 {
        return matches!((std::fs::read(src), std::fs::read(dst)), (Ok(x), Ok(y)) if x == y);
    }
    true
}

/// What tells that a file is still the one that was read or written. Its number is no help: FAT and cloud folders give it a new one
/// at will.
#[derive(Clone, PartialEq, Debug)]
struct Stamp {
    link: bool,
    len: u64,
    modified: Option<SystemTime>,
    /// When this file was made, where the drive keeps that (network folders and programs that keep a folder often do not): another
    /// one that was put in its place can have the rest.
    born: Option<SystemTime>,
    /// What is in it ([`digest`]), where the drive does not keep that. Of one longer than [`SMALL`] nothing more is known.
    text: Option<u64>,
}

impl Stamp {
    /// What the drive says of it, without its content.
    fn of(m: &Metadata) -> Self {
        let born = m.created().ok();
        #[cfg(test)]
        let born = born.filter(|_| !tests::LIKE_A_CLOUD.get());
        Self { link: m.file_type().is_symlink(), len: m.len(), modified: m.modified().ok(), born, text: None }
    }

    /// The same with its content, where that has to tell, as `read` has it.
    fn with(self, read: impl FnOnce() -> Option<u64>) -> Self {
        let text = if self.link || self.born.is_some() || self.len > SMALL { None } else { read() };
        Self { text, ..self }
    }

    /// Of what is at `p` now, of which the drive says `m`.
    fn seen(p: &Path, m: &Metadata) -> Self {
        Self::of(m).with(|| content(p))
    }

    fn at(p: &Path) -> io::Result<Option<Self>> {
        Ok(there(p)?.map(|m| Self::seen(p, &m)))
    }

    /// Whether what is at `p` now, of which the drive says `m`, is still this one: by its content only where that was read then.
    fn still(&self, p: &Path, m: &Metadata) -> bool {
        Self::of(m).with(|| self.text.and_then(|_| content(p))) == *self
    }

    fn is_at(&self, p: &Path) -> bool {
        there(p).is_ok_and(|m| m.is_some_and(|m| self.still(p, &m)))
    }
}

/// What is in the small file at `p`.
fn content(p: &Path) -> Option<u64> {
    beside(p).and_then(|(dir, name)| dir.read(name, SMALL)).ok().map(|text| digest(&text))
}

/// `from` takes the name `to` in one step, on the drive where somebody has the turn: over `old`, and over nothing else. Whether
/// that was still there. What another program puts there between the look and the rename is replaced all the same.
fn put_over(turn: &Turn, drive: &dyn Drive, from: &Path, to: &Path, old: Option<&Stamp>) -> io::Result<bool> {
    let now = there(to)?;
    if now.as_ref().is_some_and(|m| old.is_none_or(|old| !old.still(to, m))) {
        let what = if old.is_some() {
            "the existing item changed in the meantime, so it was kept"
        } else {
            "a file with that name already exists"
        };
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, what));
    }
    drive.rename(turn, from, to, now.is_some()).map(|()| now.is_some())
}

/// A file or link that this run made, as it was then.
#[derive(Clone, Debug)]
struct Own {
    stamp: Stamp,
    /// In a network or cloud folder, whose server can keep a time less closely than it was given.
    far: bool,
}

impl Own {
    fn is(&self, now: &Stamp) -> bool {
        let kept = self.far && matches!((self.stamp.modified, now.modified), (Some(a), Some(b)) if near(a, b));
        *now == if kept { Stamp { modified: now.modified, ..self.stamp.clone() } } else { self.stamp.clone() }
    }

    fn is_at(&self, p: &Path) -> bool {
        Stamp::at(p).is_ok_and(|now| now.is_some_and(|now| self.is(&now)))
    }

    /// Deletes it at `at`, unless its `original` is gone, or something else is there by now or could be: where neither the time it was
    /// made nor its stamp's content tells, it has to have in it what the original has. What there is to say when something stayed.
    fn take_back(&self, at: &Path, original: &Path, prog: &Progress) -> &'static str {
        let turn = prog.turn_to_clear(at);
        match Stamp::at(at) {
            Ok(None) => "",
            Ok(Some(now)) if !self.is(&now) => ". The copy changed in the meantime, so it was kept",
            Ok(Some(_)) if !there(original).is_ok_and(|m| m.is_some()) => ". The original can't be found anymore, so the copy was kept",
            Ok(Some(now)) if turn.is_ok() => {
                let told = now.born.is_some() || now.text.is_some();
                if !told && !same_content(original, at, now.len, &prog.give_up) {
                    ANOTHER
                } else if std::fs::remove_file(at).is_ok() {
                    ""
                } else {
                    ". The copy couldn't be removed"
                }
            }
            _ => ". The copy couldn't be removed",
        }
    }
}

/// What is said of a file that has the name of a copy, and may be somebody else's.
const ANOTHER: &str = ". The file with that name now might be a different one, so it was kept";

/// Whether the link or file at `copy` has in it what `original` has in its first `len` bytes. No when either cannot be read, or when
/// `stop` says that nobody waits for the answer.
fn same_content(original: &Path, copy: &Path, len: u64, stop: &AtomicBool) -> bool {
    let link = |p| std::fs::read_link(p).ok();
    match (link(original), link(copy)) {
        (None, None) => std::fs::metadata(original).is_ok_and(|m| m.is_file()) && same_bytes(original, copy, len, stop).unwrap_or(false),
        (a, b) => a == b,
    }
}

/// Whether the file `copy` is `len` long and has what the start of `original` has. Of a long one 16 pieces are read, the first and the
/// last among them: somebody waits for the end of a transfer, and others for their turn on the drive.
fn same_pieces(original: &Path, copy: &Path, len: u64) -> io::Result<bool> {
    use std::os::unix::fs::FileExt;
    const PIECE: u64 = 1 << 20;
    let (a, b) = (File::open(original)?, File::open(copy)?);
    if b.metadata()?.len() != len {
        return Ok(false);
    }
    let last = len.saturating_sub(PIECE);
    let step = (last / 15).max(PIECE);
    let (mut x, mut y) = (vec![0; PIECE.min(len) as usize], vec![0; PIECE.min(len) as usize]);
    for at in (0..15).map(|i| i * step).take_while(|at| *at < last).chain([last]) {
        a.read_exact_at(&mut x, at)?;
        b.read_exact_at(&mut y, at)?;
        if x != y {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A finished copy: what was read, the copy as it is now, and that one still open (none for a link).
struct Copied {
    was: Stamp,
    now: Stamp,
    file: Option<Arc<File>>,
    /// Why it could not get its rights and its time any more: there was no turn for that.
    late: Option<io::Error>,
}

/// Whether the file at `p` is still `f`, which was just written, with that in it and no more. rclone answers for an open file with
/// what has its name by now, number and all, so the length counts too.
fn still_at(mut f: &File, p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |m: Metadata| (m.dev(), m.ino(), m.len());
    let written = f.stream_position();
    matches!((f.metadata().map(id), std::fs::symlink_metadata(p).map(id)), (Ok(a), Ok(b)) if a == b && written.is_ok_and(|n| n == b.2))
}

/// Whether an open file may be answered for with another one that has its name by now, so that only the content tells. rclone does so.
fn answers_by_name(f: &File) -> bool {
    #[cfg(test)]
    if tests::LIKE_A_CLOUD.get() {
        return true;
    }
    flush::kept_by_a_program(f).unwrap_or(true)
}

/// Whether copies share their room where they can. Most tests are about copies that take their time, on whatever disk they run.
fn shares() -> bool {
    #[cfg(test)]
    return tests::SHARES.get();
    #[cfg(not(test))]
    true
}

/// Whether the disk is full on which rclone keeps what goes into the folder of `dst` until it is uploaded. All that its mount says then
/// is "Input/output error".
fn cache_is_full(dst: &Path) -> bool {
    #[cfg(test)]
    if tests::LIKE_A_CLOUD.get() {
        return tests::CACHE_FULL.get();
    }
    let real = folder(dst).canonicalize();
    let rclone = real.is_ok_and(|dir| places::mount_of(&places::mountinfo(), &dir).is_some_and(|m| m.fstype == "fuse.rclone"));
    // what is left is less than a piece, and others write there too
    rclone && cloud::cache_root().and_then(|c| places::space(&c)).is_some_and(|(_, free)| free < 4 << 20)
}

const CACHE_FULL: &str = "Your computer's disk is full. Files for a cloud drive are kept there until they're uploaded";

/// Copy one file (or link) in 1 MiB pieces, counting them into `prog` and stopping if it is cancelled. `wrote` hears of the copy
/// and how much came to it after each. Whatever stops it, the half-written copy is removed, or the error says so. The modified time is kept so a later
/// transfer can tell it is the same; one that is not `sure` before a flush has the time of [`unsure`] until then.
fn copy_file(
    src: &Path,
    dst: &Path,
    prog: &Progress,
    sure: bool,
    wrote: &mut dyn FnMut(&Arc<File>, u64) -> io::Result<()>,
) -> io::Result<Copied> {
    let meta = std::fs::symlink_metadata(src)?;
    let was = Stamp::of(&meta);
    if was.link {
        let to = std::fs::read_link(src)?;
        let made = make_new(prog, dst, |p| std::os::unix::fs::symlink(to, p).and_then(|()| std::fs::symlink_metadata(p)))?;
        return Ok(Copied { was, now: Stamp::of(&made), file: None, late: None });
    }
    if !meta.is_file() {
        // a pipe would wait for someone to write into it
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file, link, or folder"));
    }
    let mut r = File::open(src)?;
    let w = Arc::new(make_new(prog, dst, |p| File::create_new(p))?);
    let (mut written, mut start, mut late) = (0u64, vec![], None);
    let copied = (|| {
        if prog.cancelled() {
            return Err(cancelled());
        }
        // within one drive some file systems need not copy anything. What the original gets after this is read below
        if was.len > 0 && shares() && flush::share(&r, &w) {
            written = (&*w).seek(io::SeekFrom::End(0))?;
            if written <= SMALL {
                (&r).take(written).read_to_end(&mut start)?;
            }
            r.seek(io::SeekFrom::Start(written))?;
            prog.add(written);
            prog.copied(src, written);
            wrote(&w, written.min(LEAST))?;
        }
        let mut buf = vec![0u8; 1 << 20];
        loop {
            if prog.cancelled() {
                return Err(cancelled());
            }
            let n = r.read(&mut buf)?;
            if n == 0 {
                match prog.turn_for(dst) {
                    // another window can have put its own there
                    Ok(_turn) if still_at(&w, dst) => {
                        tagged::onto(&r, &w);
                        let _ = w.metadata().and_then(|now| w.set_permissions(rights(&meta, &now)));
                        if let Some(m) = if sure { was.modified } else { was.modified.and_then(unsure) } {
                            let _ = w.set_modified(m);
                        }
                    }
                    Ok(_) => {}
                    // it is a whole copy all the same, and nobody may take it away now
                    Err(e) => late = Some(e),
                }
                return w.metadata().map(|m| Stamp { len: written, ..Stamp::of(&m) });
            }
            (&*w).write_all(&buf[..n])?;
            prog.add(n as u64);
            written += n as u64;
            if written <= SMALL {
                start.extend_from_slice(&buf[..n]);
            }
            prog.copied(src, written);
            wrote(&w, n as u64)?;
        }
    })();
    match copied {
        Ok(now) => {
            let text = || Some(digest(&start));
            Ok(Copied { was: was.with(text), now: now.with(text), file: Some(w), late })
        }
        Err(e) => {
            let full = e.raw_os_error() == Some(libc::EIO) && cache_is_full(dst);
            let e = if full { io::Error::new(io::ErrorKind::StorageFull, CACHE_FULL) } else { e };
            let told = || hidden::mine(dst) || !answers_by_name(&w);
            // a full drive takes a part of a piece
            let half = (&*w).stream_position().unwrap_or(written);
            // rclone keeps one even of what it says it did not take
            let more = std::fs::symlink_metadata(dst).map_or(0, |m| m.len()).checked_sub(half);
            let more = more.filter(|more| (1..=1 << 20).contains(more) && answers_by_name(&w));
            let half = half + more.unwrap_or(0);
            let stays = match prog.turn_to_clear(dst) {
                Ok(_) if more.is_none() && !still_at(&w, dst) => "",
                Ok(_turn) if !told() && !same_pieces(src, dst, half).unwrap_or(false) => ANOTHER,
                Ok(_turn) if std::fs::remove_file(dst).is_ok() => "",
                _ => ". Part of the copy is still there",
            };
            Err(if stays.is_empty() { e } else { io::Error::other(format!("{}{stays}", reason(&e))) })
        }
    }
}

/// Closes a file that was written. A network folder says only here that it could not keep it (a full quota); nobody hears that when
/// a file is just dropped.
pub(crate) fn close(f: File) -> io::Result<()> {
    use std::os::fd::IntoRawFd;
    // SAFETY: the descriptor was given up by its owner just now, so it is closed once
    if unsafe { libc::close(f.into_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether items being dragged may be let go into `dest`: never a folder into itself or one of its own subfolders, and not
/// where every item already is (nothing would happen). Drop targets ask this every frame, so it only compares paths and
/// touches no disk; transfer() still refuses a folder into itself on its own.
pub fn drop_allowed(paths: &[PathBuf], dest: &Path) -> bool {
    !paths.is_empty() && !paths.iter().any(|p| dest.starts_with(p)) && !paths.iter().all(|p| p.parent() == Some(dest))
}

/// Bring each of `srcs` into the folder `dest`, merging with what is there: folders of the same name are entered, missing files
/// are added, and a file that is already there (and not the same) is put to `ask`, which answers `None` to stop. Nothing is
/// overwritten without a `Replace`.
///
/// With `mv` an item goes from its old place in one step where it can. Else it is copied, and its original is deleted once the
/// drive has the copy: after a flush (flush.rs), which stands for many files at once. What a copy replaces goes no sooner either. A
/// flush that fails ends the transfer, and the originals stay. On a drive that can be pulled out nothing is done before a flush,
/// whatever it is.
pub fn transfer(
    srcs: &[PathBuf],
    dest: &Path,
    mv: bool,
    ask: &mut dyn FnMut(&Path, &Path) -> Option<Decision>,
    prog: &Progress,
    drive: Arc<dyn Drive>,
) -> Outcome {
    Run::new(dest, mv, ask, prog, drive).all(srcs, |src| src, |run, src| run.bring(src))
}

/// Moves each of `ways` from where it is to the very place named with it, by the rules of [`transfer`]: what has that place by now is
/// asked about, and a folder missing on the way there is made. `made` are the ones such a move made before: they go when nothing is
/// left in them.
pub fn put_back_at(
    ways: &[Pair],
    made: &[PathBuf],
    ask: &mut dyn FnMut(&Path, &Path) -> Option<Decision>,
    prog: &Progress,
    drive: Arc<dyn Drive>,
) -> Outcome {
    let mut run = Run::new(Path::new("/"), true, ask, prog, drive);
    run.emptied = made.to_vec();
    run.all(ways, |way| &way.from, |run, way| run.bring_to(&way.from, &way.to))
}

/// What a small file, a folder or a name counts for when it is time to flush: more than its bytes, which are the least of it.
const LEAST: u64 = 64 << 10;

/// How much goes to a drive between two flushes: what it writes in about two seconds, so that the bar tells the truth and little
/// is left to wait for at the end.
struct Pace {
    step: u64,
    least: u64,
    most: u64,
}

impl Pace {
    fn of(kind: Kind) -> Self {
        let (step, least, most) = if kind == Kind::Removable { (16, 4, 64) } else { (256, 64, 1024) };
        Self { step: step << 20, least: least << 20, most: most << 20 }
    }

    /// A flush of `bytes` took `time`.
    fn took(&mut self, bytes: u64, time: Duration) {
        // the last few files say little about the drive
        if bytes >= self.least {
            self.step = ((bytes as f64 * 2.0 / time.as_secs_f64().max(0.001)) as u64).clamp(self.least, self.most);
        }
    }
}

/// A file system that things are put on.
struct Target {
    dev: u64,
    /// Whether names that differ only in their capitals are one there, and the drive does not say so ([`other_capitals`]).
    folds: bool,
    place: flush::Place,
    pace: Pace,
    /// What it was given since the last flush, that has to be on it before something counts as done.
    given: u64,
}

/// How something came to its place.
enum How {
    Copied,
    /// Copied, and the original is to go.
    Moved(Stamp),
    /// In one step: there is only this one. A whole folder, or a file.
    Renamed {
        folder: bool,
    },
}

/// Something in its place that has to be on the drive before it is done.
struct Made {
    src: PathBuf,
    dst: PathBuf,
    /// The file system it is on.
    t: usize,
    how: How,
    /// What its line says once it is.
    state: FileState,
    /// The copy, open, when it may be the only one: then only this file is flushed and not all of the disk.
    file: Option<Arc<File>>,
    /// The copy as it was left.
    own: Option<Own>,
    /// The original's time, which the copy gets once it is on the drive.
    time: Option<SystemTime>,
    /// It is to replace another, and is not at `dst` yet.
    swap: Option<Swap>,
    /// Why it could not get its place or its time.
    failed: Option<io::Error>,
    /// It is in a folder that this run made.
    inside: bool,
}

impl Made {
    /// Moved to `dst` in one step.
    fn renamed(src: &Path, dst: &Path, folder: bool, state: FileState, t: usize) -> Self {
        let (src, dst, how) = (src.into(), dst.into(), How::Renamed { folder });
        Self { src, dst, t, how, state, file: None, own: None, time: None, swap: None, failed: None, inside: false }
    }

    /// The copy is on the drive: it gets the time of its original, and one that replaces another its name, which is when the other
    /// goes. False when it needs neither.
    fn confirm(&mut self, prog: &Progress) -> bool {
        if self.failed.is_some() {
            return false;
        }
        let Some(own) = self.own.as_mut().filter(|_| self.time.is_some() || self.swap.is_some()) else { return false };
        let at = self.swap.as_ref().map_or(&self.dst, |s| &s.hidden);
        let put = prog.turn(folder(&self.dst)).and_then(|turn| {
            // one that was edited meanwhile keeps its own
            if let Some(time) = self.time.filter(|_| own.is_at(at)) {
                let _ = std::fs::set_times_nofollow(at, std::fs::FileTimes::new().set_modified(time));
                if let Ok(now) = std::fs::symlink_metadata(at).map(|m| Stamp { text: own.stamp.text, ..Stamp::of(&m) }) {
                    // the time as the drive keeps it, and nobody's edit since
                    if now.modified.is_some_and(|now| near(now, time)) && (now.len, now.born) == (own.stamp.len, own.stamp.born) {
                        own.stamp = now;
                    }
                }
            }
            let Some(swap) = &self.swap else { return Ok(true) };
            if !own.is_at(&swap.hidden) {
                return Err(io::Error::other("the copy changed in the meantime"));
            }
            put_over(&turn, &flush::Drives, &swap.hidden, &self.dst, Some(&swap.old))
        });
        match put {
            Err(e) => self.failed = Some(if self.swap.is_some() { not_replaced(e) } else { e }),
            Ok(replaced) => {
                self.swap = None;
                if !replaced {
                    self.state = FileState::Done;
                }
            }
        }
        true
    }
}

fn not_replaced(e: io::Error) -> io::Error {
    if e.kind() == io::ErrorKind::Interrupted {
        return e;
    }
    io::Error::other(format!("Not replaced: {}", reason(&e)))
}

/// What is there all the same when a drive did not take something. `old`: whether the one it was to replace still is, None when it
/// is replaced.
fn still_there(moved: bool, old: Option<bool>, state: &FileState) -> &'static str {
    match (state, old) {
        (FileState::Replaced, Some(true)) if moved => ". The original and the existing item are still there",
        (FileState::Replaced, Some(true)) => ". The existing item is still there",
        (FileState::Replaced, None) if moved => ". The existing item was replaced, and the original is still there",
        (FileState::Replaced, None) => ". The existing item was replaced",
        _ if moved => ". The original is still there",
        _ => "",
    }
}

/// A copy that waits under a hidden name beside the one it replaces.
struct Swap {
    hidden: PathBuf,
    /// What is to be replaced, as it was when that was asked.
    old: Stamp,
}

/// Whether an error of a move in one step says that there is no such step from here to there, and nothing else: only then is it to be
/// copied.
fn must_copy(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::CrossesDevices || no_such_step(e)
}

/// Why something was not moved in one step, `over` another or not. That the original is still there is sure only where nothing was
/// tried: a drive can say of a move that it failed and have made it.
fn not_moved(e: io::Error, over: bool) -> io::Error {
    let tried = e.raw_os_error().is_some() && e.kind() != io::ErrorKind::AlreadyExists;
    if tried || e.kind() == io::ErrorKind::Interrupted {
        return e;
    }
    let e = if over { not_replaced(e) } else { e };
    io::Error::new(e.kind(), format!("{}. The original is still there", reason(&e)))
}

/// Keeps other windows from putting `p` back until the answer is dropped, when that is in a trash. An error while one does.
fn not_restored(p: &Path) -> io::Result<Option<Claim>> {
    let item = |root: &Path| Some(p.strip_prefix(root.join("files")).ok()?.iter().next()?.to_owned());
    match trash_of(p).and_then(|root| Some((Bin::at(&root).ok()?, item(&root)?))) {
        Some((bin, item)) => bin.keeps(&item),
        None => Ok(None),
    }
}

/// `dst` as every drive has it: on some, names that differ only in their letter case are one.
fn any_case(dst: &Path) -> String {
    dst.to_string_lossy().to_lowercase()
}

/// A folder that was made for the one that is copied.
struct Folder {
    at: PathBuf,
    /// The original, as it was.
    was: Metadata,
    /// Its drive keeps rights: else all there have the same, which say nothing.
    kept: bool,
}

/// A transfer on its way.
struct Run<'a> {
    mv: bool,
    dest: &'a Path,
    ask: &'a mut dyn FnMut(&Path, &Path) -> Option<Decision>,
    prog: &'a Progress,
    drive: Arc<dyn Drive>,
    stats: Stats,
    /// The file systems it writes to; more than one when another is mounted somewhere in the destination.
    targets: Vec<Target>,
    /// What waits for a flush, in the order it was made.
    made: Vec<Made>,
    /// Its names, by [`any_case`].
    names: HashSet<String>,
    /// The folders in which nothing is left of a Minos that was killed ([`hidden::clean`]).
    cleaned: HashSet<PathBuf>,
    /// Folders whose contents were moved, each after the ones in it: they go after that, when they are empty.
    left: Vec<PathBuf>,
    /// The files it asked about have their contents read for so long.
    reads: Reads,
    /// The drive did not take what was written to it: nothing more goes there.
    broken: bool,
    /// For [`Outcome::placed`].
    placed: Vec<Placed>,
    /// What was given another name because its own was taken: where it was and where it is.
    numbered: Vec<(PathBuf, PathBuf)>,
    /// It is in a folder that it made.
    inside: bool,
    /// For [`Outcome::gone`].
    gone: usize,
    /// For [`Outcome::made`].
    new_dirs: Vec<PathBuf>,
    /// Folders that go at the end when they are empty.
    emptied: Vec<PathBuf>,
    /// The folders it made, each after the one it is in, which get the rights and times of their originals when nothing more
    /// comes into them.
    folders: Vec<Folder>,
    /// Nothing more comes.
    last: bool,
}

impl<'a> Run<'a> {
    fn new(
        dest: &'a Path,
        mv: bool,
        ask: &'a mut dyn FnMut(&Path, &Path) -> Option<Decision>,
        prog: &'a Progress,
        drive: Arc<dyn Drive>,
    ) -> Self {
        Run {
            mv,
            dest,
            ask,
            prog,
            drive,
            stats: Stats::default(),
            targets: vec![],
            made: vec![],
            names: HashSet::new(),
            cleaned: HashSet::new(),
            left: vec![],
            reads: Reads::default(),
            broken: false,
            placed: vec![],
            numbered: vec![],
            inside: false,
            gone: 0,
            new_dirs: vec![],
            emptied: vec![],
            folders: vec![],
            last: false,
        }
    }

    /// `bring`s each of `items`, which says where it went, and ends the run. `src` says where one is now.
    fn all<T>(
        mut self,
        items: &'a [T],
        src: impl Fn(&'a T) -> &'a PathBuf,
        bring: impl Fn(&mut Self, &'a T) -> io::Result<PathBuf>,
    ) -> Outcome {
        let mut out = Outcome::default();
        // (what waited in the panel's list before it began is the same)
        if let Ok(mut log) = self.prog.log.lock() {
            log.ahead.clear();
        }
        let is_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        let told = Ahead::new(self.prog, items.iter().map(|i| Ok(Waiting { path: src(i).clone(), is_dir: is_dir(src(i)) })));
        for (item, _told) in items.iter().zip(told) {
            match bring(&mut self, item) {
                Ok(new) => out.done.push((src(item).clone(), new)),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    out.stopped = true;
                    break;
                }
                Err(e) => self.stats.errors.push(format!("{}: {e}", src(item).display())),
            }
        }
        self.left.append(&mut self.emptied);
        out.stopped |= !self.finish();
        if self.mv {
            // out of the trash
            for (src, _) in &out.done {
                if let (Some(root), Some(name)) = (trash_of(src).filter(|r| src.parent() == Some(&r.join("files"))), src.file_name()) {
                    if let Ok(turn) = self.prog.turn(&root.join("info")) {
                        yggdrasil_trash::forget(&turn, &root, name);
                    }
                }
            }
        }
        (out.stats, out.placed, out.gone, out.made) = (self.stats, self.placed, self.gone, self.new_dirs);
        out
    }

    /// Something is new at `dst`.
    fn is_new(&mut self, src: &Path, dst: &Path, replaced: bool) {
        if !self.inside && self.placed.len() <= undo::MOST {
            self.placed.push(Placed { src: src.into(), dst: dst.into(), replaced });
        }
    }

    /// A flush failed, or a turn was waited for in vain: nothing more is begun.
    fn ended(&self) -> bool {
        self.broken || self.prog.busy.load(Ordering::Relaxed)
    }

    /// One item into the destination; where it ended up.
    fn bring(&mut self, src: &Path) -> io::Result<PathBuf> {
        if self.ended() {
            return Err(cancelled());
        }
        let dest = self.dest;
        self.may_go(src, dest).inspect_err(|e| self.refused(src, dest, e))?;
        let name = src.file_name().unwrap_or_default();
        let t = self.target(dest);
        // the drawing of a note that has another name here by now
        let beside = self.numbered.iter().find_map(|(at, new)| notes::drawing_beside(src, at, new.file_name()?));
        if let Some(name) = beside {
            let dst = dest.join(name);
            return self.merge(src, &dst, t).map(|()| dst);
        }
        if src.parent() != Some(dest) {
            let dst = dest.join(name);
            return self.merge(src, &dst, t).map(|()| dst);
        }
        if self.mv {
            return Ok(src.to_path_buf());
        }
        // copying into the folder it is already in: a numbered copy
        let sm = std::fs::symlink_metadata(src).inspect_err(|e| self.refused(src, dest, e))?;
        if !sm.is_dir() {
            self.prog.at(src);
            self.prog.begin(src, dest, false, sm.len());
        }
        let dst = self.under_free_name(src, dest, &name.to_string_lossy(), &sm, FileState::Done, t).inspect_err(|e| {
            // of a folder that is said already
            if !sm.is_dir() {
                self.prog.end_err(src, e);
            }
        })?;
        self.numbered.push((src.into(), dst.clone()));
        Ok(dst)
    }

    /// `src` into the folder `parent` as `name`, or as `name (2)`, `name (3)` ...: never into or over what somebody else put there just
    /// now. Which one.
    fn under_free_name(&mut self, src: &Path, parent: &Path, name: &str, sm: &Metadata, state: FileState, t: usize) -> io::Result<PathBuf> {
        for dst in candidates(parent, name) {
            if there(&dst)?.is_some() || self.targets[t].folds && like(&dst)?.is_some() {
                continue;
            }
            let brought = if sm.is_dir() { self.folder(src, &dst, sm, t) } else { self.put(src, &dst, sm.len(), state.clone(), None, t) };
            match brought {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                r => return r.map(|()| dst),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    /// [`put_back_at`] for one: `src` to the place `dst`, under the name that has there.
    fn bring_to(&mut self, src: &'a Path, dst: &'a Path) -> io::Result<PathBuf> {
        if self.ended() {
            return Err(cancelled());
        }
        self.dest = folder(dst);
        let ready = match there(src) {
            Ok(None) => {
                self.gone += 1;
                Err(io::Error::new(io::ErrorKind::NotFound, "it's no longer there"))
            }
            Err(e) => Err(e),
            Ok(Some(_)) => {
                // the folder it goes to may have gone too: the nearest one that is there tells whether that is in `src`
                let near = self.dest.ancestors().find(|d| d.exists()).unwrap_or(self.dest);
                let new = self.dest.ancestors().take_while(|d| *d != near).map(Path::to_path_buf);
                self.may_go(src, near).and_then(|()| refuse_trash(near)).and_then(|()| make_dirs(self.prog, self.dest))?;
                self.new_dirs.splice(0..0, new);
                Ok(())
            }
        };
        ready.inspect_err(|e| self.refused(src, dst, e))?;
        let t = self.target(self.dest);
        self.merge(src, dst, t).map(|()| dst.to_path_buf())
    }

    /// Whether `src` can go into the folder `dest` at all.
    fn may_go(&self, src: &Path, dest: &Path) -> io::Result<()> {
        refuse_root(src)?;
        // by a link too: the drive says of such a move only that it cannot be, as of a step that it does not know
        let real = |p: &Path| p.canonicalize().ok();
        let itself =
            || std::fs::symlink_metadata(src).is_ok_and(|m| m.is_dir()) && real(dest).zip(real(src)).is_some_and(|(d, s)| d.starts_with(s));
        if src.is_dir() && dest.starts_with(src) || itself() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a folder can't be copied or moved into itself"));
        }
        if self.mv {
            not_restored(src)?;
        }
        src.file_name().map(drop).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))
    }

    /// The line of something that was not even begun.
    fn refused(&self, src: &Path, dst: &Path, e: &io::Error) {
        self.prog.begin(src, dst, src.is_dir(), 0);
        self.prog.end_err(src, e);
    }

    /// The file system that the folder `dir` is on, looked at before anything is written there.
    fn target(&mut self, dir: &Path) -> usize {
        use std::os::unix::fs::MetadataExt;
        let dev = std::fs::metadata(dir).map_or(0, |m| m.dev());
        self.targets.iter().position(|t| t.dev == dev).unwrap_or_else(|| {
            let place = self.drive.place(dir);
            self.targets.push(Target { dev, folds: folds(dir), pace: Pace::of(place.kind), place, given: 0 });
            self.targets.len() - 1
        })
    }

    /// Whether what is put there has to be on the drive before it counts: on one that can be pulled out always, elsewhere only
    /// when something goes for it, the original of a copy or what it replaces. Never where there is nothing to flush.
    fn waits(&self, t: usize, goes: bool) -> bool {
        match &self.targets[t].place {
            p if p.kind == Kind::Removable => true,
            p => goes && (p.kind == Kind::Fixed || p.at.is_some()),
        }
    }

    /// `src` to `dst`, on the file system `t`: a folder into the one that is there, a file as [`Run::put_file`].
    fn merge(&mut self, src: &Path, dst: &Path, mut t: usize) -> io::Result<()> {
        if self.ended() {
            return Err(cancelled());
        }
        let prog = self.prog;
        let sm = match std::fs::symlink_metadata(src) {
            Ok(m) => m,
            Err(err) => {
                prog.begin(src, dst, false, 0);
                prog.end_err(src, &err);
                return Err(err);
            }
        };
        if self.targets[t].folds {
            match like(dst) {
                // its own name with other capitals is free for it
                Ok(Some(other)) if other != src => return self.merge(src, &other, t),
                Ok(_) => {}
                Err(err) => {
                    prog.begin(src, dst, sm.is_dir(), 0);
                    prog.end_err(src, &err);
                    return Err(err);
                }
            }
        }
        let parent = folder(dst);
        let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if sm.is_dir() {
            if prog.cancelled() {
                return Err(cancelled());
            }
            match there(dst) {
                Err(err) => {
                    prog.begin(src, dst, true, 0);
                    prog.end_err(src, &err);
                    return Err(err);
                }
                // the same folder is there: merge into it (and another drive may be mounted there)
                Ok(Some(dm)) if dm.is_dir() => t = self.target(dst),
                Ok(Some(_)) => {
                    // a file is in the way of this folder
                    match (self.ask)(src, dst).ok_or_else(cancelled)? {
                        Decision::Skip | Decision::Replace => {
                            // a file is never silently swapped for a folder
                            self.stats.skipped += 1;
                            prog.begin(src, dst, true, 0);
                            prog.end(src, FileState::Skipped);
                            return Ok(());
                        }
                        Decision::KeepBoth => {
                            self.stats.kept_both += 1;
                            return self.under_free_name(src, parent, &name, &sm, FileState::KeptBoth, t).map(drop);
                        }
                    }
                }
                Ok(None) => match self.folder(src, dst, &sm, t) {
                    // a folder has the name by now: into that one
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dst.is_dir() => t = self.target(dst),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        self.refused(src, dst, &e);
                        return Err(e);
                    }
                    r => return r,
                },
            }
            return self.fill(src, dst, t);
        }
        prog.at(src);
        prog.begin(src, dst, false, sm.len());
        self.put_file(src, dst, &sm, parent, &name, t).inspect_err(|err| prog.end_err(src, err))
    }

    /// The folder `src` to `dst`, which nothing has: in one step where it can go so, else made there and filled. `AlreadyExists`, of
    /// which nothing is said yet, when something has the name by now.
    fn folder(&mut self, src: &Path, dst: &Path, sm: &Metadata, t: usize) -> io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let prog = self.prog;
        if prog.cancelled() {
            return Err(cancelled());
        }
        if self.mv {
            match self.one_step(src, dst, None) {
                Ok(_) => {
                    prog.begin(src, dst, true, 0);
                    return self.placed(Made::renamed(src, dst, true, FileState::Done, t), self.waits(t, false));
                }
                Err(e) if must_copy(&e) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
                Err(e) => {
                    let e = not_moved(e, false);
                    self.refused(src, dst, &e);
                    return Err(e);
                }
            }
        }
        if self.waits(t, self.mv) {
            self.targets[t].given += LEAST;
        }
        // nobody sees more of it meanwhile than of the original
        let kept = File::open(src).is_ok_and(|f| flush::keeps_rights(&f));
        let mode = if kept { sm.permissions().mode() & 0o777 | 0o700 } else { 0o777 };
        make_new(prog, dst, |p| std::fs::DirBuilder::new().mode(mode).create(p)).inspect_err(|e| {
            if e.kind() != io::ErrorKind::AlreadyExists {
                self.refused(src, dst, e);
            }
        })?;
        tagged::onto_folder(src, dst);
        self.is_new(src, dst, false);
        self.folders.push(Folder { at: dst.into(), was: sm.clone(), kept });
        let was = std::mem::replace(&mut self.inside, true);
        let filled = self.fill(src, dst, t);
        self.inside = was;
        filled
    }

    /// The folders this run made get the rights and times of their originals, those within first: a folder may be one that nobody may
    /// write to.
    fn finish_folders(&mut self) {
        use std::os::unix::fs::OpenOptionsExt;
        if self.folders.is_empty() {
            return;
        }
        for Folder { at, was, kept } in std::mem::take(&mut self.folders).into_iter().rev() {
            // the one that was made, and nothing that a link in its place leads to
            let made = File::options().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&at);
            let Ok((made, now)) = made.and_then(|f| f.metadata().map(|now| (f, now))) else { continue };
            if kept {
                let _ = made.set_permissions(rights(&was, &now));
            }
            if let Ok(time) = was.modified() {
                let _ = made.set_modified(time);
            }
        }
        for t in 0..self.targets.len() {
            if self.waits(t, self.mv) {
                self.targets[t].given = self.targets[t].given.max(1);
            }
        }
    }

    /// What is in the folder `src` into the folder `dst`, which is there. Of a move `src` goes then.
    fn fill(&mut self, src: &Path, dst: &Path, t: usize) -> io::Result<()> {
        self.contents(src, dst, t)?;
        if self.mv && self.waiting() {
            self.left.push(src.to_path_buf());
        } else if self.mv {
            let _ = std::fs::remove_dir(src); // only works once it is empty
        }
        Ok(())
    }

    /// What is in the folder `src` into the folder `dst`.
    fn contents(&mut self, src: &Path, dst: &Path, t: usize) -> io::Result<()> {
        let within = std::fs::read_dir(src).inspect_err(|err| self.refused(src, dst, err))?;
        let within = within.map(|e| e.map(|e| Waiting { path: e.path(), is_dir: e.file_type().is_ok_and(|t| t.is_dir()) }));
        for e in Ahead::new(self.prog, within) {
            let from = e.inspect_err(|err| self.refused(src, dst, err))?.path;
            let to = dst.join(from.file_name().unwrap_or_default());
            match self.merge(&from, &to, t) {
                Err(err) if err.kind() == io::ErrorKind::Interrupted => return Err(err),
                Err(err) => self.stats.errors.push(format!("{}: {err}", from.display())),
                Ok(()) => {}
            }
        }
        Ok(())
    }

    /// The file part of [`Run::merge`]: put the file `src` at `dst`, asking when another is there.
    fn put_file(&mut self, src: &Path, dst: &Path, sm: &Metadata, parent: &Path, name: &str, t: usize) -> io::Result<()> {
        if self.prog.cancelled() {
            return Err(cancelled());
        }
        // one of this name out of another folder may still wait to take it, or for its time: that one goes first
        if self.names.contains(&any_case(dst)) {
            self.settle().map_err(|_| cancelled())?;
        }
        let left_alone = match there(dst)? {
            None => return self.put(src, dst, sm.len(), FileState::Done, None, t),
            // a folder is in the way of this file: keep both, never touch the folder
            Some(dm) if dm.is_dir() => return self.under_free_name(src, parent, name, sm, FileState::KeptBoth, t).map(drop),
            Some(dm) if identical(src, dst, sm, &dm) => {
                self.stats.same += 1;
                FileState::Same
            }
            Some(dm) => {
                // the one that is asked about, and no other that is there by then
                let old = Stamp::of(&dm).with(|| self.reads.read(|| content(dst)));
                match (self.ask)(src, dst).ok_or_else(cancelled)? {
                    Decision::Replace => return self.put(src, dst, sm.len(), FileState::Replaced, Some(old), t),
                    Decision::KeepBoth => {
                        let new = self.under_free_name(src, parent, name, sm, FileState::KeptBoth, t)?;
                        self.numbered.push((src.into(), new));
                        return Ok(());
                    }
                    Decision::Skip => {
                        self.stats.skipped += 1;
                        FileState::Skipped
                    }
                }
            }
        };
        self.prog.add(sm.len());
        self.prog.end(src, left_alone);
        self.prog.file_done();
        Ok(())
    }

    /// [`put_over`] for what is moved within one drive. That is asked first: the turn on one drive must not wait for another.
    fn one_step(&self, src: &Path, dst: &Path, old: Option<&Stamp>) -> io::Result<bool> {
        use std::os::unix::fs::MetadataExt;
        let drive = |p| std::fs::metadata(folder(p)).map(|m| m.dev());
        if drive(src)? != drive(dst)? {
            return Err(io::ErrorKind::CrossesDevices.into());
        }
        put_over(&self.prog.turn(folder(dst))?, &*self.drive, src, dst, old)
    }

    /// Put the file `src` at `dst`, over `old` and nothing else: moved when asked, and copied where there is no such step. A copy over
    /// another is written beside it first, then swapped in ([`Made::confirm`]), so a failure halfway never leaves a half-written file
    /// where a good one was.
    fn put(&mut self, src: &Path, dst: &Path, len: u64, state: FileState, old: Option<Stamp>, t: usize) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        if self.mv {
            match self.one_step(src, dst, old.as_ref()) {
                Ok(replaced) => {
                    self.prog.add(len);
                    let state = if old.is_some() && !replaced { FileState::Done } else { state };
                    return self.placed(Made::renamed(src, dst, false, state, t), self.waits(t, false));
                }
                Err(e) if must_copy(&e) => {}
                Err(e) => return Err(not_moved(e, old.is_some())),
            }
        }
        let over = old.is_some();
        let mut to = dst.to_path_buf();
        if over {
            let dir = folder(dst);
            if self.cleaned.insert(dir.to_path_buf()) {
                hidden::clean(dir);
            }
            to = hidden::path(dir, None)?;
        }
        let waits = self.waits(t, self.mv || over);
        let far = self.targets[t].place.kind == Kind::Far;
        // a cloud folder uploads what is written, and does not hear of another time after that
        let later = waits && !far;
        // its name is in the folder that is held open, so that these two are all there is to flush
        let alone = waits && self.targets[t].place.kind == Kind::Fixed && !self.waiting() && dst.parent() == Some(self.dest) && {
            let id = |m: std::fs::Metadata| (m.dev(), m.ino());
            let held = self.targets[t].place.at.as_ref().and_then(|at| at.metadata().ok()).map(id);
            held.is_some() && held == std::fs::metadata(self.dest).ok().map(id)
        };
        let prog = self.prog;
        let mut copied = loop {
            let before = prog.done_bytes.load(Ordering::Relaxed);
            match copy_file(src, &to, prog, !later, &mut |w, n| if waits { self.wrote(w, n, t) } else { Ok(()) }) {
                // what is to be replaced still takes its room
                Err(e)
                    if matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded)
                        && self.made.iter().any(|m| m.swap.is_some()) =>
                {
                    prog.done_bytes.store(before, Ordering::Relaxed);
                    self.settle().map_err(|_| cancelled())?;
                }
                Err(e) if self.broken && e.kind() != io::ErrorKind::Interrupted => {
                    let old = old.as_ref().is_some_and(|old| old.is_at(dst));
                    return Err(io::Error::other(format!("{}{}", reason(&e), still_there(self.mv, Some(old), &state))));
                }
                r => break r?,
            }
        };
        if let (true, Some(f)) = (waits, &copied.file) {
            // of an empty file nothing was heard; the folder may be one that cannot be opened
            self.targets[t].place.at.get_or_insert_with(|| f.clone());
        }
        let time = copied.was.modified.filter(|_| later && copied.file.is_some());
        let kept = if alone { copied.file.clone() } else { None };
        let mut own = Own { stamp: copied.now, far };
        let closed = copied.file.take().and_then(Arc::into_inner).map_or(Ok(()), close).and_then(|()| {
            // a server can give it another time once it is closed
            let now = if far { Stamp { text: own.stamp.text, ..Stamp::of(&std::fs::symlink_metadata(&to)?) } } else { own.stamp.clone() };
            if now.len == own.stamp.len {
                own.stamp = now;
            }
            Ok(())
        });
        if let Err(e) = closed {
            let stays = self.take_back(&own, &to, src);
            return Err(if stays.is_empty() || over { e } else { io::Error::other(format!("{}{stays}", reason(&e))) });
        }
        let swap = old.map(|old| Swap { hidden: to, old });
        let (src, dst, how) = (src.into(), dst.into(), if self.mv { How::Moved(copied.was) } else { How::Copied });
        self.placed(Made { src, dst, t, how, state, file: kept, own: Some(own), time, swap, failed: copied.late, inside: false }, waits)
    }

    /// [`Own::take_back`], unless another window is putting the original back out of the trash: it goes by this copy.
    fn take_back(&self, own: &Own, at: &Path, src: &Path) -> &'static str {
        match not_restored(src) {
            Ok(_claim) => own.take_back(at, src, self.prog),
            Err(_) => ". The original is being restored right now, so the copy was kept",
        }
    }

    /// Something is in its place. Where it has to be on the drive first, its line says that it is being written until
    /// [`Run::settle`]; else it is done.
    fn placed(&mut self, mut made: Made, waits: bool) -> io::Result<()> {
        made.inside = self.inside;
        if !waits {
            made.confirm(self.prog);
            drop_hidden(std::slice::from_ref(&made));
            let end = self.end(&made, &Ok(()));
            self.prog.end(&made.src, end);
            return Ok(());
        }
        self.prog.end(&made.src, FileState::Writing);
        let t = &mut self.targets[made.t];
        self.names.insert(any_case(&made.dst));
        self.made.push(made);
        t.given += LEAST;
        if t.given >= t.pace.step {
            // its line says already what went wrong
            return self.settle().map_err(|_| cancelled());
        }
        Ok(())
    }

    /// `n` bytes more of the copy `w` went to the file system `t`: flushed every few.
    fn wrote(&mut self, w: &Arc<File>, n: u64, t: usize) -> io::Result<()> {
        let to = &mut self.targets[t];
        // a folder that cannot be opened: any file on the drive will do
        to.place.at.get_or_insert_with(|| w.clone());
        to.given += n;
        if to.given < to.pace.step {
            return Ok(());
        }
        if to.place.kind == Kind::Fixed && self.made.is_empty() {
            // nothing else waits, and the disk may have much to write for others
            return self.flush(t, What::This, Some(w.clone()));
        }
        self.settle()
    }

    /// Something is not known to be on its drive yet.
    fn waiting(&self) -> bool {
        !self.made.is_empty() || !self.left.is_empty() || self.targets.iter().any(|t| t.given > 0)
    }

    /// The end, also after Cancel: what is in place is written out. False when it was not, or something was waited for in vain.
    fn finish(&mut self) -> bool {
        // one that was stopped is not whole, and may be gone on with
        self.last = !self.prog.cancelled() && !self.ended();
        if self.last && self.made.is_empty() {
            self.finish_folders();
        }
        if self.waiting() {
            self.prog.writing.store(true, Ordering::Relaxed);
            let _ = self.settle();
            self.prog.writing.store(false, Ordering::Relaxed);
        }
        !self.ended()
    }

    /// Flushes, and then what is in place is done ([`Made::confirm`]) and the originals of a move go. An error ends the transfer.
    fn settle(&mut self) -> io::Result<()> {
        let mut flushed = self.flush_all();
        if flushed.is_ok() {
            for m in &mut self.made {
                if m.confirm(self.prog) {
                    // to be flushed, though it is next to nothing
                    let given = &mut self.targets[m.t].given;
                    *given = (*given).max(1);
                }
            }
            if self.last {
                self.finish_folders();
            }
            // the names and times they got: a second flush, for all of them again
            flushed = self.flush_all();
        }
        let made = std::mem::take(&mut self.made);
        self.names.clear();
        drop_hidden(&made);
        let ends = made.into_iter().map(|m| (self.end(&m, &flushed), m)).map(|(end, m)| (m.src, end)).collect();
        self.prog.settle(ends);
        for dir in std::mem::take(&mut self.left) {
            if flushed.is_ok() {
                let _ = std::fs::remove_dir(dir); // only works once it is empty
            }
        }
        flushed
    }

    fn flush_all(&mut self) -> io::Result<()> {
        // one file in the destination: the file, then its name there
        let alone = match &self.made[..] {
            [Made { file, .. }] if self.left.is_empty() => file.clone(),
            _ => None,
        };
        for t in 0..self.targets.len() {
            if self.targets[t].given == 0 {
                continue;
            }
            let at = self.targets[t].place.at.clone();
            match &alone {
                Some(file) => {
                    self.flush(t, What::This, Some(file.clone()))?;
                    self.flush(t, What::This, at)?;
                }
                None => self.flush(t, What::All, at)?,
            }
        }
        Ok(())
    }

    /// Has the drive of `t` write out, and waits. After an error (`Interrupted` when it was given up) nothing more goes there.
    fn flush(&mut self, t: usize, what: What, at: Option<Arc<File>>) -> io::Result<()> {
        let start = Instant::now();
        let flushed = match at {
            Some(at) => written(self.prog, self.drive.clone(), what, at),
            None => Err(io::Error::other("Not written to the drive: its folder can't be opened")),
        };
        let t = &mut self.targets[t];
        t.pace.took(t.given, start.elapsed());
        t.given = 0;
        if flushed.is_err() {
            self.broken = true;
            self.targets.iter_mut().for_each(|t| t.given = 0);
        }
        flushed
    }

    /// What became of something in its place, after a flush that ended so: its line, and the counts.
    fn end(&mut self, m: &Made, flushed: &io::Result<()>) -> FileState {
        let ended = m.failed.as_ref().map_or(flushed.as_ref(), Err);
        // it can have been put back out of the trash meanwhile
        let moved = matches!(m.how, How::Moved(_)) && (ended.is_ok() || there(&m.src).is_ok_and(|o| o.is_some()));
        let state = match (ended, &m.how) {
            (Ok(_), How::Moved(was)) => {
                let in_place = m.own.as_ref().is_some_and(|own| own.is_at(&m.dst));
                tagged::copied(&m.src, &m.dst);
                match remove_original(self.prog, &m.src, was, in_place) {
                    Err(why) => why,
                    Ok(()) => {
                        tagged::gone(&m.src);
                        m.state.clone()
                    }
                }
            }
            (Ok(_), How::Copied) => {
                tagged::copied(&m.src, &m.dst);
                m.state.clone()
            }
            (Ok(_), _) => m.state.clone(),
            // it replaced nothing, and is gone again
            (Err(e), _) if e.kind() == io::ErrorKind::Interrupted && m.swap.is_some() => FileState::Stopped,
            (Err(e), _) if e.kind() == io::ErrorKind::Interrupted && moved => FileState::Kept,
            (Err(e), _) if e.kind() == io::ErrorKind::Interrupted => FileState::Unwritten,
            // it waited for its turn in vain, and is a whole copy
            (Err(e), _) if e.kind() == io::ErrorKind::ResourceBusy && m.failed.is_some() => {
                FileState::Failed(format!("Copied, but {}{}", reason(e), still_there(moved, None, &FileState::Done)))
            }
            (Err(e), _) => {
                // it may have holes. One that has replaced another did so once it was on the drive, and is all there is
                let stays = match (&m.swap, &m.own) {
                    (None, Some(own)) if m.state != FileState::Replaced => self.take_back(own, &m.dst, &m.src),
                    _ => "",
                };
                let old = m.swap.as_ref().map(|s| s.old.is_at(&m.dst));
                FileState::Failed(format!("{}{}{stays}", reason(e), still_there(moved, old, &m.state)))
            }
        };
        match &state {
            FileState::Done => self.stats.copied += 1,
            FileState::Replaced => self.stats.replaced += 1,
            FileState::KeptBoth => self.stats.kept_both += 1,
            FileState::Failed(why) => self.stats.errors.push(format!("{}: {why}", m.src.display())),
            FileState::Kept => self.stats.kept += 1,
            FileState::Unwritten => self.stats.unwritten += 1,
            _ => {}
        }
        let done = matches!(state, FileState::Done | FileState::Replaced | FileState::KeptBoth);
        if done && matches!(m.how, How::Renamed { folder: true }) {
            self.prog.done_folders.fetch_add(1, Ordering::Relaxed);
        } else if done {
            self.prog.file_done();
        }
        // a copy that may not be written yet is there all the same; of a move the original still is
        if (done || state == FileState::Unwritten) && !m.inside {
            self.is_new(&m.src, &m.dst, state == FileState::Replaced);
        }
        state
    }
}

/// Deletes the copies among `made` that did not take the place they were made for: nobody else has their names.
fn drop_hidden(made: &[Made]) {
    let hidden: Vec<PathBuf> = made.iter().filter_map(|m| m.swap.as_ref()).map(|s| s.hidden.clone()).collect();
    if hidden.is_empty() {
        return;
    }
    let start = Instant::now();
    // a drive that hangs does not answer this either
    flush::wait(
        move || start.elapsed() > Duration::from_secs(1),
        move || {
            hidden.iter().for_each(|h| drop(std::fs::remove_file(h)));
            Ok(())
        },
    );
}

/// Has a drive write out, and waits for it: `Interrupted` when it was given up.
fn written(prog: &Progress, drive: Arc<dyn Drive>, what: What, at: Arc<File>) -> io::Result<()> {
    let flushed = flush::wait(
        || prog.give_up.load(Ordering::Relaxed),
        move || {
            let r = drive.flush(what, &at);
            drop(at);
            r
        },
    );
    match flushed {
        Some(Ok(())) => Ok(()),
        Some(Err(e)) => Err(io::Error::new(e.kind(), format!("Not written to the drive: {}", reason(&e)))),
        None => Err(cancelled()),
    }
}

/// What was unpacked into `place` (looked at before) is done as a copy is: on a drive that can be pulled out once it is written.
/// The error is why it is not, [`UNWRITTEN`] when the drive was given up.
pub fn write_out(place: flush::Place, prog: &Progress, drive: Arc<dyn Drive>) -> Result<(), String> {
    let (Kind::Removable, Some(at)) = (place.kind, place.at) else { return Ok(()) };
    prog.writing.store(true, Ordering::Relaxed);
    let r = written(prog, drive, What::All, at);
    prog.writing.store(false, Ordering::Relaxed);
    r.map_err(|e| if e.kind() == io::ErrorKind::Interrupted { UNWRITTEN.into() } else { e.to_string() })
}

/// Deletes the original of a copy that is safe and was `in_place` just now, unless it is not what was copied any more. The copy is
/// looked at before the turn on the drive of the original, or one drive would hold up the other: whatever another Minos does to the
/// copy after that, it was told to do to this copy. The error is what became of it then.
fn remove_original(prog: &Progress, src: &Path, was: &Stamp, in_place: bool) -> Result<(), FileState> {
    let failed = |why: &str| Err(FileState::Failed(format!("Copied, but the {why}")));
    if !in_place {
        return failed("copy changed or was removed in the meantime, so the original was kept");
    }
    let removed = prog.turn(folder(src)).and_then(|_turn| match Stamp::at(src)? {
        Some(now) if now != *was => Ok(false),
        Some(_) => std::fs::remove_file(src).map(|()| true),
        None => Ok(true),
    });
    match removed {
        Ok(false) => failed("original changed in the meantime, so it was kept"),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(FileState::Kept),
        Err(e) if e.kind() != io::ErrorKind::NotFound => failed(&format!("original couldn't be removed: {}", reason(&e))),
        _ => Ok(()),
    }
}

pub fn rename(path: &Path, new_name: &str) -> io::Result<PathBuf> {
    refuse_root(path)?;
    if trash_of(path).is_some() || path.parent().is_some_and(leads_into_trash) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "items in the trash can't be renamed, because then they couldn't be restored",
        ));
    }
    if new_name.is_empty() || new_name.contains('/') || new_name.contains('\\') || new_name == "." || new_name == ".." {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid name"));
    }
    let dst = path.with_file_name(new_name);
    let turn = Turn::at(folder(path))?;
    let done = match other_capitals(&dst)? {
        Some(other) if other != path => Err(io::ErrorKind::AlreadyExists.into()),
        _ => rename_in(&turn, path, &dst),
    };
    match done {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && other_case(path, &dst) => change_case(&turn, path, &dst),
        r => r,
    }
    .map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => io::Error::new(e.kind(), "a file with that name already exists"),
        _ => e,
    })?;
    Ok(dst)
}

/// Whether what "is" at `dst` is `path` itself: only its letter case is to change, and the drive has one name for both (FAT, exFAT,
/// some network folders).
fn other_case(path: &Path, dst: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |p: &Path| std::fs::symlink_metadata(p).map(|m| (m.dev(), m.ino())).ok();
    path != dst && any_case(path) == any_case(dst) && id(path).is_some_and(|this| id(dst) == Some(this))
}

/// Such a drive does nothing when it is asked for the other letters, so the way there is by a name in between. It is not a hidden
/// one: a Minos killed there leaves the file where it is seen.
fn change_case(turn: &Turn, path: &Path, dst: &Path) -> io::Result<()> {
    let name = dst.file_name().unwrap_or_default().to_string_lossy();
    let between = first_free(candidates(folder(dst), &name), |to| rename_in(turn, path, to))?;
    rename_in(turn, &between, dst).map_err(|e| match rename_in(turn, &between, path) {
        Ok(()) => e,
        Err(_) => io::Error::other(format!("{}. It's now called {}", reason(&e), name_of(&between))),
    })
}

/// Gives `path` a free name for a moment, so that another can have its own. It is not a hidden one either.
pub(crate) fn step_aside(path: &Path) -> io::Result<PathBuf> {
    refuse_root(path)?;
    let turn = Turn::at(folder(path))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    first_free(candidates(folder(path), &name).filter(|p| p != path), |to| rename_in(&turn, path, to))
}

pub fn new_folder(dir: &Path) -> io::Result<PathBuf> {
    refuse_trash(dir)?;
    make_folder(&Progress::default(), dir, "New folder")
}

pub fn new_file(dir: &Path) -> io::Result<PathBuf> {
    refuse_trash(dir)?;
    first_free(candidates(dir, "New file"), |p| make_new(&Progress::default(), p, |p| File::create_new(p).map(drop)))
}

/// A picture from the clipboard as a PNG in `dir`, named after the time it is `now`.
pub fn new_picture(dir: &Path, png: &[u8], now: SystemTime) -> io::Result<PathBuf> {
    refuse_trash(dir)?;
    let name = format!("Picture {}.png", crate::fmt::stamp(now).replace(':', "."));
    first_free(candidates(dir, &name), |p| {
        let mut f = make_new(&Progress::default(), p, |p| File::create_new(p))?;
        // half a picture (the disk is full) is not left there; the file is the one made just now
        io::Write::write_all(&mut f, png).inspect_err(|_| drop(std::fs::remove_file(p)))
    })
}

/// The freedesktop trash of this user: `Trash` in the data directory (`$XDG_DATA_HOME`, else `~/.local/share`).
pub fn trash_root() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| dirs::home_dir().map(|h| h.join(".local/share")))?;
    Some(base.join("Trash"))
}

/// The trash that `p` is, or is a part of at any depth: the home trash, or this user's own on another drive. Only by its path
/// (this is asked on every frame): whether a drive's trash may be used is looked at when something is done with it.
pub fn trash_of(p: &Path) -> Option<PathBuf> {
    let on_drive = || p.ancestors().find(|a| drive_top(a).is_some()).map(Path::to_path_buf);
    trash_root().filter(|r| p.starts_with(r)).or_else(on_drive)
}

/// Whether what is put into `dir` lands in a trash, also when `dir` is a link that leads into one. The drive is asked, and a slow
/// one takes its time.
pub fn leads_into_trash(dir: &Path) -> bool {
    let home = || trash_root().and_then(|r| r.canonicalize().ok());
    let leads = |d: PathBuf| trash_of(&d).is_some() || home().is_some_and(|r| d.starts_with(r));
    trash_of(dir).is_some() || dir.canonicalize().is_ok_and(leads)
}

/// Nothing is made in a trash or in a folder that leads into one: it would have no record to be restored by.
pub fn refuse_trash(dir: &Path) -> io::Result<()> {
    if leads_into_trash(dir) {
        return Err(io::Error::other("this is a trash folder, which only holds deleted items"));
    }
    Ok(())
}

/// Whether `dir` is a folder that holds trashed files (the dock's Trash opens the home trash's).
pub fn is_trash_folder(dir: &Path) -> bool {
    trash_of(dir).is_some_and(|r| dir == r.join("files"))
}

/// Whether `p` is a trash's `files` folder or anything inside it, at any depth (what a folder opened from the trash shows).
pub fn in_trash_tree(p: &Path) -> bool {
    trash_of(p).is_some_and(|r| p.starts_with(r.join("files")))
}

/// A folder of the trash (`files`, `info`) as a real directory: a missing one is None, one that is a link to somewhere else is
/// an error (nothing outside the trash is ever touched).
fn trash_subdir(root: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let p = root.join(name);
    match std::fs::symlink_metadata(&p) {
        Ok(m) if m.is_dir() => Ok(Some(p)),
        Ok(_) => Err(format!("{} isn't a regular folder, so it was left alone", p.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// Whether `item` is inside the trash's `files` folder `files` at any depth, by a path of real folders only: no `..`, and no
/// link on the way (a trashed link to a folder is listed by its target).
fn inside_files(files: &Path, item: &Path) -> bool {
    let Ok(rest) = item.strip_prefix(files) else { return false };
    if rest.as_os_str().is_empty() || rest.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return false;
    }
    let mut dir = item.parent();
    while let Some(d) = dir.filter(|d| *d != files) {
        if !std::fs::symlink_metadata(d).is_ok_and(|m| m.is_dir()) {
            return false;
        }
        dir = d.parent();
    }
    true
}

/// What restoring did: how many items went back, and a line for each that did not.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Restored {
    pub restored: usize,
    /// Where they are now.
    pub back: Vec<PathBuf>,
    pub failed: Vec<String>,
    /// Why a drive that can be pulled out may not have what is back yet.
    pub unwritten: Option<String>,
}

impl Restored {
    /// What there is to say of that.
    pub fn not_written(&self) -> Option<String> {
        self.unwritten.as_ref().map(|why| format!("what was restored {EJECT_FIRST} ({why})"))
    }
}

/// The original place a record names: its `Path=` line, percent-decoded. None when there is no usable one.
pub fn trashinfo_path(text: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let raw = text.lines().find_map(|l| l.strip_prefix("Path="))?.trim_end().as_bytes();
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        match (raw[i], raw.get(i + 1).copied().and_then(hex), raw.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push(h * 16 + l);
                i += 3;
            }
            (b, ..) => {
                out.push(b);
                i += 1;
            }
        }
    }
    (!out.is_empty()).then(|| PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// The top of the filesystem the trash at `root` is on: what a relative `Path=` is relative to (freedesktop trash specification).
fn mount_top(root: &Path) -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
    let want = dev(root);
    let mut top = root;
    while let Some(up) = top.parent() {
        if dev(up) != want {
            break;
        }
        top = up;
    }
    top.to_path_buf()
}

/// The place a record's `Path=` names: absolute as it is, relative against `top` (the trash's mount). Never one with `..` in it.
fn original_place(top: &Path, from: PathBuf) -> Result<PathBuf, String> {
    if from.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err("its original location has \"..\" in it".into());
    }
    if from.as_os_str().len() >= libc::PATH_MAX as usize {
        return Err("its original location is too long to be valid".into());
    }
    let dest = if from.is_absolute() { from } else { top.join(from) };
    if dest.file_name().is_none() {
        return Err("its original location has no file name".into());
    }
    Ok(dest)
}

fn taken(dest: &Path) -> String {
    format!("{} already exists, so the item stays in the trash", dest.display())
}

/// Move `from` to `to` only if nothing is at `to`, not even an empty folder ([`Dir::move_in`]). A name that is taken is
/// `AlreadyExists`, another filesystem `CrossesDevices`, and a drive that cannot tell what is there is an error too.
pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let ((dir, name), (into, new)) = (beside(from)?, beside(to)?);
    dir.move_to(name, &into, new).inspect(|()| tagged::moved(from, to))
}

/// The same in a turn on that drive which somebody has.
pub(crate) fn rename_in(turn: &Turn, from: &Path, to: &Path) -> io::Result<()> {
    let ((dir, name), (into, new)) = (beside(from)?, beside(to)?);
    dir.move_in(turn, name, &into, new).inspect(|()| tagged::moved(from, to))
}

/// Copy the file, link or folder `src` to `dst`, which must not exist (nothing is overwritten): files in pieces by [`copy_file`],
/// links as links, folders with what is in them and their permissions and times. What is neither is refused. `made` gets each: a
/// file or link as it was left, a folder (None) after what is in it.
fn copy_new(src: &Path, dst: &Path, prog: &Progress, made: &mut Vec<(PathBuf, Option<Stamp>)>) -> io::Result<()> {
    let m = std::fs::symlink_metadata(src)?;
    if !m.is_dir() {
        let copied = copy_file(src, dst, prog, true, &mut |_, _| Ok(()))?;
        made.push((dst.to_path_buf(), Some(copied.now)));
        return copied.file.and_then(Arc::into_inner).map_or(Ok(()), close);
    }
    std::fs::create_dir(dst)?;
    tagged::onto_folder(src, dst);
    for e in std::fs::read_dir(src)? {
        let e = e?;
        copy_new(&e.path(), &dst.join(e.file_name()), prog, made)?;
    }
    made.push((dst.to_path_buf(), None));
    std::fs::set_permissions(dst, m.permissions())?;
    if let Ok(t) = m.modified() {
        std::fs::File::open(dst)?.set_modified(t)?;
    }
    Ok(())
}

/// Whether the copy at `b` has what the original at `a` has: the same kinds, names, link targets and file sizes, all the way down.
fn same_tree(a: &Path, b: &Path) -> io::Result<bool> {
    let (ma, mb) = (std::fs::symlink_metadata(a)?, std::fs::symlink_metadata(b)?);
    if ma.is_dir() != mb.is_dir() || ma.file_type().is_symlink() != mb.file_type().is_symlink() {
        return Ok(false);
    }
    if ma.is_dir() {
        let names = |p: &Path| -> io::Result<std::collections::BTreeSet<std::ffi::OsString>> {
            std::fs::read_dir(p)?.map(|e| e.map(|e| e.file_name())).collect()
        };
        let n = names(a)?;
        if n != names(b)? {
            return Ok(false);
        }
        for name in n {
            if !same_tree(&a.join(&name), &b.join(&name))? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if ma.file_type().is_symlink() {
        return Ok(std::fs::read_link(a)? == std::fs::read_link(b)?);
    }
    Ok(ma.len() == mb.len())
}

/// Put the item `name` of the trash `bin`, which is at `item`, at `dest` and drop its record. On the same filesystem it is one rename
/// that cannot replace anything. On another it is copied under a hidden name next to `dest`, checked, written to the disk, moved to
/// `dest` only if that is still free, and only then removed from the trash; any failure leaves the trashed item whole, removes only
/// that copy, and never touches what else is at `dest`. When only the removal fails, restoring the item again does what is left of it.
/// `alone` is why another window could be doing the same, if it could: then nothing is copied.
fn put_back(bin: &Bin, item: &Path, dest: &Path, drive: &dyn Drive, alone: Result<(), String>) -> Result<(), String> {
    let fail = |e: io::Error| format!("{}: {e}", dest.display());
    let (name, files) = (item.file_name().unwrap_or_default(), bin.files().ok_or("not in the trash")?);
    match rename_no_replace(item, dest) {
        Ok(()) => {
            bin.drop_record(name);
            return Ok(());
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(taken(dest)),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
        Err(e) => return Err(fail(e)),
    }
    alone.map_err(|why| {
        let needs = "restoring to another drive needs a lock on its trash record";
        format!("{}: {needs} ({why}), so it stays in the trash", dest.display())
    })?;
    let was = files.look(name).map_err(fail)?;
    // the place is on another filesystem than the trash (the kernel says so before it looks at the place): a taken place is
    // named before anything is copied; place_copy checks again in the step that moves the copy there
    let parent = folder(dest);
    let at = File::open(parent).map_err(fail)?;
    let mut made = vec![];
    if there(dest).map_err(fail)?.is_none() {
        made = place_copy(item, dest)?;
    } else if holds(dest, item).unwrap_or(false) {
        sync_tree(dest).map_err(fail)?;
    } else {
        return Err(taken(dest));
    }
    let far = drive.place(parent).kind == Kind::Far;
    // its name, and those of the folders made for it now or by an earlier try, are above what was synced
    if let Err(e) = drive.flush(What::All, &at) {
        // the next try would take the copy for one that is safe
        let stays = take_copy_back(made, far, dest, item);
        return Err(format!("{}: not written to the drive, so it stays in the trash: {}{stays}", dest.display(), reason(&e)));
    }
    let in_place = |(p, file): &(PathBuf, Option<Stamp>)| match file {
        Some(stamp) => Own { stamp: stamp.clone(), far }.is_at(p),
        None => std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()),
    };
    if !(if made.is_empty() { holds(dest, item).unwrap_or(false) } else { made.iter().all(in_place) }) {
        return Err(format!("{}: the copy changed in the meantime, so the original stays in the trash too", dest.display()));
    }
    // a program can still have it open and write to it
    if !made.is_empty() && !same_tree(item, dest).unwrap_or(false) {
        return Err(format!("{}: it changed while it was being restored, so it stays in the trash too", dest.display()));
    }
    tagged::copied(item, dest);
    files
        .remove(name, Some(was))
        .map_err(|e| format!("{}: restored, but it couldn't be removed from the trash: {e}. Restore it again to retry", dest.display()))?;
    tagged::gone(item);
    bin.drop_record(name);
    Ok(())
}

/// Takes back what a restore of `item` to `dest` `made` ([`copy_new`]), file by file: what somebody else put there or changed by now
/// stays, and so do the folders it is in. What there is to say when something stayed.
fn take_copy_back(made: Vec<(PathBuf, Option<Stamp>)>, far: bool, dest: &Path, item: &Path) -> &'static str {
    use std::os::unix::fs::PermissionsExt;
    let folder = |p: &Path| std::fs::symlink_metadata(p).ok().filter(Metadata::is_dir).map(|m| m.permissions());
    // nothing goes out of a folder that is read-only, as its original in the trash is
    let mut shut = vec![];
    for (p, _) in made.iter().rev().filter(|(_, file)| file.is_none()) {
        if let Some(rights) = folder(p).filter(|r| r.mode() & 0o300 != 0o300) {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(rights.mode() | 0o700));
            shut.push((p.clone(), rights));
        }
    }
    let (prog, mut stays) = (Progress::default(), "");
    for (p, file) in made {
        let part = ". Part of the copy is still there";
        let kept = match file {
            Some(stamp) if p == dest => Own { stamp, far }.take_back(&p, item, &prog),
            Some(stamp) => {
                let original = item.join(p.strip_prefix(dest).unwrap_or(&p));
                let own = Own { stamp, far };
                match own.take_back(&p, &original, &prog) {
                    "" => "",
                    _ => part,
                }
            }
            None if std::fs::remove_dir(&p).is_err_and(|e| e.kind() != io::ErrorKind::NotFound) => part,
            None => "",
        };
        stays = if kept.is_empty() { stays } else { kept };
    }
    for (p, rights) in shut {
        if folder(&p).is_some() {
            let _ = std::fs::set_permissions(&p, rights);
        }
    }
    stays
}

/// Whether all that `item` still has is at `dest` too, its files byte for byte: an earlier restore put it there and could not
/// remove (all of) it from the trash.
fn holds(dest: &Path, item: &Path) -> io::Result<bool> {
    let (a, b) = (std::fs::symlink_metadata(item)?, std::fs::symlink_metadata(dest)?);
    if a.is_symlink() && b.is_symlink() {
        return Ok(std::fs::read_link(item)? == std::fs::read_link(dest)?);
    }
    if a.is_dir() && b.is_dir() {
        for e in std::fs::read_dir(item)? {
            let name = e?.file_name();
            if !holds(&dest.join(&name), &item.join(&name))? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    Ok(a.is_file() && b.is_file() && a.len() == b.len() && same_bytes(item, dest, a.len(), &AtomicBool::new(false))?)
}

/// Whether all of the file `b` is what the first `len` bytes of `a` are. An error too when `stop` says so.
fn same_bytes(a: &Path, b: &Path, len: u64, stop: &AtomicBool) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?.take(len), File::open(b)?.take(u64::MAX));
    let (mut x, mut y) = (Vec::new(), Vec::new());
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        for (f, piece) in [(&mut a, &mut x), (&mut b, &mut y)] {
            piece.clear();
            f.by_ref().take(1 << 20).read_to_end(piece)?;
        }
        if x != y || x.is_empty() {
            return Ok(x == y);
        }
    }
}

/// Copy `item` to `dest` on another filesystem without ever touching what is at `dest`: the copy is made in a new private
/// folder next to `dest` that has a hidden name (hidden.rs), compared with the original, synced to the disk file by file, then moved
/// to `dest`, never over anything ([`rename_no_replace`]). On any failure the private folder and the half-made copy in it are
/// removed (read-only folders too, as [`remove_tree`] does) and a copy that cannot be removed is named. What it made comes back, as
/// [`copy_new`] tells it, by where it is now.
fn place_copy(item: &Path, dest: &Path) -> Result<Vec<(PathBuf, Option<Stamp>)>, String> {
    use std::os::unix::fs::DirBuilderExt;
    let fail = |e: io::Error| format!("{}: {e}", dest.display());
    let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) else { return Err(format!("{}: no name", dest.display())) };
    hidden::clean(parent);
    let stage = hidden::path(parent, None).map_err(fail)?;
    std::fs::DirBuilder::new().mode(0o700).create(&stage).map_err(fail)?;
    let staged = stage.join(name);
    let mut made = vec![];
    let placed = (|| -> Result<(), String> {
        copy_new(item, &staged, &Progress::default(), &mut made).map_err(fail)?;
        if !same_tree(item, &staged).unwrap_or(false) {
            return Err(format!("{}: the copy didn't match the original, so it stays in the trash", dest.display()));
        }
        sync_tree(&staged).map_err(fail)?;
        match rename_no_replace(&staged, dest) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(taken(dest)),
            Err(e) => Err(fail(e)),
        }
    })();
    let cleaned = remove_tree(&stage);
    placed.map_err(|e| match cleaned {
        Ok(()) => e,
        Err(c) => format!("{e}. The incomplete copy in {} couldn't be removed: {c}", stage.display()),
    })?;
    Ok(made.into_iter().map(|(p, was)| (parent.join(p.strip_prefix(&stage).unwrap_or(&p)), was)).collect())
}

/// Write every file and folder of the copy at `p` to the disk (`fsync`); links are kept in their folder's entry, which the
/// folder's own sync covers.
fn sync_tree(p: &Path) -> io::Result<()> {
    let m = std::fs::symlink_metadata(p)?;
    if m.file_type().is_symlink() {
        return Ok(());
    }
    if m.is_dir() {
        for e in std::fs::read_dir(p)? {
            sync_tree(&e?.path())?;
        }
    }
    std::fs::File::open(p)?.sync_all()
}

/// Put the chosen items of the trash at `root` back where their records say (`Path=`), making missing folders on the way and
/// removing the record after each success. An item whose place is taken is never overwritten: it is named, left in the trash, and
/// the others go on. From the trash of another drive nothing leaves that drive.
pub fn restore_from_trash(root: &Path, items: &[PathBuf]) -> Restored {
    restore(root, items, &flush::Drives)
}

fn restore(root: &Path, items: &[PathBuf], drives: &dyn Drive) -> Restored {
    let mut out = Restored::default();
    let bin = Bin::at(root).and_then(|bin| Ok((bin, drive_top(root).map(|top| Dir::root(top).map(|dir| (dir, top))).transpose()?)));
    let (bin, drive) = match bin {
        Ok(b) => b,
        Err(e) => {
            out.failed.push(format!("The trash: {}", why(&e)));
            return out;
        }
    };
    let files = match (trash_subdir(root, "files"), trash_subdir(root, "info")) {
        (Ok(Some(f)), Ok(Some(_))) => f,
        (Err(e), _) | (_, Err(e)) => {
            out.failed.push(e);
            return out;
        }
        _ => {
            out.failed.push("the trash has no records of where its items came from".into());
            return out;
        }
    };
    let top = drive.as_ref().map_or_else(|| mount_top(root), |(_, top)| top.to_path_buf());
    for item in items {
        let name = item.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let result = (|| -> Result<PathBuf, String> {
            if item.parent() != Some(files.as_path()) {
                return Err(if inside_files(&files, item) {
                    "it has no record of its own. Restore the folder it's in instead".into()
                } else {
                    "not in the trash".into()
                });
            }
            let id = item.file_name().unwrap_or_default();
            let claim = match bin.restores(id) {
                Err(e) if e.kind() == io::ErrorKind::ResourceBusy => return Err(why(&e)),
                claim => claim,
            };
            let text = bin.record(id).map_err(|e| match e.kind() {
                io::ErrorKind::NotFound if there(item).is_ok_and(|i| i.is_none()) => "it's no longer in the trash".into(),
                io::ErrorKind::NotFound => "its original location is unknown".into(),
                _ => format!("its trash record can't be read: {}", why(&e)),
            })?;
            // letters that are none would make another name of it
            if text.contains(char::REPLACEMENT_CHARACTER) {
                return Err("its trash record can't be read".into());
            }
            let from = trashinfo_path(&text).ok_or("its trash record has no original location")?;
            let dest = original_place(&top, from)?;
            if other_capitals(&dest).map_err(|e| format!("{}: {}", dest.display(), why(&e)))?.is_some() {
                return Err(taken(&dest));
            }
            if let Some((dir, top)) = &drive {
                // the record may be from whoever had the drive before: it leads nowhere else, by a link neither
                let to = dest.strip_prefix(top).map_err(|_| "its original location is on another drive")?;
                return bin.put_back(id, dir, to).map(|()| dest.clone()).map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => taken(&dest),
                    _ => format!("{}: {}", dest.display(), why(&e)),
                });
            }
            if let Some(parent) = dest.parent() {
                make_dirs(&Progress::default(), parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            put_back(&bin, item, &dest, drives, claim.as_ref().map(drop).map_err(why)).map(|()| dest)
        })();
        match result {
            Ok(at) => {
                out.restored += 1;
                out.back.push(at);
            }
            Err(e) => out.failed.push(format!("{name}: {e}")),
        }
    }
    let _ = std::fs::remove_file(root.join("directorysizes"));
    // within a drive that can be pulled out it was only one step, which has to be on the drive too
    if let Some((_, top)) = drive.filter(|_| out.restored > 0) {
        let place = drives.place(top);
        if let (Kind::Removable, Some(at)) = (place.kind, place.at) {
            out.unwritten = drives.flush(What::All, &at).err().map(|e| reason(&e));
        }
    }
    out
}

/// What the status line after a copy or a move says of what a drive was not waited for.
pub fn unwritten_status(stats: &Stats) -> Vec<String> {
    let mut parts = vec![];
    if stats.kept > 0 {
        parts.push(format!("{} copied, but the original{} still there", stats.kept, if stats.kept == 1 { " is" } else { "s are" }));
    }
    if stats.unwritten > 0 {
        parts.push(format!("{} {EJECT_FIRST}", stats.unwritten));
    }
    parts
}

pub fn items_word(n: usize) -> String {
    if n == 1 {
        "1 item".to_string()
    } else {
        format!("{n} items")
    }
}

/// The status line after restoring.
pub fn restored_status(r: &Restored) -> String {
    let mut said = format!("Restored {}", items_word(r.restored));
    if !r.failed.is_empty() {
        said += &format!("; {} couldn't be restored: {}", r.failed.len(), r.failed.join("; "));
    }
    r.not_written().map_or(said.clone(), |why| format!("{said}; {why}"))
}

/// The status line after emptying the trash.
pub fn emptied_status(e: &Emptied) -> String {
    if e.failed.is_empty() {
        format!("Permanently deleted {}", items_word(e.removed))
    } else {
        format!("Permanently deleted {}; {} couldn't be deleted: {}", items_word(e.removed), e.failed.len(), e.failed.join("; "))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::scratch::Scratch;

    /// One item brought into `dest` by [`super::transfer`], on the computer's own drives.
    fn transfer(
        src: &Path,
        dest: &Path,
        mv: bool,
        ask: &mut dyn FnMut(&Path, &Path) -> Option<Decision>,
        stats: &mut Stats,
        prog: &Progress,
    ) -> io::Result<PathBuf> {
        let mut out = super::transfer(&[src.to_path_buf()], dest, mv, ask, prog, Arc::new(flush::Drives));
        *stats = out.stats;
        match out.done.pop() {
            _ if out.stopped => Err(cancelled()),
            Some((_, new)) => Ok(new),
            None => Err(io::Error::other(stats.errors.concat())),
        }
    }

    /// A copy or move as the window makes one (nothing is in the way in these tests: Skip is never needed).
    fn copy_to(src: &Path, dest: &Path) -> io::Result<PathBuf> {
        transfer(src, dest, false, &mut |_, _| Some(Decision::Skip), &mut Stats::default(), &Progress::default())
    }

    fn move_to(src: &Path, dest: &Path) -> io::Result<PathBuf> {
        transfer(src, dest, true, &mut |_, _| Some(Decision::Skip), &mut Stats::default(), &Progress::default())
    }

    fn tmp(tag: &str) -> Scratch {
        Scratch::new(&format!("ops-{tag}"))
    }

    /// YGG-729: "Keep both" gives the note another name, and its drawing that name too, without another question.
    #[test]
    fn the_drawing_of_a_note_that_is_kept_beside_another_is_called_like_it() {
        let d = tmp("keep-note");
        std::fs::create_dir_all(d.join("dest")).unwrap();
        for f in ["Trip.md", "Trip.mtzy", "dest/Trip.md", "dest/Trip.mtzy"] {
            std::fs::write(d.join(f), f).unwrap();
        }
        for (mv, new) in [(false, "Trip (2).md"), (true, "Trip (3).md")] {
            let mut asked = vec![];
            let mut ask = |src: &Path, _: &Path| {
                asked.push(src.to_path_buf());
                Some(Decision::KeepBoth)
            };
            let srcs = [d.join("Trip.md"), d.join("Trip.mtzy")];
            let out = super::transfer(&srcs, &d.join("dest"), mv, &mut ask, &Progress::default(), Arc::new(flush::Drives));
            assert_eq!((asked, out.stats.errors.len(), out.placed.len()), (vec![d.join("Trip.md")], 0, 2));
            let words = |n: &str| std::fs::read_to_string(d.join("dest").join(n)).unwrap();
            assert_eq!((words(new), words(&format!("{new}.mtzy"))), ("Trip.md".into(), "Trip.mtzy".into()));
            assert_eq!((words("Trip.md"), words("Trip.mtzy")), ("dest/Trip.md".into(), "dest/Trip.mtzy".into()));
            assert_eq!((srcs[0].exists(), srcs[1].exists()), (!mv, !mv));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unique_names() {
        let d = tmp("unique");
        std::fs::write(d.join("a.txt"), "x").unwrap();
        assert_eq!(unique_path(&d, "a.txt").unwrap(), d.join("a (2).txt"));
        std::fs::write(d.join("a (2).txt"), "x").unwrap();
        assert_eq!(unique_path(&d, "a.txt").unwrap(), d.join("a (3).txt"));
        assert_eq!(unique_path(&d, "b").unwrap(), d.join("b"));
        // a link that points nowhere still takes its name
        std::os::unix::fs::symlink(d.join("nowhere"), d.join("c")).unwrap();
        assert_eq!(unique_path(&d, "c").unwrap(), d.join("c (2)"));
    }

    #[test]
    fn moving_to_a_free_name_never_replaces_anything() {
        let d = tmp("move-free");
        std::fs::create_dir_all(d.join("to")).unwrap();
        std::fs::write(d.join("to/a.txt"), "mine").unwrap();
        // a dangling link where the name is: kept, not replaced
        std::os::unix::fs::symlink(d.join("nowhere"), d.join("to/a (2).txt")).unwrap();
        std::fs::write(d.join("a.txt"), "new").unwrap();
        let went = move_to_free_name(&d.join("a.txt"), &d.join("to"), "a.txt").unwrap();
        assert_eq!(went, d.join("to/a (3).txt"));
        assert_eq!(std::fs::read_to_string(d.join("to/a.txt")).unwrap(), "mine");
        assert!(std::fs::symlink_metadata(d.join("to/a (2).txt")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&went).unwrap(), "new");
        // a folder moves the same way
        std::fs::create_dir_all(d.join("sub/x")).unwrap();
        std::fs::create_dir_all(d.join("to/sub")).unwrap();
        assert_eq!(move_to_free_name(&d.join("sub"), &d.join("to"), "sub").unwrap(), d.join("to/sub (2)"));
        assert!(d.join("to/sub (2)/x").is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn copy_move_rename() {
        let d = tmp("ops");
        std::fs::create_dir_all(d.join("src/sub")).unwrap();
        std::fs::write(d.join("src/sub/f.txt"), "hi").unwrap();
        std::fs::create_dir(d.join("dest")).unwrap();

        let c = copy_to(&d.join("src"), &d.join("dest")).unwrap();
        assert_eq!(std::fs::read_to_string(c.join("sub/f.txt")).unwrap(), "hi");
        assert!(d.join("src/sub/f.txt").exists());

        // copying into the folder it is already in: a numbered copy
        let c2 = copy_to(&d.join("dest/src"), &d.join("dest")).unwrap();
        assert_eq!(c2, d.join("dest/src (2)"));

        let m = move_to(&d.join("src"), &d.join("dest/src (2)")).unwrap();
        assert!(m.join("sub/f.txt").exists());
        assert!(!d.join("src").exists());
        // moving onto its own folder changes nothing
        assert_eq!(move_to(&m, &d.join("dest/src (2)")).unwrap(), m);

        let r = rename(&m, "renamed").unwrap();
        assert!(r.ends_with("renamed") && r.exists());
        assert!(rename(&r, "a/b").is_err());
        // "sub" now sits next to nothing, but renaming onto an existing sibling must fail.
        std::fs::create_dir(r.with_file_name("taken")).unwrap();
        assert!(rename(&r, "taken").is_err());
    }

    #[test]
    fn drop_allowed_never_into_itself() {
        let p = PathBuf::from;
        let (a, f) = ("/home/u/Documents/a", "/home/u/Documents/notes.txt");
        // the folder itself, one of its subfolders, deeper down
        assert!(!drop_allowed(&[p(a)], Path::new("/home/u/Documents/a")));
        assert!(!drop_allowed(&[p(a)], Path::new("/home/u/Documents/a/b")));
        assert!(!drop_allowed(&[p(f), p(a)], Path::new("/home/u/Documents/a/b/c")));
        // where they already are: nothing to do
        assert!(!drop_allowed(&[p(a), p(f)], Path::new("/home/u/Documents")));
        assert!(!drop_allowed(&[], Path::new("/home/u")));
        // a sibling, a parent further up, a folder whose name only starts the same
        assert!(drop_allowed(&[p(a)], Path::new("/home/u/Documents/b")));
        assert!(drop_allowed(&[p(a)], Path::new("/home/u")));
        assert!(drop_allowed(&[p(a)], Path::new("/home/u/Documents/ab")));
        // one of several already there, the other not: the drop moves that one
        assert!(drop_allowed(&[p(f), p("/home/u/x.txt")], Path::new("/home/u/Documents")));
    }

    #[test]
    fn refuses_folder_into_itself() {
        let d = tmp("self");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        assert!(copy_to(&d.join("a"), &d.join("a/b")).is_err());
        assert!(move_to(&d.join("a"), &d.join("a/b")).is_err());
        assert!(d.join("a/b").exists());
    }

    #[test]
    fn a_picture_is_named_after_its_time_and_overwrites_nothing() {
        let d = tmp("new-picture");
        let now = SystemTime::now();
        let (a, b) = (new_picture(&d, b"one", now).unwrap(), new_picture(&d, b"two", now).unwrap());
        assert_eq!((std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap()), (b"one".to_vec(), b"two".to_vec()));
        let name = a.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("Picture 20") && name.ends_with(".png") && !name.contains(':'), "{name}");
        assert_eq!(b.file_name().unwrap().to_str().unwrap(), name.replace(".png", " (2).png"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_new_file_does_not_overwrite() {
        let d = tmp("nfile");
        assert_eq!(new_file(&d).unwrap(), d.join("New file"));
        assert_eq!(new_file(&d).unwrap(), d.join("New file (2)"));
    }

    #[test]
    fn roots_cannot_be_moved_copied_or_renamed() {
        let d = tmp("rootops");
        assert!(move_to(Path::new("/"), &d).is_err());
        assert!(copy_to(Path::new("/"), &d).is_err());
        assert!(rename(Path::new("/"), "x").is_err());
    }

    #[test]
    fn new_folder_does_not_overwrite() {
        let d = tmp("nf");
        assert_eq!(new_folder(&d).unwrap(), d.join("New folder"));
        assert_eq!(new_folder(&d).unwrap(), d.join("New folder (2)"));
    }

    #[test]
    fn transfer_merges_and_asks_before_overwriting() {
        let d = tmp("merge");
        for (dir, files) in [
            ("src/Sarina", vec![("a.txt", "same"), ("b.txt", "NEW b"), ("sub/c.txt", "c")]),
            ("dest/Sarina", vec![("b.txt", "old b"), ("keep.txt", "mine")]),
        ] {
            for (f, body) in files {
                let p = d.join(dir).join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, body).unwrap();
            }
        }
        let mut asked = vec![];
        let mut stats = Stats::default();
        // answer Skip: the existing b.txt must survive
        let out = transfer(
            &d.join("src/Sarina"),
            &d.join("dest"),
            false,
            &mut |s, t| {
                asked.push((s.to_path_buf(), t.to_path_buf()));
                Some(Decision::Skip)
            },
            &mut stats,
            &Progress::default(),
        )
        .unwrap();
        assert_eq!(out, d.join("dest/Sarina"));
        assert_eq!(std::fs::read_to_string(d.join("dest/Sarina/b.txt")).unwrap(), "old b");
        assert_eq!(std::fs::read_to_string(d.join("dest/Sarina/a.txt")).unwrap(), "same"); // missing: added
        assert_eq!(std::fs::read_to_string(d.join("dest/Sarina/sub/c.txt")).unwrap(), "c");
        assert_eq!(std::fs::read_to_string(d.join("dest/Sarina/keep.txt")).unwrap(), "mine");
        assert_eq!(asked.len(), 1);
        assert_eq!((stats.copied, stats.skipped, stats.replaced), (2, 1, 0));
        assert!(d.join("src/Sarina/a.txt").exists(), "a copy leaves the source alone");

        // the same again: a.txt and c.txt are now identical, so only b.txt is asked about; Replace swaps it
        let mut stats = Stats::default();
        transfer(&d.join("src/Sarina"), &d.join("dest"), false, &mut |_, _| Some(Decision::Replace), &mut stats, &Progress::default())
            .unwrap();
        assert_eq!(std::fs::read_to_string(d.join("dest/Sarina/b.txt")).unwrap(), "NEW b");
        assert_eq!((stats.replaced, stats.same), (1, 2));

        // KeepBoth keeps the old one and numbers the new
        std::fs::write(d.join("src/Sarina/b.txt"), "third b").unwrap();
        let mut stats = Stats::default();
        transfer(&d.join("src/Sarina"), &d.join("dest"), false, &mut |_, _| Some(Decision::KeepBoth), &mut stats, &Progress::default())
            .unwrap();
        assert_eq!(std::fs::read_to_string(d.join("dest/Sarina/b.txt")).unwrap(), "NEW b");
        assert_eq!(std::fs::read_to_string(d.join("dest/Sarina/b (2).txt")).unwrap(), "third b");
    }

    #[test]
    fn transfer_cancel_stops_and_move_keeps_what_was_skipped() {
        let d = tmp("mvmerge");
        std::fs::create_dir_all(d.join("src/x")).unwrap();
        std::fs::create_dir_all(d.join("dest/x")).unwrap();
        std::fs::write(d.join("src/x/clash.txt"), "src").unwrap();
        std::fs::write(d.join("src/x/new.txt"), "n").unwrap();
        std::fs::write(d.join("dest/x/clash.txt"), "dest").unwrap();
        let mut stats = Stats::default();
        let r = transfer(&d.join("src/x"), &d.join("dest"), true, &mut |_, _| None, &mut stats, &Progress::default());
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(std::fs::read_to_string(d.join("dest/x/clash.txt")).unwrap(), "dest");
        assert!(d.join("src/x/clash.txt").exists());

        let mut stats = Stats::default();
        transfer(&d.join("src/x"), &d.join("dest"), true, &mut |_, _| Some(Decision::Skip), &mut stats, &Progress::default()).unwrap();
        assert!(d.join("dest/x/new.txt").exists() && !d.join("src/x/new.txt").exists(), "what was added is moved");
        assert!(d.join("src/x/clash.txt").exists(), "what was skipped stays in the source");
        assert_eq!(std::fs::read_to_string(d.join("dest/x/clash.txt")).unwrap(), "dest");
    }

    #[test]
    fn progress_counts_bytes_and_cancel_stops_without_leaving_halves() {
        let d = tmp("prog");
        std::fs::create_dir_all(d.join("src/sub")).unwrap();
        std::fs::create_dir(d.join("dest")).unwrap();
        std::fs::write(d.join("src/a.bin"), vec![1u8; 3_000_000]).unwrap();
        std::fs::write(d.join("src/sub/b.bin"), vec![2u8; 500]).unwrap();
        let prog = Progress::default();
        scan(&[d.join("src")], &prog);
        assert_eq!((prog.total_files.load(Ordering::Relaxed), prog.total_bytes.load(Ordering::Relaxed)), (2, 3_000_500));
        let mut stats = Stats::default();
        transfer(&d.join("src"), &d.join("dest"), false, &mut |_, _| Some(Decision::Skip), &mut stats, &prog).unwrap();
        assert_eq!((prog.done_files.load(Ordering::Relaxed), prog.done_bytes.load(Ordering::Relaxed)), (2, 3_000_500));
        assert_eq!(std::fs::metadata(d.join("dest/src/a.bin")).unwrap().len(), 3_000_000);

        // cancelled before it starts: nothing half-written is left behind
        let _ = std::fs::remove_dir_all(d.join("dest/src"));
        let prog = Progress::default();
        prog.cancel.store(true, Ordering::Relaxed);
        let r = transfer(&d.join("src"), &d.join("dest"), false, &mut |_, _| Some(Decision::Skip), &mut Stats::default(), &prog);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(!d.join("dest/src/a.bin").exists());
    }

    fn rows(prog: &Progress) -> Vec<(String, FileState)> {
        let log = prog.log.lock().unwrap();
        (0..log.len()).map(|i| log.row(i).unwrap()).map(|e| (e.name.clone(), e.state.clone())).collect()
    }

    fn waits(prog: &Progress) -> Vec<String> {
        let log = prog.log.lock().unwrap();
        let line = |l| match l {
            Line::File(e) => format!("{} {:?}", e.name, e.state),
            Line::Waiting(w) => format!("{}{} waits", name_of(&w.path), if w.is_dir { "/" } else { "" }),
            Line::More => "more".into(),
        };
        let all = (0..log.lines()).map(|i| line(log.line(i).unwrap())).collect();
        assert_eq!(log.line(log.lines()), None);
        all
    }

    /// What a transfer has not reached yet is in the panel's list (YGG-171): in the order it is taken, the innermost folder's
    /// first, never more than AHEAD of a folder, and nothing of it once the transfer ends, also when it is stopped.
    #[test]
    fn what_comes_next_is_listed() {
        let d = tmp("ahead");
        std::fs::create_dir_all(d.join("many")).unwrap();
        std::fs::create_dir_all(d.join("dest/many")).unwrap();
        for i in 0..AHEAD + 20 {
            std::fs::write(d.join(format!("many/f{i:03}")), "new").unwrap();
            std::fs::write(d.join(format!("dest/many/f{i:03}")), "another").unwrap();
        }
        std::fs::write(d.join("last.txt"), "x").unwrap();
        std::fs::create_dir(d.join("folder")).unwrap();
        let prog = Progress::default();
        let srcs = ["many", "last.txt", "folder"].map(|n| d.join(n));
        // asked about each file: a look at the list each time
        let mut seen: Vec<Vec<String>> = vec![];
        let mut ask = |_: &Path, _: &Path| {
            seen.push(waits(&prog));
            Some(Decision::Skip)
        };
        super::transfer(&srcs, &d.join("dest"), false, &mut ask, &prog, Arc::new(flush::Drives));
        assert_eq!(seen.len(), AHEAD + 20);
        // the first: 100 more of its folder are listed, and that more comes
        assert_eq!(seen[0].len(), 1 + AHEAD + 1);
        assert!(seen[0][0].ends_with("Copying") && seen[0][AHEAD + 1] == "more", "{:?}", seen[0]);
        // each one after it was the next that was listed
        for (now, then) in seen.iter().zip(&seen[1..]) {
            assert_eq!(now[1].strip_suffix(" waits"), then[0].strip_suffix(" Copying"));
        }
        // the last of the folder: then the other items, then what was done, the newest first
        let last = &seen[AHEAD + 19];
        assert_eq!(last[1..3], ["last.txt waits", "folder/ waits"]);
        assert_eq!((last.len(), last[3].ends_with("Skipped")), (AHEAD + 20 + 2, true));
        assert!(prog.log.lock().unwrap().ahead.is_empty());
        // stopped at the first question
        let prog = Progress::default();
        let mut stop = |_: &Path, _: &Path| None;
        assert!(super::transfer(&srcs, &d.join("dest"), false, &mut stop, &prog, Arc::new(flush::Drives)).stopped);
        assert!(prog.log.lock().unwrap().ahead.is_empty());
    }

    #[test]
    fn the_log_lists_each_file_and_what_became_of_it() {
        let d = tmp("log");
        std::fs::create_dir_all(d.join("src/sub")).unwrap();
        std::fs::create_dir_all(d.join("dest/src")).unwrap();
        std::fs::write(d.join("src/new.txt"), "new").unwrap();
        std::fs::write(d.join("src/sub/same.txt"), "same").unwrap();
        std::fs::write(d.join("src/clash.txt"), "mine").unwrap();
        std::fs::write(d.join("dest/src/clash.txt"), "theirs").unwrap();
        // copy sub/same.txt first, so it is already there (same size, time and bytes) the second time
        std::fs::create_dir_all(d.join("dest/src/sub")).unwrap();
        let prog0 = Progress::default();
        transfer(&d.join("src/sub"), &d.join("dest/src"), false, &mut |_, _| Some(Decision::Skip), &mut Stats::default(), &prog0).unwrap();
        assert_eq!(rows(&prog0), vec![("same.txt".into(), FileState::Done)]);

        let prog = Progress::default();
        transfer(&d.join("src"), &d.join("dest"), false, &mut |_, _| Some(Decision::Skip), &mut Stats::default(), &prog).unwrap();
        let mut got = rows(&prog);
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            vec![("clash.txt".into(), FileState::Skipped), ("new.txt".into(), FileState::Done), ("same.txt".into(), FileState::Same),]
        );
        let log = prog.log.lock().unwrap();
        assert_eq!((log.skipped, log.same, log.failures), (1, 1, 0));
        let new = log.recent.iter().find(|e| e.name == "new.txt").unwrap();
        assert_eq!((new.size, new.done), (3, 3), "a finished file shows all its bytes");
        assert_eq!(new.dst, d.join("dest/src/new.txt"));
    }

    #[test]
    fn failures_are_kept_listed_first_with_the_reason() {
        let d = tmp("logfail");
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir(d.join("dest")).unwrap();
        std::fs::write(d.join("src/ok.txt"), "ok").unwrap();
        // a file in the way of the destination folder's own creation: the folder "src" cannot be made under it
        std::fs::write(d.join("blocker"), "x").unwrap();
        let prog = Progress::default();
        let r = transfer(&d.join("src"), &d.join("blocker"), false, &mut |_, _| Some(Decision::Skip), &mut Stats::default(), &prog);
        assert!(r.is_err());
        // a source that is gone
        let r = transfer(&d.join("missing.txt"), &d.join("dest"), false, &mut |_, _| Some(Decision::Skip), &mut Stats::default(), &prog);
        assert!(r.is_err());
        transfer(&d.join("src/ok.txt"), &d.join("dest"), false, &mut |_, _| Some(Decision::Skip), &mut Stats::default(), &prog).unwrap();
        let got = rows(&prog);
        assert_eq!(got.len(), 3);
        // failures first (newest first), then the rest
        assert_eq!(got[0].0, "missing.txt");
        assert!(matches!(&got[0].1, FileState::Failed(why) if why.contains("No such file")), "{:?}", got[0]);
        assert!(!got[0].1.reason().contains("os error"));
        assert_eq!(got[1].0, "src");
        assert!(matches!(got[1].1, FileState::Failed(_)));
        assert_eq!(got[2], ("ok.txt".into(), FileState::Done));
        assert_eq!(prog.log.lock().unwrap().failures, 2);
        // a folder into itself is refused and listed
        let prog = Progress::default();
        assert!(copy_to_with(&d.join("src"), &d.join("src"), &prog).is_err());
        assert!(matches!(rows(&prog)[0].1, FileState::Failed(_)));
    }

    fn copy_to_with(src: &Path, dest: &Path, prog: &Progress) -> io::Result<PathBuf> {
        transfer(src, dest, false, &mut |_, _| Some(Decision::Skip), &mut Stats::default(), prog)
    }

    #[test]
    fn the_log_is_capped_and_counts_the_rest() {
        let mut log = FileLog::default();
        let entry = |i: usize, state: FileState| FileEntry {
            name: format!("f{i}"),
            src: PathBuf::from(format!("/s/f{i}")),
            dst: PathBuf::new(),
            is_dir: false,
            size: 1,
            done: 0,
            state,
        };
        for i in 0..LOG_CAP + 10 {
            log.push(entry(i, FileState::Copying));
            let state = if i % 2 == 0 { FileState::Done } else { FileState::Failed("nope".into()) };
            log.finish_last(Path::new(&format!("/s/f{i}")), state);
        }
        // half failed: all of those kept (under the cap), the others too (under the cap)
        assert_eq!(log.failures as usize, (LOG_CAP + 10) / 2);
        assert_eq!(log.failed.len(), (LOG_CAP + 10) / 2);
        assert_eq!(log.recent.len(), (LOG_CAP + 10) / 2);
        for i in 0..LOG_CAP * 2 {
            log.push(entry(i, FileState::Copying));
            log.finish_last(Path::new(&format!("/s/f{i}")), FileState::Done);
        }
        assert_eq!(log.recent.len(), LOG_CAP);
        assert!(log.dropped > 0);
        assert_eq!(log.row(0).unwrap().state, FileState::Failed("nope".into()));
        assert_eq!(log.row(log.failed.len()).unwrap().name, format!("f{}", LOG_CAP * 2 - 1), "the newest first after the failures");
        assert!(log.row(log.len()).is_none());
        // past the cap, failures are counted, not kept
        for i in 0..LOG_CAP {
            log.push(entry(i, FileState::Copying));
            log.finish_last(Path::new(&format!("/s/f{i}")), FileState::Failed("late".into()));
        }
        assert_eq!(log.failed.len(), LOG_CAP);
        assert_eq!(log.failures as usize, (LOG_CAP + 10) / 2 + LOG_CAP);
    }

    #[test]
    fn a_cancelled_file_is_listed_as_stopped() {
        let d = tmp("logstop");
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir(d.join("dest")).unwrap();
        std::fs::write(d.join("src/big.bin"), vec![0u8; 10]).unwrap();
        let prog = Progress::default();
        prog.cancel.store(true, Ordering::Relaxed);
        assert!(copy_to_with(&d.join("src/big.bin"), &d.join("dest"), &prog).is_err());
        assert_eq!(rows(&prog), vec![("big.bin".into(), FileState::Stopped)]);
    }

    #[test]
    fn emptying_the_trash_removes_items_and_records_only_inside_it() {
        let d = tmp("empty-trash");
        let root = d.join("Trash");
        std::fs::create_dir_all(root.join("files/folder")).unwrap();
        std::fs::create_dir_all(root.join("info")).unwrap();
        std::fs::write(root.join("files/a.txt"), "a").unwrap();
        std::fs::write(root.join("files/folder/b.txt"), "b").unwrap();
        std::fs::write(root.join("info/a.txt.trashinfo"), "[Trash Info]").unwrap();
        std::fs::write(root.join("info/folder.trashinfo"), "[Trash Info]").unwrap();
        std::fs::write(root.join("info/old.trashinfo"), "[Trash Info]").unwrap();
        age(&root.join("info/old.trashinfo"));
        std::fs::write(root.join("directorysizes"), "").unwrap();
        // outside the trash: a file a trashed link points at, and a neighbour
        let outside = d.join("outside.txt");
        std::fs::write(&outside, "keep").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("files/link")).unwrap();
        std::fs::write(d.join("neighbour.txt"), "keep").unwrap();
        assert_eq!(trash_items(&root).len(), 3);
        let r = empty_trash(&root, &trash_items(&root));
        assert_eq!(r, Emptied { removed: 3, failed: vec![] });
        assert_eq!(trash_items(&root).len(), 0);
        assert_eq!(std::fs::read_dir(root.join("info")).unwrap().count(), 0, "records go, orphans too");
        assert!(!root.join("directorysizes").exists());
        assert!(outside.exists() && d.join("neighbour.txt").exists(), "a trashed link is removed, not followed");
        assert_eq!(emptied_status(&r), "Permanently deleted 3 items");
    }

    #[test]
    fn a_trash_folder_that_is_a_link_out_is_left_alone() {
        let d = tmp("empty-trash-link");
        let root = d.join("Trash");
        let elsewhere = d.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("keep.txt"), "keep").unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("files")).unwrap();
        assert_eq!(trash_items(&root).len(), 0);
        let r = empty_trash(&root, &trash_items(&root));
        assert_eq!(r.removed, 0);
        assert_eq!(r.failed.len(), 1);
        assert!(elsewhere.join("keep.txt").exists());
        assert_eq!(empty_trash(&d.join("missing"), &[]), Emptied::default(), "no trash at all is nothing to do");
    }

    /// A trash with the given items, each with a record naming `Path=` (as the `trash` crate writes them).
    fn trash_with(tag: &str, items: &[(&str, &str)]) -> (Scratch, PathBuf) {
        let d = tmp(tag);
        let root = d.join("Trash");
        std::fs::create_dir_all(root.join("files")).unwrap();
        std::fs::create_dir_all(root.join("info")).unwrap();
        for (name, path) in items {
            std::fs::write(root.join("files").join(name), name).unwrap();
            std::fs::write(
                root.join("info").join(format!("{name}.trashinfo")),
                format!("[Trash Info]\nPath={path}\nDeletionDate=2026-12-07T10:00:00\n"),
            )
            .unwrap();
        }
        (d, root)
    }

    fn asked(items: &[PathBuf]) -> Vec<Asked> {
        items.iter().cloned().map(Asked::about).collect()
    }

    #[test]
    fn deleting_chosen_items_for_good_leaves_the_rest_and_the_outside() {
        let (d, root) = trash_with("del-chosen", &[("a.txt", "/x/a.txt"), ("b.txt", "/x/b.txt"), ("c.txt", "/x/c.txt")]);
        let outside = d.join("outside.txt");
        std::fs::write(&outside, "keep").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("files/link")).unwrap();
        let r = delete_from_trash(
            &root,
            &asked(&[root.join("files/a.txt"), root.join("files/link"), outside.clone(), root.join("files/gone")]),
        );
        assert_eq!(r.removed, 2);
        assert_eq!(r.failed.len(), 2, "{:?}", r.failed);
        assert!(r.failed[0].contains("not in the trash") && r.failed[1].starts_with("gone"));
        assert!(!root.join("files/a.txt").exists() && !root.join("info/a.txt.trashinfo").exists());
        assert!(root.join("files/b.txt").exists() && root.join("info/b.txt.trashinfo").exists());
        assert!(outside.exists(), "a trashed link is removed, not followed");
        assert_eq!(trash_items(&root).len(), 2);
    }

    /// What Settings > Storage > Free up space puts in the trash (yggdrasil-trash's `Bin::put`) is restored here as anything else.
    #[test]
    fn what_the_shared_code_trashed_is_restored() {
        use yggdrasil_trash::{dir::Dir, Bin};
        let d = tmp("put-restore");
        std::fs::create_dir_all(d.join("Down loads")).unwrap();
        std::fs::write(d.join("Down loads/old é.iso"), "disc").unwrap();
        std::fs::create_dir(d.join("Trash")).unwrap();
        let bin = Bin::make(Dir::root(&d.join("Trash")).unwrap()).unwrap();
        let from = Dir::root(&d.join("Down loads")).unwrap();
        bin.put(&from, "old é.iso".as_ref(), &d.join("Down loads/old é.iso")).unwrap();
        assert!(!d.join("Down loads/old é.iso").exists());
        let r = restore_from_trash(&d.join("Trash"), &[d.join("Trash/files/old é.iso")]);
        assert_eq!((r.restored, r.failed.len()), (1, 0), "{:?}", r.failed);
        assert_eq!(std::fs::read_to_string(d.join("Down loads/old é.iso")).unwrap(), "disc");
        assert!(trash_items(&d.join("Trash")).is_empty());
        // the longest name there can be: cut in the trash, whole again in its place
        let long = format!("{}.iso", "l".repeat(251));
        std::fs::write(d.join("Down loads").join(&long), "long").unwrap();
        bin.put(&from, long.as_ref(), &d.join("Down loads").join(&long)).unwrap();
        let r = restore_from_trash(&d.join("Trash"), &trash_items(&d.join("Trash")).into_iter().map(|i| i.path).collect::<Vec<_>>());
        assert_eq!((r.restored, r.failed.len()), (1, 0), "{:?}", r.failed);
        assert_eq!(std::fs::read_to_string(d.join("Down loads").join(&long)).unwrap(), "long");
    }

    #[test]
    fn deleting_from_a_trash_whose_files_folder_is_a_link_touches_nothing() {
        let d = tmp("del-link");
        let root = d.join("Trash");
        let elsewhere = d.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("keep.txt"), "keep").unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("files")).unwrap();
        let r = delete_from_trash(&root, &asked(&[root.join("files/keep.txt")]));
        assert_eq!((r.removed, r.failed.len()), (0, 1));
        assert!(elsewhere.join("keep.txt").exists());
        let r = restore_from_trash(&root, &[root.join("files/keep.txt")]);
        assert_eq!((r.restored, r.failed.len()), (0, 1));
        assert!(elsewhere.join("keep.txt").exists());
    }

    #[test]
    fn a_record_names_its_place_percent_decoded() {
        let t = |s: &str| trashinfo_path(s);
        assert_eq!(
            t("[Trash Info]\nPath=/home/u/My%20Docs/caf%C3%A9%2520.txt\nDeletionDate=x\n"),
            Some(PathBuf::from("/home/u/My Docs/café%20.txt"))
        );
        assert_eq!(t("[Trash Info]\nPath=rel/a%zz%4\n"), Some(PathBuf::from("rel/a%zz%4")), "a broken escape stays as written");
        assert_eq!(t("[Trash Info]\nDeletionDate=x\n"), None);
        assert_eq!(t("[Trash Info]\nPath=\n"), None);
    }

    #[test]
    fn a_relative_place_is_against_the_trash_mount_and_never_climbs() {
        let top = Path::new("/mnt/disk");
        assert_eq!(original_place(top, "dir/a.txt".into()), Ok(PathBuf::from("/mnt/disk/dir/a.txt")));
        assert_eq!(original_place(top, "/home/u/a.txt".into()), Ok(PathBuf::from("/home/u/a.txt")));
        assert!(original_place(top, "../a.txt".into()).is_err() && original_place(top, "/".into()).is_err());
        let d = tmp("mount-top");
        std::fs::create_dir_all(d.join("Trash")).unwrap();
        assert!(d.starts_with(mount_top(&d.join("Trash"))));
    }

    #[test]
    fn restoring_puts_items_back_makes_folders_and_never_overwrites() {
        let (d, root) = trash_with("restore", &[("a.txt", ""), ("b.txt", ""), ("c.txt", ""), ("d.txt", ""), ("nolink", "")]);
        let place = |n: &str| d.join("home").join(n);
        let record = |n: &str, path: &Path| {
            std::fs::write(
                root.join("info").join(format!("{n}.trashinfo")),
                format!("[Trash Info]\nPath={}\n", path.display().to_string().replace(' ', "%20")),
            )
            .unwrap()
        };
        record("a.txt", &place("new folder/deep/a.txt"));
        record("b.txt", &place("b.txt"));
        record("c.txt", &place("c.txt"));
        std::fs::remove_file(root.join("info/d.txt.trashinfo")).unwrap();
        std::fs::remove_file(root.join("info/nolink.trashinfo")).unwrap();
        std::fs::create_dir_all(d.join("home")).unwrap();
        std::fs::write(place("b.txt"), "mine").unwrap();
        let items: Vec<PathBuf> = ["a.txt", "b.txt", "c.txt", "d.txt"].iter().map(|n| root.join("files").join(n)).collect();
        let r = restore_from_trash(&root, &items);
        assert_eq!(r.restored, 2, "{:?}", r.failed);
        assert_eq!(r.failed.len(), 2);
        assert!(r.failed[0].starts_with("b.txt") && r.failed[0].contains("already exists"), "names the conflict: {:?}", r.failed);
        assert!(r.failed[1].starts_with("d.txt") && r.failed[1].contains("its original location is unknown"));
        assert_eq!(std::fs::read_to_string(place("new folder/deep/a.txt")).unwrap(), "a.txt");
        assert_eq!(std::fs::read_to_string(place("c.txt")).unwrap(), "c.txt");
        assert_eq!(std::fs::read_to_string(place("b.txt")).unwrap(), "mine", "nothing is overwritten");
        assert!(root.join("files/b.txt").exists() && root.join("info/b.txt.trashinfo").exists(), "a skipped item stays whole");
        assert!(!root.join("files/a.txt").exists() && !root.join("info/a.txt.trashinfo").exists(), "the record goes with a success");
        assert_eq!(restored_status(&r), format!("Restored 2 items; 2 couldn't be restored: {}", r.failed.join("; ")));
        assert_eq!(restored_status(&Restored { restored: 1, ..Default::default() }), "Restored 1 item");
    }

    #[test]
    fn restoring_a_folder_and_a_link_moves_them_as_they_are() {
        let (d, root) = trash_with("restore-kinds", &[("dir", ""), ("lnk", "")]);
        std::fs::remove_file(root.join("files/dir")).unwrap();
        std::fs::create_dir_all(root.join("files/dir")).unwrap();
        std::fs::write(root.join("files/dir/in.txt"), "in").unwrap();
        std::fs::remove_file(root.join("files/lnk")).unwrap();
        let target = d.join("target.txt");
        std::fs::write(&target, "t").unwrap();
        std::os::unix::fs::symlink(&target, root.join("files/lnk")).unwrap();
        for n in ["dir", "lnk"] {
            std::fs::write(
                root.join("info").join(format!("{n}.trashinfo")),
                format!("[Trash Info]\nPath={}\n", d.join("back").join(n).display()),
            )
            .unwrap();
        }
        let r = restore_from_trash(&root, &[root.join("files/dir"), root.join("files/lnk")]);
        assert_eq!((r.restored, r.failed.len()), (2, 0), "{:?}", r.failed);
        assert_eq!(std::fs::read_to_string(d.join("back/dir/in.txt")).unwrap(), "in");
        assert!(std::fs::symlink_metadata(d.join("back/lnk")).unwrap().file_type().is_symlink());
        assert_eq!(trash_items(&root).len(), 0);
    }

    #[test]
    fn the_status_line_names_what_failed() {
        let e = Emptied { removed: 1, failed: vec!["x: denied".into()] };
        assert_eq!(emptied_status(&e), "Permanently deleted 1 item; 1 couldn't be deleted: x: denied");
    }

    #[test]
    fn a_move_without_replacing_never_replaces_a_file_or_a_folder() {
        let d = tmp("noreplace");
        std::fs::write(d.join("from"), "trashed").unwrap();
        std::fs::write(d.join("to"), "made a moment ago").unwrap();
        let e = rename_no_replace(&d.join("from"), &d.join("to")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(d.join("to")).unwrap(), "made a moment ago");
        assert!(d.join("from").exists());
        // a plain rename would swap a folder for an empty one: this does not
        std::fs::create_dir_all(d.join("dir_from")).unwrap();
        std::fs::create_dir_all(d.join("dir_to")).unwrap();
        assert_eq!(rename_no_replace(&d.join("dir_from"), &d.join("dir_to")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(d.join("dir_from").exists());
        rename_no_replace(&d.join("from"), &d.join("free")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("free")).unwrap(), "trashed");
    }

    #[test]
    fn a_restore_that_loses_the_race_keeps_the_item_in_the_trash() {
        let (d, root) = trash_with("restore-race", &[("a.txt", "")]);
        let dest = d.join("back/a.txt");
        std::fs::create_dir_all(d.join("back")).unwrap();
        // the file appears after the check a plain restore would have made: put_back is where the move happens
        std::fs::write(&dest, "theirs").unwrap();
        let e = put_back(&Bin::at(&root).unwrap(), &root.join("files/a.txt"), &dest, &flush::Drives, Ok(())).unwrap_err();
        assert!(e.contains("already exists"), "{e}");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "theirs");
        assert!(root.join("files/a.txt").exists() && root.join("info/a.txt.trashinfo").exists());
    }

    /// A folder on another filesystem than the temp folder (tmpfs `/dev/shm`), or None with a note when there is not one.
    fn other_filesystem(tag: &str) -> Option<PathBuf> {
        use std::os::unix::fs::MetadataExt;
        let p = PathBuf::from("/dev/shm").join(format!("lf-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        if std::fs::create_dir_all(&p).is_err() {
            eprintln!("skipped: /dev/shm is not writable, so there is no second filesystem");
            return None;
        }
        if std::fs::metadata(&p).map(|m| m.dev()).ok() == std::fs::metadata(std::env::temp_dir()).map(|m| m.dev()).ok() {
            eprintln!("skipped: /dev/shm is on the same filesystem as the temp folder");
            let _ = std::fs::remove_dir_all(&p);
            return None;
        }
        Some(p)
    }

    #[test]
    fn restoring_to_another_filesystem_copies_checks_then_removes() {
        use std::os::unix::fs::PermissionsExt;
        let Some(far) = other_filesystem("xdev") else { return };
        let (d, root) = trash_with("restore-xdev", &[("note.txt", ""), ("dir", ""), ("lnk", ""), ("taken.txt", "")]);
        std::fs::remove_file(root.join("files/dir")).unwrap();
        std::fs::create_dir_all(root.join("files/dir/sub")).unwrap();
        std::fs::write(root.join("files/dir/sub/in.txt"), "inside").unwrap();
        std::fs::set_permissions(root.join("files/dir/sub/in.txt"), std::fs::Permissions::from_mode(0o640)).unwrap();
        std::fs::remove_file(root.join("files/lnk")).unwrap();
        std::os::unix::fs::symlink("target-nowhere", root.join("files/lnk")).unwrap();
        for (n, to) in [("note.txt", "note.txt"), ("dir", "dir"), ("lnk", "lnk"), ("taken.txt", "taken.txt")] {
            std::fs::write(
                root.join("info").join(format!("{n}.trashinfo")),
                format!("[Trash Info]\nPath={}\n", far.join("back").join(to).display()),
            )
            .unwrap();
        }
        std::fs::create_dir_all(far.join("back")).unwrap();
        std::fs::write(far.join("back/taken.txt"), "theirs").unwrap();
        let mtime = std::fs::metadata(root.join("files/note.txt")).unwrap().modified().unwrap();
        let r = restore_from_trash(
            &root,
            &[root.join("files/note.txt"), root.join("files/dir"), root.join("files/lnk"), root.join("files/taken.txt")],
        );
        assert_eq!((r.restored, r.failed.len()), (3, 1), "{:?}", r.failed);
        assert!(r.failed[0].contains("already exists"));
        assert_eq!(std::fs::read_to_string(far.join("back/note.txt")).unwrap(), "note.txt");
        assert_eq!(std::fs::metadata(far.join("back/note.txt")).unwrap().modified().unwrap(), mtime);
        assert_eq!(std::fs::read_to_string(far.join("back/dir/sub/in.txt")).unwrap(), "inside");
        assert_eq!(std::fs::metadata(far.join("back/dir/sub/in.txt")).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(std::fs::read_link(far.join("back/lnk")).unwrap(), PathBuf::from("target-nowhere"));
        for n in ["note.txt", "dir", "lnk"] {
            assert!(std::fs::symlink_metadata(root.join("files").join(n)).is_err(), "{n} left the trash");
            assert!(!root.join("info").join(format!("{n}.trashinfo")).exists());
        }
        assert_eq!(std::fs::read_to_string(far.join("back/taken.txt")).unwrap(), "theirs");
        assert!(root.join("files/taken.txt").exists() && root.join("info/taken.txt.trashinfo").exists());
        let _ = std::fs::remove_dir_all(far);
        let _ = std::fs::remove_dir_all(d);
    }

    /// It used to go while the folders made for it were only in memory: a power cut then left it in neither place on a stick.
    #[test]
    fn a_restored_item_goes_once_the_folders_made_for_it_are_on_the_drive() {
        use std::os::unix::fs::MetadataExt;
        let Some(far) = other_filesystem("restore-flush").map(Scratch) else { return };
        let d = scratch("restore-flush");
        let root = d.join("Trash");
        let (item, dest) = (root.join("files/a.txt"), far.join("gone/deep/a.txt"));
        let record = write(&root.join("info/a.txt.trashinfo"), format!("[Trash Info]\nPath={}\n", dest.display()));
        write(&item, "text");
        let seen = Arc::new(Mutex::new(vec![]));
        let (i, there, told) = (item.clone(), dest.clone(), seen.clone());
        let drive = pretend(Kind::Fixed, move |what| {
            let mut told = told.lock().unwrap();
            told.push((what, i.exists(), there.exists()));
            if told.len() == 1 {
                return broken();
            }
            Ok(())
        });
        let r = restore(&root, std::slice::from_ref(&item), &*drive);
        let why = format!("a.txt: {}: not written to the drive, so it stays in the trash: Input/output error", dest.display());
        assert_eq!((r.restored, r.failed), (0, vec![why]));
        assert!(item.exists() && record.exists() && !dest.exists(), "the next try would take it for a safe one");
        let r = restore(&root, std::slice::from_ref(&item), &*drive);
        assert_eq!((r.restored, r.failed), (1, vec![]));
        assert!(!item.exists() && !record.exists());
        // put there by a restore that could not take it out of the trash
        write(&item, "text");
        write(&record, format!("[Trash Info]\nPath={}\n", dest.display()));
        assert_eq!(restore(&root, std::slice::from_ref(&item), &*drive).restored, 1);
        assert_eq!(*seen.lock().unwrap(), [(What::All, true, true); 3]);
        let on = std::fs::metadata(&*far).unwrap().dev();
        assert!(drive.flushes.lock().unwrap().iter().all(|(_, dev)| *dev == on));
    }

    /// A stick can come with records of any kind.
    #[test]
    fn a_record_that_cannot_be_one_is_refused_in_a_few_words() {
        let long = "/x".repeat(50_000);
        let (d, root) = trash_with("odd-records", &[("long", long.as_str()), ("latin", ""), ("huge", "")]);
        std::fs::write(root.join("info/latin.trashinfo"), b"[Trash Info]\nPath=/caf\xe9\n").unwrap();
        File::create(root.join("info/huge.trashinfo")).unwrap().set_len(1 << 40).unwrap();
        for (name, why) in [
            ("long", "its original location is too long to be valid"),
            ("latin", "its trash record can't be read"),
            ("huge", "its trash record has no original location"),
        ] {
            let r = restore_from_trash(&root, &[root.join("files").join(name)]);
            let says = r.failed.concat();
            assert!(r.restored == 0 && says == format!("{name}: {why}"), "{} letters: {}", says.len(), &says[..says.len().min(200)]);
            assert!(root.join("files").join(name).exists());
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// YGG-361: it was back, but the trash kept it for good, as restoring it again only said that its place is taken.
    #[test]
    fn what_a_restore_could_not_take_out_of_the_trash_goes_with_the_next_one() {
        use std::os::unix::fs::PermissionsExt;
        let Some(far) = other_filesystem("xdev-again") else { return };
        let mode = |p: &Path, mode: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        let (d, root) = trash_with("restore-again", &[("note.txt", ""), ("other.txt", "")]);
        write(&root.join("files/dir/sub/in.txt"), "in");
        let record = |n: &str| root.join("info").join(format!("{n}.trashinfo"));
        for n in ["note.txt", "dir", "other.txt"] {
            write(&record(n), format!("[Trash Info]\nPath={}\n", far.join(n).display()));
        }
        write(&root.join("files/dir/two.txt"), "two");
        let items = ["note.txt", "dir"].map(|n| root.join("files").join(n));
        // SAFETY: always succeeds
        if unsafe { libc::geteuid() } != 0 {
            // nothing can be removed from it for now
            mode(&root.join("files"), 0o555);
            let r = restore_from_trash(&root, &items);
            mode(&root.join("files"), 0o755);
            assert_eq!((r.restored, r.failed.len()), (0, 2));
            for f in &r.failed {
                assert!(
                    f.contains("restored, but it couldn't be removed from the trash") && f.ends_with("Restore it again to retry"),
                    "{f}"
                );
            }
            assert!(record("note.txt").exists() && record("dir").exists());
        } else {
            std::fs::copy(&items[0], far.join("note.txt")).unwrap();
            copy_new(&items[1], &far.join("dir"), &Progress::default(), &mut vec![]).unwrap();
        }
        // some of the folder was gone already
        let _ = std::fs::remove_file(root.join("files/dir/two.txt"));
        let r = restore_from_trash(&root, &items);
        assert_eq!((r.restored, r.failed), (2, vec![]));
        assert!(items.iter().all(|i| !i.exists()) && !record("note.txt").exists() && !record("dir").exists());
        assert_eq!(std::fs::read_to_string(far.join("dir/two.txt")).unwrap(), "two");
        // as long as the name, and as old, but not the same
        write(&far.join("other.txt"), "OTHER.txt");
        let r = restore_from_trash(&root, &[root.join("files/other.txt")]);
        assert!(r.restored == 0 && r.failed[0].contains("already exists"), "{:?}", r.failed);
        assert!(root.join("files/other.txt").exists() && record("other.txt").exists());
        let _ = std::fs::remove_dir_all(far);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Whoever had the drive before may have written its records.
    #[test]
    fn restoring_on_a_drive_never_leads_off_it() {
        let d = scratch("restore-drive");
        // SAFETY: always succeeds
        let root = d.join(format!("disk/.Trash-{}", unsafe { libc::geteuid() }));
        write(&d.join("home/keep"), "");
        write(&d.join("disk/taken.txt"), "theirs");
        std::os::unix::fs::symlink(d.join("home"), d.join("disk/link")).unwrap();
        let whole = d.join("disk/whole.txt").display().to_string();
        let home = d.join("home/x").display().to_string();
        let records = [
            ("up", "../home/up", ""),
            ("off", home.as_str(), "its original location is on another drive"),
            ("link", "link/x", "it's a link to somewhere else"),
            ("taken", "taken.txt", "already exists, so the item stays in the trash"),
            ("whole", whole.as_str(), "back"),
        ];
        for (name, place, _) in records {
            write(&root.join("files").join(name), name);
            write(&root.join("info").join(format!("{name}.trashinfo")), format!("[Trash Info]\nPath={place}\n"));
        }
        std::fs::set_permissions(&root, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        for (name, _, says) in records {
            let r = restore_from_trash(&root, &[root.join("files").join(name)]);
            if says == "back" {
                assert_eq!((r.restored, r.failed), (1, vec![]));
                assert_eq!(std::fs::read_to_string(&whole).unwrap(), "whole");
                continue;
            }
            assert!(r.restored == 0 && r.failed[0].contains(says), "{name}: {:?}", r.failed);
            assert!(root.join("files").join(name).exists() && root.join("info").join(format!("{name}.trashinfo")).exists());
        }
        assert_eq!(files_in(&d.join("home")), ["keep"]);
        assert_eq!(std::fs::read_to_string(d.join("disk/taken.txt")).unwrap(), "theirs");
        // the drive's trash is only used when it is as it should be
        std::fs::set_permissions(&root, std::os::unix::fs::PermissionsExt::from_mode(0o777)).unwrap();
        let r = restore_from_trash(&root, &[root.join("files/up")]);
        assert_eq!((r.restored, r.failed), (0, vec!["The trash: other users can change what's in it".to_string()]));
    }

    /// YGG-368: its record is found by its name.
    #[test]
    fn nothing_in_a_trash_gets_another_name() {
        let d = scratch("trash-name");
        // SAFETY: always succeeds
        let files = d.join(format!("disk/.Trash-{}/files", unsafe { libc::geteuid() }));
        for item in [write(&files.join("a.txt"), "a"), write(&files.join("dir/b.txt"), "b")] {
            let e = rename(&item, "c.txt").unwrap_err();
            assert_eq!(e.to_string(), "items in the trash can't be renamed, because then they couldn't be restored");
            assert!(item.exists());
        }
        rename(&write(&d.join("disk/a.txt"), "a"), "c.txt").unwrap();
    }

    #[test]
    fn a_folder_is_a_part_of_a_trash_by_its_path_and_by_a_link() {
        let home = trash_root().unwrap();
        // SAFETY: always succeeds
        let own = PathBuf::from(format!("/mnt/disk/.Trash-{}", unsafe { libc::geteuid() }));
        for root in [&home, &own] {
            assert_eq!(trash_of(&root.join("files/a/b")).as_ref(), Some(root));
            assert_eq!(trash_of(&root.join("info")).as_ref(), Some(root));
            assert!(is_trash_folder(&root.join("files")) && !is_trash_folder(root) && !is_trash_folder(&root.join("files/a")));
            assert!(in_trash_tree(&root.join("files/a/b")) && !in_trash_tree(&root.join("info")));
            assert!(leads_into_trash(root) && leads_into_trash(&root.join("files/a")));
        }
        for other in ["/mnt/disk/.Trash-other/files", "/mnt/disk", "/home/u/files"] {
            assert!(trash_of(Path::new(other)).is_none() && !leads_into_trash(Path::new(other)), "{other}");
        }
        let d = scratch("leads-into");
        // SAFETY: always succeeds
        let files = d.join(format!("disk/.Trash-{}/files", unsafe { libc::geteuid() }));
        std::fs::create_dir_all(&files).unwrap();
        std::os::unix::fs::symlink(&files, d.join("bin")).unwrap();
        assert!(leads_into_trash(&d.join("bin")) && !leads_into_trash(&d.join("disk")));
    }

    #[test]
    fn a_failed_copy_to_another_filesystem_leaves_the_item_and_no_half_copy() {
        let Some(far) = other_filesystem("xdev-fail") else { return };
        let (d, root) = trash_with("restore-xdev-fail", &[("dir", "")]);
        std::fs::remove_file(root.join("files/dir")).unwrap();
        std::fs::create_dir_all(root.join("files/dir")).unwrap();
        std::fs::write(root.join("files/dir/a.txt"), "a").unwrap();
        // something that is neither a file, a link nor a folder is refused, after a.txt may already be copied
        let fifo = std::ffi::CString::new(root.join("files/dir/pipe").to_str().unwrap()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        std::fs::write(root.join("info/dir.trashinfo"), format!("[Trash Info]\nPath={}\n", far.join("back/dir").display())).unwrap();
        let r = restore_from_trash(&root, &[root.join("files/dir")]);
        assert_eq!((r.restored, r.failed.len()), (0, 1), "{:?}", r.failed);
        assert!(!far.join("back/dir").exists(), "the half-made copy is gone");
        assert_eq!(std::fs::read_dir(far.join("back")).unwrap().count(), 0, "and so is the private folder it was made in");
        assert!(root.join("files/dir/a.txt").exists() && root.join("info/dir.trashinfo").exists());
        let _ = std::fs::remove_dir_all(far);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Give the file at `p` a modified time two minutes ago (older than [`ORPHAN_AGE`]).
    fn age(p: &Path) {
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        std::fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
    }

    fn mkfifo(p: &Path) {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }

    /// No private copy folder of a restore is left in `dir`.
    fn no_stage_in(dir: &Path) -> bool {
        std::fs::read_dir(dir).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".minos-tmp"))
    }

    #[test]
    fn a_failed_restore_to_another_filesystem_never_touches_what_is_at_the_place() {
        use std::os::unix::fs::PermissionsExt;
        let Some(far) = other_filesystem("xdev-keep") else { return };
        let (d, root) = trash_with("restore-xdev-keep", &[("secret.txt", ""), ("pipe", "")]);
        let back = far.join("back");
        std::fs::create_dir_all(back.join("pipe")).unwrap();
        std::fs::write(back.join("secret.txt"), "mine").unwrap();
        std::fs::write(back.join("pipe/inside.txt"), "mine too").unwrap();
        // a trashed file that cannot be read (as root it can, and then the place being taken stops it)
        std::fs::set_permissions(root.join("files/secret.txt"), std::fs::Permissions::from_mode(0o000)).unwrap();
        // a trashed fifo whose place is a folder with a file in it
        std::fs::remove_file(root.join("files/pipe")).unwrap();
        mkfifo(&root.join("files/pipe"));
        for n in ["secret.txt", "pipe"] {
            std::fs::write(root.join("info").join(format!("{n}.trashinfo")), format!("[Trash Info]\nPath={}\n", back.join(n).display()))
                .unwrap();
        }
        let keeps = || {
            assert_eq!(std::fs::read_to_string(back.join("secret.txt")).unwrap(), "mine");
            assert_eq!(std::fs::read_to_string(back.join("pipe/inside.txt")).unwrap(), "mine too");
            assert!(no_stage_in(&back));
            for n in ["secret.txt", "pipe"] {
                assert!(std::fs::symlink_metadata(root.join("files").join(n)).is_ok());
                assert!(root.join("info").join(format!("{n}.trashinfo")).exists());
            }
        };
        let r = restore_from_trash(&root, &[root.join("files/secret.txt"), root.join("files/pipe")]);
        assert_eq!((r.restored, r.failed.len()), (0, 2), "{:?}", r.failed);
        keeps();
        // the copy step on its own (the place taken after the first look): the copy fails, or the move does, and only the copy goes
        for n in ["secret.txt", "pipe"] {
            assert!(place_copy(&root.join("files").join(n), &back.join(n)).is_err());
            keeps();
        }
        std::fs::set_permissions(root.join("files/secret.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(far);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_copy_with_a_read_only_folder_that_cannot_be_placed_is_removed_whole() {
        use std::os::unix::fs::PermissionsExt;
        let Some(far) = other_filesystem("xdev-ro") else { return };
        let d = tmp("restore-xdev-ro");
        let item = d.join("proj");
        std::fs::create_dir_all(item.join("ro")).unwrap();
        std::fs::write(item.join("ro/f.txt"), "f").unwrap();
        std::fs::set_permissions(item.join("ro"), std::fs::Permissions::from_mode(0o555)).unwrap();
        // the place is taken when the copy is moved there: the whole copy, read-only folder and all, has to go
        std::fs::write(far.join("proj"), "theirs").unwrap();
        let e = place_copy(&item, &far.join("proj")).unwrap_err();
        assert!(e.contains("already exists") && !e.contains("couldn't be removed"), "{e}");
        assert_eq!(std::fs::read_to_string(far.join("proj")).unwrap(), "theirs");
        assert!(no_stage_in(&far), "no half copy is left");
        assert!(item.join("ro/f.txt").exists());
        std::fs::set_permissions(item.join("ro"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(far);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn emptying_deletes_only_what_was_asked_about_and_keeps_young_records() {
        let (d, root) = trash_with("empty-snapshot", &[("a.txt", "/x/a.txt"), ("b.txt", "/x/b.txt")]);
        let asked = trash_items(&root);
        assert_eq!(asked.len(), 2);
        // trashed after the question
        std::fs::write(root.join("files/late.txt"), "late").unwrap();
        std::fs::write(root.join("info/late.txt.trashinfo"), "[Trash Info]\nPath=/x/late.txt\n").unwrap();
        // the record of an item being trashed right now (the trash crate writes it before it moves the item)
        std::fs::write(root.join("info/coming.txt.trashinfo"), "[Trash Info]\nPath=/x/coming.txt\n").unwrap();
        // an old record left without its item
        std::fs::write(root.join("info/stale.txt.trashinfo"), "[Trash Info]\nPath=/x/stale.txt\n").unwrap();
        age(&root.join("info/stale.txt.trashinfo"));
        // one of the asked items was restored meanwhile: it is skipped, not a failure
        std::fs::remove_file(root.join("files/b.txt")).unwrap();
        let r = empty_trash(&root, &asked);
        assert_eq!(r, Emptied { removed: 1, failed: vec![] });
        assert!(!root.join("files/a.txt").exists() && !root.join("info/a.txt.trashinfo").exists());
        assert!(root.join("files/late.txt").exists() && root.join("info/late.txt.trashinfo").exists(), "trashed after the ask");
        assert!(root.join("info/coming.txt.trashinfo").exists(), "a young record may belong to an item on its way");
        assert!(!root.join("info/stale.txt.trashinfo").exists(), "an old orphan record goes");
        // an item outside the trash is never deleted through this
        let outside = d.join("outside.txt");
        std::fs::write(&outside, "keep").unwrap();
        let r = empty_trash(&root, &[Asked::about(outside.clone())]);
        assert_eq!((r.removed, r.failed.len()), (0, 1));
        assert!(outside.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_name_that_is_not_utf8_finds_its_own_record() {
        use std::os::unix::ffi::OsStrExt;
        let (d, root) = trash_with("non-utf8", &[]);
        let raw = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
        let record = |n: &std::ffi::OsStr| {
            let mut r = n.to_os_string();
            r.push(".trashinfo");
            root.join("info").join(r)
        };
        let place = d.join("home");
        std::fs::create_dir_all(&place).unwrap();
        // restore finds the record by the name's bytes
        std::fs::write(root.join("files").join(raw), "x").unwrap();
        std::fs::write(record(raw), format!("[Trash Info]\nPath={}/caf%E9.txt\n", place.display())).unwrap();
        let r = restore_from_trash(&root, &[root.join("files").join(raw)]);
        assert_eq!((r.restored, r.failed.len()), (1, 0), "{:?}", r.failed);
        assert!(place.join(raw).exists() && !record(raw).exists());
        // emptying keeps an old record whose item is still there (not asked about), and removes the item's record with it
        let other = std::ffi::OsStr::from_bytes(b"na\xefve");
        std::fs::write(root.join("files").join(raw), "x").unwrap();
        std::fs::write(record(raw), "[Trash Info]\nPath=/x\n").unwrap();
        std::fs::write(root.join("files").join(other), "x").unwrap();
        std::fs::write(record(other), "[Trash Info]\nPath=/x\n").unwrap();
        age(&record(other));
        let r = empty_trash(&root, &asked(&[root.join("files").join(raw)]));
        assert_eq!(r, Emptied { removed: 1, failed: vec![] });
        assert!(!record(raw).exists(), "the item's record went with it");
        assert!(record(other).exists(), "a record whose item is there is no orphan");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn items_inside_a_trashed_folder_are_deleted_for_good_but_not_restored() {
        let (d, root) = trash_with("inside", &[("dir", "/x/dir")]);
        std::fs::remove_file(root.join("files/dir")).unwrap();
        std::fs::create_dir_all(root.join("files/dir/sub")).unwrap();
        std::fs::write(root.join("files/dir/a.txt"), "a").unwrap();
        std::fs::write(root.join("files/dir/sub/b.txt"), "b").unwrap();
        let outside = d.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "keep").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("files/dir/out")).unwrap();
        let r = restore_from_trash(&root, &[root.join("files/dir/a.txt")]);
        assert_eq!((r.restored, r.failed.len()), (0, 1));
        assert!(r.failed[0].contains("no record of its own"), "{:?}", r.failed);
        assert!(root.join("files/dir/a.txt").exists());
        // a link on the way is never walked through
        let r = delete_from_trash(&root, &asked(&[root.join("files/dir/out/keep.txt")]));
        assert_eq!((r.removed, r.failed.len()), (0, 1));
        assert!(outside.join("keep.txt").exists());
        let r = delete_from_trash(
            &root,
            &asked(&[root.join("files/dir/a.txt"), root.join("files/dir/sub"), root.join("files/dir/out"), root.join("files/dir/../dir")]),
        );
        assert_eq!((r.removed, r.failed.len()), (3, 1), "{:?}", r.failed);
        assert!(!root.join("files/dir/a.txt").exists() && !root.join("files/dir/sub").exists());
        assert!(outside.join("keep.txt").exists(), "a trashed link is removed, not followed");
        assert!(root.join("files/dir").exists() && root.join("info/dir.trashinfo").exists(), "the folder and its record stay");
    }

    #[test]
    fn a_read_only_tree_in_the_trash_is_emptied() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("ro-tree");
        let root = d.join("Trash");
        let item = root.join("files/proj");
        std::fs::create_dir_all(item.join("sub/locked")).unwrap();
        std::fs::create_dir_all(root.join("info")).unwrap();
        std::fs::write(root.join("info/proj.trashinfo"), "[Trash Info]\nPath=/x\n").unwrap();
        std::fs::write(item.join("a.txt"), "x").unwrap();
        std::fs::write(item.join("sub/b.txt"), "x").unwrap();
        std::fs::write(item.join("sub/locked/c.txt"), "x").unwrap();
        let mode = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        for f in ["a.txt", "sub/b.txt", "sub/locked/c.txt"] {
            mode(&item.join(f), 0o444);
        }
        mode(&item.join("sub/locked"), 0o000);
        mode(&item.join("sub"), 0o555);
        mode(&item, 0o555);
        let r = empty_trash(&root, &trash_items(&root));
        assert_eq!((r.removed, r.failed.clone()), (1, vec![]));
        assert!(std::fs::read_dir(root.join("files")).unwrap().next().is_none());
        assert!(!root.join("info/proj.trashinfo").exists());
        // and the same through the chosen-items path
        let item = root.join("files/again");
        std::fs::create_dir_all(item.join("in")).unwrap();
        std::fs::write(item.join("in/f"), "x").unwrap();
        mode(&item.join("in/f"), 0o444);
        mode(&item.join("in"), 0o555);
        mode(&item, 0o555);
        let r = delete_from_trash(&root, &asked(std::slice::from_ref(&item)));
        assert_eq!((r.removed, r.failed.clone()), (1, vec![]));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_link_to_a_read_only_folder_is_removed_as_a_link_and_the_folder_is_not_touched() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("ro-link");
        let outside = d.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o555)).unwrap();
        let root = d.join("Trash");
        std::fs::create_dir_all(root.join("files/box")).unwrap();
        std::fs::create_dir_all(root.join("info")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("files/lnk")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("files/box/inner")).unwrap();
        let r = empty_trash(&root, &trash_items(&root));
        assert_eq!((r.removed, r.failed.clone()), (2, vec![]));
        assert!(outside.join("keep").exists());
        assert_eq!(std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777, 0o555, "not changed through the link");
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_item_that_cannot_be_deleted_is_named_and_the_rest_goes_on() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("ro-fail");
        let root = d.join("Trash");
        std::fs::create_dir_all(root.join("files/a")).unwrap();
        std::fs::create_dir_all(root.join("info")).unwrap();
        std::fs::write(root.join("files/b"), "x").unwrap();
        std::fs::write(root.join("files/a/f"), "x").unwrap();
        std::fs::set_permissions(root.join("files/a"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let r = delete_from_trash(&root, &asked(&[root.join("files/gone"), root.join("files/b"), root.join("files/a")]));
        assert_eq!(r.removed, 2);
        assert_eq!(r.failed.len(), 1, "{:?}", r.failed);
        assert!(r.failed[0].starts_with("gone: "));
        let _ = std::fs::remove_dir_all(d);
    }

    fn scratch(tag: &str) -> Scratch {
        tmp(tag)
    }

    fn write(p: &Path, body: impl AsRef<[u8]>) -> PathBuf {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
        p.to_path_buf()
    }

    type Answer = Box<dyn Fn(What) -> io::Result<()> + Send + Sync>;

    /// Stands in for the drives. To it everything is on a drive of its own, unless `one`; it hears each flush (what of, and on
    /// which file system) and answers it as told.
    struct Pretend {
        kind: Kind,
        one: bool,
        flushes: Mutex<Vec<(What, u64)>>,
        answer: Answer,
    }

    impl Drive for Pretend {
        fn place(&self, dir: &Path) -> flush::Place {
            let at = if self.kind == Kind::Far { None } else { File::open(dir).ok().map(Arc::new) };
            flush::Place { kind: self.kind, at }
        }
        fn rename(&self, turn: &Turn, from: &Path, to: &Path, over: bool) -> io::Result<()> {
            if self.one {
                return flush::Drives.rename(turn, from, to, over);
            }
            Err(io::Error::from_raw_os_error(libc::EXDEV))
        }
        fn flush(&self, what: What, at: &File) -> io::Result<()> {
            use std::os::unix::fs::MetadataExt;
            self.flushes.lock().unwrap().push((what, at.metadata()?.dev()));
            (self.answer)(what)
        }
    }

    impl Pretend {
        fn heard(&self) -> Vec<What> {
            self.flushes.lock().unwrap().iter().map(|(what, _)| *what).collect()
        }
    }

    /// The same, held by the folder above the one that things go to.
    struct Above(Arc<Pretend>);

    impl Drive for Above {
        fn place(&self, dir: &Path) -> flush::Place {
            self.0.place(dir.parent().unwrap())
        }
        fn rename(&self, turn: &Turn, from: &Path, to: &Path, over: bool) -> io::Result<()> {
            self.0.rename(turn, from, to, over)
        }
        fn flush(&self, what: What, at: &File) -> io::Result<()> {
            self.0.flush(what, at)
        }
    }

    fn pretend(kind: Kind, answer: impl Fn(What) -> io::Result<()> + Send + Sync + 'static) -> Arc<Pretend> {
        Arc::new(Pretend { kind, one: false, flushes: Mutex::default(), answer: Box::new(answer) })
    }

    fn within_one_drive(kind: Kind) -> Arc<Pretend> {
        Arc::new(Pretend { kind, one: true, flushes: Mutex::default(), answer: Box::new(|_| Ok(())) })
    }

    fn broken() -> io::Result<()> {
        Err(io::Error::from_raw_os_error(libc::EIO))
    }

    fn run(srcs: &[PathBuf], dest: &Path, mv: bool, prog: &Progress, drive: &Arc<Pretend>) -> Outcome {
        super::transfer(srcs, dest, mv, &mut |_, _| Some(Decision::Replace), prog, drive.clone())
    }

    /// The names of the files at any depth in `dir`, sorted.
    fn files_in(dir: &Path) -> Vec<String> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                out.extend(files_in(&e.path()));
            } else {
                out.push(e.file_name().into_string().unwrap());
            }
        }
        out.sort();
        out
    }

    /// YGG-533: the original used to go at once, while its copy was only in memory.
    #[test]
    fn a_moved_file_goes_once_its_copy_and_the_name_of_it_are_on_the_drive() {
        let d = scratch("flush-one");
        let (src, dest) = (write(&d.join("notes.txt"), "mine"), d.join("dest"));
        std::fs::create_dir(&dest).unwrap();
        let seen = Arc::new(Mutex::new(vec![]));
        let (s, copy, told) = (src.clone(), dest.join("notes.txt"), seen.clone());
        let drive = pretend(Kind::Fixed, move |what| {
            told.lock().unwrap().push((what, s.exists(), std::fs::read_to_string(&copy).unwrap_or_default()));
            Ok(())
        });
        let asked = |copy: &str| (What::This, true, copy.to_string());
        let prog = Progress::default();
        let out = run(std::slice::from_ref(&src), &dest, true, &prog, &drive);
        assert_eq!(*seen.lock().unwrap(), vec![asked("mine"); 4], "the file, then its folder; and both again with its time");
        assert!(!src.exists());
        assert_eq!(std::fs::read_to_string(dest.join("notes.txt")).unwrap(), "mine");
        assert_eq!(rows(&prog), [("notes.txt".into(), FileState::Done)]);
        assert_eq!((out.stats.copied, out.stopped, out.done.len()), (1, false, 1));
        // over another one, which goes once this one is on the drive
        write(&src, "newer");
        run(std::slice::from_ref(&src), &dest, true, &Progress::default(), &drive);
        assert_eq!(seen.lock().unwrap()[4..], [asked("mine"), asked("mine"), asked("newer"), asked("newer")]);
        assert_eq!((src.exists(), std::fs::read_to_string(dest.join("notes.txt")).unwrap()), (false, "newer".into()));
    }

    #[test]
    fn a_moved_folder_goes_after_two_flushes_for_all_of_it() {
        let d = scratch("flush-many");
        let (src, dest) = (d.join("src/album"), d.join("dest"));
        for i in 0..300 {
            write(&src.join(format!("{}/{i}.txt", i % 7)), format!("{i}"));
        }
        std::fs::create_dir_all(src.join("empty/deeper")).unwrap();
        std::fs::create_dir(&dest).unwrap();
        let seen = Arc::new(Mutex::new(vec![]));
        let (s, copy, told) = (src.clone(), dest.clone(), seen.clone());
        let drive = pretend(Kind::Fixed, move |what| {
            told.lock().unwrap().push((what, files_in(&s).len(), files_in(&copy).len()));
            Ok(())
        });
        let prog = Progress::default();
        let out = run(std::slice::from_ref(&src), &dest, true, &prog, &drive);
        assert_eq!(*seen.lock().unwrap(), [(What::All, 300, 300); 2], "what is in them, then their times");
        assert!(!src.exists() && dest.join("album/empty/deeper").is_dir());
        assert_eq!((out.stats.copied, prog.done_files.load(Ordering::Relaxed), files_in(&dest).len()), (300, 300, 300));
    }

    /// The same on the computer's own file systems, from the temporary folder to `/dev/shm`.
    #[test]
    fn a_folder_moves_to_another_file_system() {
        let Some(far) = other_filesystem("flush-real").map(Scratch) else { return };
        let d = scratch("flush-real");
        write(&d.join("album/a.txt"), "a");
        write(&d.join("album/sub/b.txt"), "b");
        std::os::unix::fs::symlink("nowhere", d.join("album/link")).unwrap();
        write(&d.join("one.txt"), "one");
        for (item, whole) in [("album", vec!["a.txt", "b.txt", "link"]), ("one.txt", vec!["a.txt", "b.txt", "link", "one.txt"])] {
            move_to(&d.join(item), &far).unwrap();
            assert!(!d.join(item).exists());
            assert_eq!(files_in(&far), whole);
        }
    }

    #[test]
    fn a_flush_that_fails_keeps_the_originals_and_the_list_says_so() {
        let d = scratch("flush-fails");
        let (src, dest) = (d.join("src/album"), d.join("dest"));
        std::fs::create_dir(&dest).unwrap();
        for (i, name) in ["a.txt", "b.txt", "c.txt"].iter().enumerate() {
            write(&src.join(name), vec![b'x'; i]);
        }
        let lone = write(&d.join("lone.txt"), "lone");
        let drive = pretend(Kind::Fixed, |_| broken());
        for (item, names) in [(&src, vec!["a.txt", "b.txt", "c.txt"]), (&lone, vec!["lone.txt"])] {
            let prog = Progress::default();
            let out = run(std::slice::from_ref(item), &dest, true, &prog, &drive);
            assert!(item.exists(), "nothing is deleted");
            let mut got = rows(&prog);
            got.sort_by(|a, b| a.0.cmp(&b.0));
            let why = "Not written to the drive: Input/output error. The original is still there";
            let failed: Vec<_> = names.iter().map(|n| (n.to_string(), FileState::Failed(why.into()))).collect();
            assert_eq!(got, failed);
            assert_eq!((out.stats.copied, prog.done_files.load(Ordering::Relaxed), out.stopped), (0, 0, true));
            assert!(out.stats.errors[0].ends_with(why), "{:?}", out.stats.errors);
            assert_eq!(prog.log.lock().unwrap().failures as usize, out.stats.errors.len());
            assert!(files_in(&dest).is_empty(), "a copy that may have holes would pass for the same file next time");
        }
        assert_eq!(files_in(&d).len(), 4);
        // halfway through a big one, onto a stick: the drive is not tried again
        let big = d.join("big.bin");
        File::create_new(&big).unwrap().set_len(40 << 20).unwrap();
        let drive = pretend(Kind::Removable, |_| broken());
        let prog = Progress::default();
        let out = run(&[big.clone(), lone.clone()], &dest, false, &prog, &drive);
        assert_eq!(rows(&prog), [("big.bin".into(), FileState::Failed("Not written to the drive: Input/output error".into()))]);
        assert_eq!((drive.heard().len(), out.stopped, out.stats.errors.len(), files_in(&dest).len()), (1, true, 1, 0));
    }

    #[test]
    fn on_a_stick_nothing_is_done_before_it_is_written() {
        let d = scratch("flush-stick");
        let (src, dest) = (d.join("src/album"), d.join("stick"));
        std::fs::create_dir(&dest).unwrap();
        for i in 0..5 {
            write(&src.join(format!("{i}.txt")), "x");
        }
        let prog = Arc::new(Progress::default());
        let seen = Arc::new(Mutex::new(vec![]));
        let (p, told) = (prog.clone(), seen.clone());
        let drive = pretend(Kind::Removable, move |_| {
            let waiting = rows(&p).iter().filter(|r| r.1 == FileState::Writing).count();
            told.lock().unwrap().push((p.writing.load(Ordering::Relaxed), waiting, p.done_files.load(Ordering::Relaxed)));
            Ok(())
        });
        let out = run(std::slice::from_ref(&src), &dest, false, &prog, &drive);
        assert_eq!(*seen.lock().unwrap(), [(true, 5, 0); 2], "all are copied, none is done");
        assert!(rows(&prog).iter().all(|r| r.1 == FileState::Done) && !prog.writing.load(Ordering::Relaxed));
        assert_eq!((out.stats.copied, prog.done_files.load(Ordering::Relaxed), src.exists()), (5, 5, true));
        assert_eq!(FileState::Writing.reason(), "Writing to the drive…");
        // what changes only names waits too: an empty folder, a numbered copy, a move on the stick itself
        std::fs::create_dir(d.join("empty")).unwrap();
        let inside = write(&dest.join("inside.txt"), "in");
        let to = dest.join("album");
        for (one, item, dest, mv, flushes) in
            [(false, d.join("empty"), &dest, false, 1), (false, inside.clone(), &dest, false, 2), (true, inside, &to, true, 1)]
        {
            let drive = Arc::new(Pretend { kind: Kind::Removable, one, flushes: Mutex::default(), answer: Box::new(|_| Ok(())) });
            assert!(!run(std::slice::from_ref(&item), dest, mv, &Progress::default(), &drive).stopped);
            assert_eq!(drive.heard(), vec![What::All; flushes], "{}", item.display());
        }
        assert!(dest.join("empty").is_dir() && dest.join("inside (2).txt").exists() && to.join("inside.txt").exists());
    }

    /// YGG-575: a folder is as open, and as old, as the one it is a copy of, whichever way it is copied, and links stay links.
    #[test]
    fn a_copied_folder_has_the_rights_and_the_time_of_its_original() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("folder-rights");
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
        for (n, (drive, mv)) in [
            (pretend(Kind::Fixed, |_| Ok(())), false),
            (pretend(Kind::Fixed, |_| Ok(())), true),
            (pretend(Kind::Removable, |_| Ok(())), false),
            (pretend(Kind::Removable, |_| Ok(())), true),
            (pretend(Kind::Far, |_| Ok(())), false),
        ]
        .into_iter()
        .enumerate()
        {
            let at = d.join(n.to_string());
            let src = at.join("album");
            write(&src.join("private/letter.txt"), "a");
            std::fs::create_dir(src.join("empty")).unwrap();
            std::os::unix::fs::symlink("private", src.join("link")).unwrap();
            // of a move the original has to go, so only a copy may be read only
            let closed = if mv { 0o750 } else { 0o550 };
            let dirs = [("private", 0o700), ("empty", 0o711), ("", closed)];
            for (dir, mode) in dirs {
                std::fs::set_permissions(src.join(dir), std::fs::Permissions::from_mode(mode)).unwrap();
                File::open(src.join(dir)).unwrap().set_modified(old).unwrap();
            }
            let same = |album: &Path| {
                for (dir, mode) in dirs {
                    let m = std::fs::symlink_metadata(album.join(dir)).unwrap();
                    assert_eq!(
                        (m.permissions().mode() & 0o7777, m.modified().unwrap()),
                        (mode, old),
                        "{n}: {dir:?} of {}",
                        album.display()
                    );
                }
                assert_eq!(std::fs::read_link(album.join("link")).unwrap(), Path::new("private"));
                assert_eq!(std::fs::read_to_string(album.join("link/letter.txt")).unwrap(), "a");
            };
            let to = at.join("to");
            std::fs::create_dir(&to).unwrap();
            if !mv {
                assert_eq!(run(std::slice::from_ref(&src), &at, false, &Progress::default(), &drive).stats.errors, [""; 0]);
                same(&at.join("album (2)"));
            }
            let out = run(std::slice::from_ref(&src), &to, mv, &Progress::default(), &drive);
            assert_eq!((out.stopped, out.stats.errors.len(), src.exists()), (false, 0, !mv), "{:?}", out.stats);
            same(&to.join("album"));
            // the scratch folder has to go again
            for album in [src, at.join("album (2)"), to.join("album")] {
                let _ = std::fs::set_permissions(album, std::fs::Permissions::from_mode(0o700));
            }
        }
    }

    /// One that was stopped halfway can be gone on with, and shows nobody more than the original meanwhile.
    #[test]
    fn a_folder_on_its_way_is_no_more_open_than_its_original() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("folder-stopped");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        write(&d.join("box/big.bin"), vec![7; 3 << 20]);
        std::fs::create_dir(d.join("to")).unwrap();
        std::fs::set_permissions(d.join("box"), std::fs::Permissions::from_mode(0o500)).unwrap();
        let (prog, to) = (Progress::default(), d.join("to/box"));
        std::thread::scope(|s| {
            s.spawn(|| {
                while !to.exists() {
                    std::hint::spin_loop();
                }
                assert_eq!(mode(&to) & 0o077, 0);
                prog.stop();
            });
            run(&[d.join("box")], &d.join("to"), false, &prog, &pretend(Kind::Fixed, |_| Ok(())));
        });
        let out = run(&[d.join("box")], &d.join("to"), false, &Progress::default(), &pretend(Kind::Fixed, |_| Ok(())));
        assert_eq!((out.stats.errors, files_in(&to)), (vec![], vec!["big.bin".to_string()]));
        for p in [d.join("box"), to] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }

    /// Only the owner's own programs keep what lets others run them as the owner.
    #[test]
    fn a_copy_of_somebody_elses_program_does_not_run_as_me() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("setuid");
        let f = write(&d.join("f"), "");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o6755)).unwrap();
        let (mine, theirs) =
            (std::fs::metadata(&f).unwrap(), std::fs::metadata("/proc/1/root").or_else(|_| std::fs::metadata("/")).unwrap());
        assert_eq!(rights(&mine, &mine).mode() & 0o7777, 0o6755);
        if theirs.is_dir() && std::os::unix::fs::MetadataExt::uid(&theirs) != std::os::unix::fs::MetadataExt::uid(&mine) {
            assert_eq!(rights(&mine, &theirs).mode() & 0o6000, 0);
        }
    }

    /// YGG-575: "Keep both" and a copy beside itself take the next number when another program has just taken theirs.
    #[test]
    fn a_number_that_is_taken_just_now_is_passed_over() {
        for (mv, folder) in [(false, false), (true, false), (false, true), (true, true)] {
            let d = scratch("number-taken");
            let (src, dest) = (d.join("src/a"), d.join("dest"));
            if folder {
                write(&src.join("in.txt"), "mine");
                write(&dest.join("a"), "a file in the way");
            } else {
                write(&src, "mine");
                write(&dest.join("a"), "theirs");
            }
            // a drive on which somebody is always a step ahead, twice
            struct Ahead(Mutex<usize>);
            impl Drive for Ahead {
                fn place(&self, dir: &Path) -> flush::Place {
                    flush::Drives.place(dir)
                }
                fn rename(&self, turn: &Turn, from: &Path, to: &Path, over: bool) -> io::Result<()> {
                    let mut left = self.0.lock().unwrap();
                    if *left > 0 {
                        *left -= 1;
                        std::fs::write(to, "theirs").unwrap();
                    }
                    flush::Drives.rename(turn, from, to, over)
                }
                fn flush(&self, _: What, _: &File) -> io::Result<()> {
                    Ok(())
                }
            }
            let steps = if mv { 2 } else { 0 };
            let mut ask = |_: &Path, _: &Path| Some(Decision::KeepBoth);
            let prog = Progress::default();
            let out = super::transfer(std::slice::from_ref(&src), &dest, mv, &mut ask, &prog, Arc::new(Ahead(Mutex::new(steps))));
            assert_eq!((out.stopped, out.stats.errors.len()), (false, 0), "{mv} {folder}: {:?}", out.stats);
            let new = dest.join(format!("a ({})", steps + 2));
            assert_eq!(std::fs::read_to_string(if folder { new.join("in.txt") } else { new }).unwrap(), "mine");
            for n in 2..steps + 2 {
                assert_eq!(std::fs::read_to_string(dest.join(format!("a ({n})"))).unwrap(), "theirs");
            }
        }
    }

    /// YGG-575: where the file system can, a copy takes no room of its own; elsewhere it is copied, and nobody sees a difference.
    #[test]
    fn a_copy_within_a_drive_shares_its_room_where_that_can_be() {
        SHARES.set(true);
        let d = scratch("share");
        let body: Vec<u8> = (0..5_000_003u32).map(|n| (n % 251) as u8).collect();
        let (big, small, empty) = (write(&d.join("big.bin"), &body), write(&d.join("small.txt"), "small"), write(&d.join("empty"), ""));
        std::fs::create_dir(d.join("to")).unwrap();
        let prog = Progress::default();
        let out = run(&[big.clone(), small, empty], &d.join("to"), false, &prog, &pretend(Kind::Fixed, |_| Ok(())));
        assert_eq!((out.stats.copied, out.stats.errors.len(), prog.done_bytes.load(Ordering::Relaxed)), (3, 0, 5_000_008));
        assert!(std::fs::read(d.join("to/big.bin")).unwrap() == body);
        assert_eq!(std::fs::read_to_string(d.join("to/small.txt")).unwrap(), "small");
        let shares = flush::share(&File::open(&big).unwrap(), &File::create(d.join("try")).unwrap());
        assert_eq!(shared(&File::open(d.join("to/big.bin")).unwrap()), shares);
        eprintln!("this drive can share: {shares}");
    }

    /// YGG-575: what goes back from the trash of a stick, or is packed on it, is done once the stick has it.
    #[test]
    fn a_restore_and_an_archive_on_a_stick_are_written_out() {
        let d = scratch("stick-writes");
        let root = d.join(format!("stick/.Trash-{}", unsafe { libc::geteuid() }));
        let bin = |name: &str| {
            write(&root.join("files").join(name), name);
            write(
                &root.join("info").join(format!("{name}.trashinfo")),
                format!("[Trash Info]\nPath={name}\nDeletionDate=2026-12-01T10:00:00\n"),
            );
            root.join("files").join(name)
        };
        bin("a.txt");
        std::fs::set_permissions(&root, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        for (kind, flushes) in [(Kind::Removable, vec![What::All]), (Kind::Fixed, vec![])] {
            let drive = pretend(kind, |_| Ok(()));
            let r = restore(&root, &[bin("a.txt")], &*drive);
            assert_eq!((r.restored, &r.failed, r.unwritten, drive.heard()), (1, &vec![], None, flushes));
            std::fs::remove_file(d.join("stick/a.txt")).unwrap();
        }
        let r = restore(&root, &[bin("a.txt")], &*pretend(Kind::Removable, |_| broken()));
        assert_eq!((r.restored, &r.failed), (1, &vec![]), "it is there all the same");
        let said =
            "Restored 1 item; what was restored might not be written yet, so eject the drive before you unplug it (Input/output error)";
        assert_eq!(restored_status(&r), said);
        if crate::archive::find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let pack = |drive| {
            crate::archive::make(&d.join("stick"), "a.zip", &[d.join("stick/a.txt")], crate::archive::Format::Zip, drive, &mut |_| {})
        };
        let (stick, disk) = (pretend(Kind::Removable, |_| Ok(())), pretend(Kind::Fixed, |_| Ok(())));
        assert_eq!((pack(stick.clone()), stick.heard()), (Ok(d.join("stick/a.zip")), vec![What::All]));
        assert_eq!((pack(disk.clone()), disk.heard()), (Ok(d.join("stick/a (2).zip")), vec![]));
        assert_eq!(pack(pretend(Kind::Removable, |_| broken())), Err("Not written to the drive: Input/output error".into()));
    }

    /// Whether the first piece of a file is one that others have too (FS_IOC_FIEMAP).
    fn shared(f: &File) -> bool {
        use std::os::fd::AsRawFd;
        // struct fiemap with room for one struct fiemap_extent
        let mut map = [0u64; 4 + 7];
        map[1] = u64::MAX;
        map[2] = 1; // write it out first
        map[3] = 1;
        // SAFETY: a file held open, and room for the one piece that is asked for
        let asked = unsafe { libc::ioctl(f.as_raw_fd(), 0xC020_660B_u32 as _, map.as_mut_ptr()) };
        asked == 0 && (map[4 + 5] & 0xffff_ffff) & 0x2000 != 0
    }

    /// Copies on the computer's own disk stay as fast as they were; a flush on a network or cloud folder can wait for the network.
    #[test]
    fn a_copy_on_a_fixed_disk_and_anything_on_a_network_folder_waits_for_no_flush() {
        let d = scratch("flush-none");
        let (src, dest) = (d.join("src/album"), d.join("dest"));
        std::fs::create_dir(&dest).unwrap();
        for (drive, mv) in [
            (pretend(Kind::Fixed, |_| broken()), false),
            (within_one_drive(Kind::Fixed), true),
            (pretend(Kind::Far, |_| broken()), false),
            (pretend(Kind::Far, |_| broken()), true),
        ] {
            write(&src.join("a.txt"), "a");
            write(&src.join("sub/b.txt"), "b");
            let out = run(std::slice::from_ref(&src), &dest, mv, &Progress::default(), &drive);
            assert_eq!((drive.heard().len(), out.stopped, src.exists()), (0, false, !mv), "{:?} {mv}", drive.kind);
            assert_eq!(files_in(&dest), ["a.txt", "b.txt"]);
            std::fs::remove_dir_all(dest.join("album")).unwrap();
        }
    }

    /// The bar counts what was handed to the kernel. On a stick that would be all of a film at once, and the end a long wait.
    #[test]
    fn a_big_file_is_written_out_as_it_goes() {
        let d = scratch("flush-big");
        let (src, dest) = (d.join("film.mkv"), d.join("dest"));
        std::fs::create_dir(&dest).unwrap();
        File::create_new(&src).unwrap().set_len(40 << 20).unwrap();
        let prog = Arc::new(Progress::default());
        let at = Arc::new(Mutex::new(vec![]));
        let (p, told) = (prog.clone(), at.clone());
        let drive = pretend(Kind::Removable, move |_| {
            told.lock().unwrap().push(p.done_bytes.load(Ordering::Relaxed) >> 20);
            Ok(())
        });
        run(std::slice::from_ref(&src), &dest, false, &prog, &drive);
        assert_eq!(*at.lock().unwrap(), [16, 40, 40]);
        // about two seconds' worth for each drive
        let mut stick = Pace::of(Kind::Removable);
        for (bytes, secs, step) in [(16, 4.0, 8), (8, 8.0, 4), (4, 0.01, 64), (1, 9.0, 64)] {
            stick.took(bytes << 20, Duration::from_secs_f64(secs));
            assert_eq!(stick.step >> 20, step, "{bytes} MiB in {secs} s");
        }
    }

    /// `src` brought to a stick that never answers, which is given up once it is asked; `one`: from that stick itself.
    fn given_up(src: &Path, dest: &Path, mv: bool, one: bool) -> (Outcome, Vec<(String, FileState)>) {
        let prog = Arc::new(Progress::default());
        let (asked, flushing) = std::sync::mpsc::channel();
        let (answer, waits) = std::sync::mpsc::channel::<()>();
        let waits = Mutex::new(waits);
        let never = move |_| {
            asked.send(()).unwrap();
            let _ = waits.lock().unwrap().recv();
            Ok(())
        };
        let drive = Arc::new(Pretend { kind: Kind::Removable, one, flushes: Mutex::default(), answer: Box::new(never) });
        let start = Instant::now();
        let transfer = {
            let (src, dest, prog) = (src.to_path_buf(), dest.to_path_buf(), prog.clone());
            std::thread::spawn(move || run(&[src], &dest, mv, &prog, &drive))
        };
        flushing.recv_timeout(Duration::from_secs(10)).expect("the drive is asked");
        assert!(prog.writing.load(Ordering::Relaxed) && (one || src.exists()));
        prog.stop();
        let out = transfer.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(10) && out.stopped);
        drop(answer);
        (out, rows(&prog))
    }

    #[test]
    fn what_is_waited_for_can_be_given_up_and_the_originals_stay() {
        let d = scratch("flush-give-up");
        let unwritten = (FileState::Unwritten, "Might not be written to the drive yet");
        for (i, (mv, one, (state, reason), status)) in [
            (true, false, (FileState::Kept, "Copied, and the original is still there"), "2 copied, but the originals are still there"),
            (false, false, unwritten.clone(), "2 might not be written yet, so eject the drive before you unplug it"),
            // moved within the stick: there is no original
            (true, true, unwritten, "1 might not be written yet, so eject the drive before you unplug it"),
        ]
        .into_iter()
        .enumerate()
        {
            let (src, dest) = (d.join(format!("src-{i}")), d.join(format!("dest-{i}")));
            std::fs::create_dir(&dest).unwrap();
            write(&src.join("a.txt"), "a");
            write(&src.join("b.txt"), "b");
            let (out, lines) = given_up(&src, &dest, mv, one);
            assert_eq!((out.stats.copied, out.stats.errors.len(), src.exists()), (0, 0, !one));
            assert_eq!(files_in(&dest), ["a.txt", "b.txt"]);
            assert!(lines.iter().all(|l| l.1 == state && l.1.reason() == reason), "{lines:?}");
            assert_eq!(unwritten_status(&out.stats), [status]);
        }
    }

    /// How many files at any depth in `dir` have this text.
    fn holding(dir: &Path, text: &str) -> usize {
        let hidden = |p: &Path| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
        let here = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| !hidden(p));
        here.map(|p| if p.is_dir() { holding(&p, text) } else { usize::from(std::fs::read(&p).unwrap() == text.as_bytes()) }).sum()
    }

    /// What was there used to go while its replacement was only in memory. A flush that failed then left neither of the two.
    #[test]
    fn what_is_replaced_goes_once_its_replacement_is_on_the_drive() {
        let d = scratch("flush-over");
        for mv in [false, true] {
            let (src, dest) = (d.join(format!("src-{mv}/album")), d.join(format!("dest-{mv}")));
            for i in 0..300 {
                write(&src.join(format!("{}/{i}.txt", i % 7)), "new one");
                write(&dest.join(format!("album/{}/{i}.txt", i % 7)), "old");
            }
            let seen = Arc::new(Mutex::new(vec![]));
            let (s, there, told) = (src.clone(), dest.clone(), seen.clone());
            let drive = pretend(Kind::Fixed, move |what| {
                told.lock().unwrap().push((what, holding(&there, "old"), holding(&there, "new one"), files_in(&s).len()));
                Ok(())
            });
            let out = run(std::slice::from_ref(&src), &dest, mv, &Progress::default(), &drive);
            assert_eq!(*seen.lock().unwrap(), [(What::All, 300, 0, 300), (What::All, 0, 300, 300)], "a flush for all, not for each");
            assert_eq!((out.stats.replaced, out.stopped, src.exists()), (300, false, !mv));
            assert_eq!(files_in(&dest).len(), 300, "nothing is left beside them");
        }
    }

    #[test]
    fn a_flush_that_fails_says_what_became_of_the_one_that_was_there() {
        let d = scratch("flush-over-fails");
        for (i, (mv, fails, there, says)) in [
            (false, 1, "old", "The existing item is still there"),
            (true, 1, "old", "The original and the existing item are still there"),
            (false, 3, "new one", "The existing item was replaced"),
            (true, 3, "new one", "The existing item was replaced, and the original is still there"),
        ]
        .into_iter()
        .enumerate()
        {
            let (src, dest) = (write(&d.join(format!("src-{i}/a.txt")), "new one"), d.join(format!("dest-{i}")));
            write(&dest.join("a.txt"), "old");
            let nth = AtomicU64::new(0);
            let drive = pretend(Kind::Fixed, move |_| if nth.fetch_add(1, Ordering::Relaxed) + 1 == fails { broken() } else { Ok(()) });
            let prog = Progress::default();
            let out = run(std::slice::from_ref(&src), &dest, mv, &prog, &drive);
            assert_eq!(std::fs::read_to_string(dest.join("a.txt")).unwrap(), there, "{says}");
            let why = format!("Not written to the drive: Input/output error. {says}");
            assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why))]);
            assert_eq!((out.stopped, out.stats.replaced, out.stats.errors.len(), src.exists()), (true, 0, 1, true));
            assert_eq!(files_in(&dest), ["a.txt"]);
        }
        // halfway through a big one, and in one step on the stick itself
        let (big, there) = (d.join("big.bin"), write(&d.join("stick/big.bin"), "old"));
        File::create_new(&big).unwrap().set_len(20 << 20).unwrap();
        for (one, size, says) in
            [(false, 3, "The original and the existing item are still there"), (true, 20 << 20, "The existing item was replaced")]
        {
            let drive = Arc::new(Pretend { kind: Kind::Removable, one, flushes: Mutex::default(), answer: Box::new(|_| broken()) });
            let prog = Progress::default();
            run(std::slice::from_ref(&big), &d.join("stick"), true, &prog, &drive);
            let why = format!("Not written to the drive: Input/output error. {says}");
            assert_eq!(rows(&prog), [("big.bin".into(), FileState::Failed(why))]);
            assert_eq!((std::fs::metadata(&there).unwrap().len(), files_in(&d.join("stick"))), (size, vec!["big.bin".to_string()]));
        }
    }

    #[test]
    fn a_copy_that_is_given_up_or_comes_too_late_replaces_nothing() {
        let d = scratch("flush-over-not");
        let (src, dest) = (write(&d.join("a.txt"), "new one"), d.join("dest"));
        let there = write(&dest.join("a.txt"), "old");
        for mv in [false, true] {
            let (out, lines) = given_up(&src, &dest, mv, false);
            assert_eq!(std::fs::read_to_string(&there).unwrap(), "old");
            assert_eq!((lines, files_in(&dest)), (vec![("a.txt".into(), FileState::Stopped)], vec!["a.txt".to_string()]));
            assert!(out.stats == Stats::default() && src.exists());
        }
        // what was there is another one by now
        let t = there.clone();
        let drive = pretend(Kind::Fixed, move |_| std::fs::write(&t, "saved just now"));
        let prog = Progress::default();
        run(std::slice::from_ref(&src), &dest, true, &prog, &drive);
        assert_eq!(std::fs::read_to_string(&there).unwrap(), "saved just now");
        let why = "Not replaced: the existing item changed in the meantime, so it was kept. The original is still there";
        assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why.into()))]);
        assert_eq!((files_in(&dest), src.exists()), (vec!["a.txt".to_string()], true));
        // the copy itself is
        let at = dest.clone();
        let drive = pretend(Kind::Fixed, move |_| {
            let mut copies = std::fs::read_dir(&at)?.flatten().filter(|e| e.file_name() != "a.txt");
            copies.try_for_each(|e| std::fs::write(e.path(), "not what was copied"))
        });
        let prog = Progress::default();
        run(std::slice::from_ref(&src), &dest, true, &prog, &drive);
        assert_eq!(std::fs::read_to_string(&there).unwrap(), "saved just now");
        let why = "Not replaced: the copy changed in the meantime. The original and the existing item are still there";
        assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why.into()))]);
        assert!(src.exists());
    }

    /// The second is about the first, and not about what the first is still to replace.
    #[test]
    fn two_files_for_one_name_go_one_after_the_other() {
        let d = scratch("flush-over-twice");
        let srcs = [write(&d.join("one/a.txt"), "first"), write(&d.join("two/a.txt"), "the second")];
        let there = write(&d.join("dest/a.txt"), "old");
        let mut asked = vec![];
        let mut ask = |_: &Path, there: &Path| {
            asked.push(std::fs::read_to_string(there).unwrap());
            Some(Decision::Replace)
        };
        let drive = pretend(Kind::Fixed, |_| Ok(()));
        let out = super::transfer(&srcs, &d.join("dest"), true, &mut ask, &Progress::default(), drive);
        assert_eq!(asked, ["old", "first"]);
        assert_eq!((std::fs::read_to_string(&there).unwrap(), files_in(&d)), ("the second".into(), vec!["a.txt".to_string()]));
        assert_eq!((out.stats.replaced, out.stats.errors.len()), (2, 0));
        // the same file twice: nothing is asked
        let srcs = [write(&d.join("one/b.txt"), "same"), write(&d.join("two/b.txt"), "same")];
        let drive = pretend(Kind::Removable, |_| Ok(()));
        let out = super::transfer(&srcs, &d.join("dest"), false, &mut |_, _| panic!("asked"), &Progress::default(), drive);
        assert_eq!((out.stats.copied, out.stats.same), (1, 1));
    }

    fn time(p: &Path) -> SystemTime {
        std::fs::metadata(p).unwrap().modified().unwrap()
    }

    #[test]
    fn a_copy_gets_the_time_of_its_original_once_it_is_on_the_drive() {
        let d = scratch("flush-time");
        let src = write(&d.join("a.txt"), "text");
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        File::options().write(true).open(&src).unwrap().set_modified(old).unwrap();
        let (dest, copy) = (d.join("dest"), d.join("dest/a.txt"));
        std::fs::create_dir(&dest).unwrap();
        let seen = Arc::new(Mutex::new(vec![]));
        let (c, told) = (copy.clone(), seen.clone());
        let drive = pretend(Kind::Removable, move |_| {
            told.lock().unwrap().push(near(time(&c), old));
            Ok(())
        });
        run(std::slice::from_ref(&src), &dest, false, &Progress::default(), &drive);
        assert_eq!(*seen.lock().unwrap(), [false, true]);
        assert_eq!(time(&copy), old);
        // one that is edited while it waits is no copy any more
        std::fs::remove_file(&copy).unwrap();
        let c = copy.clone();
        let drive = pretend(Kind::Removable, move |_| std::fs::write(&c, "edited"));
        run(std::slice::from_ref(&src), &dest, false, &Progress::default(), &drive);
        assert!(!near(time(&copy), old));
    }

    /// It has the size of its original, and may have holes: with the time of it as well it was "Already there" the next time.
    #[test]
    fn a_copy_that_was_never_confirmed_does_not_pass_for_the_same_file() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("flush-unsure");
        let film = write(&d.join("film.mkv"), vec![1; 3 << 20]);
        let (given, pulled) = (d.join("given-up"), d.join("pulled-out"));
        std::fs::create_dir(&given).unwrap();
        std::fs::create_dir(&pulled).unwrap();
        given_up(&film, &given, false, false);
        // nothing can be removed from a stick that is gone
        let p = pulled.clone();
        let drive = pretend(Kind::Removable, move |_| {
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o555))?;
            broken()
        });
        run(std::slice::from_ref(&film), &pulled, false, &Progress::default(), &drive);
        std::fs::set_permissions(&pulled, std::fs::Permissions::from_mode(0o755)).unwrap();
        for dest in [given, pulled] {
            let copy = dest.join("film.mkv");
            // root may remove it all the same
            if copy.exists() {
                let (t, mut f) = (time(&copy), File::options().write(true).open(&copy).unwrap());
                f.write_all(&vec![0; 2 << 20]).unwrap();
                f.set_modified(t).unwrap();
            }
            let again = || {
                let drive = pretend(Kind::Removable, |_| Ok(()));
                run(std::slice::from_ref(&film), &dest, false, &Progress::default(), &drive).stats
            };
            assert_eq!(again().same, 0, "{}", dest.display());
            assert!(std::fs::read(&copy).unwrap() == std::fs::read(&film).unwrap());
            assert_eq!(again().same, 1, "and that one is known again");
        }
    }

    #[test]
    fn nothing_is_deleted_when_the_drive_cannot_be_asked() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("flush-drop-box");
        let (link, file, dest) = (d.join("link"), write(&d.join("file.txt"), "text"), d.join("drop"));
        std::os::unix::fs::symlink("nowhere", &link).unwrap();
        std::fs::create_dir(&dest).unwrap();
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o300)).unwrap();
        if File::open(&dest).is_ok() {
            return eprintln!("skipped: root may open every folder");
        }
        let drive = pretend(Kind::Fixed, |_| Ok(()));
        let lines = [&link, &file].map(|item| {
            let prog = Progress::default();
            run(std::slice::from_ref(item), &dest, true, &prog, &drive);
            rows(&prog).remove(0).1
        });
        // asked through a folder above it, whose own flush says nothing of a name in here
        let drive = Arc::new(Above(pretend(Kind::Fixed, |_| Ok(()))));
        super::transfer(&[write(&d.join("two.txt"), "text")], &dest, true, &mut |_, _| None, &Progress::default(), drive.clone());
        assert_eq!(drive.0.heard(), [What::All, What::All]);
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(std::fs::symlink_metadata(&link).is_ok(), "gone with no flush");
        let why = "Not written to the drive: its folder can't be opened. The original is still there";
        // the drive is asked through the file itself
        assert_eq!(lines, [FileState::Failed(why.into()), FileState::Done]);
        assert_eq!((files_in(&dest), file.exists()), (vec!["file.txt".to_string(), "two.txt".to_string()], false));
    }

    /// Cancel in the middle: what is copied by then is moved as a whole, and nothing more.
    #[test]
    fn cancel_ends_with_what_is_copied_safe_and_moved() {
        let d = scratch("flush-cancel");
        let dest = d.join("dest");
        let names = ["1.txt", "2.txt", "3.txt", "4.txt"];
        let srcs: Vec<PathBuf> = names.iter().map(|n| write(&d.join("src").join(n), *n)).collect();
        write(&dest.join("3.txt"), "in the way");
        let drive = pretend(Kind::Fixed, |_| Ok(()));
        let prog = Progress::default();
        let mut stop = |_: &Path, _: &Path| {
            prog.stop();
            None
        };
        let out = super::transfer(&srcs, &dest, true, &mut stop, &prog, drive.clone());
        assert_eq!((out.stopped, out.stats.copied, out.stats.kept, drive.heard()), (true, 2, 0, vec![What::All; 2]));
        assert_eq!(files_in(&d.join("src")), ["3.txt", "4.txt"]);
        assert_eq!(files_in(&dest), ["1.txt", "2.txt", "3.txt"]);
        assert_eq!(std::fs::read_to_string(dest.join("3.txt")).unwrap(), "in the way");
        // asked a second time it does not wait for the drive either
        assert!(!prog.give_up.load(Ordering::Relaxed));
        prog.stop();
        assert!(prog.give_up.load(Ordering::Relaxed));
    }

    #[test]
    fn an_original_that_changed_or_cannot_go_stays_and_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("flush-changed");
        let dest = d.join("dest");
        std::fs::create_dir(&dest).unwrap();
        let src = write(&d.join("src/log.txt"), "before");
        let s = src.clone();
        let drive = pretend(Kind::Fixed, move |_| std::fs::write(&s, "before and after"));
        let prog = Progress::default();
        let out = run(std::slice::from_ref(&src), &dest, true, &prog, &drive);
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "before and after");
        let why = "Copied, but the original changed in the meantime, so it was kept";
        assert_eq!(rows(&prog), [("log.txt".into(), FileState::Failed(why.into()))]);
        assert!(out.stats.errors[0].ends_with(why) && !out.stopped);
        // its folder is read-only
        let drive = pretend(Kind::Fixed, |_| Ok(()));
        std::fs::remove_file(dest.join("log.txt")).unwrap();
        std::fs::set_permissions(d.join("src"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let prog = Progress::default();
        run(std::slice::from_ref(&src), &dest, true, &prog, &drive);
        std::fs::set_permissions(d.join("src"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // root may remove it all the same
        if src.exists() {
            let why = "Copied, but the original couldn't be removed: Permission denied";
            assert_eq!(rows(&prog), [("log.txt".into(), FileState::Failed(why.into()))]);
            assert!(dest.join("log.txt").exists());
        }
    }

    /// Within one drive a replaced file needs no copy, and there is no moment without either of the two.
    #[test]
    fn a_move_over_another_file_on_the_same_drive_is_one_step() {
        use std::os::unix::fs::MetadataExt;
        let d = scratch("replace-one-step");
        let (src, dest) = (write(&d.join("a.txt"), "new"), d.join("dest"));
        write(&dest.join("a.txt"), "old one");
        let number = std::fs::metadata(&src).unwrap().ino();
        let out = run(std::slice::from_ref(&src), &dest, true, &Progress::default(), &within_one_drive(Kind::Fixed));
        assert_eq!((out.stats.replaced, src.exists()), (1, false));
        assert_eq!(std::fs::read_to_string(dest.join("a.txt")).unwrap(), "new");
        assert_eq!(std::fs::metadata(dest.join("a.txt")).unwrap().ino(), number, "moved, not copied");
    }

    /// A folder of the destination can be where another drive is mounted: that one is flushed too.
    #[test]
    fn each_file_system_written_to_is_flushed() {
        use std::os::unix::fs::MetadataExt;
        let Some(far) = other_filesystem("flush-two").map(Scratch) else { return };
        let d = scratch("flush-two");
        write(&d.join("src/here.txt"), "here");
        write(&d.join("src/mounted/there.txt"), "there");
        std::fs::create_dir(d.join("dest")).unwrap();
        let drive = pretend(Kind::Fixed, |_| Ok(()));
        let prog = Progress::default();
        let (dest, mut ask) = (d.join("dest"), |_: &Path, _: &Path| None);
        let mut run = Run::new(&dest, true, &mut ask, &prog, drive.clone());
        run.bring(&d.join("src/here.txt")).unwrap();
        run.merge(&d.join("src/mounted"), &far, 0).unwrap();
        assert!(run.finish());
        let dev = |p: &Path| std::fs::metadata(p).unwrap().dev();
        let both = [(What::All, dev(&d)), (What::All, dev(&far))];
        assert_eq!(*drive.flushes.lock().unwrap(), [both, both].concat());
        assert!(files_in(&d.join("src")).is_empty() && far.join("there.txt").exists());
    }

    /// More files wait for a flush than the list keeps lines.
    #[test]
    fn the_lines_of_a_whole_batch_end_in_their_order() {
        let mut log = FileLog::default();
        let src = |i: usize| PathBuf::from(format!("/s/f{i}"));
        let n = LOG_CAP + 100;
        for i in 0..n {
            let state = if i % 10 == 9 { FileState::Skipped } else { FileState::Writing };
            log.push(FileEntry { name: format!("f{i}"), src: src(i), dst: PathBuf::new(), is_dir: false, size: 1, done: 1, state });
        }
        let fails = |i: usize| i % 10 == 3;
        let end = |i| if fails(i) { FileState::Failed("full".into()) } else { FileState::Done };
        log.settle((0..n).filter(|i| i % 10 != 9).map(|i| (src(i), end(i))).collect());
        assert_eq!(log.failures as usize, n / 10);
        assert_eq!(log.failed.iter().map(|e| e.src.clone()).collect::<Vec<_>>(), (0..n).filter(|i| fails(*i)).map(src).collect::<Vec<_>>());
        assert!(log.recent.iter().all(|e| matches!(e.state, FileState::Done | FileState::Skipped)));
        assert_eq!(log.recent.back().unwrap().state, FileState::Skipped);
    }

    /// Opening a pipe waits for someone to write into it, and Cancel would never be heard.
    #[test]
    fn a_pipe_is_refused_instead_of_waited_for() {
        let d = scratch("pipe");
        std::fs::create_dir(d.join("dest")).unwrap();
        mkfifo(&d.join("pipe"));
        assert!(copy_to(&d.join("pipe"), &d.join("dest")).unwrap_err().to_string().contains("not a file, link, or folder"));
        assert!(!d.join("dest/pipe").exists());
    }

    /// YGG-368: dragged out of the trash into a folder, on the same drive or another, an item leaves no record behind.
    #[test]
    fn what_is_moved_out_of_a_trash_takes_its_record_along() {
        let d = scratch("out-of-trash");
        let dest = d.join("dest");
        std::fs::create_dir(&dest).unwrap();
        // SAFETY: always succeeds
        let trash = d.join(format!(".Trash-{}", unsafe { libc::geteuid() }));
        for (i, drive) in [within_one_drive(Kind::Fixed), pretend(Kind::Fixed, |_| Ok(()))].iter().enumerate() {
            let (item, record) = (trash.join(format!("files/{i}.txt")), trash.join(format!("info/{i}.txt.trashinfo")));
            write(&item, "x");
            write(&record, "[Trash Info]\nPath=x\n");
            // a copy out of it leaves both
            run(std::slice::from_ref(&item), &dest, false, &Progress::default(), drive);
            assert!(item.exists() && record.exists());
            std::fs::remove_file(dest.join(format!("{i}.txt"))).unwrap();
            run(std::slice::from_ref(&item), &dest, true, &Progress::default(), drive);
            assert!(dest.join(format!("{i}.txt")).exists() && !item.exists());
            assert!(!record.exists(), "the record of {i}.txt stayed behind");
        }
        // something out of a trashed folder: the folder and its record stay
        let (inside, record) = (trash.join("files/dir/in.txt"), trash.join("info/dir.trashinfo"));
        write(&inside, "x");
        write(&record, "[Trash Info]\nPath=dir\n");
        run(std::slice::from_ref(&inside), &dest, true, &Progress::default(), &within_one_drive(Kind::Fixed));
        assert!(record.exists() && dest.join("in.txt").exists());
    }

    /// Two windows bring a file of the same name: the one's hidden copy used to be the other's, which deleted it or put it in place
    /// half written.
    #[test]
    fn two_runs_that_replace_the_same_file_keep_to_their_own_copies() {
        use std::sync::mpsc::channel;
        let d = scratch("flush-two-runs");
        let dest = d.join("dest");
        let (first, second) = (write(&d.join("one/film.bin"), "the first"), write(&d.join("two/film.bin"), vec![2; 20 << 20]));
        let there = write(&dest.join("film.bin"), "old");
        let ((begin, begun), (go_on, going), (end, ended)) = (channel(), channel::<()>(), channel());
        let (going, ended) = (Mutex::new(going), Mutex::new(ended));
        std::thread::scope(|s| {
            let one = s.spawn(|| {
                // it waits for the drive until the other one is halfway through its copy
                let times = AtomicU64::new(0);
                let drive = pretend(Kind::Removable, move |_| {
                    if times.fetch_add(1, Ordering::Relaxed) == 0 {
                        begin.send(()).unwrap();
                        going.lock().unwrap().recv().unwrap();
                    }
                    Ok(())
                });
                let prog = Progress::default();
                run(std::slice::from_ref(&first), &dest, true, &prog, &drive);
                end.send(std::fs::read(&there).unwrap()).unwrap();
                rows(&prog)
            });
            begun.recv().unwrap();
            let (times, in_place) = (AtomicU64::new(0), Arc::new(Mutex::new(vec![])));
            let seen = in_place.clone();
            let drive = pretend(Kind::Removable, move |_| {
                if times.fetch_add(1, Ordering::Relaxed) == 0 {
                    go_on.send(()).unwrap();
                    *seen.lock().unwrap() = ended.lock().unwrap().recv().unwrap();
                }
                Ok(())
            });
            let prog = Progress::default();
            run(std::slice::from_ref(&second), &dest, true, &prog, &drive);
            assert_eq!(String::from_utf8_lossy(&in_place.lock().unwrap()[..9]), "the first");
            assert_eq!(one.join().unwrap(), [("film.bin".into(), FileState::Replaced)]);
            let why = "Not replaced: the existing item changed in the meantime, so it was kept. The original is still there";
            assert_eq!(rows(&prog), [("film.bin".into(), FileState::Failed(why.into()))]);
        });
        assert_eq!((std::fs::read(&there).unwrap(), first.exists(), second.exists()), (b"the first".to_vec(), false, true));
        assert_eq!(files_in(&dest), ["film.bin"]);
    }

    /// The hidden name was the file's own and a few letters more.
    #[test]
    fn a_file_with_the_longest_name_can_be_replaced() {
        let d = scratch("flush-over-long");
        let name = "n".repeat(255);
        let (src, there) = (write(&d.join("src").join(&name), "new"), write(&d.join("dest").join(&name), "the old"));
        // what a Minos left that was killed doing the same goes on the way
        hidden::tests::left_behind(&d.join("dest"));
        let out = run(std::slice::from_ref(&src), &d.join("dest"), false, &Progress::default(), &pretend(Kind::Fixed, |_| Ok(())));
        assert_eq!((out.stats.errors, std::fs::read_to_string(there).unwrap()), (vec![], "new".into()));
        assert_eq!(files_in(&d.join("dest")), [name]);
    }

    /// A drive that fails is asked last, and somebody may have opened the copy and saved in it by then.
    #[test]
    fn after_a_flush_that_fails_only_what_is_still_the_copy_goes() {
        let d = scratch("flush-fails-edited");
        let srcs = ["a.txt", "b.txt", "c.txt"].map(|n| write(&d.join("src").join(n), "mine"));
        for (i, (mv, says)) in [
            (false, ". The copy changed in the meantime, so it was kept"),
            (true, ". The original is still there. The copy changed in the meantime, so it was kept"),
        ]
        .into_iter()
        .enumerate()
        {
            let dest = d.join(format!("dest-{i}"));
            std::fs::create_dir(&dest).unwrap();
            let at = dest.clone();
            let drive = pretend(Kind::Removable, move |_| {
                std::fs::write(at.join("a.txt"), "edited").unwrap();
                // saved the way most programs do, and with a time it had before
                std::fs::write(at.join("new"), "mine").unwrap();
                let t = std::fs::metadata(at.join("b.txt")).unwrap().modified().unwrap() + Duration::from_nanos(1);
                File::options().write(true).open(at.join("new")).unwrap().set_modified(t).unwrap();
                std::fs::rename(at.join("new"), at.join("b.txt")).unwrap();
                broken()
            });
            let prog = Progress::default();
            run(&srcs, &dest, mv, &prog, &drive);
            assert_eq!(files_in(&dest), ["a.txt", "b.txt"], "c.txt may have holes, and the other two are somebody's");
            assert_eq!(std::fs::read_to_string(dest.join("a.txt")).unwrap(), "edited");
            let why = |more: &str| FileState::Failed(format!("Not written to the drive: Input/output error{more}"));
            let mut got = rows(&prog);
            got.sort_by(|a, b| a.0.cmp(&b.0));
            let plain = if mv { ". The original is still there" } else { "" };
            assert_eq!(got.into_iter().map(|r| r.1).collect::<Vec<_>>(), [why(says), why(says), why(plain)]);
            assert_eq!(files_in(&d.join("src")).len(), 3);
        }
    }

    /// The same for a folder that is put back from the trash onto another drive.
    #[test]
    fn a_restore_the_drive_did_not_take_leaves_what_others_put_there() {
        use std::os::unix::fs::PermissionsExt;
        let Some(far) = other_filesystem("restore-edited").map(Scratch) else { return };
        let d = scratch("restore-edited");
        let root = d.join("Trash");
        let (item, dest) = (root.join("files/box"), far.join("box"));
        write(&root.join("info/box.trashinfo"), format!("[Trash Info]\nPath={}\n", dest.display()));
        for f in ["edited", "kept/shut/deep", "open/whole", "whole"] {
            write(&item.join(f), "text");
        }
        std::os::unix::fs::symlink("nowhere", item.join("open/link")).unwrap();
        let mode = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        mode(&item.join("kept/shut"), 0o555);
        let at = dest.clone();
        let drive = pretend(Kind::Fixed, move |_| {
            std::fs::write(at.join("edited"), "text and more").unwrap();
            std::fs::write(at.join("kept/new"), "somebody's").unwrap();
            broken()
        });
        let r = restore(&root, std::slice::from_ref(&item), &*drive);
        mode(&item.join("kept/shut"), 0o755);
        let why = format!(
            "box: {}: not written to the drive, so it stays in the trash: Input/output error. Part of the copy is still there",
            dest.display()
        );
        assert_eq!((r.restored, r.failed), (0, vec![why]));
        assert_eq!(files_in(&far), ["edited", "new"]);
        assert_eq!(std::fs::read_to_string(dest.join("edited")).unwrap(), "text and more");
        assert_eq!(files_in(&item).len(), 5, "all of it is still in the trash");
    }

    #[test]
    fn a_rename_never_replaces_anything() {
        let d = scratch("rename");
        let file = write(&d.join("a.txt"), "mine");
        write(&d.join("taken.txt"), "theirs");
        std::fs::create_dir(d.join("folder")).unwrap();
        // a link that points nowhere is something too
        std::os::unix::fs::symlink("nowhere", d.join("link")).unwrap();
        for name in ["taken.txt", "folder", "link", "a.txt"] {
            let e = rename(&file, name).unwrap_err();
            assert_eq!(
                (e.kind(), e.to_string().as_str()),
                (io::ErrorKind::AlreadyExists, "a file with that name already exists"),
                "{name}"
            );
        }
        assert_eq!(std::fs::read_link(d.join("link")).unwrap(), PathBuf::from("nowhere"));
        // only the letter case changes; where both names can be, one that is taken stays
        assert_eq!(rename(&file, "A.TXT").unwrap(), d.join("A.TXT"));
        std::fs::hard_link(d.join("A.TXT"), &file).unwrap();
        assert_eq!(rename(&file, "A.TXT").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(files_in(&d), ["A.TXT", "a.txt", "link", "taken.txt"]);
    }

    /// A drive that fails, or a folder that may not be looked into, has no free names: that was taken for one.
    #[test]
    fn what_cannot_be_looked_at_is_not_free() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("not-free");
        let (dir, src) = (d.join("shut"), write(&d.join("a.txt"), "mine"));
        std::fs::create_dir(&dir).unwrap();
        let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o600);
        let (name, folder) = (unique_path(&dir, "a.txt"), new_folder(&dir));
        let prog = Progress::default();
        run(std::slice::from_ref(&src), &dir, true, &prog, &within_one_drive(Kind::Fixed));
        mode(0o700);
        // root may look into every folder
        if let Err(e) = name {
            assert_eq!((e.kind(), folder.unwrap_err().kind()), (io::ErrorKind::PermissionDenied, io::ErrorKind::PermissionDenied));
            assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed("Permission denied".into()))]);
            assert!(src.exists());
        }
    }

    /// The name was looked for first and used later: of two that did so at once one failed, or wrote into the other's file.
    #[test]
    fn whatever_is_made_at_the_same_moment_gets_a_name_of_its_own() {
        let d = scratch("free-names");
        let src = write(&d.join("copy.txt"), "text");
        let (ways, gate) = (8, std::sync::Barrier::new(8));
        let made: io::Result<Vec<PathBuf>> = std::thread::scope(|s| {
            let all: Vec<_> = (0..ways)
                .map(|_| {
                    s.spawn(|| {
                        let mut mine = vec![];
                        for _ in 0..20 {
                            gate.wait();
                            mine.push(new_file(&d));
                            gate.wait();
                            mine.push(new_folder(&d));
                            gate.wait();
                            mine.push(copy_to(&src, &d));
                        }
                        mine
                    })
                })
                .collect();
            all.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        let made = made.unwrap();
        let names: std::collections::BTreeSet<_> = made.iter().collect();
        assert_eq!((made.len(), names.len(), std::fs::read_dir(&*d).unwrap().count()), (ways * 60, ways * 60, ways * 60 + 1));
        // what is there is never written to
        let taken = write(&d.join("taken.txt"), "theirs");
        assert_eq!(copy_new(&src, &taken, &Progress::default(), &mut vec![]).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&taken).unwrap(), "theirs");
    }

    /// Of two windows at one name each used to look first, and then both acted on what they had seen.
    #[test]
    fn whatever_is_done_to_a_name_waits_for_its_turn() {
        use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
        let d = scratch("turns");
        let bring = |c: &Path, mv: bool, one: bool, asked: &Sender<()>| {
            let drive = if one { within_one_drive(Kind::Fixed) } else { pretend(Kind::Fixed, |_| Ok(())) };
            let mut ask = |_: &Path, _: &Path| {
                asked.send(()).unwrap();
                Some(Decision::Replace)
            };
            super::transfer(&[c.join("from/a.txt")], &c.join("to"), mv, &mut ask, &Progress::default(), drive);
        };
        type Way<'a> = (&'a str, &'a str, &'a (dyn Fn(&Path, &Sender<()>) + Sync));
        let ways: [Way; 10] = [
            ("rename", "a.txt", &|c, _| drop(rename(&c.join("to/b.txt"), "a.txt"))),
            ("new file", "New file", &|c, _| drop(new_file(&c.join("to")))),
            ("new folder", "New folder", &|c, _| drop(new_folder(&c.join("to")))),
            ("copy beside itself", "b (2).txt", &|c, _| drop(copy_to(&c.join("to/b.txt"), &c.join("to")))),
            ("free name", "c.txt", &|c, _| drop(move_to_free_name(&c.join("from/a.txt"), &c.join("to"), "c.txt"))),
            ("restore", "r.txt", &|c, _| drop(restore_from_trash(&c.join("Trash"), &[c.join("Trash/files/r.txt")]))),
            ("copy", "a.txt", &|c, asked| bring(c, false, false, asked)),
            ("move", "a.txt", &|c, asked| bring(c, true, true, asked)),
            ("replace", "a.txt", &|c, asked| bring(c, true, false, asked)),
            ("replace in one step", "a.txt", &|c, asked| bring(c, true, true, asked)),
        ];
        for (what, name, act) in ways {
            let c = d.join(what);
            for f in ["from/a.txt", "to/b.txt", "Trash/files/r.txt"] {
                write(&c.join(f), "mine");
            }
            write(
                &c.join("Trash/info/r.txt.trashinfo"),
                format!("[Trash Info]\nPath={}\n", c.join("to/r.txt").display().to_string().replace(' ', "%20")),
            );
            let at = c.join("to").join(name);
            let asks = what.starts_with("replace");
            if asks {
                write(&at, "old");
            }
            let ((ask, asked), (end, ended)) = (channel(), channel());
            let turn = Turn::at(&c.join("to")).unwrap();
            std::thread::scope(|s| {
                let c = &c;
                s.spawn(move || {
                    act(c, &ask);
                    end.send(()).unwrap();
                });
                if asks {
                    asked.recv().unwrap();
                }
                let waits = ended.recv_timeout(Duration::from_millis(100));
                assert_eq!(waits, Err(RecvTimeoutError::Timeout), "{what} did not wait");
                write(&at, "theirs");
                drop(turn);
            });
            assert_eq!(std::fs::read_to_string(&at).unwrap(), "theirs", "{what}");
            assert!(holding(&c, "mine") >= 3, "{what} lost a file");
        }
    }

    /// The same for what comes after a flush: another window is at that name just when the drive has answered.
    #[test]
    fn what_a_flush_decides_waits_for_its_turn_too() {
        use std::sync::mpsc::{channel, RecvTimeoutError};
        let d = scratch("turns-late");
        let ways = [
            // what is copied, the flush after which the other window is there, whether that fails, and what the other one changes
            (
                "replace",
                4,
                2,
                false,
                "to/a.txt",
                "Not replaced: the existing item changed in the meantime, so it was kept. The original is still there",
            ),
            ("delete the original", 4, 4, false, "from/a.txt", "Copied, but the original changed in the meantime, so it was kept"),
            (
                "take back",
                4,
                1,
                true,
                "to/a.txt",
                "Not written to the drive: Input/output error. The original is still there. The copy changed in the meantime, so it was kept",
            ),
            ("take back half", 20 << 20, 1, true, "to/a.txt", "Not written to the drive: Input/output error. The original is still there"),
        ];
        for (what, len, nth, fails, name, why) in ways {
            let c = d.join(what);
            let src = write(&c.join("from/a.txt"), vec![b'm'; len]);
            std::fs::create_dir(c.join("to")).unwrap();
            if what == "replace" {
                write(&c.join("to/a.txt"), "old");
            }
            let ((flushed, flushing), (go, going), (end, ended)) = (channel(), channel::<()>(), channel());
            let (times, going) = (AtomicU64::new(0), Mutex::new(going));
            // a stick is flushed on the way
            let kind = if what == "take back half" { Kind::Removable } else { Kind::Fixed };
            let drive = pretend(kind, move |_| {
                if times.fetch_add(1, Ordering::Relaxed) + 1 == nth {
                    flushed.send(()).unwrap();
                    going.lock().unwrap().recv().unwrap();
                    return if fails { broken() } else { Ok(()) };
                }
                Ok(())
            });
            let prog = Progress::default();
            std::thread::scope(|s| {
                s.spawn(|| {
                    run(std::slice::from_ref(&src), &c.join("to"), true, &prog, &drive);
                    end.send(()).unwrap();
                });
                flushing.recv().unwrap();
                let turn = Turn::at(&c).unwrap();
                go.send(()).unwrap();
                assert_eq!(ended.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Timeout), "{what} did not wait");
                std::fs::rename(write(&c.join("new"), "theirs"), c.join(name)).unwrap();
                drop(turn);
            });
            assert_eq!(std::fs::read_to_string(c.join(name)).unwrap(), "theirs", "{what}");
            assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why.into()))], "{what}");
            assert!(src.exists() && files_in(&c.join("to")) == ["a.txt"], "{what}");
        }
    }

    /// A drive that hangs would keep the turn on the other one.
    #[test]
    fn nobody_waits_for_one_drive_in_the_turn_on_another() {
        struct Two;
        impl Drive for Two {
            fn place(&self, _: &Path) -> flush::Place {
                flush::Place { kind: Kind::Far, at: None }
            }
            fn rename(&self, _: &Turn, from: &Path, _: &Path, _: bool) -> io::Result<()> {
                panic!("{} is asked for in the turn on the other", from.display())
            }
            fn flush(&self, _: What, _: &File) -> io::Result<()> {
                Ok(())
            }
        }
        let (d, Some(other)) = (scratch("two-drives"), other_filesystem("two-drives")) else { return };
        let srcs = [write(&other.join("a.txt"), "a"), write(&other.join("box/b.txt"), "b").parent().unwrap().to_path_buf()];
        let out = super::transfer(&srcs, &d, true, &mut |_, _| panic!("asked"), &Progress::default(), Arc::new(Two));
        assert_eq!((out.stats.copied, files_in(&d), files_in(&other)), (2, vec!["a.txt".into(), "b.txt".into()], vec![]));
        std::fs::remove_dir_all(other).unwrap();
    }

    /// Another window, or any program, can put another file there while the question is open: that one used to be replaced.
    #[test]
    fn only_the_file_that_was_asked_about_is_replaced() {
        let d = scratch("asked-about");
        for (i, (mv, one)) in [(false, false), (true, false), (true, true)].into_iter().enumerate() {
            let (src, dest) = (write(&d.join(format!("src-{i}/a.txt")), "new one"), d.join(format!("dest-{i}")));
            let there = write(&dest.join("a.txt"), "old");
            let bring = |meanwhile: &dyn Fn()| {
                let drive = if one { within_one_drive(Kind::Fixed) } else { pretend(Kind::Fixed, |_| Ok(())) };
                let mut ask = |_: &Path, _: &Path| {
                    meanwhile();
                    Some(Decision::Replace)
                };
                let prog = Progress::default();
                let out = super::transfer(std::slice::from_ref(&src), &dest, mv, &mut ask, &prog, drive);
                (rows(&prog), out.stats)
            };
            let (line, stats) = bring(&|| drop(write(&there, "saved meanwhile")));
            assert_eq!((std::fs::read_to_string(&there).unwrap().as_str(), src.exists()), ("saved meanwhile", true), "mv {mv}, one {one}");
            let original = if mv { ". The original is still there" } else { "" };
            let why = format!("Not replaced: the existing item changed in the meantime, so it was kept{original}");
            assert_eq!(line, [("a.txt".into(), FileState::Failed(why))]);
            assert_eq!((stats.replaced, stats.errors.len(), files_in(&dest).len()), (0, 1, 1));
            // it went meanwhile: nothing was replaced, and nothing says so
            let (line, stats) = bring(&|| std::fs::remove_file(&there).unwrap());
            assert_eq!((std::fs::read_to_string(&there).unwrap().as_str(), src.exists()), ("new one", !mv));
            assert_eq!((line, stats.copied, stats.replaced), (vec![("a.txt".into(), FileState::Done)], 1, 0), "mv {mv}, one {one}");
        }
    }

    /// The copy may be gone, or another one, by the time the original is to go.
    #[test]
    fn an_original_goes_only_when_its_copy_is_where_it_was_put() {
        let d = scratch("copy-gone");
        for (i, (over, edited)) in [(false, false), (false, true), (true, false), (true, true)].into_iter().enumerate() {
            let (src, dest) = (write(&d.join(format!("src-{i}/a.txt")), "mine"), d.join(format!("dest-{i}")));
            std::fs::create_dir(&dest).unwrap();
            if over {
                write(&dest.join("a.txt"), "old");
            }
            let (copy, nth) = (dest.join("a.txt"), AtomicU64::new(0));
            let drive = pretend(Kind::Fixed, move |_| match nth.fetch_add(1, Ordering::Relaxed) {
                3 if edited => std::fs::write(&copy, "edited"),
                3 => std::fs::remove_file(&copy),
                _ => Ok(()),
            });
            let prog = Progress::default();
            let out = run(std::slice::from_ref(&src), &dest, true, &prog, &drive);
            assert_eq!((drive.heard().len(), src.exists()), (4, true), "over {over}, edited {edited}");
            let why = "Copied, but the copy changed or was removed in the meantime, so the original was kept";
            assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why.into()))]);
            assert_eq!((out.stats.errors.len(), out.stats.copied + out.stats.replaced), (1, 0));
        }
    }

    /// The same for an item in the trash. One that has its name by now is not the one that was put back.
    #[test]
    fn an_item_goes_from_the_trash_only_when_its_copy_is_where_it_was_put() {
        let Some(far) = other_filesystem("restore-copy-gone").map(Scratch) else { return };
        let d = scratch("restore-copy-gone");
        let root = d.join("Trash");
        for (i, name) in ["a.txt", "box"].into_iter().enumerate() {
            let (item, dest) = (root.join("files").join(name), far.join(name));
            let file = |p: &Path| if name == "box" { p.join("in.txt") } else { p.to_path_buf() };
            write(&root.join(format!("info/{name}.trashinfo")), format!("[Trash Info]\nPath={}\n", dest.display()));
            write(&file(&item), "text");
            let edit = file(&dest);
            let drive = pretend(Kind::Fixed, move |_| std::fs::write(&edit, "edited"));
            let r = restore(&root, std::slice::from_ref(&item), &*drive);
            let why = format!("{name}: {}: the copy changed in the meantime, so the original stays in the trash too", dest.display());
            assert_eq!((r.restored, r.failed), (0, vec![why]));
            assert_eq!(std::fs::read_to_string(file(&item)).unwrap(), "text");
            // put back by another window meanwhile, and then something else of that name was deleted
            remove_tree(&dest).unwrap();
            let (old, new, gone) = (item.clone(), file(&item), d.join(format!("gone-{i}")));
            let drive = pretend(Kind::Fixed, move |_| {
                std::fs::rename(&old, &gone).unwrap();
                write(&new, "another");
                Ok(())
            });
            let r = restore(&root, std::slice::from_ref(&item), &*drive);
            assert_eq!((r.restored, std::fs::read_to_string(file(&item)).unwrap().as_str()), (0, "another"), "{:?}", r.failed);
        }
    }

    /// On FAT and some network folders both have one name.
    #[test]
    fn a_name_in_other_letters_goes_first_as_the_same_name_does() {
        let d = scratch("other-letters");
        let srcs = [write(&d.join("src/a.txt"), "first"), write(&d.join("src/A.TXT"), "the second")];
        write(&d.join("dest/A.TXT"), "old");
        let original = time(&srcs[0]);
        let first = d.join("dest/a.txt");
        let mut asked = vec![];
        let mut ask = |_: &Path, _: &Path| {
            asked.push(time(&first) == original);
            Some(Decision::Replace)
        };
        super::transfer(&srcs, &d.join("dest"), true, &mut ask, &Progress::default(), pretend(Kind::Fixed, |_| Ok(())));
        assert_eq!(asked, [true], "the first is done when the second is asked about");
    }

    /// A copy into the folder it is in: the pipe was opened before anybody looked what it is.
    #[test]
    fn a_pipe_is_not_waited_for_in_a_numbered_copy_either() {
        let d = scratch("pipe-numbered");
        mkfifo(&d.join("pipe"));
        std::fs::create_dir(d.join("box")).unwrap();
        mkfifo(&d.join("box/pipe"));
        let (tx, rx) = std::sync::mpsc::channel();
        let at = d.to_path_buf();
        let copy = move |n| run(&[at.join(n)], &at, false, &Progress::default(), &within_one_drive(Kind::Fixed));
        std::thread::spawn(move || ["pipe", "box"].map(|n| drop(tx.send(copy(n)))));
        for what in ["pipe", "box"] {
            let out = rx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| panic!("it waits for the {what}"));
            assert!(out.stats.errors.concat().contains("not a file, link, or folder"), "{:?}", out.stats);
        }
        // the rest of the folder is copied, as anywhere else
        let prog = Progress::default();
        assert_eq!((run(&[d.join("pipe")], &d, false, &prog, &within_one_drive(Kind::Fixed)).done.len(), rows(&prog).len()), (0, 1));
        assert!(d.join("box (2)").is_dir() && !d.join("box (2)/pipe").exists() && !d.join("pipe (2)").exists());
    }

    /// A cloud folder answers for an open file with the one that has its name by now, its number and its time too: only how much was
    /// written to the own one tells them apart. Here another window adds to the copy in its turn, which looks the same.
    #[test]
    fn a_copy_that_is_another_ones_by_the_end_is_not_taken_for_our_own() {
        let d = scratch("another-ones");
        let (src, dst, held) = (write(&d.join("a"), "ours"), d.join("b"), AtomicBool::new(false));
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        File::options().append(true).open(&src).unwrap().set_modified(old).unwrap();
        for stopped in [false, true] {
            let (copied, waited) = std::thread::scope(|s| {
                let copied = copy_file(&src, &dst, &Progress::default(), true, &mut |_, _| {
                    s.spawn(|| {
                        let _turn = Turn::at(&d).unwrap();
                        held.store(true, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(100));
                        File::options().append(true).open(&dst).unwrap().write_all(b" and theirs").unwrap();
                        held.store(false, Ordering::SeqCst);
                    });
                    while !held.load(Ordering::SeqCst) {
                        std::thread::yield_now();
                    }
                    if stopped {
                        Err(cancelled())
                    } else {
                        Ok(())
                    }
                });
                (copied, !held.load(Ordering::SeqCst))
            });
            assert!(waited, "it is not its turn");
            assert_eq!((std::fs::read_to_string(&dst).unwrap(), copied.is_err()), ("ours and theirs".into(), stopped));
            assert_ne!(std::fs::metadata(&dst).unwrap().modified().unwrap(), old);
            assert!(!copied.is_ok_and(|c| c.now.is_at(&dst)));
            std::fs::remove_file(&dst).unwrap();
        }
    }

    /// The half copy that cannot be taken away is not said to be.
    #[test]
    fn a_half_copy_that_stays_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let (d, prog) = (scratch("half-stays"), Progress::default());
        std::fs::create_dir(d.join("to")).unwrap();
        std::fs::write(d.join("a"), "ours").unwrap();
        let rights = |mode| std::fs::set_permissions(d.join("to"), std::fs::Permissions::from_mode(mode)).unwrap();
        let half = copy_file(&d.join("a"), &d.join("to/a"), &prog, true, &mut |_, _| {
            rights(0o500);
            Err(cancelled())
        });
        rights(0o700);
        // (root may take it away all the same)
        let says = if unsafe { libc::geteuid() } == 0 { "canceled" } else { "canceled. Part of the copy is still there" };
        assert_eq!(half.err().unwrap().to_string(), says);
    }

    thread_local! {
        /// The drives of this test do not know when a file was made, and are folders that a program keeps.
        pub(super) static LIKE_A_CLOUD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The disk with rclone's cache is full in this test, whose drives are [`LIKE_A_CLOUD`].
        pub(super) static CACHE_FULL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// In this test capitals do not count in the cloud, and the folder does not say so.
        pub(crate) static FOLDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// This test's copies share their room, where the disk it runs on can do that.
        pub(super) static SHARES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// How long this test waits for a turn.
        pub(super) static PATIENCE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
    }

    /// `body` in the file at `p`, another one than there was, with a time that all of them have.
    fn swap_in(p: &Path, body: impl AsRef<[u8]>) {
        let new = write(&p.with_file_name("swapped in"), body);
        File::options().write(true).open(&new).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)).unwrap();
        std::fs::rename(new, p).unwrap();
    }

    /// One at a time of the tests that keep the turn on the second file system, or do not wait long for it: it is one drive for all.
    fn turns() -> std::sync::MutexGuard<'static, ()> {
        static TURNS: Mutex<()> = Mutex::new(());
        TURNS.lock().unwrap_or_else(|e| e.into_inner())
    }

    const BUSY: &str = "the drive is busy with another task, in this window or another. Try again";

    /// Runs `act` while somebody else has the turn on the drive of `dir`: what it says, and how long it took.
    fn while_busy<T>(dir: &Path, act: impl FnOnce() -> T) -> (T, Duration) {
        let ((has, had), (done, end)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        std::thread::scope(|s| {
            s.spawn(move || {
                let _turn = Turn::at(dir).unwrap();
                has.send(()).unwrap();
                let _ = end.recv();
            });
            had.recv().unwrap();
            let (start, said) = (Instant::now(), act());
            let took = start.elapsed();
            drop(done);
            (said, took)
        })
    }

    /// Two windows restored one item to another drive: the second took the copy of the first for its own and deleted the item, and
    /// then the drive did not take the first one, which took its copy back. Nothing was left.
    #[test]
    fn a_restore_has_its_item_alone() {
        let Some(far) = other_filesystem("restore-twice").map(Scratch) else { return };
        let d = scratch("restore-twice");
        let root = d.join("Trash");
        let (item, dest) = (root.join("files/a.txt"), far.join("a.txt"));
        let record = write(&root.join("info/a.txt.trashinfo"), format!("[Trash Info]\nPath={}\n", dest.display()));
        write(&item, "text");
        let others = Arc::new(Mutex::new(vec![]));
        let (at, i, said) = (root.clone(), item.clone(), others.clone());
        let drive = pretend(Kind::Fixed, move |_| {
            let mut said = said.lock().unwrap();
            said.extend(restore(&at, std::slice::from_ref(&i), &*pretend(Kind::Fixed, |_| Ok(()))).failed);
            said.extend(empty_trash(&at, &trash_items(&at)).failed);
            broken()
        });
        let r = restore(&root, std::slice::from_ref(&item), &*drive);
        let why = format!("a.txt: {}: not written to the drive, so it stays in the trash: Input/output error", dest.display());
        assert_eq!((r.restored, r.failed), (0, vec![why]));
        assert_eq!(std::fs::read_to_string(&item).unwrap(), "text");
        assert_eq!(
            *others.lock().unwrap(),
            [
                "a.txt: it's being restored, moved, or deleted right now, in this window or another, so nothing was done with it",
                "a.txt: it's being restored right now, in this window or another, so it was kept",
            ]
        );
        assert!(record.exists() && !dest.exists());
        assert_eq!(restore(&root, &[item], &flush::Drives).restored, 1);
    }

    /// An item dragged out of the trash while another window puts it back, and one that is put back when its copy is to be taken back.
    #[test]
    fn a_move_out_of_the_trash_leaves_what_is_being_restored() {
        let d = scratch("restore-dragged");
        let root = &yggdrasil_trash::drive_roots(&d)[1];
        std::fs::create_dir(d.join("to")).unwrap();
        std::fs::set_permissions(&*d, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let item = write(&root.join("files/a.txt"), "text");
        let record = write(&root.join("info/a.txt.trashinfo"), "[Trash Info]\nPath=a.txt\n");
        std::fs::set_permissions(root, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let restores = Arc::new(File::options().write(true).open(record).unwrap());
        restores.try_lock().unwrap();
        for drive in [within_one_drive(Kind::Fixed), pretend(Kind::Fixed, |_| Ok(()))] {
            let out = run(std::slice::from_ref(&item), &d.join("to"), true, &Progress::default(), &drive);
            let why = format!("{}: it's being restored right now, in this window or another, so it was kept", item.display());
            assert_eq!((out.stats.errors, files_in(&d.join("to")).len()), (vec![why], 0));
        }
        restores.unlock().unwrap();
        let drive = pretend(Kind::Fixed, move |_| restores.try_lock().map_err(io::Error::from).and_then(|()| broken()));
        let prog = Progress::default();
        run(std::slice::from_ref(&item), &d.join("to"), true, &prog, &drive);
        let why = "Not written to the drive: Input/output error. The original is still there. The original is being restored right now, so the copy was kept";
        assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why.into()))]);
        assert_eq!((files_in(&d.join("to")), item.exists()), (vec!["a.txt".to_string()], true));
    }

    /// A record that cannot be locked: only what is moved in one step comes back.
    #[test]
    fn without_a_lock_on_its_record_nothing_is_restored_by_copying() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return eprintln!("SKIPPED: root may lock every record");
        }
        let Some(far) = other_filesystem("restore-unlocked").map(Scratch) else { return };
        let d = scratch("restore-unlocked");
        let root = d.join("Trash");
        for (name, dest) in [("near", d.join("back/near")), ("far", far.join("far"))] {
            write(&root.join("files").join(name), name);
            let record = write(&root.join(format!("info/{name}.trashinfo")), format!("[Trash Info]\nPath={}\n", dest.display()));
            std::fs::set_permissions(record, std::fs::Permissions::from_mode(0o400)).unwrap();
        }
        let r = restore_from_trash(&root, &["near", "far"].map(|n| root.join("files").join(n)));
        let why = format!(
            "far: {}: restoring to another drive needs a lock on its trash record (permission denied), so it stays in the trash",
            far.join("far").display()
        );
        assert_eq!((r.restored, r.failed), (1, vec![why]));
        assert!(d.join("back/near").exists() && root.join("files/far").exists() && files_in(&far).is_empty());
    }

    /// A move out of the trash, whose item another window has put back by the time the drive does not take the copy.
    #[test]
    fn a_copy_whose_original_is_gone_is_not_taken_back() {
        let d = scratch("flush-fails-gone");
        let (src, dest) = (write(&d.join("src/a.txt"), "mine"), d.join("dest"));
        std::fs::create_dir(&dest).unwrap();
        let original = src.clone();
        let drive = pretend(Kind::Fixed, move |_| {
            std::fs::remove_file(&original).unwrap();
            broken()
        });
        let prog = Progress::default();
        run(&[src], &dest, true, &prog, &drive);
        assert_eq!(files_in(&dest), ["a.txt"], "it is all there is");
        let why = "Not written to the drive: Input/output error. The original can't be found anymore, so the copy was kept";
        assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why.into()))]);
    }

    /// Where a drive does not know when a file was made, another one with the length and the time of the copy was deleted for it.
    #[test]
    fn without_a_birth_time_only_the_content_tells_that_it_is_the_copy() {
        LIKE_A_CLOUD.set(true);
        let d = scratch("unborn-back");
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        for len in [13, (64 << 10) + 1] {
            let (src, dest) = (d.join(format!("src-{len}")), d.join(format!("dest-{len}")));
            std::fs::create_dir(&dest).unwrap();
            let srcs = ["ours", "theirs"].map(|n| write(&src.join(n), vec![b'3'; len]));
            for s in &srcs {
                File::options().write(true).open(s).unwrap().set_modified(time).unwrap();
            }
            let at = dest.join("theirs");
            let drive = pretend(Kind::Removable, move |_| {
                swap_in(&at, vec![b'4'; len]);
                File::options().write(true).open(&at).unwrap().set_modified(unsure(time).unwrap()).unwrap();
                broken()
            });
            let prog = Progress::default();
            run(&srcs, &dest, false, &prog, &drive);
            assert_eq!(files_in(&dest), ["theirs"], "{len} bytes");
            assert_eq!(std::fs::read(dest.join("theirs")).unwrap(), vec![b'4'; len]);
            let why = if len == 13 {
                "The copy changed in the meantime, so it was kept"
            } else {
                "The file with that name now might be a different one, so it was kept"
            };
            let mut said: Vec<_> = rows(&prog).into_iter().map(|r| r.1.reason().to_string()).collect();
            said.sort_by_key(String::len);
            let error = "Not written to the drive: Input/output error";
            assert_eq!(said, [error.to_string(), format!("{error}. {why}")]);
        }
    }

    /// The same for the half copy of one that was cancelled: a cloud folder answers for the open file with what has its name.
    #[test]
    fn in_a_cloud_folder_only_the_content_tells_that_it_is_the_half_copy() {
        LIKE_A_CLOUD.set(true);
        let d = scratch("unborn-half");
        for (ours, theirs, left, says) in [
            (4, Some("mine"), Some("mine"), "canceled. The file with that name now might be a different one, so it was kept"),
            // stopped after the first piece
            ((1 << 20) + 5, None, None, "canceled"),
        ] {
            let (src, dst) = (write(&d.join("a"), vec![b'x'; ours]), d.join("b"));
            let half = copy_file(&src, &dst, &Progress::default(), true, &mut |_, _| {
                if let Some(theirs) = theirs {
                    std::fs::write(&dst, theirs).unwrap();
                }
                Err(cancelled())
            });
            assert_eq!(std::fs::read_to_string(&dst).ok().as_deref(), left);
            assert_eq!(half.err().unwrap().to_string(), says);
            let _ = std::fs::remove_file(dst);
        }
    }

    /// A full drive takes a part of a piece, and who gives up waiting does not wait for the reading of what was copied.
    #[test]
    fn in_a_cloud_folder_the_half_copy_goes_on_a_full_drive_and_when_nobody_waits() {
        LIKE_A_CLOUD.set(true);
        let d = scratch("unborn-full");
        let src = write(&d.join("a"), vec![b'x'; (1 << 20) + 5]);
        for part in [0, 3] {
            let (dst, prog) = (d.join("b"), Progress::default());
            let (has, had) = std::sync::mpsc::channel();
            let at = d.to_path_buf();
            let half = copy_file(&src, &dst, &prog, true, &mut |w, _| {
                (&**w).write_all(&vec![b'x'; part])?;
                prog.stop();
                prog.stop();
                // another window has its turn just then
                let (at, has) = (at.clone(), has.clone());
                std::thread::spawn(move || {
                    let _turn = Turn::at(&at).unwrap();
                    has.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(100));
                });
                had.recv().unwrap();
                Err(io::ErrorKind::StorageFull.into())
            });
            assert_eq!((half.err().unwrap().kind(), dst.exists()), (io::ErrorKind::StorageFull, false), "{part} bytes more");
        }
    }

    /// OneDrive, Dropbox and Box have one file for both names, and rclone's folder shows them as two.
    #[test]
    fn in_a_cloud_without_regard_to_capitals_no_file_takes_the_name_of_another() {
        FOLDS.set(true);
        let d = scratch("capitals");
        let (from, to) = (d.join("from"), d.join("to"));
        let srcs = [write(&from.join("notes.txt"), "ours"), write(&from.join("docs/a.txt"), "ours").parent().unwrap().to_path_buf()];
        let theirs = [write(&to.join("Notes.txt"), "theirs"), write(&to.join("Docs/A.txt"), "theirs")];
        for (mv, decision) in [(false, Decision::Skip), (true, Decision::Skip), (false, Decision::KeepBoth)] {
            let mut asked = vec![];
            let mut ask = |_: &Path, there: &Path| {
                asked.push(there.to_path_buf());
                Some(decision)
            };
            super::transfer(&srcs, &to, mv, &mut ask, &Progress::default(), within_one_drive(Kind::Far));
            assert_eq!(asked, theirs, "{mv} {decision:?}");
            assert!(theirs.iter().all(|p| std::fs::read_to_string(p).unwrap() == "theirs"));
        }
        assert_eq!(files_in(&to), ["A (2).txt", "A.txt", "Notes (2).txt", "Notes.txt"]);
        super::transfer(&srcs[..1], &to, true, &mut |_, _| Some(Decision::Replace), &Progress::default(), within_one_drive(Kind::Far));
        assert_eq!((files_in(&to).len(), std::fs::read_to_string(&theirs[0]).unwrap()), (4, "ours".into()), "under the name it has there");

        // a new name, and one that is free
        assert_eq!(rename(&to.join("Notes (2).txt"), "NOTES.txt").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(unique_path(&to, "NOTES.txt").unwrap(), to.join("NOTES (2).txt").with_file_name("NOTES (3).txt"));
        write(&to.join("new FILE"), "theirs");
        assert_eq!(new_file(&to).unwrap(), to.join("New file (2)"));
        // out of this drive's own trash, and out of the one in the home folder
        let drive = yggdrasil_trash::drive_roots(&to)[1].clone();
        for (root, place) in [(drive, "new file".to_string()), (d.join("Trash"), to.join("new file").display().to_string())] {
            let item = write(&root.join("files/new file"), "ours");
            write(&root.join("info/new file.trashinfo"), format!("[Trash Info]\nPath={}\n", place.replace(' ', "%20")));
            std::fs::set_permissions(&root, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
            let failed = restore_from_trash(&root, std::slice::from_ref(&item)).failed;
            assert!(failed.len() == 1 && failed[0].contains("already exists") && item.exists(), "{failed:?}");
        }
        // only the capitals of one file are to change
        assert_eq!(rename(&theirs[0], "notes.txt").unwrap(), to.join("notes.txt"));
        assert!(!theirs[0].exists());
    }

    /// rclone says only "Input/output error" when the disk with its cache is full, and the file is longer by then than it told.
    #[test]
    fn in_a_cloud_folder_the_half_copy_goes_when_the_cache_of_rclone_is_full() {
        LIKE_A_CLOUD.set(true);
        let d = scratch("unborn-cache");
        let (src, dst) = (write(&d.join("a"), vec![b'x'; (1 << 20) + 5]), d.join("b"));
        let fail = |full: bool, more: &[u8]| {
            CACHE_FULL.set(full);
            let half = copy_file(&src, &dst, &Progress::default(), true, &mut |_, _| {
                File::options().append(true).open(&dst).unwrap().write_all(more).unwrap();
                broken()
            });
            (half.err().unwrap().to_string(), std::fs::remove_file(&dst).is_ok())
        };
        assert_eq!(fail(true, b"xxx"), (super::CACHE_FULL.into(), false));
        let error = reason(&broken().unwrap_err());
        let (says, stays) = fail(false, b"xxx");
        assert!(says.starts_with(&error) && !stays, "{says}");
        // not what this copy wrote
        assert_eq!(fail(false, b"xyz"), (format!("{error}{ANOTHER}"), true));
    }

    #[test]
    fn a_half_copy_is_told_by_pieces_of_it() {
        let d = scratch("pieces");
        let (a, b) = (d.join("a"), d.join("b"));
        for len in [0, 1, 1 << 20, (1 << 20) + 1, 40 << 20] {
            let file = |p: &Path| File::create(p).and_then(|f| f.set_len(len + 7).map(|()| f)).unwrap();
            file(&a);
            let copy = file(&b);
            assert!(!same_pieces(&a, &b, len).unwrap(), "{len}: it is longer");
            copy.set_len(len).unwrap();
            assert!(same_pieces(&a, &b, len).unwrap(), "{len}");
            for at in [0, len / 15, len.saturating_sub(1)].into_iter().filter(|at| *at < len) {
                std::os::unix::fs::FileExt::write_all_at(&copy, b"x", at).unwrap();
                assert!(!same_pieces(&a, &b, len).unwrap(), "{len}: another at {at}");
                std::os::unix::fs::FileExt::write_all_at(&copy, &[0], at).unwrap();
            }
        }
    }

    /// Nobody waits for a flush there: the copy that could not take the place of another stayed under its hidden name.
    #[test]
    fn a_copy_that_replaced_nothing_in_a_cloud_folder_does_not_stay() {
        let d = scratch("far-hidden");
        let (src, dest) = (write(&d.join("a.txt"), "new one"), d.join("dest"));
        let there = write(&dest.join("a.txt"), "old");
        let mut ask = |_: &Path, _: &Path| {
            std::fs::write(&there, "saved meanwhile").unwrap();
            Some(Decision::Replace)
        };
        let prog = Progress::default();
        super::transfer(&[src], &dest, false, &mut ask, &prog, pretend(Kind::Far, |_| Ok(())));
        let why = "Not replaced: the existing item changed in the meantime, so it was kept";
        assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why.into()))]);
        assert_eq!((files_in(&dest), std::fs::read_to_string(&there).unwrap()), (vec!["a.txt".to_string()], "saved meanwhile".into()));
    }

    /// The folder after the file that was asked about was moved all the same.
    #[test]
    fn after_cancel_no_folder_is_moved() {
        let d = scratch("cancel-folder");
        let dest = d.join("dest");
        write(&dest.join("a.txt"), "theirs");
        write(&dest.join("into/there"), "theirs");
        let srcs = [write(&d.join("from/a.txt"), "ours"), d.join("from/box"), d.join("from/into")];
        write(&srcs[1].join("b.txt"), "b");
        std::fs::create_dir_all(srcs[2].join("sub")).unwrap();
        let prog = Progress::default();
        let mut ask = |_: &Path, _: &Path| {
            prog.stop();
            Some(Decision::Skip)
        };
        let out = super::transfer(&srcs, &dest, true, &mut ask, &prog, within_one_drive(Kind::Fixed));
        assert!(out.stopped && srcs[1].join("b.txt").exists() && srcs[2].join("sub").exists());
        assert!(!dest.join("box").exists() && !dest.join("into/sub").exists());
    }

    /// Each file of the copy of a folder is held against its own original, not against the folder.
    #[test]
    fn the_copy_of_a_restored_folder_is_taken_back_in_a_cloud_folder() {
        let Some(far) = other_filesystem("unborn-restore").map(Scratch) else { return };
        LIKE_A_CLOUD.set(true);
        let d = scratch("unborn-restore");
        let (root, dest) = (d.join("Trash"), far.join("docs"));
        write(&root.join("info/docs.trashinfo"), format!("[Trash Info]\nPath={}\n", dest.display()));
        let item = root.join("files/docs");
        write(&item.join("sub/long"), vec![b'3'; (64 << 10) + 1]);
        write(&item.join("short"), "3");
        let r = restore(&root, std::slice::from_ref(&item), &*pretend(Kind::Fixed, |_| broken()));
        let why = format!("docs: {}: not written to the drive, so it stays in the trash: Input/output error", dest.display());
        assert_eq!((r.failed, files_in(&item).len(), dest.exists()), (vec![why], 2, false));
    }

    /// A program that had a trashed file open wrote on while it was restored: what it wrote was gone.
    #[test]
    fn what_is_written_to_an_item_while_it_is_restored_keeps_it_in_the_trash() {
        let Some(far) = other_filesystem("restore-written").map(Scratch) else { return };
        let d = scratch("restore-written");
        let root = d.join("Trash");
        for (item, file) in [("log", "log"), ("logs", "logs/sub/log")] {
            let dest = far.join(item);
            write(&root.join(format!("info/{item}.trashinfo")), format!("[Trash Info]\nPath={}\n", dest.display()));
            let file = write(&root.join("files").join(file), "a line");
            let at = file.clone();
            let drive = pretend(Kind::Fixed, move |_| File::options().append(true).open(&at)?.write_all(b", and one more"));
            let r = restore(&root, &[root.join("files").join(item)], &*drive);
            let why = format!("{item}: {}: it changed while it was being restored, so it stays in the trash too", dest.display());
            assert_eq!((r.restored, r.failed), (0, vec![why]));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "a line, and one more");
        }
        // put back by another window meanwhile
        let r = restore_from_trash(&root, &[root.join("files/gone")]);
        assert_eq!(r.failed, ["gone: it's no longer in the trash"]);
    }

    /// The drive says EINVAL to that, which is what it says of a step that it does not know: a nest of 1,364 folders was made.
    #[test]
    fn a_folder_does_not_go_into_itself_through_a_link() {
        let d = scratch("itself");
        write(&d.join("box/sub/a.txt"), "a");
        std::os::unix::fs::symlink(d.join("box/sub"), d.join("way in")).unwrap();
        for mv in [false, true] {
            let out = run(&[d.join("box")], &d.join("way in"), mv, &Progress::default(), &pretend(Kind::Fixed, |_| Ok(())));
            assert_eq!(out.stats.errors, [format!("{}: a folder can't be copied or moved into itself", d.join("box").display())]);
            assert_eq!(files_in(&d.join("box")), ["a.txt"]);
        }
        // the link itself can go into the folder that it leads to
        let out = run(&[d.join("way in")], &d.join("box/sub"), true, &Progress::default(), &pretend(Kind::Fixed, |_| Ok(())));
        assert!(out.stats.errors.is_empty() && d.join("box/sub/way in").is_symlink(), "{:?}", out.stats);
    }

    /// "version 1.2.3" and "version 1.2.4", both from archives that give every file the same time.
    #[test]
    fn without_a_birth_time_a_small_file_is_known_by_its_content() {
        LIKE_A_CLOUD.set(true);
        let d = scratch("unborn-asked");
        for (i, (mv, one, len)) in [(false, false, 13), (true, false, 13), (true, true, 13), (true, true, 64 << 10)].into_iter().enumerate()
        {
            let (src, dest) = (write(&d.join(format!("src-{i}/a.txt")), "new one"), d.join(format!("dest-{i}")));
            let there = write(&dest.join("a.txt"), "");
            swap_in(&there, vec![b'3'; len]);
            let drive = if one { within_one_drive(Kind::Fixed) } else { pretend(Kind::Fixed, |_| Ok(())) };
            let mut ask = |_: &Path, _: &Path| {
                swap_in(&there, vec![b'4'; len]);
                Some(Decision::Replace)
            };
            let prog = Progress::default();
            super::transfer(std::slice::from_ref(&src), &dest, mv, &mut ask, &prog, drive);
            assert_eq!((std::fs::read(&there).unwrap(), src.exists()), (vec![b'4'; len], true), "mv {mv}, one {one}");
            let original = if mv { ". The original is still there" } else { "" };
            let why = format!("Not replaced: the existing item changed in the meantime, so it was kept{original}");
            assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why))]);
        }
        // the original of a move, saved again before it goes
        let (src, dest) = (write(&d.join("src/a.txt"), ""), d.join("dest"));
        swap_in(&src, "version 1.2.3");
        std::fs::create_dir(&dest).unwrap();
        let at = src.clone();
        let drive = pretend(Kind::Fixed, move |_| {
            swap_in(&at, "version 1.2.4");
            Ok(())
        });
        let prog = Progress::default();
        run(std::slice::from_ref(&src), &dest, true, &prog, &drive);
        let why = "Copied, but the original changed in the meantime, so it was kept";
        assert_eq!(rows(&prog), [("a.txt".into(), FileState::Failed(why.into()))]);
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "version 1.2.4");
    }

    /// What was not read before the question is not held against what is read after it.
    #[test]
    fn a_small_file_that_was_not_read_is_known_by_length_and_time() {
        LIKE_A_CLOUD.set(true);
        let d = scratch("unborn-unread");
        let at = write(&d.join("a.txt"), "old");
        let old = Stamp::of(&std::fs::symlink_metadata(&at).unwrap());
        assert!(old.is_at(&at) && old.text.is_none());
        write(&at, "older");
        assert!(!old.is_at(&at));
    }

    /// Another job had the turn for a minute, and Cancel was not heard before each file had waited its ten seconds.
    #[test]
    fn cancel_is_heard_while_a_turn_is_waited_for() {
        let Some(far) = other_filesystem("turn-cancel").map(Scratch) else { return };
        let _turns = turns();
        let d = scratch("turn-cancel");
        for f in ["1", "2", "3"] {
            write(&d.join("box").join(f), f);
            write(&far.join("box").join(f), f);
        }
        std::fs::create_dir(far.join("to")).unwrap();
        for (mv, src) in [(false, d.join("box")), (true, d.join("box")), (true, far.join("box"))] {
            let prog = Progress::default();
            let (out, took) = while_busy(&far, || {
                std::thread::scope(|s| {
                    s.spawn(|| {
                        std::thread::sleep(Duration::from_millis(200));
                        prog.stop();
                    });
                    run(std::slice::from_ref(&src), &far.join("to"), mv, &prog, &within_one_drive(Kind::Fixed))
                })
            });
            assert!(took < Duration::from_secs(5), "{took:?}");
            assert_eq!((out.stopped, out.stats, files_in(&src).len()), (true, Stats::default(), 3));
            assert!(!far.join("to/box").exists());
        }
        // and between two files of a folder that is copied beside itself
        let prog = Progress::default();
        prog.stop();
        let out = run(&[d.join("box")], &d, false, &prog, &within_one_drive(Kind::Fixed));
        assert_eq!((out.stopped, d.join("box (2)").exists()), (true, false));
    }

    /// The record of what has left the trash already waited for its own turn, a minute long and whatever the person said.
    #[test]
    fn cancel_is_heard_once_something_has_left_the_trash() {
        use std::sync::mpsc::channel;
        let Some(far) = other_filesystem("turn-record").map(Scratch) else { return };
        let _turns = turns();
        // SAFETY: always succeeds
        let trash = far.join(format!(".Trash-{}", unsafe { libc::geteuid() }));
        let items = ["1", "2"].map(|f| {
            write(&trash.join(format!("info/{f}.trashinfo")), "[Trash Info]\nPath=x\n");
            write(&trash.join("files").join(f), f)
        });
        let there = write(&far.join("to/2"), "another");
        let prog = Progress::default();
        let ((go, asked), (has, had), (done, end)) = (channel(), channel(), channel::<()>());
        let (out, took) = std::thread::scope(|s| {
            let (drive, prog) = (&far, &prog);
            s.spawn(move || {
                asked.recv().unwrap();
                let _turn = Turn::at(drive).unwrap();
                has.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(200));
                prog.stop();
                let _ = end.recv();
            });
            let mut start = Instant::now();
            let mut ask = |_: &Path, _: &Path| {
                go.send(()).unwrap();
                had.recv().unwrap();
                start = Instant::now();
                Some(Decision::Replace)
            };
            let out = super::transfer(&items, &far.join("to"), true, &mut ask, prog, within_one_drive(Kind::Fixed));
            drop(done);
            (out, start.elapsed())
        });
        assert!(took < Duration::from_secs(5), "{took:?}");
        assert_eq!((out.stopped, out.stats.copied, items[0].exists(), items[1].exists()), (true, 1, false, true));
        assert_eq!(std::fs::read_to_string(there).unwrap(), "another");
    }

    /// Each file waited for itself, and what could be moved in one step was copied and deleted instead.
    #[test]
    fn a_drive_that_stays_busy_ends_the_transfer() {
        let Some(far) = other_filesystem("turn-busy").map(Scratch) else { return };
        let _turns = turns();
        PATIENCE.set(Some(Duration::from_millis(100)));
        let d = scratch("turn-busy");
        std::fs::create_dir(far.join("to")).unwrap();
        for (mv, dir) in [(false, &d), (true, &d), (true, &far)] {
            let srcs = ["1", "2", "3"].map(|f| write(&dir.join("from").join(f), f));
            let prog = Progress::default();
            let (out, took) = while_busy(&far, || run(&srcs, &far.join("to"), mv, &prog, &within_one_drive(Kind::Fixed)));
            assert!(took < Duration::from_secs(5), "{took:?}");
            let one_step = if mv && std::ptr::eq(dir, &far) { ". The original is still there" } else { "" };
            assert_eq!(out.stats, Stats { errors: vec![format!("{}: {BUSY}{one_step}", srcs[0].display())], ..Stats::default() });
            assert_eq!((out.stopped, files_in(&far.join("to")).len(), files_in(&dir.join("from")).len()), (true, 0, 3));
            assert_eq!(prog.done_bytes.load(Ordering::Relaxed), 0);
        }
        // who waited in vain does not wait at all until it had a turn again, and other tests have theirs on this drive
        while Turn::at(&far).is_err() {}
        PATIENCE.set(Some(Duration::from_secs(1)));
        // what was copied before that stays, and so does its original
        let srcs = ["1", "2"].map(|f| write(&d.join("from").join(f), f));
        let prog = Progress::default();
        let ((has, had), (done, end)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        let (at, hold) = (far.to_path_buf(), Mutex::new(Some((has, had, end))));
        let drive = pretend(Kind::Fixed, move |_| {
            if let Some((has, had, end)) = hold.lock().unwrap().take() {
                let at = at.clone();
                std::thread::spawn(move || {
                    let _turn = Turn::at(&at).unwrap();
                    has.send(()).unwrap();
                    let _ = end.recv();
                });
                had.recv().unwrap();
            }
            Ok(())
        });
        let out = run(&srcs, &far.join("to"), true, &prog, &drive);
        drop(done);
        assert!(out.stopped && out.stats.copied == 0, "{:?}", out.stats);
        assert_eq!(out.stats.errors, [format!("{}: Copied, but {BUSY}. The original is still there", srcs[0].display())]);
        assert_eq!((files_in(&far.join("to")).len(), files_in(&d.join("from")).len()), (2, 3));
    }

    /// The wait is told once it is one that can be seen.
    #[test]
    fn a_transfer_that_waits_for_its_turn_says_so() {
        let Some(far) = other_filesystem("turn-said").map(Scratch) else { return };
        let _turns = turns();
        let d = scratch("turn-said");
        let (src, prog) = (write(&d.join("a.txt"), "a"), Progress::default());
        let out = std::thread::scope(|s| {
            let turn = Turn::at(&far).unwrap();
            let run = s.spawn(|| run(std::slice::from_ref(&src), &far, false, &prog, &within_one_drive(Kind::Fixed)));
            std::thread::sleep(Duration::from_millis(1000));
            assert!(!prog.waiting.load(Ordering::Relaxed), "a cloud folder takes a second for many a step");
            std::thread::sleep(Duration::from_millis(1500));
            assert!(prog.waiting.load(Ordering::Relaxed));
            drop(turn);
            run.join().unwrap()
        });
        assert_eq!((out.stats.copied, prog.waiting.load(Ordering::Relaxed)), (1, false));
    }

    /// Any error of a move in one step used to lead to a copy and a deleted original.
    #[test]
    fn only_a_drive_without_that_step_leads_to_a_copy() {
        struct Says(i32);
        impl Drive for Says {
            fn place(&self, _: &Path) -> flush::Place {
                flush::Place { kind: Kind::Far, at: None }
            }
            fn rename(&self, _: &Turn, _: &Path, _: &Path, _: bool) -> io::Result<()> {
                Err(io::Error::from_raw_os_error(self.0))
            }
            fn flush(&self, _: What, _: &File) -> io::Result<()> {
                Ok(())
            }
        }
        let d = scratch("one-step");
        for (code, copies) in [
            (libc::EXDEV, true),
            (libc::EINVAL, true),
            (libc::ENOSYS, true),
            (libc::ENOTSUP, true),
            (libc::EBUSY, false),
            (libc::EIO, false),
            (libc::EACCES, false),
            (libc::ENOLCK, false),
            (libc::ENOSPC, false),
        ] {
            let c = d.join(code.to_string());
            let srcs = [write(&c.join("from/a.txt"), "a"), write(&c.join("from/box/b.txt"), "b").parent().unwrap().to_path_buf()];
            std::fs::create_dir(c.join("to")).unwrap();
            let prog = Progress::default();
            let out = super::transfer(&srcs, &c.join("to"), true, &mut |_, _| panic!("asked"), &prog, Arc::new(Says(code)));
            let there = [files_in(&c.join("from")).len(), files_in(&c.join("to")).len()];
            assert_eq!((there, out.stats.copied), if copies { ([0, 2], 2) } else { ([2, 0], 0) }, "{code}");
            // a drive can have made the move all the same: nothing is said of the original
            let why = |src: &PathBuf| format!("{}: {}", src.display(), io::Error::from_raw_os_error(code));
            assert_eq!(out.stats.errors, if copies { vec![] } else { srcs.iter().map(why).collect() }, "{code}");
            assert!(copies || !c.join("to/box").exists());
        }
    }
}
