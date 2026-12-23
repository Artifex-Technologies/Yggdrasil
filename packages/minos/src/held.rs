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
//! Nothing is deleted: a file leaves the waiting place only after its copy went through the mount.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::cloud::{self, Avail, QueueItem};
use crate::{fileops, places};

/// More waiting uploads than this are parked at start; a handful are left to rclone, which checks them quickly.
pub const PARK_ABOVE: usize = 50;

/// Files put into the drive per round. Until it is uploaded a file is only in rclone's cache under ~/.cache, so no more than about
/// this many are on their way at a time.
const BATCH: usize = 20;
const BATCH_PAUSE: Duration = Duration::from_secs(5);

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
    let at = file.metadata()?.modified()?;
    copy(&mut file, &half, at).and_then(|()| fs::rename(&half, to)).inspect_err(|_| {
        let _ = fs::remove_file(&half);
    })?;
    fs::remove_file(from)
}

/// Copies `from` to a new file with the time `at`, out to the disk where the file system knows how.
fn copy(from: &mut File, to: &Path, at: SystemTime) -> io::Result<()> {
    let mut to = File::create_new(to)?;
    io::copy(from, &mut to)?;
    to.set_modified(at)?;
    to.sync_all()
}

/// Removes the folders that `gone` left empty, up to `base` and with it.
fn prune(gone: &Path, base: &Path) {
    for dir in gone.ancestors().skip(1).take_while(|d| d.starts_with(base)) {
        if fs::remove_dir(dir).is_err() {
            break;
        }
    }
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

/// Moves the waiting uploads' data files from `data_dir` to `place` when there are more than `limit`, and drops their cache records
/// so rclone no longer looks them up. A file whose parts are not all here stays: rclone fetches the rest before it uploads it, and
/// written back as it is it would put zeros over the good copy. Returns how many were parked; one that fails stays with rclone too.
pub fn park(data_dir: &Path, meta_dir: &Path, place: &Path, limit: usize) -> io::Result<usize> {
    let items = waiting(meta_dir);
    if items.len() <= limit {
        return Ok(0);
    }
    let batch = fileops::unique_path(place, &dated(UPLOADS));
    each(items, |rel| park_one(&data_dir.join(rel), &meta_dir.join(rel), &batch.join(rel)))
}

fn park_one(data: &Path, record: &Path, to: &Path) -> io::Result<bool> {
    let parked = match fs::metadata(data) {
        // a copy into the drive that was cut off: the file itself still waits
        Ok(_) if data.ends_with(HALF) => fs::remove_file(data).map(|()| false)?,
        Ok(m) if !whole(&fs::read(record)?, m.len()) => return Ok(false),
        Ok(_) => move_file(data, to).map(|()| true)?,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    // the record goes after the data: a stop in between leaves a record whose data is simply parked, never data without a trace
    fs::remove_file(record)?;
    Ok(parked)
}

/// Moves what an earlier version parked in `old` (~/.cache/minos-parked-uploads) to `place`. That version also parked files whose
/// parts were not all here and dropped the records that said so. rclone leaves a hole in the file where a part is missing: such a
/// file is kept, but never goes into the drive.
pub fn move_old(old: &Path, place: &Path) -> io::Result<usize> {
    if !old.is_dir() {
        return Ok(0);
    }
    let [uploads, incomplete] = [UPLOADS, INCOMPLETE].map(|k| fileops::unique_path(place, &dated(k)));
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
    /// Writes rclone's copy of the drive's file `rel` out to the disk (a sync through the mount does nothing).
    fn flush(&self, rel: &Path);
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

    fn flush(&self, rel: &Path) {
        for part in ["vfs", "vfsMeta"] {
            let _ = File::open(self.cache.join(part).join("proton").join(rel)).and_then(|f| f.sync_all());
        }
    }

    fn queue(&self) -> Option<Vec<QueueItem>> {
        cloud::upload_queue()
    }

    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }

    fn tell(&self, text: &str) -> bool {
        let args = ["-a", "Minos", "-i", "minos", "Proton Drive", text];
        Command::new("notify-send").args(args).stdin(Stdio::null()).status().is_ok_and(|s| s.success())
    }
}

/// One waiting file (or folder that holds nothing).
struct Item {
    from: PathBuf,
    /// The folder of everything set aside with it, and its path below that: the one it has in the drive.
    base: PathBuf,
    rel: PathBuf,
    /// A change made in the drive itself, so it may take the place of the older file there. A file saved while the drive was off never
    /// does: whoever saved it did not see what the drive has under that name.
    upload: bool,
}

/// What became of an item.
enum Fate {
    /// In the drive under this name.
    Put(PathBuf),
    /// The drive had the same file.
    Same,
    /// An empty folder, made there.
    Folder,
}

/// Something that did not go in: the waiting place it is in, why, and whether another try can help.
struct Left {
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
    /// How many could not go in when that was last told: told again only when it is more.
    left: usize,
}

impl Tally {
    fn load(place: &Path) -> Tally {
        fs::read(place.join(TALLY)).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
    }

    fn save(&self, place: &Path) {
        let file = place.join(TALLY);
        let _ =
            if *self == Tally::default() { fs::remove_file(file) } else { fs::write(file, serde_json::to_vec(self).unwrap_or_default()) };
    }

    /// The notification's text; None when there is nothing new to say.
    fn words(&self, left: &[Left], place: &Path) -> Option<String> {
        let mut out = vec![];
        match self.saved {
            0 => {}
            1 => out.push(format!("{} is in the drive now. You saved it while the drive was off.", self.name)),
            n => out.push(format!("{n} files are in the drive now. You saved them while it was off.")),
        }
        if self.beside > 0 {
            out.push(format!("{} got \"conflict\" in the name: the drive had a different file of that name.", files(self.beside)));
        }
        if left.len() > self.left {
            let why: BTreeSet<&str> = left.iter().map(|l| l.why.as_str()).collect();
            let why = why.into_iter().collect::<Vec<_>>().join(", ");
            let next = if left.iter().any(|l| l.again) { " and tried again while the drive is on" } else { "" };
            let n = files(left.len());
            out.push(format!("{n} could not go in ({why}). {} kept in {}{next}.", they_are(left.len()), short(&left[0].place)));
        }
        if self.incomplete > 0 {
            let (n, are) = (files(self.incomplete), they_are(self.incomplete));
            out.push(format!("{n} set aside by an earlier version did not go in, for want of a part. {are} kept in {}.", short(place)));
        }
        (!out.is_empty()).then(|| out.join(" "))
    }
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
/// (UTC), then with " (2)", " (3)" ... behind that.
fn names(rel: &Path, at: SystemTime) -> impl Iterator<Item = PathBuf> {
    let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name.as_str(), ""),
    };
    // a colon is refused by some file systems and by Windows, where the drive may be synced too
    let first = format!("{stem} (conflict from {})", crate::fmt::datetime(at).replace(':', "."));
    let (rel, ext) = (rel.to_path_buf(), ext.to_string());
    (0..).map(move |n| match n {
        0 => rel.clone(),
        1 => rel.with_file_name(format!("{first}{ext}")),
        n => rel.with_file_name(format!("{first} ({n}){ext}")),
    })
}

