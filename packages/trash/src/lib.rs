//! The freedesktop trash of one user, shared by Minos (its trash and "Empty trash") and Settings' "Free up space"
//! (yggdrasil-cleanup), and under it removing and measuring folders by their handles (dir.rs).
//!
//! What is deleted on another drive than the home folder's stays on that drive, in a trash at its top ([`drive_top`]). A drive
//! can come from anywhere, so that trash is used only when it is this user's own real folder ([`Bin::at`]).
//!
//! Nothing here asks the environment where the trash is: the caller says, so a test can never reach a real one.

pub mod dir;
pub mod turn;

use std::ffi::{OsStr, OsString};
use std::fs::{File, TryLockError};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use dir::{uid, Dir, Reads, Seen, Sweep};
use turn::Turn;

/// How old a record without an item must be before emptying removes it: whoever puts something in the trash writes the record
/// first and moves the item after it, so a younger one may belong to an item being trashed right now.
const ORPHAN_AGE: Duration = Duration::from_secs(60);

const RECORD: &str = ".trashinfo";
/// The longest name an item can have in the trash: a name has at most 255 bytes, and its record's is longer by its ending.
const LONGEST: usize = 255 - RECORD.len();

/// A trash folder, held open: the items in `files`, a record for each in `info`. A part that is a link, on another drive, or not
/// to be read is not used, and named in `refused`.
#[derive(Debug)]
pub struct Bin {
    root: Dir,
    files: Option<Dir>,
    info: Option<Dir>,
    pub refused: Vec<String>,
    /// Whether the drive has one file for "Notes.txt" and "notes.txt" although its folders show two: some clouds do. Who opens the trash
    /// says so.
    pub any_case: bool,
}

/// An item of the trash that somebody works on ([`Bin::restores`], [`Bin::keeps`]): the lock on its record.
#[derive(Debug)]
pub struct Claim(File);

impl Drop for Claim {
    fn drop(&mut self) {
        // not only closed: a program that is being started at this moment has the open file too
        let _ = self.0.unlock();
    }
}

/// The two places this user's trash can have on a drive, below its top: in a folder for everybody that whoever runs the
/// computer made there, else on its own.
fn on_drives() -> [PathBuf; 2] {
    [format!(".Trash/{}", uid()).into(), format!(".Trash-{}", uid()).into()]
}

/// The top of the drive that the trash at `root` is for, when that is where this user has one on a drive. None for the home
/// trash, which has another name, and for the trash of someone else.
pub fn drive_top(root: &Path) -> Option<&Path> {
    on_drives().iter().find(|way| root.ends_with(way)).and_then(|way| root.ancestors().nth(way.iter().count()))
}

/// Where this user's trash can be on the drive with this `top`.
pub fn drive_roots(top: &Path) -> [PathBuf; 2] {
    on_drives().map(|way| top.join(way))
}

/// The trash `way` below the top of a drive, as the freedesktop specification has it checked: a real folder, this user's, that
/// others may not change; and a `.Trash` for everybody only with the sticky bit, without which anyone could swap what is in it.
fn drive_trash(top: &Dir, way: &Path) -> io::Result<Dir> {
    if let Some(shared) = way.parent().filter(|p| !p.as_os_str().is_empty()) {
        if !top.open(shared)?.sticky()? {
            return Err(io::Error::other(format!("the {} folder it's in has no sticky bit", shared.display())));
        }
    }
    top.open(way)?.mine(top)
}

impl Bin {
    /// The trash at `root`. The home trash is the caller's own folder; one on another drive is checked first.
    pub fn at(root: &Path) -> io::Result<Bin> {
        match drive_top(root) {
            Some(top) => drive_trash(&Dir::root(top)?, root.strip_prefix(top).unwrap_or(root)),
            None => Dir::root(root),
        }
        .map(Bin::open)
    }

    /// The trash for what is deleted on the drive with this `top`, made when it is missing, and where it is. An error when there
    /// can be none there: the drive or its top cannot be written to, or what has the name is not to be used.
    pub fn on_drive(top: &Path) -> io::Result<(PathBuf, Bin)> {
        let dir = Dir::root(top)?;
        let [shared, own] = on_drives();
        // the one for everybody counts only where it is as it should be; this user's folder in it is then made as the others are
        let sound = dir.open(Path::new(".Trash")).and_then(|d| d.sticky()).unwrap_or(false);
        let made = |way: &Path| dir.make(way).and_then(|_| drive_trash(&dir, way)).and_then(Bin::make).map(|b| (top.join(way), b));
        if sound {
            if let Ok(done) = made(&shared) {
                return Ok(done);
            }
        }
        made(&own)
    }

