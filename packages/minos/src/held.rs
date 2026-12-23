//! Files that wait to go into Proton Drive.
//!
//! **Uploads.** rclone's `--vfs-cache-mode full` keeps every unfinished upload in its cache, and at the next start it looks each one
//! up on the remote before the mount is announced as ready. With many files Proton keeps refusing ("a draft exists") that is hundreds
//! of slow lookups in a row, longer than the unit's start limit, and the mount never came up: `park` sets such a crowd aside.
//!
//! **Files saved while the drive was off.** ~/ProtonDrive is an ordinary folder then, and rclone refuses to mount over one that is
//! not empty: one file saved there kept the drive off for good. `take_folder` sets the whole folder aside.
//!
//! Both happen before rclone starts (`minos-cloud park-uploads`, ExecStartPre). After a start that failed the folder's files go back
//! to where they were saved (`put_back`, ExecStopPost). Once the drive is on, `bring_in` puts everything into it (`minos-cloud
//! resume-uploads`, ExecStartPost), where rclone queues it like any other upload, and one notification says what became of the files.
//! Nothing is lost: a file leaves the waiting place only once it is uploaded, and only if it still is the one that was copied, or once
//! a newer save of it waits there too. rclone's cache under ~/.cache is no place for the only copy: a cleaning tool may empty it, and
//! a file the cloud refuses stays there.
//!
//! **What an upload may replace.** Copies of Minos, `cp -p` and restored backups keep an old time, so the times of two files do not
//! say which one was saved last. An upload replaces only the very file it was made from ([`NOTE`]), and only until it was in the drive
//! once: whatever is there after that is a later save.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use yggdrasil_trash::dir::{self, Dir, FileId};

use crate::cloud::{self, QueueItem};
use crate::{fileops, flush, places};

/// More waiting uploads than this are parked at start; a handful are left to rclone, which checks them quickly.
pub const PARK_ABOVE: usize = 50;

/// How many files are on their way into the drive at a time, and how many bytes (beside them one file that is bigger than that alone):
/// until it is uploaded a file is on the disk twice.
const BATCH: usize = PARK_ABOVE;
const BATCH_BYTES: u64 = 1 << 30;

/// How long it takes until the first look at what was uploaded: a little longer than rclone waits before it starts (5 s).
const PAUSE: Duration = Duration::from_secs(6);

/// What could not go in is tried again after the first pause, then after twice as long each time.
const RETRY_FIRST: Duration = Duration::from_secs(30);
const RETRY_MOST: Duration = Duration::from_secs(30 * 60);

/// What a copy into rclone's cache leaves free on its disk.
const KEEP_FREE: u64 = 512 << 20;

/// A file being copied, until it is whole and gets its name.
const HALF: &str = ".minos-bringing-in";

/// In a waiting place, each with the date it was set aside: uploads, saved files, and an earlier version's uploads that are not whole.
const UPLOADS: &str = "uploads";
const SAVED: &str = "saved";
const INCOMPLETE: &str = "incomplete";
/// In a waiting place: what was not told yet.
const TALLY: &str = "brought-in";

/// Where files wait for the drive at `folder`: in the data folder, which cleaning tools leave alone and backups keep (~/.cache is
/// neither), or beside the drive's folder when that is on another disk, so setting it aside is a rename and never copies gigabytes.
pub fn waiting_places(folder: &Path) -> Vec<PathBuf> {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    let beside = folder.file_name().map(|n| folder.with_file_name(format!(".{} waiting", n.to_string_lossy())));
    dirs::data_dir().map(|d| d.join("minos/proton-waiting")).into_iter().chain(beside).collect()
}

/// A name for what is set aside now: "saved 2026-12-22 18-50" (UTC). A later one sorts behind an earlier one.
fn dated(kind: &str) -> String {
    format!("{kind} {}", crate::fmt::datetime(SystemTime::now()).replace(':', "-"))
}

/// The files below `dir` and its folders that hold nothing (or cannot be read), relative to it.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
        let before = out.len();
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&e.path(), base, out);
            } else if let Ok(rel) = e.path().strip_prefix(base) {
                out.push(rel.to_path_buf());
            }
        }
        if out.len() == before && dir != base {
            out.extend(dir.strip_prefix(base).map(Path::to_path_buf));
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// How many files are below `dir`.
pub fn count(dir: &Path) -> usize {
    let of = |e: fs::DirEntry| if e.file_type().is_ok_and(|t| t.is_dir()) { count(&e.path()) } else { 1 };
    fs::read_dir(dir).into_iter().flatten().flatten().map(of).sum()
}

/// Moves a file to `to`. On another disk it is copied, under a name of its own until it is whole.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    match fs::rename(from, to) {
        Err(e) if e.kind() == ErrorKind::CrossesDevices => {}
        done => return done,
    }
    let half = to.with_file_name(HALF);
    let _ = fs::remove_file(&half);
    let mut file = File::open(from)?;
    let seen = at_rest(&file)?;
    copy(&mut file, &half, seen.at).and_then(fileops::close).and_then(|()| fs::rename(&half, to)).inspect_err(|_| {
        let _ = fs::remove_file(&half);
    })?;
    // the new name has to be on the disk before the old one goes
    let synced = to.parent().map_or(Ok(()), |dir| File::open(dir)?.sync_all());
    if let Err(e) = synced.and_then(|()| at_rest(&File::open(from)?)).and_then(|now| seen.still(&now)) {
        let _ = fs::remove_file(to);
        return Err(e);
    }
    fs::remove_file(from)
}

/// Copies `from` to a new file with the time `at`, out to the disk where the file system knows how.
fn copy(from: &mut File, to: &Path, at: SystemTime) -> io::Result<File> {
    let mut to = File::create_new(to)?;
    from.rewind()?;
    io::copy(from, &mut to)?;
    to.set_modified(at)?;
    to.sync_all()?;
    Ok(to)
}