/// The name for a waiting file in the drive, so that nothing there is overwritten: the first one that is free, or the file's own when
/// it is an upload and the drive's file is not newer. None when the drive has the same file already.
fn name_for(root: &Path, item: &Item, at: SystemTime) -> io::Result<Option<PathBuf>> {
    for name in names(&item.rel, at) {
        let to = root.join(&name);
        let there = match fs::symlink_metadata(&to) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Some(name)),
            // the drive could not say, which is not the same as free
            Err(e) => return Err(e),
        };
        if there.is_file() {
            if same(&item.from, &to)? {
                return Ok(None);
            }
            if item.upload && name == item.rel && there.modified()? <= at {
                return Ok(Some(name));
            }
        }
    }
    unreachable!("unbounded range")
}

/// Whether two files hold the same bytes. The drive's one is downloaded for that, so only when it has the same size.
fn same(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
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

/// A file's size and time, refused while a program has it open for writing (a download, an editor): what is in it is not all yet.
/// Such a program keeps others from getting a lease on the file. A lease is given back at once; a file system without them never
/// refuses.
fn at_rest(f: &File) -> io::Result<(u64, SystemTime)> {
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
    Ok((m.len(), m.modified()?))
}

/// Puts one item into the drive and removes it here.
fn put(root: &File, drive: &impl Drive, item: &Item) -> io::Result<Fate> {
    // through the open handle: were the drive gone, nothing would land in the plain folder behind it
    let root = PathBuf::from(format!("/proc/self/fd/{}", root.as_raw_fd()));
    let kind = fs::symlink_metadata(&item.from)?.file_type();
    let fate = if kind.is_dir() {
        // one that cannot be read is no empty one
        fs::read_dir(&item.from)?;
        fs::create_dir_all(root.join(&item.rel))?;
        fs::remove_dir(&item.from)?;
        Fate::Folder
    } else if kind.is_file() {
        let name = copy_in(&root, drive, item).inspect_err(|_| {
            let _ = fs::remove_file(root.join(HALF));
        })?;
        fs::remove_file(&item.from)?;
        name.map_or(Fate::Same, Fate::Put)
    } else {
        return Err(io::Error::new(ErrorKind::Unsupported, "links cannot be kept there"));
    };
    prune(&item.from, &item.base);
    Ok(fate)
}

/// Copies an item's file into the drive, where it gets its name when it is whole. None when the drive has the same file already.
fn copy_in(root: &Path, drive: &impl Drive, item: &Item) -> io::Result<Option<PathBuf>> {
    let mut file = File::open(&item.from)?;
    let (len, at) = at_rest(&file)?;
    if name_for(root, item, at)?.is_none() {
        return Ok(None);
    }
    if drive.room() < len.saturating_add(KEEP_FREE) {
        return Err(io::Error::other("not enough free space on this computer"));
    }
    fs::create_dir_all(root.join(&item.rel).parent().unwrap_or(root))?;
    let half = root.join(HALF);
    // left by a run that was cut off
    let _ = fs::remove_file(&half);
    copy(&mut file, &half, at)?;
    if fs::metadata(&half)?.len() != len || at_rest(&file)? != (len, at) {
        return Err(io::Error::other("changed while it was copied"));
    }
    // asked again: the copy may have taken minutes, and the rename would replace what came there meanwhile
    let name = name_for(root, item, at)?;
    match &name {
        Some(name) => {
            fs::rename(&half, root.join(name))?;
            drive.flush(name);
        }
        None => fs::remove_file(&half)?,
    }
    Ok(name)
}

/// Everything that waits: uploads before saved files, and of each the last set aside first, so the newest gets the name in the drive.
fn items(places: &[PathBuf]) -> Vec<Item> {
    let mut out = vec![];
    for kind in [UPLOADS, SAVED] {
        let mut bases: Vec<PathBuf> = places.iter().filter_map(|p| fs::read_dir(p).ok()).flatten().flatten().map(|e| e.path()).collect();
        bases.retain(|b| b.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{kind} "))));
        bases.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        for base in bases {
            for rel in files_in(&base) {
                let from = base.join(&rel);
                if rel.ends_with(HALF) {
                    // `move_file` was cut off: the file itself is still where it was
                    let _ = fs::remove_file(from);
                } else {
                    out.push(Item { from, base: base.clone(), rel, upload: kind == UPLOADS });
                }
            }
        }
    }
    out
}

/// One run of `bring_in`.
struct Run<'a, D> {
    drive: &'a D,
    places: &'a [PathBuf],
    tally: Tally,
    told: bool,
    /// What it put into the drive, by the names rclone's queue has, and how many of them since the last pause.
    mine: BTreeSet<String>,
    round: usize,
}

/// Puts everything that waits in `places` into the drive, and tells the person once what became of it. What could not go in is
/// tried again after longer and longer pauses, for as long as the drive is on; the rest waits for the next start.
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
    Run { drive, places, tally: Tally::load(place), told: false, mine: BTreeSet::new(), round: 0 }.all();
    for p in places {
        let _ = fs::remove_dir(p);
    }
}