    pub fn open(root: Dir) -> Bin {
        let mut refused = Vec::new();
        let mut part = |name: &str| match root.open(Path::new(name)).and_then(Dir::readable) {
            Ok(d) => Some(d),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                refused.push(format!("The trash's \"{name}\" folder was left alone: {}", dir::why(&e)));
                None
            }
        };
        let (files, info) = (part("files"), part("info"));
        Bin { root, files, info, refused, any_case: false }
    }

    /// The items in it.
    pub fn names(&self) -> Vec<OsString> {
        self.files.as_ref().and_then(|f| f.names().ok()).unwrap_or_default()
    }

    /// The folder that holds the items.
    pub fn files(&self) -> Option<&Dir> {
        self.files.as_ref()
    }

    /// What an item's record says.
    pub fn record(&self, item: &OsStr) -> io::Result<String> {
        let info = self.info.as_ref().ok_or(io::ErrorKind::NotFound)?;
        Ok(String::from_utf8_lossy(&info.read(&record_name(item), 64 * 1024)?).into_owned())
    }

    /// The day an item was put here, as its record says it: "2026-12-03".
    pub fn day(&self, item: &OsStr) -> Option<String> {
        let text = self.record(item).ok()?;
        let day = text.lines().find_map(|l| l.strip_prefix("DeletionDate="))?.trim().get(..10)?;
        let shape = |(i, b): (usize, u8)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() };
        day.bytes().enumerate().all(shape).then(|| day.to_string())
    }

    /// The item for one restore alone, from before anything of it is looked at until it is gone: nobody else restores or deletes it
    /// until the answer is dropped. `ResourceBusy` when somebody does so now; nobody waits for that.
    pub fn restores(&self, item: &OsStr) -> io::Result<Claim> {
        self.claim(item, true)
    }

    /// Keeps every restore of `item` away until the answer is dropped. An error (`ResourceBusy`) only when one is going on: an item can
    /// lack its record, and where a record cannot be locked nothing is restored by copying, which is what takes its time.
    pub fn keeps(&self, item: &OsStr) -> io::Result<Option<Claim>> {
        match self.claim(item, false) {
            Err(e) if e.kind() == io::ErrorKind::ResourceBusy => Err(e),
            claim => Ok(claim.ok()),
        }
    }

    fn claim(&self, item: &OsStr, alone: bool) -> io::Result<Claim> {
        let info = self.info.as_ref().ok_or(io::ErrorKind::NotFound)?;
        // NFS locks a file for one alone only when it is open for writing; and a pipe of that name would wait for a writer
        let record = info.file(&record_name(item), libc::O_NONBLOCK | if alone { libc::O_RDWR } else { libc::O_RDONLY })?;
        let busy = |why| Err(io::Error::new(io::ErrorKind::ResourceBusy, why));
        match if alone { record.try_lock() } else { record.try_lock_shared() } {
            // whoever had it before has put the item back or deleted it
            Ok(()) if record.metadata()?.nlink() == 0 => Err(io::ErrorKind::NotFound.into()),
            Ok(()) => Ok(Claim(record)),
            Err(TryLockError::WouldBlock) if alone => {
                busy("it's being restored, moved, or deleted right now, in this window or another, so nothing was done with it")
            }
            Err(TryLockError::WouldBlock) => busy("it's being restored right now, in this window or another, so it was kept"),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// One item for good, then its record. True when nothing of it is left.
    pub fn remove(&self, item: &OsStr, sweep: &mut Sweep) -> bool {
        let Some(files) = &self.files else { return false };
        self.unless_restored(item, sweep, |sweep| {
            let gone = sweep.remove(files, item);
            if gone {
                self.drop_record(item);
            }
            gone
        })
    }

    /// `remove` for `item` or something in it: while it is being restored all of it stays.
    fn unless_restored(&self, item: &OsStr, sweep: &mut Sweep, remove: impl FnOnce(&mut Sweep) -> bool) -> bool {
        match self.keeps(item) {
            Ok(_claim) => remove(sweep),
            Err(e) => {
                sweep.leave(item.into(), &e);
                false
            }
        }
    }

    /// Drops the record of an item that is gone, unless another one has its name by now.
    pub fn drop_record(&self, item: &OsStr) {
        self.drop_older(item, None);
    }

    fn drop_older(&self, item: &OsStr, age: Option<Duration>) {
        if let Some(Ok(turn)) = self.info.as_ref().map(Dir::turn) {
            self.drop_in(&turn, item, age);
        }
    }

    fn drop_in(&self, _turn: &Turn, item: &OsStr, age: Option<Duration>) {
        let (Some(info), Some(files)) = (&self.info, &self.files) else { return };
        let record = record_name(item);
        let gone = matches!(files.meta(item), Err(e) if e.kind() == io::ErrorKind::NotFound);
        let old = |age: Duration| info.meta(&record).is_ok_and(|m| now() - m.modified >= age.as_secs() as i64);
        if gone && age.is_none_or(old) {
            let _ = info.unlink(&record, 0);
        }
    }

    /// Removes the list of sizes, and the records whose item is gone (removed by hand, or left by an earlier failure), once
    /// they are [`ORPHAN_AGE`] old.
    pub fn tidy(&self) {
        let _ = self.root.unlink(OsStr::new("directorysizes"), 0);
        for name in self.info.as_ref().and_then(|info| info.names().ok()).unwrap_or_default() {
            if let Some(item) = name.as_bytes().strip_suffix(RECORD.as_bytes()).filter(|i| !i.is_empty()) {
                self.drop_older(OsStr::from_bytes(item), Some(ORPHAN_AGE));
            }
        }
    }

    /// The trash at `root` with its folders, made when they are missing.
    pub fn make(root: Dir) -> io::Result<Bin> {
        let files = root.make(Path::new("files"))?;
        let info = root.make(Path::new("info"))?;
        Ok(Bin { root, files: Some(files), info: Some(info), refused: Vec::new(), any_case: false })
    }

    /// Moves `name` out of the folder `from` into the trash. Its record says that it was at `original`, so that Minos can put it
    /// back under its whole name; in the trash a very long name is cut. On another drive than the home folder's `original` is the
    /// way from its top, as the specification has it: the drive can be mounted somewhere else tomorrow. Only within one drive, and
    /// on btrfs within one subvolume: else it is an error (`EXDEV`) and nothing is moved. The name it has in the trash comes back.
    pub fn put(&self, from: &Dir, name: &OsStr, original: &Path) -> io::Result<OsString> {
        let (Some(files), Some(info)) = (&self.files, &self.info) else { return Err(io::ErrorKind::NotFound.into()) };
        let record = record(original, now());
        for n in 1..=10_000 {
            let item = numbered(name, n);
            let kept = record_name(&item);
            let turn = files.turn()?;
            // an item without a record has its name too
            if files.meta(&item).is_ok() || self.any_case && (like(files, &item)? || like(info, &kept)?) {
                continue;
            }
            // the record first: it takes the name, for every program that follows the specification
            match info.write_new(&kept, record.as_bytes()) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                r => r?,
            }
            match from.move_in(&turn, name, files, &item) {
                Ok(()) => return Ok(item),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => drop(info.unlink(&kept, 0)),
                Err(e) => {
                    // a drive can say that a move failed and have made it. The kernel can still answer for a name with what was there
                    // before, for a list it asks the drive
                    let listed = |dir: &Dir, name: &OsStr| dir.names().map(|all| all.iter().any(|n| n == name));
                    match listed(files, &item) {
                        Ok(true) if listed(from, name).is_ok_and(|there| !there) => return Ok(item),
                        Ok(false) if files.meta(&item).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) => {
                            let _ = info.unlink(&kept, 0);
                        }
                        _ => {}
                    }
                    return Err(e);
                }
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    /// Moves `item` back to `to`, a way below the `top` of the drive this trash is on, and drops its record. Folders missing on the
    /// way are made. Never over anything that is there, and never through a link or onto another drive: whoever had the drive
    /// before may have written the record.
    pub fn put_back(&self, item: &OsStr, top: &Dir, to: &Path) -> io::Result<()> {
        let files = self.files.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let name = to.file_name().filter(|_| dir::leads_down(to)).ok_or(io::ErrorKind::InvalidInput)?;
        files.meta(item)?;
        let below = to.parent().filter(|p| !p.as_os_str().is_empty()).map(|p| top.make_as(p, 0o777)).transpose()?;
        files.move_to(item, below.as_ref().unwrap_or(top), name)?;
        self.drop_record(item);
        Ok(())
    }
}

/// The name of an item's record, byte for byte, so a name that is not UTF-8 finds its own.
fn record_name(item: &OsStr) -> OsString {
    let mut name = item.to_os_string();
    name.push(RECORD);
    name
}

/// Whether something in `dir` has this name but for the capitals.
fn like(dir: &Dir, name: &OsStr) -> io::Result<bool> {
    let any_case = |name: &OsStr| name.to_string_lossy().to_lowercase();
    let name = any_case(name);
    Ok(dir.names()?.iter().any(|n| any_case(n) == name))
}

/// `notes.txt`, then `notes.2.txt`, `notes.3.txt`..., none longer than [`LONGEST`]: the end of what is before the ending goes.
fn numbered(name: &OsStr, n: u32) -> OsString {
    let number = if n == 1 { String::new() } else { format!(".{n}") };
    let b = name.as_bytes();
    let over = (b.len() + number.len()).saturating_sub(LONGEST);
    // what follows the last dot is no ending when there is nothing before it, or not enough to cut
    let dot = b.iter().rposition(|c| *c == b'.').filter(|i| *i > over).unwrap_or(b.len());
    let mut end = dot - over;
    // not in the middle of a letter
    while over > 0 && end > 1 && b[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    OsString::from_vec([&b[..end], number.as_bytes(), &b[dot..]].concat())
}

/// A record as the freedesktop trash specification writes it.
fn record(original: &Path, at: i64) -> String {
    let mut path = String::new();
    for b in original.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(b) {
            path.push(*b as char);
        } else {
            path.push_str(&format!("%{b:02X}"));
        }
    }
    format!("[Trash Info]\nPath={path}\nDeletionDate={}\n", local(at))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// A moment in the computer's own time zone: "2026-12-03T18:05:00".
pub fn local(at: i64) -> String {
    let at: libc::time_t = at;
    // SAFETY: localtime_r fills the struct it is given (plain numbers and a pointer that is not read here)
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&at, &mut t) };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec)
}

