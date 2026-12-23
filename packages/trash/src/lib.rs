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
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use dir::{uid, Dir, Meta, Sweep};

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
            return Err(io::Error::other(format!("the {} folder it is in has no sticky bit", shared.display())));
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
                refused.push(format!("The trash's \"{name}\" folder is left alone: {}", dir::why(&e)));
                None
            }
        };
        let (files, info) = (part("files"), part("info"));
        Bin { root, files, info, refused }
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

    /// One item for good, then its record. True when nothing of it is left.
    pub fn remove(&self, item: &OsStr, sweep: &mut Sweep) -> bool {
        let Some(files) = &self.files else { return false };
        let gone = sweep.remove(files, item);
        if gone {
            self.drop_record(item);
        }
        gone
    }

    /// Drops the record of an item that is gone, unless another one has its name by now.
    pub fn drop_record(&self, item: &OsStr) {
        self.drop_older(item, None);
    }

    fn drop_older(&self, item: &OsStr, age: Option<Duration>) {
        let (Some(info), Some(files)) = (&self.info, &self.files) else { return };
        let (record, Ok(_turn)) = (record_name(item), info.turn()) else { return };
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
        Ok(Bin { root, files: Some(files), info: Some(info), refused: Vec::new() })
    }

    /// Moves `name` out of the folder `from` into the trash. Its record says that it was at `original`, so that Minos can put it
    /// back under its whole name; in the trash a very long name is cut. On another drive than the home folder's `original` is the
    /// way from its top, as the specification has it: the drive can be mounted somewhere else tomorrow. Only within one drive, and
    /// on btrfs within one subvolume: else it is an error (`EXDEV`) and nothing is moved.
    pub fn put(&self, from: &Dir, name: &OsStr, original: &Path) -> io::Result<()> {
        let (Some(files), Some(info)) = (&self.files, &self.info) else { return Err(io::ErrorKind::NotFound.into()) };
        let record = record(original, now());
        for n in 1..=10_000 {
            let item = numbered(name, n);
            let kept = record_name(&item);
            let turn = files.turn()?;
            // the record first: it takes the name, for every program that follows the specification
            match info.write_new(&kept, record.as_bytes()) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                r => r?,
            }
            match from.move_in(&turn, name, files, &item) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let _ = info.unlink(&kept, 0);
                    if e.kind() != io::ErrorKind::AlreadyExists {
                        return Err(e);
                    }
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

impl Emptied {
    /// Removes one item, which `was` this; what of it had to stay is one line.
    fn one(&mut self, was: Meta, remove: impl FnOnce(&mut Sweep) -> bool) {
        let mut go = || true;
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
    was: Result<Meta, String>,
}

impl Asked {
    /// `path` as it is now.
    pub fn about(path: PathBuf) -> Self {
        let was = beside(&path).and_then(|(dir, name)| dir.meta(name)).map_err(|e| dir::why(&e));
        Asked { path, was }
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
    bin.names().into_iter().map(|n| Asked::about(root.join("files").join(n))).collect()
}

/// Drops the record of `item` in the trash at `root`, when the item has left it by another way than being put back or deleted
/// (dragged into a folder): the next item of that name would not get one of its own.
pub fn forget(root: &Path, item: &OsStr) {
    if let Ok(bin) = Bin::at(root) {
        bin.drop_record(item);
    }
}

/// Empties the trash at `root` for good: deletes `items` (what [`trash_items`] listed when the user was asked; an item trashed
/// after that stays) with their records, then [`Bin::tidy`]. An item that is already gone is skipped; a failure is noted and
/// the rest goes on.
pub fn empty_trash(root: &Path, items: &[Asked]) -> Emptied {
    delete(root, items, true)
}

/// Deletes the chosen items of the trash at `root` for good: an item of `files` with its record, or an item inside a trashed
/// folder (it has no record of its own). An item outside the trash is refused, one that is not there is named.
pub fn delete_from_trash(root: &Path, items: &[Asked]) -> Emptied {
    delete(root, items, false)
}

/// Deletes `items` for good where they lie: what no trash takes.
pub fn delete_for_good(items: &[Asked]) -> Emptied {
    let mut out = Emptied::default();
    for item in items {
        let there = beside(&item.path).and_then(|(dir, name)| dir.meta(name).map(|_| (dir, name)));
        match there.map_err(|e| dir::why(&e)).and_then(|there| Ok((there, item.was.clone()?))) {
            Ok(((dir, name), was)) => out.one(was, |s| s.remove(&dir, name)),
            Err(why) => out.failed.push(format!("{}: {why}", label(&item.path))),
        }
    }
    out
}

/// What an item is called in a line about it.
fn label(item: &Path) -> String {
    item.file_name().unwrap_or(item.as_os_str()).to_string_lossy().into_owned()
}

fn delete(root: &Path, items: &[Asked], all: bool) -> Emptied {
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
    for item in items {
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
            (Ok(Some(d)), Ok(was)) => out.one(*was, |s| s.remove(&d, name)),
            (Ok(None), Ok(was)) => out.one(*was, |s| bin.remove(name, s)),
        }
    }
    if all {
        bin.tidy();
    } else {
        let _ = bin.root.unlink(OsStr::new("directorysizes"), 0);
    }
    out
}

#[cfg(test)]
mod tests;