impl<D: Drive> Run<'_, D> {
    fn all(&mut self) {
        let (mut pause, mut last, mut refusal_told) = (RETRY_FIRST, (0, 0), false);
        while let Some(left) = self.pass() {
            self.tell(&left);
            let (going, refused) = self.on_their_way();
            if going == 0 && refused > 0 && !refusal_told {
                let are = they_are(refused);
                self.say(&format!(
                    "{} could not be uploaded yet. {are} in the drive's folder, marked red, and tried again.",
                    files(refused)
                ));
                refusal_told = true;
            }
            if going == 0 && !left.iter().any(|l| l.again) {
                return;
            }
            // something moves: soon again
            if last != (self.mine.len(), going) {
                (pause, last) = (RETRY_FIRST, (self.mine.len(), going));
            }
            self.drive.wait(pause);
            pause = (pause * 2).min(RETRY_MOST);
        }
    }

    /// Goes through everything that waits once. Returns what could not go in; None when the drive went away.
    fn pass(&mut self) -> Option<Vec<Left>> {
        let mut left = vec![];
        for item in items(self.places) {
            let fate = put(&self.drive.root()?, self.drive, &item);
            match fate {
                Ok(fate) => self.count(&item, fate),
                // the failure of a drive that went away is none of the file's
                Err(_) if self.drive.root().is_none() => return None,
                // somebody took it out of here
                Err(e) if e.kind() == ErrorKind::NotFound && fs::symlink_metadata(&item.from).is_err() => {}
                Err(e) => {
                    let (why, place) = (fileops::reason(&e), item.base.parent().unwrap_or(&item.base).to_path_buf());
                    eprintln!("not in the drive: {}: {why}", item.from.display());
                    left.push(Left { place, why, again: e.kind() != ErrorKind::Unsupported });
                }
            }
            if self.round >= BATCH {
                self.round = 0;
                self.pace();
            }
        }
        Some(left)
    }

    fn count(&mut self, item: &Item, fate: Fate) {
        if let Fate::Put(name) = &fate {
            self.mine.insert(name.to_string_lossy().into_owned());
            self.round += 1;
        }
        if self.told || matches!(fate, Fate::Folder) {
            return;
        }
        self.tally.beside += usize::from(matches!(fate, Fate::Put(name) if name != item.rel));
        if !item.upload {
            self.tally.saved += 1;
            self.tally.name = item.rel.file_name().unwrap_or_default().to_string_lossy().into_owned();
        }
        self.tally.save(&self.places[0]);
    }

    /// Lets rclone upload: a pause after each round, and longer ones until fewer than a round's files are on their way.
    fn pace(&self) {
        let mut pause = BATCH_PAUSE;
        loop {
            self.drive.wait(pause);
            if self.on_their_way().0 < BATCH || self.drive.root().is_none() {
                return;
            }
            pause = (pause * 2).min(RETRY_FIRST);
        }
    }

    /// How many of this run's files are still being uploaded, and how many were refused so far (rclone goes on trying those).
    fn on_their_way(&self) -> (usize, usize) {
        let queue = self.drive.queue().unwrap_or_default();
        let mine: Vec<Avail> = queue.iter().filter(|i| self.mine.contains(&i.name)).map(cloud::queue_state).collect();
        let refused = mine.iter().filter(|a| **a == Avail::Failed).count();
        (mine.len() - refused, refused)
    }

    /// The one notification, after the first pass. What could not be told is kept, for the next pass or the next start.
    fn tell(&mut self, left: &[Left]) {
        if !self.told {
            self.told = self.tally.words(left, &self.places[0]).is_none_or(|text| self.say(&text));
        }
        if self.told {
            self.tally = Tally { left: left.len(), ..Tally::default() };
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

/// Files that are not in the drive yet: how many, and a folder that holds some of them (None when all are changes in rclone's cache).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotIn {
    pub files: usize,
    pub at: Option<PathBuf>,
}

/// What waits in `places`, `here` more in the drive's `folder` (saved while it was off, or refused by Proton) and `cached` changes in
/// rclone's cache.
pub fn not_in_drive(places: &[PathBuf], folder: &Path, here: usize, cached: usize) -> NotIn {
    let aside = places.iter().map(|p| (count(p).saturating_sub(usize::from(p.join(TALLY).exists())), p.as_path()));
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

    /// A drive that is an ordinary folder. Its clock does not wait: each pause is written down in seconds, and `then` may change
    /// something during it.
    struct Fake {
        folder: PathBuf,
        on: Cell<bool>,
        room: Cell<u64>,
        queue: RefCell<Vec<QueueItem>>,
        desktop: Cell<bool>,
        waited: RefCell<Vec<u64>>,
        told: RefCell<Vec<String>>,
        then: Box<dyn Fn(&Fake)>,
        /// What another program writes while the first file is copied, and where.
        meanwhile: RefCell<Option<(PathBuf, &'static str)>>,
    }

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
            }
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
            if let Some((p, text)) = self.meanwhile.take() {
                write(&p, text);
            }
            self.room.get()
        }
        fn flush(&self, rel: &Path) {
            assert!(self.folder.join(rel).is_file(), "flushed under its own name");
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
        assert_eq!(park(&data, &meta, &root.join("place"), 5).unwrap(), 0);
        assert!(data.join("Docs/f0.txt").is_file() && meta.join("Docs/f0.txt").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_crowd_is_parked_and_the_finished_files_stay() {
        let root = tmp("crowd");
        let (data, meta) = cache(&root, 8);
        let place = root.join("place");
        assert_eq!(park(&data, &meta, &place, 5).unwrap(), 8);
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
        assert_eq!(park(&data, &meta, &place, 0).unwrap(), 2);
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
        let _ = park(&data, &meta, &place, 0);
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
            assert_eq!(park(&data, &meta, &place, 0).unwrap(), 1);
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
        park(&data, &meta, &place, 0).unwrap();
        bring_in(from_ref(&place), &d);
        for i in 0..45 {
            assert_eq!(d.read(&format!("Docs/f{i}.txt")), format!("file {i}"));
        }
        assert_eq!(*d.waited.borrow(), [5, 5], "a pause after each round");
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
        park(&data, &meta, &place, 0).unwrap();
        // f0 was edited in the mount after it was parked; f1 is an older copy on the drive; f2 is not on the drive
        write_at(&d.folder.join("Docs/f0.txt"), "edited later", parked_at + Duration::from_secs(60));
        write_at(&d.folder.join("Docs/f1.txt"), "older", parked_at - Duration::from_secs(60));
        // a conflict copy of the same time is already there: the next one gets a number
        write(&d.folder.join("Docs/f0 (conflict from 2026-10-10 13.21).txt"), "earlier conflict");

        bring_in(from_ref(&place), &d);
        assert_eq!(d.read("Docs/f0.txt"), "edited later", "the newer edit stays");
        assert_eq!(d.read("Docs/f0 (conflict from 2026-10-10 13.21) (2).txt"), "file 0");
        assert_eq!(d.read("Docs/f1.txt"), "file 1", "an older copy is replaced");
        assert_eq!(d.read("Docs/f2.txt"), "file 2");
        assert_eq!(fs::metadata(d.folder.join("Docs/f2.txt")).unwrap().modified().unwrap(), parked_at, "with its own time");
        assert_eq!(*d.told.borrow(), ["1 file got \"conflict\" in the name: the drive had a different file of that name."]);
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
                    3 files got \"conflict\" in the name: the drive had a different file of that name.";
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
        *d.meanwhile.borrow_mut() = Some((d.folder.join("a.txt"), "came meanwhile"));
        write_at(&place.join("saved 2026-12-20 10-00/a.txt"), "saved", UNIX_EPOCH);
        bring_in(from_ref(&place), &d);
        assert_eq!((d.read("a.txt"), d.read("a (conflict from 1970-01-01 00.00).txt")), ("came meanwhile".into(), "saved".into()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_changes_during_the_copy_is_copied_again() {
        let root = tmp("changes");
        let (place, d) = (root.join("place"), Fake::new(&root, |_| {}));
        let a = place.join("saved 2026-12-20 10-00/a.txt");
        write(&a, "first");
        *d.meanwhile.borrow_mut() = Some((a, "changed later"));
        bring_in(from_ref(&place), &d);
        assert!(d.told.borrow()[0].starts_with("1 file could not go in (changed while it was copied). "), "{:?}", d.told.borrow());
        assert_eq!((d.read("a.txt"), files_in(&d.folder).len()), ("changed later".into(), 1));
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
        assert_eq!(told.len(), 1, "one notification: {told:?}");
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
        assert_eq!((d.waited.borrow().len(), told.len(), place.exists()), (1, 1, false));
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
        let d = Fake::new(&root, |d| d.on.set(false));
        for i in 0..30 {
            write(&place.join(format!("saved 2026-12-20 10-00/f{i:02}")), &format!("file {i}"));
        }
        // cut off by an earlier run while it was copied: never taken for the file
        write(&d.folder.join(HALF), "fil");
        bring_in(from_ref(&place), &d);
        assert_eq!((files_in(&d.folder).len(), count(&place)), (20, 11), "ten files and the tally wait");
        assert!(d.told.borrow().is_empty(), "not half of it");
        d.on.set(true);
        bring_in(from_ref(&place), &d);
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

    #[test]
    fn uploads_proton_refuses_are_told() {
        let root = tmp("refused");
        let place = root.join("place");
        let item = |name: &str, tries, uploading| QueueItem { id: 1, name: name.into(), tries, uploading };
        let d = Fake::new(&root, move |d| match d.waited.borrow().len() {
            // the first round is 20 files: all of them are on their way, then two are left, then those are refused
            1 => *d.queue.borrow_mut() = (0..20).map(|i| item(&format!("f{i:02}"), 0, false)).collect(),
            2 => *d.queue.borrow_mut() = vec![item("f03", 1, true), item("f04", 1, false), item("somebody else's", 0, false)],
            4 => *d.queue.borrow_mut() = vec![item("f03", 1, false), item("f04", 2, false)],
            _ => {}
        });
        for i in 0..21 {
            write(&place.join(format!("uploads 2026-12-20 10-00/f{i:02}")), &format!("file {i}"));
        }
        bring_in(from_ref(&place), &d);
        assert_eq!(*d.waited.borrow(), [5, 10, 30, 60], "the last file waits until fewer than 20 are on their way");
        assert_eq!(*d.told.borrow(), ["2 files could not be uploaded yet. They are in the drive's folder, marked red, and tried again."]);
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
    }
}