/// What emptying the trash did: how many items went, and a line for each that did not.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Emptied {
    pub removed: usize,
    pub failed: Vec<String>,
}

/// How far a removal is, for whoever shows it meanwhile.
#[derive(Debug, Default)]
pub struct Work {
    /// The items that are done, removed or not.
    pub items: AtomicUsize,
    /// The files and folders looked at so far, in all of them.
    pub entries: AtomicU64,
}

impl Emptied {
    /// Removes one item, which `was` this; what of it had to stay is one line.
    fn one(&mut self, was: Seen, work: &Work, remove: impl FnOnce(&mut Sweep) -> bool) {
        let mut go = || {
            work.entries.fetch_add(1, Relaxed);
            true
        };
        let mut sweep = Sweep::new(&mut go);
        sweep.was = Some(was);
        if remove(&mut sweep) {
            self.removed += 1;
        }
        self.failed.extend(sweep.left.first().map(|l| format!("{}: {}", l.path.display(), l.why)));
    }
}

/// What the user is asked about before it is deleted for good. While the question is open another window can put an item back, and
/// something else can get its name: that one stays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub path: PathBuf,
    /// What it is, or why nobody can tell.
    was: Result<Seen, String>,
}

impl Asked {
    /// `path` as it is now.
    pub fn about(path: PathBuf) -> Self {
        Self::one_of(path, &mut Reads::default())
    }