/// Removes the folders that `gone` left empty, up to `base` and with it.
fn prune(gone: &Path, base: &Path) {
    for dir in gone.ancestors().skip(1).take_while(|d| d.starts_with(base)) {
        if fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

// ---------------------------------------------------------------- what is known of a waiting file

/// What is known of a waiting file, kept as an extended attribute on it: that goes where the file goes. A file without one replaces
/// nothing in the drive, and does not go for a newer save. So it is safe when the disk keeps no such attributes, or when a program
/// saved the file anew: there is a conflict copy more at the most.
#[derive(Default, PartialEq, Serialize, Deserialize)]
struct Note {
    /// The files of the drive that an upload may replace, by size and time (`stamp`). None: that is looked up at the next start
    /// (`Run::look`).
    over: Option<Vec<String>>,
    /// The size, time and name the file had when it was in the drive. It replaces nothing there from then on.
    was: Option<(u64, u64, PathBuf)>,
}

const NOTE: &CStr = c"user.minos.waiting";

fn note(file: &Path) -> Option<Note> {
    let path = CString::new(file.as_os_str().as_bytes()).ok()?;
    // more than ext4 has room for
    let mut text = vec![0; 8 << 10];
    // SAFETY: both strings end in NUL, and the buffer is as long as said
    let len = unsafe { libc::getxattr(path.as_ptr(), NOTE.as_ptr(), text.as_mut_ptr().cast(), text.len()) };
    serde_json::from_slice(text.get(..usize::try_from(len).ok()?)?).ok()
}

/// Writes the note, or takes it off with None.
fn set_note(file: &Path, new: Option<&Note>) -> io::Result<()> {
    let path = CString::new(file.as_os_str().as_bytes())?;
    let done = match new {
        Some(n) => {
            let text = serde_json::to_vec(n)?;
            // SAFETY: both strings end in NUL, and the text is as long as said
            unsafe { libc::setxattr(path.as_ptr(), NOTE.as_ptr(), text.as_ptr().cast(), text.len(), 0) }
        }
        None if note(file).is_none() => 0,
        // SAFETY: both strings end in NUL
        None => unsafe { libc::removexattr(path.as_ptr(), NOTE.as_ptr()) },
    };
    if done == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// A file's size and time as rclone's records have them: "12,2026-12-08 13:21:05" (UTC, whole seconds).
fn stamp(m: &fs::Metadata) -> io::Result<String> {
    let at = m.modified()?;
    let seconds = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() % 60);
    Ok(format!("{},{}:{seconds:02}", m.len(), crate::fmt::datetime(at)))
}

/// What a change that rclone still had to upload may replace. Its record knows the file in the cloud that was changed, but not when the
/// file was new or was saved as most programs do, renamed over the old one. When that was one of the `older` waiting files, which was in
/// the drive as `rel`, the cloud has that one or what it replaced there.
fn made_from(record: &[u8], rel: &Path, older: &[Item]) -> Note {
    let record: serde_json::Value = serde_json::from_slice(record).unwrap_or_default();
    let known = record.get("Fingerprint").and_then(|f| f.as_str()).and_then(|f| {
        let (len, at) = f.split_once(',')?;
        Some(vec![format!("{len},{}", at.get(..19)?)])
    });
    let after = || {
        let i = older.iter().find(|i| was_in(&i.from).is_some())?;
        let mut over = note(&i.from)?.over.unwrap_or_default();
        let own = stamp(&fs::symlink_metadata(&i.from).ok()?).ok()?;
        over.retain(|o| *o != own);
        over.push(own);
        // an attribute has little room. The first one is the cloud's, and any of the last ones could have got there
        if over.len() > 20 {
            over.remove(1);
        }
        // one that got "conflict" in its name did not replace the file of its own name, and no later save of it does
        Some(if i.rel == rel { over } else { vec![] })
    };
    Note { over: known.or_else(after), was: None }
}

/// The name a waiting file had in the drive, if it was in there as it is now.
fn was_in(file: &Path) -> Option<PathBuf> {
    let (len, at, name) = note(file)?.was?;
    let m = fs::symlink_metadata(file).ok()?;
    (m.len() == len && nanos(m.modified().ok()?) == at).then_some(name)
}

fn nanos(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)
}

// ---------------------------------------------------------------- before rclone starts

/// The paths (relative to the remote's root) of the cache records marked as waiting to upload.
fn waiting(meta_dir: &Path) -> Vec<PathBuf> {
    let dirty = |rel: &PathBuf| {
        let record = fs::read(meta_dir.join(rel)).ok().and_then(|t| serde_json::from_slice::<serde_json::Value>(&t).ok());
        record.and_then(|r| r.get("Dirty")?.as_bool()) == Some(true)
    };
    files_in(meta_dir).into_iter().filter(dirty).collect()
}

/// How many uploads rclone's cache holds as waiting.
pub fn waiting_count(meta_dir: &Path) -> usize {
    waiting(meta_dir).len()
}

/// Whether rclone's record says that all `len` bytes of a cached file are here.
fn whole(record: &[u8], len: u64) -> bool {
    let record: serde_json::Value = serde_json::from_slice(record).unwrap_or_default();
    record.get("Size").and_then(|s| s.as_u64()) == Some(len) && cloud::here_from_start(&record).unwrap_or(0) >= len
}

/// Does `one` for each path and counts the ones it says are done. One that fails does not stop the others; the first failure is
/// returned at the end.
fn each(paths: Vec<PathBuf>, mut one: impl FnMut(&Path) -> io::Result<bool>) -> io::Result<usize> {
    let (mut n, mut failed) = (0, Ok(()));
    for p in paths {
        match one(&p) {
            Ok(done) => n += usize::from(done),
            Err(e) => failed = failed.and(Err(e)),
        }
    }
    failed.map(|()| n)
}

/// Moves the waiting uploads' data files from `data_dir` to the first of `places` when there are more than `limit`, and drops their
/// cache records so rclone no longer looks them up. However few there are, one that waits in `places` already is taken from rclone,
/// into the place of the waiting one: so what waits gets no more when nothing new was saved, and of a file that was saved again only
/// the last save waits. A file whose parts are not all here stays: rclone fetches the rest before it uploads it, and written back as it
/// is it would put zeros over the good copy. Returns how many wait now that did not before; one that fails stays with rclone too.
pub fn park(data_dir: &Path, meta_dir: &Path, places: &[PathBuf], limit: usize) -> io::Result<usize> {
    let dirty = waiting(meta_dir);
    let Some(place) = places.first().filter(|_| !dirty.is_empty()) else { return Ok(0) };
    let crowd = dirty.len() > limit;
    let mut older: HashMap<PathBuf, Vec<Item>> = HashMap::new();
    for i in items(places, &BTreeMap::new()) {
        older.entry(was_in(&i.from).unwrap_or_else(|| i.rel.clone())).or_default().push(i);
    }
    let batch = fileops::unique_path(place, &dated(UPLOADS))?;
    let mut newer = vec![];
    let parked = each(dirty, |rel| {
        let older = older.remove(rel).unwrap_or_default();
        if !crowd && older.is_empty() {
            return Ok(false);
        }
        let parked = park_one(&data_dir.join(rel), &meta_dir.join(rel), &batch, rel, &older)?;
        if parked && !older.is_empty() {
            newer.push((rel.to_path_buf(), older));
        }
        Ok(parked)
    });
    let mut again = 0;
    // an older save goes only when the newer one is on the disk
    if !newer.is_empty() && File::open(place).and_then(|p| flush::sync(flush::What::All, &p)).is_ok() {
        again = newer.iter().filter(|(rel, older)| take_place(&batch, rel, older)).count();
    }
    parked.map(|n| n - again)
}

fn park_one(data: &Path, record: &Path, batch: &Path, rel: &Path, older: &[Item]) -> io::Result<bool> {
    let text = fs::read(record)?;
    let parked = match fs::metadata(data) {
        // a copy into the drive that was cut off: the file itself still waits
        Ok(_) if data.ends_with(HALF) => fs::remove_file(data).map(|()| false)?,
        Ok(m) if !whole(&text, m.len()) => return Ok(false),
        Ok(_) => {
            // of the saves of one file only the last may replace the one in the drive
            older.iter().filter(|i| was_in(&i.from).is_none()).try_for_each(|i| set_note(&i.from, None))?;
            let (to, note) = (batch.join(rel), made_from(&text, rel, older));
            move_file(data, &to)?;
            let _ = set_note(&to, Some(&note));
            true
        }
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    // the record goes after the data: a stop in between leaves a record whose data is simply parked, never data without a trace
    fs::remove_file(record)?;
    Ok(parked)
}

/// Puts a save that was just set aside into the place of the older ones of its file, which go. Returns whether there was one.
fn take_place(batch: &Path, rel: &Path, older: &[Item]) -> bool {
    let newer = batch.join(rel);
    let gone: Vec<&Item> = older.iter().filter(|i| make_way(i, &newer).unwrap_or(false)).collect();
    let Some(i) = gone.first() else { return false };
    // there it still is a file that was saved while the drive was off, or one that gets "conflict" in its name. On another disk it
    // stays where it is, and goes in as well
    let _ = fs::create_dir_all(i.from.parent().unwrap_or(&i.base)).and_then(|()| fileops::rename_no_replace(&newer, &i.from));
    prune(&newer, batch);
    true
}

/// Deletes a waiting file of which a newer save waits as well, if it was in the drive as it is: who saved the newer one had this one
/// there. One that never got there was seen by nobody, and stays, unless the newer one is the same. So does one a program has open.
fn make_way(item: &Item, newer: &Path) -> io::Result<bool> {
    let (mut file, seen) = open_waiting(item)?;
    Ok((was_in(&item.from).is_some() || same(&mut file, newer)?) && remove(item, &seen).map(|()| true)?)
}

/// Moves what an earlier version parked in `old` (~/.cache/minos-parked-uploads) to `place`. That version also parked files whose
/// parts were not all here and dropped the records that said so. rclone leaves a hole in the file where a part is missing: such a
/// file is kept, but never goes into the drive.
pub fn move_old(old: &Path, place: &Path) -> io::Result<usize> {
    if !old.is_dir() {
        return Ok(0);
    }
    let (uploads, incomplete) = (fileops::unique_path(place, &dated(UPLOADS))?, fileops::unique_path(place, &dated(INCOMPLETE))?);
    let mut tally = Tally::load(place);
    let moved = each(files_in(old), |rel| {
        let from = old.join(rel);
        let is_file = from.is_file();
        if is_file {
            let hole = has_hole(&from)?;
            move_file(&from, &if hole { &incomplete } else { &uploads }.join(rel))?;
            tally.incomplete += usize::from(hole);
        } else {
            fs::remove_dir(&from)?;
        }
        prune(&from, old);
        Ok(is_file)
    });
    tally.save(place);
    moved
}

/// Whether a part of the file was never written.
fn has_hole(p: &Path) -> io::Result<bool> {
    let f = File::open(p)?;
    let len = f.metadata()?.len();
    // SAFETY: a plain call on an open handle
    let hole = unsafe { libc::lseek(f.as_raw_fd(), 0, libc::SEEK_HOLE) };
    // every file ends in one
    Ok(u64::try_from(hole).is_ok_and(|at| at < len))
}

/// Sets aside what is in the drive's folder while the drive is off, with one rename: nothing is copied, a full disk does not matter,
/// and a program that is writing a file in it goes on writing that file. Returns whether there was anything.
pub fn take_folder(folder: &Path, places: &[PathBuf]) -> io::Result<bool> {
    let folder = folder.canonicalize()?;
    if fs::read_dir(&folder)?.next().is_none() {
        return Ok(false);
    }
    let mode = fs::metadata(&folder)?.permissions();
    let mut failed = io::Error::from(ErrorKind::NotFound);
    for place in places {
        let taken = place.join(SAVED);
        // what an earlier start took and could not put back gets its own name first
        match fs::create_dir_all(place).and_then(|()| keep_taken(place)).and_then(|()| fs::rename(&folder, &taken)) {
            Ok(()) => {
                return fs::create_dir(&folder).and_then(|()| fs::set_permissions(&folder, mode)).map(|()| true).inspect_err(|_| {
                    let _ = fs::rename(&taken, &folder);
                });
            }
            Err(e) => failed = e,
        }
        let _ = fs::remove_dir(place);
    }
    Err(failed)
}

/// What the start under way took waits for good from now on: with a date in its name it is no longer put back.
fn keep_taken(place: &Path) -> io::Result<()> {
    let taken = place.join(SAVED);
    if taken.is_dir() {
        fileops::move_to_free_name(&taken, place, &dated(SAVED))?;
    }
    Ok(())
}

/// After the drive's service ended. An rclone that crashed leaves a mount behind that answers nothing and lets no other one in: it is
/// removed. What a start that failed had taken goes back to where it was saved, to be opened there while the drive is off. The kernel
/// puts a folder only over an empty one that is no mount; when something new is in it, both wait for the next start.
pub fn put_back(folder: &Path, places: &[PathBuf]) {
    if fs::read_dir(folder).is_err_and(|e| e.kind() == ErrorKind::NotConnected) {
        let _ = Command::new("fusermount3").arg("-uz").arg(folder).status();
    }
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    for place in places {
        let _ = fs::rename(place.join(SAVED), &folder);
        let _ = fs::remove_dir(place);
    }
}

// ---------------------------------------------------------------- once the drive is on

/// The drive and the computer around it, as `bring_in` needs them.
pub trait Drive {
    /// The drive's folder, held open, while rclone has the drive mounted there.
    fn root(&self) -> Option<File>;
    /// Bytes free on the disk of rclone's cache.
    fn room(&self) -> u64;
    /// Where rclone keeps its copy of the drive's file `rel`, and its record of it.
    fn cached(&self, rel: &Path) -> [PathBuf; 2];
    /// rclone's upload queue, when it can be asked.
    fn queue(&self) -> Option<Vec<QueueItem>>;
    fn wait(&self, time: Duration);
    /// Shows a notification; false while there is no desktop to show it.
    fn tell(&self, text: &str) -> bool;
}

/// Proton Drive as the unit mounts it, with rclone's cache folder.
pub struct ProtonDrive {
    pub folder: PathBuf,
    pub cache: PathBuf,
}

impl Drive for ProtonDrive {
    fn root(&self) -> Option<File> {
        // opened first and looked up then: were the drive gone in between, the plain folder is on another device
        let root = File::open(&self.folder).ok()?;
        let table = places::mountinfo();
        let there = places::mounted_at(&table, &self.folder).filter(|m| m.is_proton())?;
        let dev = root.metadata().ok()?.dev();
        (there.dev == format!("{}:{}", libc::major(dev), libc::minor(dev))).then_some(root)
    }

    fn room(&self) -> u64 {
        places::space(&self.cache).map_or(u64::MAX, |(_, free)| free)
    }

    fn cached(&self, rel: &Path) -> [PathBuf; 2] {
        ["vfs", "vfsMeta"].map(|part| self.cache.join(part).join("proton").join(rel))
    }

    fn queue(&self) -> Option<Vec<QueueItem>> {
        cloud::upload_queue()
    }

    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }

    fn tell(&self, text: &str) -> bool {
        // the text can start with a file's name, and that with a "-"
        let args = ["-a", "Minos", "-i", "minos", "--", "Proton Drive", text];
        Command::new("notify-send").args(args).stdin(Stdio::null()).status().is_ok_and(|s| s.success())
    }
}

/// One waiting file (or folder that holds nothing).
#[derive(Clone)]
struct Item {
    from: PathBuf,
    /// The folder of everything set aside with it, and its path below that: the one it has in the drive.
    base: PathBuf,
    rel: PathBuf,
    /// A change made in the drive itself, so it may take the place of the file it was made from. A file saved while the drive was off
    /// never does: whoever saved it did not see what the drive has under that name.
    upload: bool,
    len: u64,
}

/// A waiting file as it was when it was looked at.
#[derive(Clone, Copy, PartialEq)]
struct Seen {
    id: FileId,
    len: u64,
    at: SystemTime,
}

impl Seen {
    /// An error when it is another file `now`, or was changed.
    fn still(&self, now: &Seen) -> io::Result<()> {
        if self == now {
            return Ok(());
        }
        Err(io::Error::other("changed meanwhile"))
    }
}

/// A file that was put into the drive. It waits here as well until it is uploaded.
struct Going {
    item: Item,
    seen: Seen,
    /// Its name in the drive, and the time of the file there.
    name: PathBuf,
    at: SystemTime,
    /// Whether it went in next to a different file of its name.
    beside: bool,
}

impl Going {
    /// Whether the drive's file is still the one that was put there. The cloud may keep whole seconds only.
    fn is(&self, there: &fs::Metadata) -> bool {
        let apart = |t: SystemTime| t.duration_since(self.at).unwrap_or_else(|e| e.duration());
        there.is_file() && there.len() == self.seen.len && there.modified().is_ok_and(|t| apart(t) < Duration::from_secs(2))
    }
}

/// What is in the drive under the name a waiting file gets.
enum There {
    Nothing,
    /// The file it may replace.
    Older,
    /// The same file, with this time.
    Same(SystemTime),
}

/// Something that did not go in: its path, the waiting place it is in, why, and whether another try can help.
struct Left {
    rel: PathBuf,
    place: PathBuf,
    why: String,
    again: bool,
}

/// What the person has not been told yet. It is kept in the waiting place, so a run that is cut off loses none of it.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Tally {
    /// Files saved while the drive was off that are in it now, and the last one's name.
    saved: usize,
    name: String,
    /// Files that went in next to a different one of their name.
    beside: usize,
    /// Files an earlier version set aside that are not whole.
    incomplete: usize,
    /// How many could not go in or were refused when that was last told: told again only when it is more.
    left: usize,
    /// The same for how many are on their way.
    sent: usize,
}

impl Tally {
    /// One more file is uploaded.
    fn count(&mut self, g: &Going) {
        self.beside += usize::from(g.beside);
        self.sent = self.sent.saturating_sub(1);
        if !g.item.upload {
            self.saved += 1;
            self.name = g.item.rel.file_name().unwrap_or_default().to_string_lossy().into_owned();
        }
    }

    fn load(place: &Path) -> Tally {
        fs::read(place.join(TALLY)).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
    }

    fn save(&self, place: &Path) {
        let file = place.join(TALLY);
        let _ =
            if *self == Tally::default() { fs::remove_file(file) } else { fs::write(file, serde_json::to_vec(self).unwrap_or_default()) };
    }

    /// The notification's text; None when there is nothing new to say. `refused`: how many the cloud did not take so
    /// far, with what waits behind them, and where they are kept.
    fn words(&self, left: &[Left], (refused, kept): &(usize, String), place: &Path) -> Option<String> {
        let mut out = vec![];
        match self.saved {
            0 => {}
            1 => out.push(format!("{} is in the drive now. You saved it while the drive was off.", self.name)),
            n => out.push(format!("{n} files are in the drive now. You saved them while it was off.")),
        }
        if self.beside > 0 {
            out.push(format!("{} got \"conflict\" in the name: the drive had something else of that name.", files(self.beside)));
        }
        let more = files_left(left) + refused > self.left;
        if more && !left.is_empty() {
            let why: BTreeSet<&str> = left.iter().map(|l| l.why.as_str()).collect();
            let why = why.into_iter().collect::<Vec<_>>().join(", ");
            let next = if left.iter().any(|l| l.again) { " and tried again while the drive is on" } else { "" };
            let (n, are) = (files(files_left(left)), they_are(files_left(left)));
            out.push(format!("{n} could not go in ({why}). {are} kept in {}{next}.", short(&left[0].place)));
        }
        if more && *refused > 0 {
            let (n, are) = (files(*refused), they_are(*refused));
            out.push(format!("{n} could not be uploaded yet. {are} kept in {kept} and tried again."));
        }
        if self.incomplete > 0 {
            let (n, are) = (files(self.incomplete), they_are(self.incomplete));
            out.push(format!("{n} set aside by an earlier version did not go in, for want of a part. {are} kept in {}.", short(place)));
        }
        (!out.is_empty()).then(|| out.join(" "))
    }
}

/// How many files are left, each once, however often it was saved.
fn files_left(left: &[Left]) -> usize {
    left.iter().map(|l| &l.rel).collect::<HashSet<_>>().len()
}

fn files(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

fn they_are(n: usize) -> &'static str {
    if n == 1 {
        "It is"
    } else {
        "They are"
    }
}

/// A path as the person knows it, with ~ for the home folder.
fn short(p: &Path) -> String {
    match dirs::home_dir().and_then(|h| p.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rel) => format!("~/{}", rel.display()),
        None => p.display().to_string(),
    }
}

/// The names a waiting file may get in the drive: its own, then "name (conflict from 2026-12-08 13.21).ext" with the file's own time
/// (UTC), then with " (2)", " (3)" ... behind that. A long name is cut for it: rclone's cache holds no name of more than 255 bytes.
fn names(rel: &Path, at: SystemTime) -> impl Iterator<Item = PathBuf> {
    let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ext) = match name.rfind('.') {
        // what is longer is a part of the name
        Some(i) if i > 0 && name.len() - i <= 32 => name.split_at(i),
        _ => (name.as_str(), ""),
    };
    // a colon is refused by some file systems and by Windows, where the drive may be synced too
    let mark = format!(" (conflict from {})", crate::fmt::datetime(at).replace(':', "."));
    let (rel, stem, ext) = (rel.to_path_buf(), stem.to_string(), ext.to_string());
    // a file under way has the name `HALF`, so none can keep it
    (usize::from(rel.ends_with(HALF))..).map(move |n| {
        let end = match n {
            0 => return rel.clone(),
            1 => format!("{mark}{ext}"),
            n => format!("{mark} ({n}){ext}"),
        };
        rel.with_file_name(format!("{}{end}", &stem[..stem.floor_char_boundary(255 - end.len())]))
    })
}