    /// The same of one that is asked about with others, for which there are these `reads`.
    pub fn one_of(path: PathBuf, reads: &mut Reads) -> Self {
        let was = beside(&path).and_then(|(dir, name)| dir.look_in(name, reads)).map_err(|e| dir::why(&e));
        Asked { path, was }
    }

    /// `paths` as they are now, for one question.
    pub fn all(paths: impl IntoIterator<Item = PathBuf>) -> Vec<Self> {
        let mut reads = Reads::default();
        paths.into_iter().map(|p| Self::one_of(p, &mut reads)).collect()
    }
}

/// The folder that `path` is in, held open, and its name there.
pub fn beside(path: &Path) -> io::Result<(Dir, &OsStr)> {
    let (name, at) = path.file_name().zip(path.parent()).ok_or_else(|| io::Error::other("not a file or folder"))?;
    Ok((Dir::root(at)?, name))
}

/// The items in the trash at `root` (the entries of its `files` folder), as they are when the user is asked: emptying deletes
/// these and nothing that was trashed after the question.
pub fn trash_items(root: &Path) -> Vec<Asked> {
    let Ok(bin) = Bin::at(root) else { return Vec::new() };
    Asked::all(bin.names().into_iter().map(|n| root.join("files").join(n)))
}

/// What of the trash at `root` is not used, a line for each: an item in there is not listed either.
pub fn refused(root: &Path) -> Vec<String> {
    match Bin::at(root) {
        Ok(bin) => bin.refused,
        Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
        Err(e) => vec![format!("The trash: {}", dir::why(&e))],
    }
}

/// Drops the record of `item` in the trash at `root`, when the item has left it by another way than being put back or deleted
/// (dragged into a folder): the next item of that name would not get one of its own. `turn` is one on the drive of that trash.
pub fn forget(turn: &Turn, root: &Path, item: &OsStr) {
    if let Ok(bin) = Bin::at(root) {
        bin.drop_in(turn, item, None);
    }
}

/// Empties the trash at `root` for good: deletes `items` (what [`trash_items`] listed when the user was asked; an item trashed
/// after that stays) with their records, then [`Bin::tidy`]. An item that is already gone is skipped; a failure is noted and
/// the rest goes on.
pub fn empty_trash(root: &Path, items: &[Asked]) -> Emptied {
    empty_trash_seen(root, items, &Work::default())
}

/// The same, and how far it is in `work`.
pub fn empty_trash_seen(root: &Path, items: &[Asked], work: &Work) -> Emptied {
    delete(root, items, true, work)
}

/// Deletes the chosen items of the trash at `root` for good: an item of `files` with its record, or an item inside a trashed
/// folder (it has no record of its own). An item outside the trash is refused, one that is not there is named.
pub fn delete_from_trash(root: &Path, items: &[Asked]) -> Emptied {
    delete(root, items, false, &Work::default())
}

/// Deletes `items` for good where they lie: what no trash takes.
pub fn delete_for_good(items: &[Asked]) -> Emptied {
    let mut out = Emptied::default();
    for item in items {
        let there = beside(&item.path).and_then(|(dir, name)| dir.meta(name).map(|_| (dir, name)));
        match there.map_err(|e| dir::why(&e)).and_then(|there| Ok((there, item.was.clone()?))) {
            Ok(((dir, name), was)) => out.one(was, &Work::default(), |s| s.remove(&dir, name)),
            Err(why) => out.failed.push(format!("{}: {why}", label(&item.path))),
        }
    }
    out
}

/// What an item is called in a line about it.
fn label(item: &Path) -> String {
    item.file_name().unwrap_or(item.as_os_str()).to_string_lossy().into_owned()
}

fn delete(root: &Path, items: &[Asked], all: bool, work: &Work) -> Emptied {
    let mut out = Emptied::default();
    let bin = match Bin::at(root) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return out,
        Err(e) => {
            out.failed.push(format!("The trash: {}", dir::why(&e)));
            return out;
        }
    };
    out.failed.extend(bin.refused.iter().cloned());
    let Some(files) = &bin.files else { return out };
    for (done, item) in items.iter().enumerate() {
        work.items.store(done, Relaxed);
        let label = label(&item.path);
        let inside = item.path.strip_prefix(root.join("files")).ok().filter(|r| dir::leads_down(r));
        let Some((rel, name)) = inside.and_then(|r| Some((r, r.file_name()?))) else {
            out.failed.push(format!("{label}: not in the trash"));
            continue;
        };
        // an item in a trashed folder is reached by real folders only
        let deeper = rel.parent().filter(|p| !p.as_os_str().is_empty()).map(|p| files.open(p)).transpose();
        let there = deeper.and_then(|d| d.as_ref().unwrap_or(files).meta(name).map(|_| d));
        match (there, &item.was) {
            (Err(e), _) if all && e.kind() == io::ErrorKind::NotFound => {}
            (Err(e), _) => out.failed.push(format!("{label}: {}", dir::why(&e))),
            (_, Err(why)) => out.failed.push(format!("{label}: {why}")),
            (Ok(Some(d)), Ok(was)) => {
                let top = rel.iter().next().unwrap_or(name);
                out.one(*was, work, |s| bin.unless_restored(top, s, |s| s.remove(&d, name)))
            }
            (Ok(None), Ok(was)) => out.one(*was, work, |s| bin.remove(name, s)),
        }
    }
    work.items.store(items.len(), Relaxed);
    if all {
        bin.tidy();
    } else {
        let _ = bin.root.unlink(OsStr::new("directorysizes"), 0);
    }
    out
}

#[cfg(test)]
mod tests;