/// Whether two files hold the same bytes. The drive's one, `b`, is downloaded for that, so only when it has the same size.
fn same(a: &mut File, b: &Path) -> io::Result<bool> {
    let mut b = File::open(b)?;
    a.rewind()?;
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut x, mut y) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    loop {
        let n = a.read(&mut x)?;
        b.read_exact(&mut y[..n])?;
        if n == 0 || x[..n] != y[..n] {
            return Ok(n == 0);
        }
    }
}

/// What a waiting file is now, refused while a program has it open for writing (a download, an editor): what is in it is not all yet.
/// Such a program keeps others from getting a lease on the file. A lease is given back at once; a file system without them never
/// refuses.
fn at_rest(f: &File) -> io::Result<Seen> {
    // SAFETY: a plain call on an open handle
    let lease = |kind: i32| unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETLEASE, kind) };
    let mut tries = 0;
    while lease(libc::F_RDLCK) != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EAGAIN) {
        // a program that is just being started holds the handles of the one that starts it for a moment
        tries += 1;
        if tries > 5 {
            return Err(io::Error::other("still open in a program"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    lease(libc::F_UNLCK);
    let m = f.metadata()?;
    Ok(Seen { id: (m.dev(), m.ino()), len: m.len(), at: m.modified()? })
}

/// Opens a waiting file in the folder it was found in. A folder on the way that is a link by now leads out of the waiting place: what
/// is behind it is no waiting file.
fn open_waiting(item: &Item) -> io::Result<(File, Seen)> {
    let file = File::options().read(true).custom_flags(libc::O_NOFOLLOW).open(&item.from)?;
    let seen = at_rest(&file)?;
    let there = real_folder(item)?.meta(item.from.file_name().unwrap_or_default())?;
    if there.id != seen.id {
        return Err(io::Error::other("changed meanwhile"));
    }
    Ok((file, seen))
}

/// The folder a waiting item is in, with no link between it and the waiting place.
fn real_folder(item: &Item) -> io::Result<Dir> {
    let place = item.base.parent().unwrap_or(&item.base);
    let folder = item.from.parent().and_then(|d| d.strip_prefix(place).ok()).unwrap_or(Path::new(""));
    Dir::root(place)?.open(folder).map_err(|e| match e.kind() {
        ErrorKind::NotFound => e,
        kind => io::Error::new(kind, dir::why(&e)),
    })
}

/// Deletes a waiting file whose content is in the drive, if it still is the file that was copied and no program writes it.
fn remove(item: &Item, seen: &Seen) -> io::Result<()> {
    seen.still(&open_waiting(item)?.1)?;
    // A program may save in this very moment. So the file is taken to where none looks for it, and deleted when it is the right one
    // there. That is a waiting folder as well: a run that is cut off here leaves nothing behind that is not found again.
    let name = item.base.file_name().unwrap_or_default().to_string_lossy();
    let base = fileops::unique_path(item.base.parent().unwrap_or(&item.base), &format!("{name} out"))?;
    let out = Item { from: base.join(&item.rel), base, ..item.clone() };
    fs::create_dir_all(out.from.parent().unwrap_or(&out.base))?;
    let done =
        fs::rename(&item.from, &out.from).and_then(|()| seen.still(&open_waiting(&out)?.1)).and_then(|()| fs::remove_file(&out.from));
    if done.is_err() {
        // when something has its name by now, it waits where it is
        let _ = fileops::rename_no_replace(&out.from, &item.from);
    }
    prune(&out.from, &out.base);
    done?;
    prune(&item.from, &item.base);
    Ok(())
}

/// Everything that waits, but what is on its way: uploads before saved files, and of each the last set aside first, so the newest gets
/// the name in the drive.
fn items(places: &[PathBuf], going: &BTreeMap<PathBuf, Going>) -> VecDeque<Item> {
    let mut out = vec![];
    for kind in [UPLOADS, SAVED] {
        let mut bases: Vec<PathBuf> = places.iter().filter_map(|p| fs::read_dir(p).ok()).flatten().flatten().map(|e| e.path()).collect();
        bases.retain(|b| b.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{kind} "))));
        bases.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        for base in bases {
            for rel in files_in(&base) {
                let from = base.join(&rel);
                let upload = kind == UPLOADS;
                if upload && rel.ends_with(HALF) {
                    // `move_file` was cut off: the file itself is still where it was
                    let _ = fs::remove_file(from);
                } else if !going.contains_key(&from) {
                    let len = fs::symlink_metadata(&from).map_or(0, |m| if m.is_file() { m.len() } else { 0 });
                    out.push(Item { from, base: base.clone(), rel, upload, len });
                }
            }
        }
    }
    // big files last, so that they hold up no small one. Those of one path stay in their order, whatever their sizes
    let mut weight = HashMap::new();
    for i in &out {
        weight.entry(i.rel.clone()).or_insert(i.len / (BATCH_BYTES / BATCH as u64));
    }
    out.sort_by_key(|i| weight[&i.rel]);
    out.into()
}

/// One run of `bring_in`.
struct Run<'a, D> {
    drive: &'a D,
    places: &'a [PathBuf],
    /// What still has to go in, what is in and not known to be uploaded, by its place here, and what could not go in.
    todo: VecDeque<Item>,
    going: BTreeMap<PathBuf, Going>,
    left: Vec<Left>,
    /// What went in and was saved again here before it was uploaded.
    resaved: BTreeMap<PathBuf, Going>,
    tally: Tally,
    /// Whether it was told that files are on their way, and what became of them.
    started: bool,
    told: bool,
    waited: Duration,
}

/// Puts everything that waits in `places` into the drive, and tells the person what became of it. What could not go in is tried again
/// after longer and longer pauses, for as long as the drive is on; the rest waits for the next start.
pub fn bring_in(places: &[PathBuf], drive: &impl Drive) {
    let Some(place) = places.first() else { return };
    let _ = fs::create_dir_all(place);
    // one run at a time: a second one waits here for the first
    let _lock = File::open(place).and_then(|f| f.lock().map(|()| f));
    // a program that opens a file in the moment `at_rest` looks at it must not end this one
    // SAFETY: ignoring a signal touches no memory
    unsafe { libc::signal(libc::SIGIO, libc::SIG_IGN) };
    for p in places {
        if let Err(e) = keep_taken(p) {
            eprintln!("cannot keep what was set aside in {}: {e}", p.display());
        }
    }
    Run::new(places, drive).all();
    for p in places {
        let _ = fs::remove_dir(p);
    }
}

impl<'a, D: Drive> Run<'a, D> {
    fn new(places: &'a [PathBuf], drive: &'a D) -> Self {
        Run {
            drive,
            places,
            todo: items(places, &BTreeMap::new()),
            going: BTreeMap::new(),
            left: vec![],
            resaved: BTreeMap::new(),
            tally: Tally::load(&places[0]),
            started: false,
            told: false,
            waited: Duration::ZERO,
        }
    }

    /// None when the drive went away before everything was in it.
    fn all(&mut self) -> Option<()> {
        // nothing is on its way into a drive that is not there
        self.drive.root()?;
        if self.todo.len() > BATCH || self.todo.iter().map(|i| i.len).sum::<u64>() > BATCH_BYTES {
            self.tell_start();
        }
        self.look()?;
        let (mut pause, mut retry, mut retry_at, mut one_more) = (PAUSE, RETRY_FIRST, None, false);
        loop {
            let uploaded = self.fill(one_more)?;
            let refused = self.refused();
            let moving = self.going.len() > refused;
            let next = self.left.iter().any(|l| l.again).then(|| *retry_at.get_or_insert(self.waited + retry));
            if self.going.is_empty() && self.todo.is_empty() && next.is_none() {
                self.tell();
                return Some(());
            }
            if moving && self.waited >= RETRY_FIRST {
                self.tell_start();
            }
            // a refusal is told when it lasts
            let still = if refused > 0 { self.waited >= RETRY_FIRST } else { self.todo.is_empty() };
            if !moving && still && !self.told {
                self.tell();
            }
            if uploaded {
                pause = PAUSE;
            }
            let most = if moving { RETRY_FIRST } else { RETRY_MOST };
            let until = next.map(|n| n.saturating_sub(self.waited));
            self.wait(match until {
                Some(until) if self.going.is_empty() => until,
                _ => pause.min(most).min(until.unwrap_or(most)),
            });
            pause = (pause * 2).min(most.max(pause));
            // refused files keep their places, or all of a crowd would lie in rclone's cache as well. One more goes in after each pause:
            // the cloud may take that one
            one_more = !moving;
            if next.is_some_and(|n| self.waited >= n) {
                (retry, retry_at) = ((retry * 2).min(RETRY_MOST), None);
                self.left.clear();
                self.todo = items(self.places, &self.going);
            }
        }
    }

    /// Puts in what there is room for, and with `one_more` one file beyond that. Returns whether a file was uploaded; None when the
    /// drive went away.
    fn fill(&mut self, mut one_more: bool) -> Option<bool> {
        let mut uploaded = false;
        while let Some(len) = self.todo.front().map(|i| i.len) {
            if !self.fits(len) {
                if self.settle()? {
                    uploaded = true;
                    continue;
                }
                if !std::mem::take(&mut one_more) {
                    break;
                }
            }
            let (root, item) = (self.drive.root()?, self.todo.pop_front()?);
            match self.put(&through(&root), &item) {
                Ok(Some(going)) => {
                    self.going.insert(item.from, going);
                }
                Ok(None) => {}
                // the failure of a drive that went away is none of the file's
                Err(_) if self.drive.root().is_none() => return None,
                Err(e) => self.leave(&item, &e),
            }
        }
        Some(self.settle()? || uploaded)
    }

    /// Whether there is room for `len` more bytes on the way.
    fn fits(&self, len: u64) -> bool {
        let (big, small): (Vec<u64>, Vec<u64>) = self.going.values().map(|g| g.seen.len).partition(|l| *l > BATCH_BYTES);
        let room = if len > BATCH_BYTES { big.is_empty() } else { small.iter().sum::<u64>() + len <= BATCH_BYTES };
        room && self.going.len() < BATCH
    }

    /// Puts one item into the drive, or finds it there. None for an empty folder, which is through with that.
    fn put(&self, root: &Path, item: &Item) -> io::Result<Option<Going>> {
        let kind = fs::symlink_metadata(&item.from)?.file_type();
        if kind.is_dir() {
            real_folder(item)?;
            // one that cannot be read is no empty one
            fs::read_dir(&item.from)?;
            fs::create_dir_all(root.join(&item.rel))?;
            fs::remove_dir(&item.from)?;
            prune(&item.from, &item.base);
            return Ok(None);
        }
        if !kind.is_file() {
            return Err(io::Error::new(ErrorKind::Unsupported, "links cannot be kept there"));
        }
        let (mut file, seen) = open_waiting(item)?;
        let waiting = through(&file);
        let over = note(&waiting).and_then(|n| n.over);
        let (name, there) = match self.name_for(root, item, &mut file, &seen)? {
            (name, There::Same(at)) => (name, Some(at)),
            _ => self.copy_in(root, item, &mut file, &seen).inspect_err(|_| {
                let _ = fs::remove_file(root.join(HALF));
            })?,
        };
        let beside = name != item.rel;
        let name = self.spelled(root, name)?;
        // whatever is there from now on is a later save
        set_note(&waiting, None)?;
        let [data, record] = self.drive.cached(&name);
        if there.is_none() {
            // rclone says the rename went well even when its own copy kept the old name, and then it never uploads it
            let taken = fs::metadata(data).is_ok_and(|m| m.len() == seen.len);
            if !taken || self.drive.cached(Path::new(HALF)).iter().any(|p| p.exists()) {
                return Err(io::Error::other("rclone did not take it"));
            }
        } else if seen.len > 0 && !record.exists() {
            // it would never be known to be uploaded. An empty file that is not in rclone's cache has none
            return Err(io::Error::other("rclone has no record of it"));
        }
        let _ = set_note(&waiting, Some(&Note { over, was: Some((seen.len, nanos(seen.at), name.clone())) }));
        Ok(Some(Going { item: item.clone(), seen, name, at: there.unwrap_or(seen.at), beside }))
    }

    /// The name as the drive spells it, which is the one in rclone's cache: rclone finds a file or folder also by a name whose accents
    /// are written another way, as a Mac does. Which one it found then shows by the file. When two could be it, the name stays.
    fn spelled(&self, root: &Path, name: PathBuf) -> io::Result<PathBuf> {
        if self.drive.cached(&name).iter().any(|p| p.exists()) {
            return Ok(name);
        }
        let mut out = PathBuf::new();
        for (i, part) in name.iter().enumerate() {
            let dir = root.join(&out);
            let all = fs::read_dir(&dir)?.map(|e| e.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>()?;
            if all.iter().any(|n| n == part) {
                out.push(part);
                continue;
            }
            let file = |n: &OsStr| {
                let m = fs::symlink_metadata(dir.iter().chain([n]).chain(name.iter().skip(i + 1)).collect::<PathBuf>())?;
                Ok::<_, io::Error>((m.len(), m.modified()?))
            };
            let found = file(part)?;
            let mut like = all.iter().filter(|n| file(n).is_ok_and(|f| f == found));
            match (like.next(), like.next()) {
                (Some(n), None) => out.push(n),
                _ => return Ok(name),
            }
        }
        Ok(out)
    }

    /// Copies a file into the drive, where it gets its name when it is whole. Returns that, and the time of the same file when the drive
    /// has it by now.
    fn copy_in(&self, root: &Path, item: &Item, file: &mut File, seen: &Seen) -> io::Result<(PathBuf, Option<SystemTime>)> {
        if self.drive.room() < seen.len.saturating_add(KEEP_FREE) {
            return Err(io::Error::other("not enough free space on this computer"));
        }
        fs::create_dir_all(root.join(&item.rel).parent().unwrap_or(root))?;
        let half = root.join(HALF);
        // left by a run that was cut off
        let _ = fs::remove_file(&half);
        let copied = copy(file, &half, seen.at)?;
        // a sync through the mount does nothing: without this one a power cut leaves a hole in rclone's cache, and rclone uploads that
        File::open(&self.drive.cached(Path::new(HALF))[0])?.sync_all()?;
        seen.still(&open_waiting(item)?.1)?;
        // asked again: the copy may have taken minutes, and something else can be there by now
        let (name, there) = self.name_for(root, item, file, seen)?;
        // closed only now: from then on rclone may upload it, under the name it has
        fileops::close(copied)?;
        let (to, waiting) = (root.join(&name), through(file));
        let before = note(&waiting);
        // rclone has no rename that looks first. Only what comes in the moment since `name_for` looked could be replaced
        let put: fn(&Path, &Path) -> io::Result<()> = match there {
            There::Same(at) => return fs::remove_file(&half).map(|()| (name, Some(at))),
            There::Nothing => fileops::rename_no_replace,
            There::Older => |half, to| fs::rename(half, to),
        };
        // before the rename: a run that is cut off right behind it must not leave a file that may still replace something
        set_note(&waiting, None)?;
        put(&half, &to).inspect_err(|_| {
            let _ = set_note(&waiting, before.as_ref());
        })?;
        Ok((name, None))
    }

    /// Finds out what an upload may replace, when rclone's record did not say it: the file the drive has now, if that is older and
    /// nobody has used it on this computer since rclone started, which has a record of it then. That is done once, before anything goes
    /// in. Later the file could be one that somebody put there while the upload waited, whatever its time says. None when the drive
    /// went away.
    fn look(&self) -> Option<()> {
        let root = self.drive.root()?;
        for i in self.todo.iter().filter(|i| i.upload && note(&i.from) == Some(Note::default())) {
            let over = match self.older(&through(&root), i) {
                // the failure of a drive that went away says nothing of the file
                Err(_) if self.drive.root().is_none() => return None,
                found => found.unwrap_or_default(),
            };
            let _ = set_note(&i.from, Some(&Note { over: Some(over.into_iter().collect()), was: None }));
        }
        Some(())
    }

    fn older(&self, root: &Path, item: &Item) -> io::Result<Option<String>> {
        let saved = fs::symlink_metadata(&item.from)?.modified()?;
        let used = self.drive.cached(&item.rel).iter().any(|p| p.exists());
        let there = fileops::there(&root.join(&item.rel))?.filter(|m| m.is_file() && !used);
        // by a second at least, as the cloud may keep whole seconds only
        there.filter(|m| m.modified().is_ok_and(|at| at + Duration::from_secs(1) <= saved)).map(|m| stamp(&m)).transpose()
    }

    /// The name for a waiting file in the drive, so that nothing there is lost: the first one that is free, or the file's own when it is
    /// an upload and the drive still has the file that was made from. When the drive has the same file already, that one's name.
    fn name_for(&self, root: &Path, item: &Item, file: &mut File, seen: &Seen) -> io::Result<(PathBuf, There)> {
        // saved again here since it went in: that one is replaced, as long as nobody changed it there
        let before = self.resaved.get(&item.from).filter(|g| fs::symlink_metadata(root.join(&g.name)).is_ok_and(|m| g.is(&m)));
        if let Some(g) = before {
            let there = if same(file, &root.join(&g.name))? { There::Same(g.at) } else { There::Older };
            return Ok((g.name.clone(), there));
        }
        let over = note(&through(file)).filter(|n| item.upload && n.was.is_none()).and_then(|n| n.over).unwrap_or_default();
        for name in names(&item.rel, seen.at) {
            // rclone cannot keep a file where its cache has a folder, not even when that is gone from the drive
            let mut free = true;
            for p in self.drive.cached(&name) {
                match fs::symlink_metadata(p) {
                    Ok(m) => free &= !m.is_dir(),
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
            let to = root.join(&name);
            // when the drive cannot say, that is not the same as free
            let there = match fileops::there(&to)? {
                Some(m) if m.is_file() => m,
                None if free => return Ok((name, There::Nothing)),
                _ => continue,
            };
            let at = there.modified()?;
            if same(file, &to)? {
                return Ok((name, There::Same(at)));
            }
            if free && name == item.rel && over.contains(&stamp(&there)?) {
                return Ok((name, There::Older));
            }
        }
        unreachable!("unbounded range")
    }

    /// Deletes what waits here of each file that is uploaded, and returns whether there was one. None when the drive went away.
    fn settle(&mut self) -> Option<bool> {
        let (root, mut uploaded) = (self.drive.root()?, false);
        for (from, g) in std::mem::take(&mut self.going) {
            match self.uploaded(&through(&root), &g) {
                None => {
                    self.going.insert(from, g);
                }
                // looked for in the drive again, and put in once more when it is not there
                Some(false) => self.todo.push_front(g.item),
                Some(true) => match remove(&g.item, &g.seen) {
                    Ok(()) => {
                        self.tally.count(&g);
                        uploaded = true;
                    }
                    Err(e) => {
                        self.leave(&g.item, &e);
                        self.resaved.insert(from, g);
                    }
                },
            }
        }
        if uploaded {
            self.tally.save(&self.places[0]);
        }
        Some(uploaded)
    }

    /// Whether a file that was put in is uploaded and in the drive as it was. None while rclone still has to upload it.
    fn uploaded(&self, root: &Path, g: &Going) -> Option<bool> {
        let record = match fs::read(&self.drive.cached(&g.name)[1]) {
            // rclone may be writing it just now
            Ok(text) => serde_json::from_slice::<serde_json::Value>(&text).ok()?,
            Err(e) if e.kind() == ErrorKind::NotFound && g.seen.len > 0 => return Some(false),
            Err(e) if e.kind() == ErrorKind::NotFound => serde_json::json!({ "Dirty": false, "Fingerprint": "none" }),
            Err(_) => return None,
        };
        if record.get("Dirty")?.as_bool()? {
            return None;
        }
        // rclone also drops an upload whose data somebody deleted from its cache. It never got the cloud's fingerprint then
        let known = record.get("Fingerprint").and_then(|f| f.as_str()).is_some_and(|f| !f.is_empty());
        match fs::symlink_metadata(root.join(&g.name)) {
            Ok(there) => Some(known && g.is(&there)),
            Err(e) if e.kind() == ErrorKind::NotFound => Some(false),
            Err(_) => None,
        }
    }

    /// How many of the files on their way were refused so far (rclone goes on trying those).
    fn refused(&self) -> usize {
        let queue = if self.going.is_empty() { None } else { self.drive.queue() }.unwrap_or_default();
        // the first try counts as one while it runs
        let refused: BTreeSet<&str> = queue.iter().filter(|i| i.tries > u64::from(i.uploading)).map(|i| i.name.as_str()).collect();
        self.going.values().filter(|g| refused.contains(&*g.name.to_string_lossy())).count()
    }

    fn leave(&mut self, item: &Item, e: &io::Error) {
        // somebody took it out of here
        if e.kind() == ErrorKind::NotFound && fs::symlink_metadata(&item.from).is_err() {
            return;
        }
        let (why, place) = (fileops::reason(e), item.base.parent().unwrap_or(&item.base).to_path_buf());
        eprintln!("not in the drive: {}: {why}", item.from.display());
        self.left.push(Left { rel: item.rel.clone(), place, why, again: e.kind() != ErrorKind::Unsupported });
    }

    fn wait(&mut self, time: Duration) {
        self.drive.wait(time);
        self.waited += time;
    }

    /// Says that files are on their way, once, when that takes longer. It is tried again with the next look when there is no desktop yet.
    fn tell_start(&mut self) {
        if self.started || self.told {
            return;
        }
        let (n, place) = self.on_the_way();
        let (is, they_are) = if n == 1 { ("is", "it is") } else { ("are", "they are") };
        // what was on its way or refused at the last start already is no news
        self.started = n <= self.tally.left.max(self.tally.sent)
            || self.drive.tell(&format!("{} {is} being uploaded to the drive. Until that is done {they_are} kept in {place}.", files(n)));
        if self.started {
            self.tally.sent = n;
            self.tally.save(&self.places[0]);
        }
    }

    /// How many files are not uploaded yet, each once however often it was saved, but the ones that could not go in, and where they wait.
    fn on_the_way(&self) -> (usize, String) {
        let mut items = self.going.values().map(|g| &g.item).chain(self.todo.iter().filter(|i| !i.from.is_dir())).peekable();
        let place = short(items.peek().map_or(&self.places[0], |i| i.base.parent().unwrap_or(&i.base)));
        (items.map(|i| &i.rel).collect::<HashSet<_>>().len(), place)
    }

    /// Says what became of the files: once nothing moves any more, and what came after that at the end. What could not be told is kept,
    /// for the next look or the next start.
    fn tell(&mut self) {
        let refused = self.on_the_way();
        self.told = self.tally.words(&self.left, &refused, &self.places[0]).is_none_or(|text| self.say(&text));
        if self.told {
            self.tally = Tally { left: files_left(&self.left) + refused.0, sent: self.tally.sent.min(refused.0), ..Tally::default() };
        }
        self.tally.save(&self.places[0]);
    }

    /// Shows a notification. Right after a login there may be no desktop yet, so it is tried for about four minutes.
    fn say(&self, text: &str) -> bool {
        (0..8).any(|n| {
            let said = self.drive.tell(text);
            if !said {
                self.drive.wait(Duration::from_secs(1 << n));
            }
            said
        })
    }
}

/// The folder of an open handle as a path. Were the drive gone, nothing would land in the plain folder behind it.
fn through(root: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", root.as_raw_fd()))
}

/// The files that were set aside in `place`: where each one is, and its path as it was saved.
fn set_aside(place: &Path) -> Vec<(PathBuf, PathBuf)> {
    let batches = fs::read_dir(place).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
    let files = batches.flat_map(|b| files_in(&b).into_iter().map(move |rel| (b.join(&rel), rel)));
    files.filter(|(from, _)| fs::symlink_metadata(from).is_ok_and(|m| !m.is_dir())).collect()
}

/// The paths in the drive of what waits in `places`, until it is uploaded: as it was saved, and as it is called there by now.
pub fn waiting_names(places: &[PathBuf]) -> HashSet<PathBuf> {
    places.iter().flat_map(|p| set_aside(p)).flat_map(|(from, rel)| [was_in(&from), Some(rel)]).flatten().collect()
}

/// How many uploads rclone's cache holds that wait in none of `places` as well.
pub fn only_in_cache(meta_dir: &Path, places: &[PathBuf]) -> usize {
    let aside = waiting_names(places);
    waiting(meta_dir).iter().filter(|rel| !aside.contains(*rel)).count()
}

/// Files that are not in the drive yet: how many, and a folder that holds some of them (None when all are changes in rclone's cache).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotIn {
    pub files: usize,
    pub at: Option<PathBuf>,
}

/// What waits in `places` (each file once, however often it was set aside), `here` more in the drive's `folder` (saved while it was off,
/// or refused by Proton) and `cached` changes in rclone's cache.
pub fn not_in_drive(places: &[PathBuf], folder: &Path, here: usize, cached: usize) -> NotIn {
    let mut names = HashSet::new();
    let aside = places.iter().map(|p| (set_aside(p).into_iter().filter(|(_, rel)| names.insert(rel.clone())).count(), p.as_path()));
    let mut out = NotIn { files: cached, at: None };
    for (n, at) in aside.chain([(here, folder)]).filter(|(n, _)| *n > 0) {
        out.files += n;
        out.at.get_or_insert_with(|| at.to_path_buf());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::slice::from_ref;
    use std::time::UNIX_EPOCH;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("minos-held-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn write_at(p: &Path, text: &str, at: SystemTime) {
        write(p, text);
        File::options().write(true).open(p).unwrap().set_modified(at).unwrap();
    }

    fn read(p: &Path) -> String {
        fs::read_to_string(p).unwrap_or_else(|e| format!("{}: {e}", p.display()))
    }

    /// A cache with `n` waiting uploads in a subfolder and one finished file.
    fn cache(root: &Path, n: usize) -> (PathBuf, PathBuf) {
        let (data, meta) = (root.join("vfs"), root.join("vfsMeta"));
        for i in 0..n {
            let text = format!("file {i}");
            write(&data.join(format!("Docs/f{i}.txt")), &text);
            write(
                &meta.join(format!("Docs/f{i}.txt")),
                &format!(r#"{{"Size":{0},"Rs":[{{"Pos":0,"Size":{0}}}],"Dirty":true}}"#, text.len()),
            );
        }
        write(&data.join("done.txt"), "done");
        write(&meta.join("done.txt"), r#"{"Size":4,"Rs":[{"Pos":0,"Size":4}],"Dirty":false}"#);
        (data, meta)
    }

    /// The one folder of what was parked in `place`.
    fn parked(place: &Path) -> PathBuf {
        let all: Vec<PathBuf> = fs::read_dir(place).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(all.len(), 1, "{all:?}");
        all.into_iter().next().unwrap()
    }

    /// A drive that is an ordinary folder, and rclone's cache with it: the data are the drive's own files, and what is not in the queue
    /// is uploaded. Its clock does not wait: each pause is written down in seconds, and `then` may change something during it.
    struct Fake {
        folder: PathBuf,
        on: Cell<bool>,
        room: Cell<u64>,
        queue: RefCell<Vec<QueueItem>>,
        desktop: Cell<bool>,
        waited: RefCell<Vec<u64>>,
        told: RefCell<Vec<String>>,
        then: Box<dyn Fn(&Fake)>,
        /// What another program does while the first file is copied.
        meanwhile: RefCell<Option<Box<dyn Fn()>>>,
        /// The record of a file that is not in the queue, and the name rclone's cache does not take.
        record: RefCell<&'static str>,
        stuck: RefCell<PathBuf>,
        /// Files that are in the cloud only, as they were put there: rclone's cache has nothing of them.
        cloud: RefCell<Vec<(PathBuf, FileId, SystemTime)>>,
    }

    const CLEAN: &str = r#"{"Dirty":false,"Fingerprint":"1"}"#;

    impl Fake {
        fn new(root: &Path, then: impl Fn(&Fake) + 'static) -> Fake {
            let folder = root.join("drive");
            fs::create_dir_all(&folder).unwrap();
            Fake {
                folder,
                on: Cell::new(true),
                room: Cell::new(u64::MAX),
                queue: Default::default(),
                desktop: Cell::new(true),
                waited: Default::default(),
                told: Default::default(),
                then: Box::new(then),
                meanwhile: Default::default(),
                record: RefCell::new(CLEAN),
                stuck: Default::default(),
                cloud: Default::default(),
            }
        }

        /// Puts a file into the cloud, as another computer does.
        fn in_cloud(&self, rel: &str, text: &str, at: SystemTime) {
            write_at(&self.folder.join(rel), text, at);
            let m = fs::metadata(self.folder.join(rel)).unwrap();
            self.cloud.borrow_mut().push((rel.into(), (m.dev(), m.ino()), at));
        }

        /// Whether `rel` still is as it was put into the cloud.
        fn only_in_cloud(&self, rel: &Path) -> bool {
            let m = fs::metadata(self.folder.join(rel)).ok();
            m.is_some_and(|m| self.cloud.borrow().contains(&(rel.into(), (m.dev(), m.ino()), m.modified().unwrap())))
        }

        /// The files of these names are in rclone's queue, after so many tries.
        fn queued(&self, names: impl IntoIterator<Item = String>, tries: u64) {
            *self.queue.borrow_mut() = names.into_iter().map(|name| QueueItem { id: 1, name, tries, uploading: false }).collect();
        }

        fn read(&self, rel: &str) -> String {
            read(&self.folder.join(rel))
        }
    }

    impl Drive for Fake {
        fn root(&self) -> Option<File> {
            self.on.get().then(|| File::open(&self.folder).unwrap())
        }
        fn room(&self) -> u64 {
            // asked right before a file is copied
            if let Some(change) = self.meanwhile.take() {
                change();
            }
            self.room.get()
        }
        fn cached(&self, rel: &Path) -> [PathBuf; 2] {
            let records = self.folder.with_file_name("records");
            let (data, record) = (self.folder.join(rel), records.join(rel));
            let _ = fs::remove_file(&record);
            if rel != Path::new(HALF) && data.is_file() && !self.only_in_cloud(rel) {
                let queued = self.queue.borrow().iter().any(|i| Path::new(&i.name) == rel);
                write(&record, if queued { r#"{"Dirty":true,"Fingerprint":""}"# } else { *self.record.borrow() });
            }
            if rel == *self.stuck.borrow() || self.only_in_cloud(rel) {
                return [records.join("nothing"), record];
            }
            [data, record]
        }
        fn queue(&self) -> Option<Vec<QueueItem>> {
            Some(self.queue.borrow().clone())
        }
        fn wait(&self, time: Duration) {
            self.waited.borrow_mut().push(time.as_secs());
            assert!(self.waited.borrow().len() < 100, "goes on for ever: {:?}", self.told.borrow());
            (self.then)(self);
        }
        fn tell(&self, text: &str) -> bool {
            if self.desktop.get() {
                self.told.borrow_mut().push(text.to_string());
            }
            self.desktop.get()
        }
    }

    #[test]
    fn a_few_waiting_uploads_are_left_alone() {
        let root = tmp("few");
        let (data, meta) = cache(&root, 3);
        assert_eq!(waiting_count(&meta), 3);
        assert_eq!(park(&data, &meta, &[root.join("place")], 5).unwrap(), 0);
        assert!(data.join("Docs/f0.txt").is_file() && meta.join("Docs/f0.txt").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_crowd_is_parked_and_the_finished_files_stay() {
        let root = tmp("crowd");
        let (data, meta) = cache(&root, 8);
        let place = root.join("place");
        assert_eq!(park(&data, &meta, from_ref(&place), 5).unwrap(), 8);
        assert_eq!(waiting_count(&meta), 0);
        assert!(!data.join("Docs/f3.txt").exists());
        assert_eq!(read(&parked(&place).join("Docs/f3.txt")), "file 3");
        // a finished upload is a cache entry for reading, not something to set aside
        assert!(data.join("done.txt").is_file() && meta.join("done.txt").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_with_missing_parts_stays_with_rclone() {
        let root = tmp("parts");
        let (data, meta) = cache(&root, 5);
        // rclone has fetched and changed only a part of these: the rest of the file is zeros here
        for (i, record) in [
            (1, r#"{"Size":6,"Rs":[{"Pos":0,"Size":2}],"Dirty":true}"#),
            (2, r#"{"Size":6,"Rs":[{"Pos":0,"Size":2},{"Pos":3,"Size":3}],"Dirty":true}"#),
            (3, r#"{"Size":6,"Rs":null,"Dirty":true}"#),
            // a record that is behind the file, from a crash
            (4, r#"{"Size":4,"Rs":[{"Pos":0,"Size":4}],"Dirty":true}"#),
        ] {
            write(&meta.join(format!("Docs/f{i}.txt")), record);
        }
        // an empty file has no parts and misses none
        write(&data.join("Docs/empty"), "");
        write(&meta.join("Docs/empty"), r#"{"Size":0,"Rs":null,"Dirty":true}"#);
        let place = root.join("place");
        assert_eq!(park(&data, &meta, from_ref(&place), 0).unwrap(), 2);
        assert_eq!(
            files_in(&parked(&place)),
            [PathBuf::from("Docs/empty"), "Docs/f0.txt".into()],
            "the others would put zeros over the good copy"
        );
        for i in 1..5 {
            assert!(data.join(format!("Docs/f{i}.txt")).is_file() && meta.join(format!("Docs/f{i}.txt")).is_file(), "f{i}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn one_upload_that_cannot_be_parked_does_not_keep_the_others() {
        let root = tmp("parkfail");
        let (data, meta) = cache(&root, 3);
        write(&data.join("A/locked.txt"), "locked");
        write(&meta.join("A/locked.txt"), r#"{"Size":6,"Rs":[{"Pos":0,"Size":6}],"Dirty":true}"#);
        // nothing can be taken out of the first one's folder (but by root)
        let mode = |m| fs::set_permissions(data.join("A"), std::os::unix::fs::PermissionsExt::from_mode(m)).unwrap();
        mode(0o555);
        let place = root.join("place");
        let _ = park(&data, &meta, from_ref(&place), 0);
        mode(0o755);
        assert_eq!((0..3).filter(|i| parked(&place).join(format!("Docs/f{i}.txt")).is_file()).count(), 3);
        assert_eq!(data.join("A/locked.txt").is_file(), meta.join("A/locked.txt").is_file(), "it stays with its record");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_second_crowd_in_the_same_minute_does_not_replace_the_first() {
        let root = tmp("twice");
        let place = root.join("place");
        for text in ["first.", "second"] {
            let (data, meta) = cache(&root, 1);
            write(&data.join("Docs/f0.txt"), text);
            assert_eq!(park(&data, &meta, from_ref(&place), 0).unwrap(), 1);
        }
        let mut all: Vec<String> = files_in(&place).iter().map(|f| read(&place.join(f))).collect();
        all.sort();
        assert_eq!(all, ["first.", "second"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parked_files_return_through_the_mount_in_batches_and_nothing_is_lost() {
        let root = tmp("resume");
        let (data, meta) = cache(&root, 45);
        let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
        park(&data, &meta, from_ref(&place), 0).unwrap();
        bring_in(from_ref(&place), &d);
        for i in 0..45 {
            assert_eq!(d.read(&format!("Docs/f{i}.txt")), format!("file {i}"));
        }
        assert!(d.waited.borrow().is_empty(), "no pause while they are uploaded as fast as they come");
        assert!(!place.exists(), "nothing waits, nothing stays");
        assert!(d.told.borrow().is_empty(), "nothing to say when all went well");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_newer_file_in_the_mount_is_kept_and_the_parked_one_becomes_a_conflict_copy() {
        let root = tmp("conflict");
        let (data, meta) = cache(&root, 3);
        let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
        let parked_at = UNIX_EPOCH + Duration::from_secs(1_791_638_519); // 2026-10-10 13:21 UTC
        for i in 0..3 {
            write_at(&data.join(format!("Docs/f{i}.txt")), &format!("file {i}"), parked_at);
        }
        park(&data, &meta, from_ref(&place), 0).unwrap();
        // f0 was edited in the mount after it was parked; f1 is an older copy in the cloud; f2 is not on the drive
        write_at(&d.folder.join("Docs/f0.txt"), "edited later", parked_at + Duration::from_secs(60));
        d.in_cloud("Docs/f1.txt", "older", parked_at - Duration::from_secs(60));
        // a conflict copy of the same time is already there: the next one gets a number
        write(&d.folder.join("Docs/f0 (conflict from 2026-10-10 13.21).txt"), "earlier conflict");

        bring_in(from_ref(&place), &d);
        assert_eq!(d.read("Docs/f0.txt"), "edited later", "the newer edit stays");
        assert_eq!(d.read("Docs/f0 (conflict from 2026-10-10 13.21) (2).txt"), "file 0");
        assert_eq!(d.read("Docs/f1.txt"), "file 1", "an older copy is replaced");
        assert_eq!(d.read("Docs/f2.txt"), "file 2");
        assert_eq!(fs::metadata(d.folder.join("Docs/f2.txt")).unwrap().modified().unwrap(), parked_at, "with its own time");
        assert_eq!(*d.told.borrow(), ["1 file got \"conflict\" in the name: the drive had something else of that name."]);
        assert!(!place.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_saved_file_never_takes_the_place_of_another() {
        let root = tmp("saved");
        let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
        let day = |n: u64| UNIX_EPOCH + Duration::from_secs(n * 86_400);
        // saved twice while the drive was off, over two starts; the drive has an older file of that name, and one that is the same
        write_at(&place.join("saved 2026-12-20 10-00/a.txt"), "first", day(10));
        write_at(&place.join("saved 2026-12-21 10-00/a.txt"), "second", day(11));
        write_at(&place.join("saved 2026-12-21 10-00/same.txt"), "same", day(11));
        write_at(&d.folder.join("a.txt"), "the drive's", day(5));
        write_at(&d.folder.join("same.txt"), "same", day(5));
        fs::create_dir_all(d.folder.join("folder.txt")).unwrap();
        write_at(&place.join("saved 2026-12-21 10-00/folder.txt"), "a folder there", day(11));
        bring_in(from_ref(&place), &d);
        assert_eq!(d.read("a.txt"), "the drive's", "even an older one");
        assert_eq!(d.read("a (conflict from 1970-01-12 00.00).txt"), "second");
        assert_eq!(d.read("a (conflict from 1970-01-11 00.00).txt"), "first");
        assert_eq!(d.read("folder (conflict from 1970-01-12 00.00).txt"), "a folder there");
        assert_eq!(files_in(&d.folder).len(), 6, "the same file is not there twice: {:?}", files_in(&d.folder));
        let told = "4 files are in the drive now. You saved them while it was off. \
                    3 files got \"conflict\" in the name: the drive had something else of that name.";
        assert_eq!(*d.told.borrow(), [told]);
        // a run that was cut off before it removed the file here: the next one finds it done
        write_at(&place.join("saved 2026-12-21 10-00/a.txt"), "second", day(11));
        bring_in(from_ref(&place), &d);
        assert_eq!(files_in(&d.folder).len(), 6, "{:?}", files_in(&d.folder));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_comes_into_the_drive_during_the_copy_is_not_replaced() {
        let root = tmp("meanwhile");
        let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
        let there = d.folder.join("a.txt");
        *d.meanwhile.borrow_mut() = Some(Box::new(move || write(&there, "came meanwhile")));
        write_at(&place.join("saved 2026-12-20 10-00/a.txt"), "saved", UNIX_EPOCH);
        bring_in(from_ref(&place), &d);
        assert_eq!((d.read("a.txt"), d.read("a (conflict from 1970-01-01 00.00).txt")), ("came meanwhile".into(), "saved".into()));
        let _ = fs::remove_dir_all(&root);
    }

    /// Saves a file as most programs do: a new one, renamed over the old one.
    fn save(p: &Path, text: &str) {
        write(&p.with_extension("new"), text);
        fs::rename(p.with_extension("new"), p).unwrap();
    }

    #[test]
    fn a_file_that_changes_during_the_copy_is_copied_again() {
        for how in [write, save] {
            let root = tmp("changes");
            let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
            let a = place.join("saved 2026-12-20 10-00/a.txt");
            write(&a, "first");
            *d.meanwhile.borrow_mut() = Some(Box::new(move || how(&a, "changed later")));
            bring_in(from_ref(&place), &d);
            assert_eq!((d.read("a.txt"), files_in(&d.folder).len()), ("changed later".into(), 1));
            assert_eq!(
                *d.told.borrow(),
                [
                    format!(
                        "1 file could not go in (changed meanwhile). It is kept in {} and tried again while the drive is on.",
                        place.display()
                    ),
                    "a.txt is in the drive now. You saved it while the drive was off.".into()
                ]
            );
            assert!(!place.exists());
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_file_that_is_saved_again_while_it_is_uploaded_goes_in_again_under_its_name() {
        for how in [write, save] {
            let root = tmp("resaved");
            let place = root.join("place");
            let a = place.join("saved 2026-12-20 10-00/a.txt");
            write_at(&a, "first", UNIX_EPOCH);
            write(&place.join("saved 2026-12-20 10-00/b.txt"), "b");
            let d = Fake::new(&root, move |d| match d.waited.borrow().len() {
                1 => how(&a, "saved again"),
                2 => d.queued([], 0),
                _ => {}
            });
            d.queued(["a.txt".into(), "b.txt".into()], 0);
            bring_in(from_ref(&place), &d);
            assert_eq!((d.read("a.txt"), d.read("b.txt"), files_in(&d.folder).len()), ("saved again".into(), "b".into(), 2));
            assert!(!place.exists());
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_file_that_is_saved_while_it_is_compared_is_kept() {
        let root = tmp("compared");
        let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
        let a = place.join("saved 2026-12-20 10-00/a.txt");
        write(&a, "the same");
        write(&d.folder.join("a.txt"), "the same");
        let mut run = Run::new(from_ref(&place), &d);
        let item = run.todo.pop_front().unwrap();
        let going = run.put(&d.folder, &item).unwrap().unwrap();
        save(&a, "THE NEWEST");
        run.going.insert(a.clone(), going);
        assert_eq!(run.settle(), Some(false));
        assert_eq!((read(&a), run.left.len()), ("THE NEWEST".into(), 1));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_is_deleted_only_as_the_one_that_was_copied() {
        let root = tmp("remove");
        let item = |rel: &str| {
            let base = root.join("place/saved 2026-12-20 10-00");
            Item { from: base.join(rel), base, rel: rel.into(), upload: false, len: 0 }
        };
        let a = item("Docs/a.txt");
        write(&a.from, "first");
        let seen = open_waiting(&a).unwrap().1;
        // a program has it open for writing
        let program = File::options().append(true).open(&a.from).unwrap();
        assert_eq!(remove(&a, &seen).unwrap_err().to_string(), "still open in a program");
        drop(program);
        // the same size and time, but another file
        fs::rename(&a.from, root.join("first")).unwrap();
        write_at(&a.from, "other", seen.at);
        assert_eq!(remove(&a, &seen).unwrap_err().to_string(), "changed meanwhile");
        assert_eq!((read(&a.from), files_in(&root.join("place")).len()), ("other".into(), 1), "back under its name");
        fs::rename(root.join("first"), &a.from).unwrap();
        remove(&a, &seen).unwrap();
        assert_eq!(files_in(&root.join("place")).len(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_moves_to_another_disk_goes_whole_or_stays() {
        let (root, shm) = (tmp("disks"), PathBuf::from(format!("/dev/shm/minos-held-{}", std::process::id())));
        if fs::create_dir_all(&shm).is_err() || fs::metadata(&shm).unwrap().dev() == fs::metadata(&root).unwrap().dev() {
            let _ = (fs::remove_dir(&root), fs::remove_dir(&shm));
            return eprintln!("skipped: no second disk");
        }
        let (from, to) = (shm.join("a.txt"), root.join("Docs/a.txt"));
        write_at(&from, "whole", UNIX_EPOCH);
        let program = File::options().append(true).open(&from).unwrap();
        assert_eq!(move_file(&from, &to).map_err(|e| e.to_string()), Err("still open in a program".into()));
        assert_eq!((read(&from), files_in(&root)), ("whole".into(), vec!["Docs".into()]));
        drop(program);
        move_file(&from, &to).unwrap();
        assert_eq!((read(&to), fs::metadata(&to).unwrap().modified().unwrap(), from.exists()), ("whole".into(), UNIX_EPOCH, false));
        assert_eq!(files_in(&root), [PathBuf::from("Docs/a.txt")]);
        let _ = (fs::remove_dir_all(&root), fs::remove_dir_all(&shm));
    }

    #[test]
    fn a_folder_that_became_a_link_leads_nowhere() {
        let root = tmp("swapped");
        let (place, d, docs) = (root.join("place"), Fake::new(&root, |_| {}), root.join("Documents"));
        write(&docs.join("two.txt"), "a private file of another folder");
        let base = place.join("saved 2026-12-20 10-00");
        write(&base.join("a.txt"), "a");
        write(&base.join("z/two.txt"), "two");
        let (z, to) = (base.join("z"), docs.clone());
        *d.meanwhile.borrow_mut() = Some(Box::new(move || {
            fs::remove_dir_all(&z).unwrap();
            std::os::unix::fs::symlink(&to, &z).unwrap();
        }));
        bring_in(from_ref(&place), &d);
        assert_eq!(read(&docs.join("two.txt")), "a private file of another folder", "neither moved nor deleted");
        assert_eq!(files_in(&d.folder), [PathBuf::from("a.txt")], "nor uploaded");
        assert!(d.told.borrow()[0].contains("1 file could not go in (it is a link to somewhere else)"), "{:?}", d.told.borrow());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_second_run_waits_for_the_first() {
        let root = tmp("lock");
        let place = root.join("place");
        write(&place.join("saved 2026-12-20 10-00/a.txt"), "a");
        let first = File::open(&place).unwrap();
        first.lock().unwrap();
        let (r, p) = (root.clone(), place.clone());
        let second = std::thread::spawn(move || bring_in(&[p], &Fake::new(&r, |_| {})));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!root.join("drive/a.txt").exists());
        drop(first);
        second.join().unwrap();
        assert_eq!((read(&root.join("drive/a.txt")), place.exists()), ("a".into(), false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_fails_does_not_stop_the_others_and_is_tried_again() {
        let root = tmp("others");
        let place = root.join("place");
        let d = Fake::new(&root, |d| {
            // the file in the way is gone after the third pause
            if d.waited.borrow().len() == 3 {
                fs::remove_file(d.folder.join("Docs/a")).unwrap();
            }
        });
        // the drive has a file where the folder of the first one goes
        write(&d.folder.join("Docs/a"), "a file");
        write(&place.join("uploads 2026-12-20 10-00/Docs/a/x.txt"), "x");
        write(&place.join("uploads 2026-12-20 10-00/Docs/b.txt"), "b");
        // a copy from another disk that was cut off is no file of anybody
        write(&place.join("uploads 2026-12-20 10-00/Docs").join(HALF), "half of ");
        std::os::unix::fs::symlink("/etc/hostname", place.join("uploads 2026-12-20 10-00/Docs/link")).unwrap();
        bring_in(from_ref(&place), &d);
        assert_eq!((d.read("Docs/b.txt"), d.read("Docs/a/x.txt")), ("b".into(), "x".into()));
        assert_eq!(files_in(&d.folder), [PathBuf::from("Docs/a/x.txt"), "Docs/b.txt".into()]);
        assert_eq!(*d.waited.borrow(), [30, 60, 120], "longer and longer pauses, and none for a link, which can never go in");
        let told = d.told.borrow().clone();
        assert_eq!(told.len(), 1, "an upload that went in later is no news: {told:?}");
        assert!(told[0].starts_with("2 files could not go in ("), "{told:?}");
        assert!(told[0].contains("links cannot be kept there"), "{told:?}");
        assert!(told[0].ends_with(&format!("They are kept in {} and tried again while the drive is on.", place.display())), "{told:?}");
        assert!(place.join("uploads 2026-12-20 10-00/Docs/link").is_symlink());
        // the next start says it only when more is left than was told
        bring_in(from_ref(&place), &d);
        assert_eq!(d.told.borrow().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_pauses_grow_to_half_an_hour() {
        let root = tmp("pauses");
        let place = root.join("place");
        let d = Fake::new(&root, |d| d.on.set(d.waited.borrow().len() < 10));
        write(&d.folder.join("a"), "a file");
        write(&place.join("saved 2026-12-20 10-00/a/x.txt"), "x");
        bring_in(from_ref(&place), &d);
        assert_eq!(*d.waited.borrow(), [30, 60, 120, 240, 480, 960, 1800, 1800, 1800, 1800]);
        assert_eq!(read(&place.join("saved 2026-12-20 10-00/a/x.txt")), "x", "waits for the next start");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_full_disk_holds_up_only_what_does_not_fit() {
        let root = tmp("full");
        let place = root.join("place");
        let d = Fake::new(&root, |d| d.room.set(u64::MAX));
        d.room.set(KEEP_FREE + 10);
        write(&place.join("saved 2026-12-20 10-00/big"), "more than ten bytes");
        write(&place.join("saved 2026-12-20 10-00/small"), "small");
        bring_in(from_ref(&place), &d);
        let told = d.told.borrow().clone();
        assert!(told[0].starts_with("small is in the drive now. You saved it while the drive was off. 1 file could not go in"), "{told:?}");
        assert!(told[0].contains("(not enough free space on this computer)"), "{told:?}");
        assert_eq!(d.read("big"), "more than ten bytes", "once there is room");
        assert_eq!(told[1..], ["big is in the drive now. You saved it while the drive was off."]);
        assert_eq!((d.waited.borrow().len(), place.exists()), (1, false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_a_program_still_writes_waits_until_it_is_closed() {
        use std::io::Write;
        let root = tmp("open");
        let (place, folder) = (root.join("place"), root.join("ProtonDrive"));
        write(&folder.join("Downloads/film.part"), "the first half");
        let program = File::options().append(true).open(folder.join("Downloads/film.part")).unwrap();
        // the folder is taken while the program writes: it goes on writing the same file
        assert!(take_folder(&folder, from_ref(&place)).unwrap());
        let program = RefCell::new(Some(program));
        let d = Fake::new(&root, move |_| {
            if let Some(mut f) = program.borrow_mut().take() {
                f.write_all(b" and the second").unwrap();
            }
        });
        bring_in(from_ref(&place), &d);
        assert_eq!(d.read("Downloads/film.part"), "the first half and the second");
        assert!(
            d.told.borrow()[0].starts_with("1 file could not go in (still open in a program). It is kept in "),
            "{:?}",
            d.told.borrow()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_drive_that_goes_away_half_way_leaves_the_rest_and_the_next_run_tells_all() {
        let root = tmp("away");
        let place = root.join("place");
        let d = Fake::new(&root, |d| d.on.set(d.waited.borrow().len() < 2));
        for i in 0..30 {
            write(&place.join(format!("saved 2026-12-20 10-00/f{i:02}")), &format!("file {i}"));
        }
        // cut off by an earlier run while it was copied: never taken for the file
        write(&d.folder.join(HALF), "fil");
        d.queued((10..30).map(|i| format!("f{i:02}")), 0);
        bring_in(from_ref(&place), &d);
        assert_eq!((files_in(&d.folder).len(), count(&place)), (30, 21), "what is not uploaded yet waits here as well, with the tally");
        assert!(d.told.borrow().is_empty(), "not half of it");
        // the next start: what rclone still has to upload is not copied again
        d.on.set(true);
        d.waited.borrow_mut().clear();
        let before = fs::metadata(d.folder.join("f29")).unwrap().ino();
        d.queued([], 0);
        bring_in(from_ref(&place), &d);
        assert_eq!(fs::metadata(d.folder.join("f29")).unwrap().ino(), before);
        assert_eq!(*d.told.borrow(), ["30 files are in the drive now. You saved them while it was off."]);
        assert_eq!(files_in(&d.folder).len(), 30);
        assert!(!place.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn it_is_told_once_there_is_a_desktop() {
        let root = tmp("desktop");
        let place = root.join("place");
        let d = Fake::new(&root, |d| d.desktop.set(d.waited.borrow().len() == 3 || d.waited.borrow().len() > 20));
        d.desktop.set(false);
        write(&place.join("saved 2026-12-20 10-00/a.txt"), "a");
        bring_in(from_ref(&place), &d);
        assert_eq!(*d.waited.borrow(), [1, 2, 4]);
        assert_eq!(*d.told.borrow(), ["a.txt is in the drive now. You saved it while the drive was off."]);
        // none at all: the next start tells it
        d.desktop.set(false);
        write(&place.join("saved 2026-12-20 10-00/b.txt"), "b");
        bring_in(from_ref(&place), &d);
        assert_eq!((d.read("b.txt"), d.told.borrow().len()), ("b".into(), 1));
        d.desktop.set(true);
        bring_in(from_ref(&place), &d);
        assert_eq!(d.told.borrow()[1], "b.txt is in the drive now. You saved it while the drive was off.");
        assert!(!place.exists());
        let _ = fs::remove_dir_all(&root);
    }

    /// YGG-330's own case. Whoever empties ~/.cache takes the drive's copies of them.
    #[test]
    fn what_the_cloud_refuses_stays_in_the_waiting_place() {
        let root = tmp("refused");
        let place = root.join("place");
        let name = |i: i32| format!("f{i:03}");
        let d = Fake::new(&root, move |d| {
            let looks = d.waited.borrow().len();
            if looks == 8 {
                let there = files_in(&d.folder).len();
                assert!((BATCH..BATCH + 8).contains(&there), "not the whole crowd lies in rclone's cache as well: {there}");
                assert_eq!(files_in(&d.folder.with_file_name("place/uploads 2026-12-20 10-00")).len(), 120);
                d.queued([], 0);
            }
        });
        d.queued((0..120).map(name), 1);
        for i in 0..120 {
            write(&place.join(format!("uploads 2026-12-20 10-00/{}", name(i))), &format!("file {i}"));
        }
        bring_in(from_ref(&place), &d);
        assert_eq!((files_in(&d.folder).len(), place.exists()), (120, false), "all of them once the cloud takes them");
        let kept = place.display();
        assert_eq!(
            *d.told.borrow(),
            [
                format!("120 files are being uploaded to the drive. Until that is done they are kept in {kept}."),
                format!("120 files could not be uploaded yet. They are kept in {kept} and tried again."),
            ]
        );
        assert_eq!(d.waited.borrow()[..8], [6, 12, 24, 48, 96, 192, 384, 768], "longer and longer pauses");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_is_called_in_the_drive_before_it_is_uploaded() {
        let root = tmp("words");
        let place = root.join("place");
        let d = Fake::new(&root, |d| {
            if d.waited.borrow().len() == 5 {
                assert_eq!(read(&d.folder.with_file_name("place/saved 2026-12-20 10-00/a.txt")), "a", "it waits until then");
                d.queued([], 0);
            }
        });
        d.queued(["a.txt".into()], 0);
        write(&place.join("saved 2026-12-20 10-00/a.txt"), "a");
        bring_in(from_ref(&place), &d);
        assert_eq!(*d.waited.borrow(), [6, 12, 24, 30, 30], "a look every half a minute while something moves");
        assert_eq!(
            *d.told.borrow(),
            [
                format!("1 file is being uploaded to the drive. Until that is done it is kept in {}.", place.display()),
                "a.txt is in the drive now. You saved it while the drive was off.".into()
            ]
        );
        assert!(!place.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_upload_that_got_lost_goes_in_again() {
        let root = tmp("lost");
        let place = root.join("place");
        let d = Fake::new(&root, |d| *d.record.borrow_mut() = CLEAN);
        // rclone drops an upload whose data are gone from its cache: no longer to do, and never done
        *d.record.borrow_mut() = r#"{"Dirty":false,"Fingerprint":""}"#;
        let a = place.join("saved 2026-12-20 10-00/a.txt");
        write(&a, "a");
        let kept = a.clone();
        *d.meanwhile.borrow_mut() = Some(Box::new(move || assert!(kept.is_file())));
        bring_in(from_ref(&place), &d);
        assert_eq!((d.read("a.txt"), d.waited.borrow().len(), place.exists()), ("a".into(), 1, false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_name_that_rclones_cache_does_not_take_keeps_the_file() {
        let root = tmp("stuck");
        let (place, d) = (root.join("place"), Fake::new(&root, |d| d.on.set(false)));
        *d.stuck.borrow_mut() = "a.txt".into();
        write(&place.join("saved 2026-12-20 10-00/a.txt"), "a");
        write(&place.join("saved 2026-12-20 10-00/b.txt"), "b");
        // a folder that is gone from the drive, and still in the cache
        fs::create_dir_all(root.join("records/Notes/Old")).unwrap();
        write_at(&place.join("saved 2026-12-20 10-00/Notes"), "notes", UNIX_EPOCH);
        bring_in(from_ref(&place), &d);
        assert_eq!(read(&place.join("saved 2026-12-20 10-00/a.txt")), "a");
        assert_eq!((d.read("b.txt"), d.read("Notes (conflict from 1970-01-01 00.00)")), ("b".into(), "notes".into()));
        let told = "2 files are in the drive now. You saved them while it was off. 1 file got \"conflict\" in the name: \
                    the drive had something else of that name. 1 file could not go in (rclone did not take it). ";
        assert!(d.told.borrow()[0].starts_with(told), "{:?}", d.told.borrow());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_upload_does_not_replace_another_one_that_is_on_its_way() {
        let root = tmp("two");
        let place = root.join("place");
        let d = Fake::new(&root, |d| d.queued([], 0));
        d.queued(["a.txt".into()], 0);
        let day = |n: u64| UNIX_EPOCH + Duration::from_secs(n * 86_400);
        // set aside first, though its own time is later
        write_at(&place.join("uploads 2026-12-20 10-00/a.txt"), "set aside first", day(11));
        write_at(&place.join("uploads 2026-12-21 10-00/a.txt"), "set aside last", day(10));
        bring_in(from_ref(&place), &d);
        assert_eq!(d.read("a.txt"), "set aside last");
        assert_eq!(d.read("a (conflict from 1970-01-12 00.00).txt"), "set aside first");
        assert!(!place.exists());
        let _ = fs::remove_dir_all(&root);
    }

    fn day(n: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(n * 86_400)
    }

    /// A change rclone has not uploaded yet, as its cache keeps it. `fingerprint`: the file of the cloud it was made to.
    fn dirty(root: &Path, rel: &str, text: &str, at: SystemTime, fingerprint: &str) {
        write_at(&root.join("vfs").join(rel), text, at);
        let (len, parts) = (text.len(), format!(r#"[{{"Pos":0,"Size":{}}}]"#, text.len()));
        write(&root.join("vfsMeta").join(rel), &format!(r#"{{"Size":{len},"Rs":{parts},"Fingerprint":"{fingerprint}","Dirty":true}}"#));
    }

    /// `minos-cloud park-uploads` before a start of the drive, with room for `limit` uploads in rclone's cache.
    fn park_all(root: &Path, limit: usize) -> usize {
        park(&root.join("vfs"), &root.join("vfsMeta"), &[root.join("place")], limit).unwrap()
    }

    /// The drive went off and is started again. What is in its queue is in rclone's cache, and `park` looks at it: what that takes from
    /// there is in the drive no more. Returns how many files were set aside.
    fn start_again(root: &Path, d: &Fake, limit: usize) -> usize {
        for i in d.queue.borrow().iter().filter(|i| d.folder.join(&i.name).is_file()) {
            let file = d.folder.join(&i.name);
            dirty(root, &i.name, &read(&file), fs::metadata(&file).unwrap().modified().unwrap(), "");
        }
        let n = park_all(root, limit);
        for i in d.queue.borrow().iter().filter(|i| !root.join("vfsMeta").join(&i.name).exists()) {
            let _ = fs::remove_file(d.folder.join(&i.name));
        }
        let _ = (fs::remove_dir_all(root.join("vfs")), fs::remove_dir_all(root.join("vfsMeta")));
        d.on.set(true);
        d.waited.borrow_mut().clear();
        n
    }

    /// What waits, but the note of what is to be told.
    fn waiting_texts(root: &Path) -> Vec<String> {
        let place = root.join("place");
        let mut all: Vec<String> = files_in(&place).iter().filter(|f| !f.ends_with(TALLY)).map(|f| read(&place.join(f))).collect();
        all.sort();
        all
    }

    /// Finding 1 of the join. Minos's own copies, `cp -p` and restored backups keep an old time: it says nothing about who came last.
    #[test]
    fn an_upload_that_was_in_the_drive_never_replaces_what_is_there_now() {
        // another version, and the very one the upload replaced
        for (n, (text, at)) in [("the version I went back to", day(5)), ("old", day(4))].into_iter().enumerate() {
            // the same run, and the next start
            for off in [false, true] {
                let root = tmp(&format!("wentback{n}{off}"));
                let place = root.join("place");
                let d = Fake::new(&root, move |d| match d.waited.borrow().len() {
                    1 => {
                        assert_eq!(d.read("a.txt"), "version 1", "it took the place of the file it was made from");
                        write_at(&d.folder.join("a.txt"), text, at);
                        d.on.set(!off);
                    }
                    2 => d.queued([], 0),
                    _ => {}
                });
                d.in_cloud("a.txt", "old", day(4));
                d.queued(["a.txt".into()], 0);
                dirty(&root, "a.txt", "version 1", day(20), "");
                assert_eq!(park_all(&root, 0), 1);
                bring_in(from_ref(&place), &d);
                if off {
                    d.on.set(true);
                    bring_in(from_ref(&place), &d);
                }
                assert_eq!(d.read("a.txt"), text, "the last save stays, {off}");
                assert_eq!(d.read("a (conflict from 1970-01-21 00.00).txt"), "version 1");
                assert_eq!(*d.told.borrow(), ["1 file got \"conflict\" in the name: the drive had something else of that name."]);
                assert!(!place.exists());
                let _ = fs::remove_dir_all(&root);
            }
        }
    }

    #[test]
    fn only_the_newest_of_two_uploads_replaces_the_drives_file() {
        let root = tmp("newest");
        let (place, d) = (root.join("place"), Fake::new(&root, |d| d.room.set(u64::MAX)));
        // the older one does not fit until the newer one is uploaded
        d.room.set(KEEP_FREE + 10);
        d.in_cloud("a.txt", "old", day(4));
        dirty(&root, "a.txt", "never in the drive", day(20), "");
        assert_eq!(park_all(&root, 0), 1);
        // saved later, though its own time is earlier. Whoever saved it did not see the other one: that is no older version of it
        dirty(&root, "a.txt", "saved last", day(10), "");
        assert_eq!(park_all(&root, 0), 1);
        assert_eq!(waiting_texts(&root), ["never in the drive", "saved last"]);
        bring_in(from_ref(&place), &d);
        assert_eq!(d.read("a.txt"), "saved last");
        assert_eq!((d.read("a (conflict from 1970-01-21 00.00).txt"), place.exists()), ("never in the drive".into(), false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn what_comes_into_the_drive_while_an_upload_waits_is_not_replaced() {
        let root = tmp("whilewaiting");
        let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
        for name in ["a.txt", "b.txt"] {
            d.in_cloud(name, "old", day(4));
            dirty(&root, name, &format!("new {name}"), day(20), "");
        }
        park_all(&root, 0);
        // b.txt waits for its turn while a.txt is copied
        let b = d.folder.join("b.txt");
        *d.meanwhile.borrow_mut() = Some(Box::new(move || write_at(&b, "went back", day(5))));
        bring_in(from_ref(&place), &d);
        assert_eq!((d.read("a.txt"), d.read("b.txt")), ("new a.txt".into(), "went back".into()));
        assert_eq!(d.read("b (conflict from 1970-01-21 00.00).txt"), "new b.txt");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_upload_replaces_the_file_it_was_made_from_and_no_other() {
        // at the first start, and after one at which the cloud refused every upload
        for refused in [false, true] {
            let root = tmp(&format!("madefrom{refused}"));
            let (place, d) = (root.join("place"), Fake::new(&root, |d| d.on.set(false)));
            let made_from = |d: &Fake| {
                for name in ["a.txt", "b.txt", "c.txt"] {
                    d.in_cloud(name, "from day 19", day(19) + Duration::from_millis(500));
                }
            };
            // rclone knows what was in the cloud when a file was changed, but not of c.txt, which was renamed over the old one
            made_from(&d);
            dirty(&root, "a.txt", "went back", day(5), "11,1970-01-20 00:00:00.5 +0000 UTC,abcdef");
            dirty(&root, "b.txt", "mine", day(20), "11,1970-01-20 00:00:00.5 +0000 UTC,abcdef");
            dirty(&root, "c.txt", "mine too", day(20), "");
            park_all(&root, 0);
            if refused {
                d.queued(["a.txt", "b.txt", "c.txt"].map(String::from), 1);
                bring_in(from_ref(&place), &d);
                assert_eq!((d.read("a.txt"), d.read("c.txt")), ("went back".into(), "mine too".into()));
                // saved again in the drive, renamed over the one that went in
                write_at(&d.folder.join("c.txt"), "mine again", day(21));
                assert_eq!(start_again(&root, &d, 50), 0);
                d.queued([], 0);
                made_from(&d);
            }
            // b.txt is another computer's by now, with an old time
            d.in_cloud("b.txt", "another one", day(3));
            bring_in(from_ref(&place), &d);
            assert_eq!((d.read("a.txt"), d.read("b.txt")), ("went back".into(), "another one".into()), "{refused}");
            assert_eq!(d.read("c.txt"), if refused { "mine again" } else { "mine too" });
            assert_eq!((d.read("b (conflict from 1970-01-21 00.00).txt"), count(&d.folder)), ("mine".into(), 4));
            let _ = fs::remove_dir_all(&root);
        }
    }

    /// Finding 4 of the join: the cloud refuses every upload, and the computer is started again and again.
    #[test]
    fn what_waits_already_is_not_set_aside_again_nor_told_again() {
        let root = tmp("again");
        let (place, d) = (root.join("place"), Fake::new(&root, |d| d.on.set(d.waited.borrow().len() < 8)));
        let name = |i: usize| format!("Docs/f{i:02}.txt");
        for i in 0..60 {
            dirty(&root, &name(i), &format!("file {i:02}"), day(20), "");
        }
        d.queued((0..60).map(name), 1);
        assert_eq!(park_all(&root, 50), 60);
        bring_in(from_ref(&place), &d);
        let kept = place.display();
        let told = [
            format!("60 files are being uploaded to the drive. Until that is done they are kept in {kept}."),
            format!("60 files could not be uploaded yet. They are kept in {kept} and tried again."),
        ];
        assert_eq!(*d.told.borrow(), told);
        for start in 2..5 {
            assert_eq!((start_again(&root, &d, 50), waiting_texts(&root).len()), (0, 60), "start {start}");
            assert_eq!(count(&d.folder), 0, "rclone has none of them to look up");
            bring_in(from_ref(&place), &d);
            assert_eq!(d.told.borrow().len(), 2, "start {start}: the same files are no news");
        }
        let known = note(&parked_file(&place, "f02.txt")).unwrap();
        assert_eq!(known.over, Some(vec!["7,1970-01-21 00:00:00".into()]), "itself, once");
        // saved again in the drive: the older ones, which were there, make way
        write_at(&d.folder.join("Docs/f00.txt"), "version 2 of it", day(21));
        write_at(&d.folder.join("Docs/f01.txt"), "went back", day(5));
        for i in 60..65 {
            dirty(&root, &name(i), &format!("file {i:02}"), day(20), "");
        }
        assert_eq!((start_again(&root, &d, 50), waiting_texts(&root).len()), (5, 65));
        let all = waiting_texts(&root);
        assert!(all.contains(&"version 2 of it".into()) && all.contains(&"went back".into()), "{all:?}");
        assert!(!all.contains(&"file 00".into()) && !all.contains(&"file 01".into()), "{all:?}");
        bring_in(from_ref(&place), &d);
        assert_eq!(d.told.borrow()[2], told[0].replace("60", "65"), "five more are");
        // the cloud takes them
        start_again(&root, &d, 50);
        d.queued([], 0);
        bring_in(from_ref(&place), &d);
        assert_eq!((files_in(&d.folder).len(), place.exists()), (65, false), "no copy of an older save: {:?}", files_in(&d.folder));
        assert_eq!((d.read("Docs/f00.txt"), d.read("Docs/f01.txt")), ("version 2 of it".into(), "went back".into()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_few_that_are_slow_are_told_at_one_start_only() {
        let root = tmp("slow");
        let (place, d) = (root.join("place"), Fake::new(&root, |d| d.on.set(d.waited.borrow().len() < 5)));
        dirty(&root, "a.txt", "a", day(20), "");
        d.queued(["a.txt".into()], 0);
        park_all(&root, 0);
        for _ in 0..3 {
            bring_in(from_ref(&place), &d);
            start_again(&root, &d, 50);
        }
        let told = format!("1 file is being uploaded to the drive. Until that is done it is kept in {}.", place.display());
        assert_eq!(*d.told.borrow(), [told]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_older_save_goes_only_when_it_was_in_the_drive_and_the_newer_one_waits() {
        // the older one is changed in the waiting place after it went in; rclone lacks a part of the newer one; both are as they should be
        for (n, (change, whole, left)) in
            [(true, true, vec!["changed here", "newer"]), (false, false, vec!["older"]), (false, true, vec!["newer"])]
                .into_iter()
                .enumerate()
        {
            let root = tmp(&format!("makesway{n}"));
            let (place, d) = (root.join("place"), Fake::new(&root, |d| d.on.set(false)));
            dirty(&root, "a.txt", "older", day(20), "");
            d.queued(["a.txt".into()], 1);
            park_all(&root, 0);
            bring_in(from_ref(&place), &d);
            if change {
                write(&parked_file(&place, "a.txt"), "changed here");
            }
            // a handful is left to rclone, but for what is an older save's newer one
            dirty(&root, "a.txt", "newer", day(21), "");
            dirty(&root, "b.txt", "b", day(21), "");
            if !whole {
                write(&root.join("vfsMeta/a.txt"), r#"{"Size":5,"Rs":[{"Pos":0,"Size":2}],"Dirty":true}"#);
            }
            assert_eq!(park_all(&root, 50), usize::from(change));
            assert_eq!((waiting_texts(&root), root.join("vfs/b.txt").exists()), (left.iter().map(|s| s.to_string()).collect(), true));
            let _ = fs::remove_dir_all(&root);
        }
    }

    /// The one file `name` of what waits in `place`.
    fn parked_file(place: &Path, name: &str) -> PathBuf {
        let mut all = files_in(place);
        all.retain(|f| f.ends_with(name));
        assert_eq!(all.len(), 1, "{all:?}");
        place.join(&all[0])
    }

    #[test]
    fn what_was_in_the_drive_takes_the_place_of_the_waiting_copy() {
        // the same file, one that a program changed and gave its old time back, and the same on a disk that keeps no notes
        for (n, (text, noted)) in [("version A", true), ("version B", true), ("version A", false)].into_iter().enumerate() {
            let root = tmp(&format!("takesplace{n}"));
            let (place, d) = (root.join("place"), Fake::new(&root, |d| d.on.set(false)));
            let a = place.join("saved 2026-12-20 10-00/Docs/a.txt");
            write_at(&a, "version A", day(20));
            d.queued(["Docs/a.txt".into()], 1);
            bring_in(from_ref(&place), &d);
            if !noted {
                set_note(&a, None).unwrap();
            }
            dirty(&root, "Docs/a.txt", text, day(20), "");
            assert_eq!(park_all(&root, 50), 0, "nothing more waits than before");
            assert_eq!((waiting_texts(&root).len(), read(&a)), (1, text.into()), "and still as a file saved while the drive was off");
            assert_eq!(count(&root.join("vfs")) + count(&root.join("vfsMeta")), 0, "rclone starts without it");
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_conflict_copy_the_cloud_refuses_replaces_nothing_at_the_next_start() {
        let root = tmp("beside");
        let (place, d) = (root.join("place"), Fake::new(&root, |d| d.on.set(false)));
        d.in_cloud("a.txt", "the drive's", day(5));
        let a = place.join("uploads 2026-12-20 10-00/a.txt");
        write_at(&a, "mine", day(20));
        let conflict = "a (conflict from 1970-01-21 00.00).txt";
        d.queued([conflict.into()], 1);
        bring_in(from_ref(&place), &d);
        assert_eq!(d.read(conflict), "mine");
        assert_eq!((start_again(&root, &d, 50), read(&a)), (0, "mine".into()));
        d.queued([], 0);
        bring_in(from_ref(&place), &d);
        assert_eq!((d.read("a.txt"), d.read(conflict)), ("the drive's".into(), "mine".into()), "though it is older");
        assert_eq!((files_in(&d.folder).len(), place.exists()), (2, false));
        assert_eq!(*d.told.borrow(), ["1 file got \"conflict\" in the name: the drive had something else of that name."]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_saved_file_that_nothing_can_be_noted_on_goes_in() {
        let root = tmp("readonly");
        let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
        let a = place.join("saved 2026-12-20 10-00/a.txt");
        write(&a, "a");
        fs::set_permissions(&a, std::os::unix::fs::PermissionsExt::from_mode(0o444)).unwrap();
        bring_in(from_ref(&place), &d);
        assert_eq!((d.read("a.txt"), place.exists()), ("a".into(), false));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn so_many_bytes_go_in_at_a_time_and_big_files_last() {
        let root = tmp("bytes");
        let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
        let base = place.join("saved 2026-12-20 10-00");
        // the files take no room: they are all hole
        for (name, len) in [("a big one", BATCH_BYTES + 1), ("b", 500 << 20), ("c", 600 << 20), ("small", 5)] {
            write(&base.join(name), "");
            File::options().write(true).open(base.join(name)).unwrap().set_len(len).unwrap();
        }
        // the newest of a path stays before an older one, however small that is
        write(&place.join("saved 2026-12-19 10-00/c"), "an older one");
        let all = items(from_ref(&place), &BTreeMap::new());
        let names: Vec<String> = all.iter().map(|i| i.from.strip_prefix(&place).unwrap().display().to_string()[6..].to_string()).collect();
        let day = |n, name| format!("2026-12-{n} 10-00/{name}");
        assert_eq!(names, [day(20, "small"), day(20, "b"), day(20, "c"), day(19, "c"), day(20, "a big one")]);
        let going = |i: &Item| {
            let seen = Seen { len: i.len, ..open_waiting(i).unwrap().1 };
            (i.from.clone(), Going { item: i.clone(), seen, name: i.rel.clone(), at: seen.at, beside: false })
        };
        let mut run = Run::new(from_ref(&place), &d);
        run.going.extend(all.iter().take(2).map(going));
        assert_eq!([5, 600 << 20, BATCH_BYTES + 1].map(|len| run.fits(len)), [true, false, true]);
        run.going.extend(all.iter().skip(4).map(going));
        assert_eq!([5, BATCH_BYTES + 1].map(|len| run.fits(len)), [true, false], "a big one holds up no small one");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn three_starts_in_a_row_lose_nothing() {
        let root = tmp("starts");
        let (place, folder) = (root.join("place"), root.join("ProtonDrive"));
        let places = [place.clone()];
        write(&folder.join("Docs/a.txt"), "a");
        for _ in 0..3 {
            assert!(take_folder(&folder, &places).unwrap());
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "rclone finds an empty folder");
            put_back(&folder, &places);
            assert_eq!((read(&folder.join("Docs/a.txt")), place.exists()), ("a".into(), false));
        }
        // something new is saved during the start: both wait for the next one
        take_folder(&folder, &places).unwrap();
        write(&folder.join("Docs/a.txt"), "new");
        put_back(&folder, &places);
        assert_eq!(read(&folder.join("Docs/a.txt")), "new");
        assert!(take_folder(&folder, &places).unwrap());
        assert!(!take_folder(&folder, &places).unwrap(), "nothing in it");
        let mut all: Vec<String> = files_in(&place).iter().map(|f| read(&place.join(f))).collect();
        all.sort();
        assert_eq!(all, ["a", "new"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_linked_folder_is_set_aside_and_stays_linked() {
        let root = tmp("link");
        let (place, disk, link) = (root.join("place"), root.join("disk/ProtonDrive"), root.join("ProtonDrive"));
        write(&disk.join("a.txt"), "a");
        std::os::unix::fs::symlink(&disk, &link).unwrap();
        assert!(take_folder(&link, from_ref(&place)).unwrap());
        assert!(link.is_symlink() && disk.is_dir() && !disk.join("a.txt").exists());
        put_back(&link, from_ref(&place));
        assert!(link.is_symlink() && read(&disk.join("a.txt")) == "a");
        let beside = root.canonicalize().unwrap().join("disk/.ProtonDrive waiting");
        assert_eq!(waiting_places(&link).pop(), Some(beside), "on the disk the folder is on");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn files_wait_outside_the_cache_folder() {
        for place in waiting_places(Path::new("/home/u/ProtonDrive")) {
            assert!(!place.starts_with(dirs::cache_dir().unwrap()), "{}", place.display());
        }
    }

    #[test]
    fn what_an_earlier_version_parked_moves_here_and_a_file_with_holes_stays_out() {
        use std::io::{Seek, SeekFrom, Write};
        let root = tmp("old");
        let (old, place, d) = (root.join("minos-parked-uploads"), root.join("place"), Fake::new(&root, |_| {}));
        write(&old.join("Docs/whole.txt"), "whole");
        fs::create_dir_all(old.join("Docs/empty")).unwrap();
        let mut f = File::create(old.join("Docs/part.bin")).unwrap();
        f.seek(SeekFrom::Start(1 << 20)).unwrap();
        f.write_all(b"the end").unwrap();
        drop(f);
        assert_eq!(move_old(&old, &place).unwrap(), 2);
        assert!(!old.exists());
        write(&d.folder.join("Docs/part.bin"), "the good copy");
        bring_in(from_ref(&place), &d);
        assert_eq!((d.read("Docs/whole.txt"), d.read("Docs/part.bin")), ("whole".into(), "the good copy".into()));
        assert_eq!(count(&place), 1, "kept: {:?}", files_in(&place));
        let told = format!("1 file set aside by an earlier version did not go in, for want of a part. It is kept in {}.", place.display());
        assert_eq!(*d.told.borrow(), [told]);
        assert_eq!(move_old(&old, &place).unwrap(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn what_is_not_in_the_drive_is_counted_wherever_it_is() {
        let root = tmp("count");
        let (folder, place) = (root.join("ProtonDrive"), root.join("place"));
        let not_in = |files, at: Option<&PathBuf>| NotIn { files, at: at.cloned() };
        let count_all = |cached| not_in_drive(from_ref(&place), &folder, count(&folder), cached);
        assert_eq!(count_all(0), not_in(0, None));
        assert_eq!(count_all(2), not_in(2, None), "changes in rclone's cache are in no folder to be shown");
        write(&folder.join("Docs/a.txt"), "a");
        fs::create_dir_all(folder.join("Empty")).unwrap();
        assert_eq!(count_all(2), not_in(3, Some(&folder)));
        write(&place.join("saved 2026-12-20 10-00/b.txt"), "b");
        write(&place.join(TALLY), "{}");
        assert_eq!(count_all(0), not_in(2, Some(&place)), "not the note of what is to be told");
        // what waits until it is uploaded is in rclone's cache as well
        for name in ["b.txt", "c.txt"] {
            write(&root.join("vfsMeta").join(name), r#"{"Dirty":true}"#);
        }
        assert_eq!(only_in_cache(&root.join("vfsMeta"), from_ref(&place)), 1);
        // set aside twice, it is one file still
        write(&place.join("uploads 2026-12-19 10-00/b.txt"), "an older one");
        assert_eq!(count_all(0), not_in(2, Some(&place)));
        // in the drive it has another name, as there is something else of its own
        let d = Fake::new(&root, |d| d.on.set(false));
        d.in_cloud("b.txt", "the drive's", day(4));
        fs::remove_dir_all(place.join("uploads 2026-12-19 10-00")).unwrap();
        write_at(&place.join("saved 2026-12-20 10-00/b.txt"), "b", day(20));
        d.queued(["b (conflict from 1970-01-21 00.00).txt".into()], 1);
        bring_in(from_ref(&place), &d);
        write(&root.join("vfsMeta/b (conflict from 1970-01-21 00.00).txt"), r#"{"Dirty":true}"#);
        assert_eq!(only_in_cache(&root.join("vfsMeta"), from_ref(&place)), 1, "and is no second one there");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_conflicts_name() {
        let two = |rel: &str| names(Path::new(rel), UNIX_EPOCH).skip(1).take(2).collect::<Vec<_>>();
        let with = |a: &str, b: &str| [PathBuf::from(a), PathBuf::from(b)];
        assert_eq!(
            two("a/b.tar.gz"),
            with("a/b.tar (conflict from 1970-01-01 00.00).gz", "a/b.tar (conflict from 1970-01-01 00.00) (2).gz")
        );
        // without an extension the mark is at the end
        assert_eq!(two("Makefile"), with("Makefile (conflict from 1970-01-01 00.00)", "Makefile (conflict from 1970-01-01 00.00) (2)"));
        assert_eq!(two(".bashrc"), with(".bashrc (conflict from 1970-01-01 00.00)", ".bashrc (conflict from 1970-01-01 00.00) (2)"));
        // a long one is cut, between two letters
        let long = two(&format!("{}.txt", "д".repeat(120)));
        assert_eq!(long[0], PathBuf::from(format!("{} (conflict from 1970-01-01 00.00).txt", "д".repeat(109))));
        assert!(long[1].as_os_str().len() <= 255 && long[1] != long[0], "{long:?}");
        assert_eq!(two(&format!("a.{}", "b".repeat(250)))[0].as_os_str().len(), 255);
        // the name of a file under way is nobody's own
        assert!(!names(Path::new(HALF), UNIX_EPOCH).next().unwrap().ends_with(HALF));
    }
}
