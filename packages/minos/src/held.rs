//! Files that wait to go into Proton Drive.
//!
//! **Uploads.** rclone's `--vfs-cache-mode full` keeps every unfinished upload in its cache, and at the next start it looks each one
//! up on the remote before the mount is ready: hundreds of them took longer than the unit's start limit. And rclone 1.76.1 can lose
//! a new file it kept that way (the drive shows it empty, and the next change to it replaces all of it). So `park` sets every one of
//! them aside at each start.
//!
//! **Files saved while the drive was off.** ~/ProtonDrive is an ordinary folder then, and rclone refuses to mount over one that is
//! not empty: one file saved there kept the drive off for good. `take_folder` sets the whole folder aside.
//!
//! Both happen before rclone starts (`minos-cloud park-uploads`, ExecStartPre), by a rename: nothing is copied. After a start that
//! failed the folder's files go back to where they were saved (`put_back`, ExecStopPost). Once the drive is on, `bring_in` sends
//! everything straight into the cloud (`minos-cloud resume-uploads`, ExecStartPost). It asks the mount's own rclone to do that, by its
//! control connection: one program, one sign-in, and what it answers comes from the cloud and not from its cache.
//!
//! **When a waiting file is deleted.** Only when the cloud, asked just then, has exactly this file, and the mount has nothing waiting
//! to be written over it ([`Run::look`], the same before an upload and after it).
//!
//! **What an upload may replace.** Copies of Minos, `cp -p` and restored backups keep an old time, so the times of two files do not
//! say which one was saved last. An upload replaces only the very file it was made from ([`NOTE`]), and nothing that was saved in the
//! drive meanwhile. In every other case it goes in beside it, with "conflict" in its name. An error of the cloud is no answer.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use yggdrasil_trash::dir::{self, Dir, FileId};

use crate::fmt::datetime;
use crate::{cloud, fileops, places};

/// What the version before called a file it was still copying.
const HALF: &str = ".minos-bringing-in";

/// In a waiting place, each with the date it was set aside: uploads, and files saved while the drive was off. The version before had
/// "incomplete" ones too: uploads that are not whole.
const UPLOADS: &str = "uploads";
const SAVED: &str = "saved";
/// In a waiting place: what was not told yet.
const TALLY: &str = "brought-in";

/// Where files wait for the drive at `folder`: in the data folder, which cleaning tools leave alone and backups keep. What is on another
/// disk waits there, beside the drive's folder or beside rclone's cache: setting it aside is a rename and never copies gigabytes.
pub fn waiting_places(folder: &Path) -> Vec<PathBuf> {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    let beside = folder.file_name().map(|n| folder.with_file_name(format!(".{} waiting", n.to_string_lossy())));
    let cache = cloud::cache_root().map(|c| c.with_file_name("minos-proton-waiting"));
    dirs::data_dir().map(|d| d.join("minos/proton-waiting")).into_iter().chain(beside).chain(cache).collect()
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

/// Removes the folders that `gone` left empty, up to `base` and with it.
fn prune(gone: &Path, base: &Path) {
    for dir in gone.ancestors().skip(1).take_while(|d| d.starts_with(base)) {
        if fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

// ---------------------------------------------------------------- times

/// Whole seconds since 1970: the cloud may keep no more.
fn seconds(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// "2026-12-08 13:21:05" (UTC).
fn date(at: i64) -> String {
    format!("{}:{:02}", datetime(UNIX_EPOCH + Duration::from_secs(at.max(0) as u64)), at.max(0) % 60)
}

/// Reads rclone's "2026-12-08T14:21:05.123+01:00".
fn read_date(text: &str) -> Option<i64> {
    let part = |at: usize| text.get(at..at + 2)?.parse::<i64>().ok();
    let (year, month, day) = (text.get(..4)?.parse::<i64>().ok()?, part(5)?, part(8)?);
    let zone = match text.get(19..).and_then(|z| z.find(['+', '-'])).map(|i| i + 19) {
        Some(i) => (part(i + 1)? * 60 + part(i + 4)?) * if text[i..].starts_with('-') { -1 } else { 1 },
        None => 0,
    };
    // a year that begins in March has its odd day at the end
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 719_469;
    Some(((days * 24 + part(11)?) * 60 + part(14)? - zone) * 60 + part(17)?)
}

/// A file's size and time as rclone's records have them: "12,2026-12-08 13:21:05".
fn stamp(len: i64, at: i64) -> String {
    format!("{len},{}", date(at))
}

// ---------------------------------------------------------------- what is set aside

/// The folders of all that was set aside, the oldest first, each with its date and whether that was saved while the drive was off: this
/// is newer than the uploads of the same time.
fn batches(places: &[PathBuf]) -> Vec<(String, bool, PathBuf)> {
    let all = places.iter().filter_map(|p| fs::read_dir(p).ok()).flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
    let known = |p: PathBuf| p.file_name()?.to_str()?.split_once(' ').map(|(kind, date)| (date.to_string(), kind == SAVED, p.clone()));
    let mut all: Vec<_> = all.filter_map(known).collect();
    all.sort();
    all
}

/// A name for what is set aside now, "saved 2026-12-22 18-50-07" (UTC): it sorts behind all that waits, whatever the clock says.
fn dated(kind: &str, places: &[PathBuf]) -> String {
    let after = batches(places).pop().map_or(String::new(), |(last, ..)| last + "+");
    format!("{kind} {}", date(seconds(SystemTime::now())).replace(':', "-").max(after))
}

/// Moves a file or folder to `to` in the first of `places` that is on its disk. Nothing is copied, and nothing replaced.
fn set_aside(from: &Path, places: &[PathBuf], to: &Path) -> io::Result<()> {
    let mut failed = io::Error::from(ErrorKind::NotFound);
    for place in places {
        let to = place.join(to);
        match fs::create_dir_all(to.parent().unwrap_or(place)).and_then(|()| fileops::rename_no_replace(from, &to)) {
            Ok(()) => return Ok(()),
            Err(e) => failed = e,
        }
        prune(&to, place);
    }
    Err(failed)
}

/// What is known of a waiting file, kept as an extended attribute on it. A file without one replaces nothing in the drive: there is a
/// conflict copy more at the most when the disk keeps no such attributes, or when a program saved the file anew.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Note {
    /// The files of the drive that this one may replace, by size and time (`stamp`). None: what the cloud has at the first look, when
    /// that is not newer.
    over: Option<Vec<String>>,
    /// Where it waited when this was written, from the waiting place on. A file that somebody moved or copied away with its attributes
    /// is another one. The version before did not write this.
    at: Option<String>,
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

/// Writes the note of a file that waits, or is going to, at `at`. On a disk that keeps none there is a conflict copy more.
fn set_note(file: &Path, at: &Path, over: Option<Vec<String>>) {
    let (Ok(path), at) = (CString::new(file.as_os_str().as_bytes()), Some(at.to_string_lossy().into_owned())) else { return };
    let text = serde_json::to_vec(&Note { over, at }).unwrap_or_default();
    // SAFETY: both strings end in NUL, and the text is as long as said
    unsafe { libc::setxattr(path.as_ptr(), NOTE.as_ptr(), text.as_ptr().cast(), text.len(), 0) };
}

// ---------------------------------------------------------------- before rclone starts

/// The paths (relative to the remote's root) of the cache records marked as waiting to upload.
fn waiting(meta_dir: &Path) -> Vec<PathBuf> {
    let dirty = |rel: &PathBuf| {
        let record = fs::read(meta_dir.join(rel)).ok().and_then(|t| serde_json::from_slice::<Value>(&t).ok());
        record.and_then(|r| r.get("Dirty")?.as_bool()) == Some(true)
    };
    files_in(meta_dir).into_iter().filter(dirty).collect()
}

/// Sets aside every upload that rclone's cache in `data_dir` still holds, and drops its record in `meta_dir`, so rclone knows nothing
/// of it any more. A file whose parts are not all here stays: rclone fetches the rest before it uploads it, and written back as it is
/// it would put zeros over the good copy. Returns how many were set aside. One that fails stays with rclone too, and does not stop the
/// others: the first failure is returned at the end.
pub fn park(data_dir: &Path, meta_dir: &Path, places: &[PathBuf]) -> io::Result<usize> {
    let batch = PathBuf::from(dated(UPLOADS, places));
    let one = |rel: &Path| {
        let (data, record) = (data_dir.join(rel), meta_dir.join(rel));
        let text: Value = serde_json::from_slice(&fs::read(&record)?).unwrap_or_default();
        let parked = match fs::metadata(&data) {
            // a copy into the drive that the version before did not finish: the file itself still waits
            Ok(_) if rel.ends_with(HALF) => fs::remove_file(&data).map(|()| false)?,
            Ok(m) => {
                // rclone writes the record when a change begins and when it ends. All behind the size it names was written after it
                let (len, size) = (m.len(), text.get("Size").and_then(Value::as_u64).unwrap_or(u64::MAX));
                if cloud::here_from_start(&text).unwrap_or(0) < size.min(len) {
                    return Ok(false);
                }
                // it knows the file in the cloud that was changed, but not when the file was new or was saved as most programs do,
                // renamed over the old one
                let known = text.get("Fingerprint").and_then(Value::as_str).and_then(|f| {
                    let (len, at) = f.split_once(',')?;
                    Some(vec![format!("{len},{}", at.get(..19)?)])
                });
                // one from the beginning cannot say whether the change was cut off: half a file replaces nothing
                let known = if size == len { known } else { Some(vec![]) };
                let to = batch.join(rel);
                // before the move: a file that waits without a note would get "conflict" in its name
                set_note(&data, &to, known);
                set_aside(&data, places, &to).map(|()| true)?
            }
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        // the record goes after the data: a stop in between leaves a record whose data is simply set aside, never data without a trace
        fs::remove_file(record)?;
        Ok(parked)
    };
    let (mut n, mut failed) = (0, Ok(()));
    for rel in waiting(meta_dir) {
        match one(&rel) {
            Ok(parked) => n += usize::from(parked),
            Err(e) => failed = failed.and(Err(e)),
        }
    }
    failed.map(|()| n)
}

/// Sets aside what an earlier version kept in `old` (~/.cache/minos-parked-uploads).
pub fn move_old(old: &Path, places: &[PathBuf]) -> io::Result<usize> {
    let n = count(old);
    if n > 0 {
        set_aside(old, places, Path::new(&dated(UPLOADS, places)))?;
    }
    Ok(n)
}

/// Sets aside what is in the drive's folder while the drive is off, with one rename: nothing is copied, a full disk does not matter,
/// and a program that is writing a file in it goes on writing that file. Returns whether there was anything.
pub fn take_folder(folder: &Path, places: &[PathBuf]) -> io::Result<bool> {
    let folder = folder.canonicalize()?;
    if fs::read_dir(&folder)?.next().is_none() {
        return Ok(false);
    }
    // what an earlier start took and could not put back gets its own name first
    keep_taken(places)?;
    let mode = fs::metadata(&folder)?.permissions();
    let mut failed = io::Error::from(ErrorKind::NotFound);
    for place in places {
        let taken = place.join(SAVED);
        match fs::create_dir_all(place).and_then(|()| fs::rename(&folder, &taken)) {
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
fn keep_taken(places: &[PathBuf]) -> io::Result<()> {
    for place in places {
        let taken = place.join(SAVED);
        if taken.is_dir() {
            fileops::move_to_free_name(&taken, place, &dated(SAVED, places))?;
        }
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

/// How many files are uploaded at a time: as many as rclone itself takes.
const TOGETHER: usize = 4;

/// How often rclone is asked what became of an upload at the least, and for the changes its mount has to upload: it does that 5 s after
/// a file was saved in the drive, so none is missed.
const LOOK: Duration = Duration::from_secs(3);
const SOON: Duration = Duration::from_millis(10);

/// How long an answer of the cloud may take.
const ANSWER: Duration = Duration::from_secs(5 * 60);

/// After so many failures in a row there is a pause, then one twice as long.
const FAILURES: usize = 5;
const RETRY_FIRST: Duration = Duration::from_secs(30);
const RETRY_MOST: Duration = Duration::from_secs(30 * 60);

/// The drive, as rclone calls it, and the name for all that this program asks of it.
const DRIVE: &str = "proton:";
const GROUP: &str = "minos";

/// The kind of an error that is the cloud's or rclone's, and not of something here.
const CLOUD: ErrorKind = ErrorKind::NetworkUnreachable;
const REFUSED: &str = "the drive refused them or gave no answer";

fn cloud_error(what: &str) -> io::Error {
    io::Error::new(CLOUD, what)
}

/// The drive and the computer around it, as `bring_in` needs them.
pub trait Drive {
    /// Where the drive is mounted.
    fn folder(&self) -> &Path;
    /// Whether rclone has it mounted there.
    fn mounted(&self) -> bool;
    /// Asks the mount's rclone. An error is what it said, or why there was no answer.
    fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> Result<Value, String>;
    fn wait(&self, time: Duration);
    /// Shows a notification; false while there is no desktop to show it.
    fn tell(&self, text: &str) -> bool;
}

/// Proton Drive as the unit mounts it.
pub struct ProtonDrive {
    pub folder: PathBuf,
}

impl Drive for ProtonDrive {
    fn folder(&self) -> &Path {
        &self.folder
    }

    fn mounted(&self) -> bool {
        places::mounted_at(&places::mountinfo(), &self.folder).is_some_and(|m| m.is_proton())
    }

    fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> Result<Value, String> {
        serde_json::from_str(&cloud::rc(call, with, Duration::from_secs(30))?).map_err(|e| e.to_string())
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

/// One waiting save of a file, or a folder that holds nothing.
#[derive(Clone)]
struct Save {
    from: PathBuf,
    /// The folder of everything set aside with it.
    base: PathBuf,
    /// A change made in the drive itself. Whoever saved a file while the drive was off did not see what the drive has of that name.
    upload: bool,
    len: u64,
    at: i64,
    /// What it may replace, as in its note.
    over: Option<Vec<String>>,
    /// As what it was uploaded in this run.
    sent: Option<Seen>,
}

impl Save {
    fn set_over(&mut self, over: Vec<String>) {
        if self.over.as_ref() != Some(&over) {
            set_note(&self.from, self.from.strip_prefix(self.place()).unwrap_or(&self.from), Some(over.clone()));
            self.over = Some(over);
        }
    }

    fn may_replace(&self, stamp: &str) -> bool {
        self.over.as_ref().is_some_and(|o| o.iter().any(|o| o == stamp))
    }

    /// The waiting place it is in.
    fn place(&self) -> &Path {
        self.base.parent().unwrap_or(&self.base)
    }
}

/// What waits for one path of the drive.
#[derive(Default)]
struct Waiting {
    /// The oldest first, as they go in: so the last one stays, and an older one of the same person is no conflict copy.
    saves: VecDeque<Save>,
    /// Its path as the drive spells it.
    own: PathBuf,
    /// Whether it was counted as saved while the drive was off.
    saved: bool,
    /// The name with "conflict" that an older save of it got, and that one's stamp: the next one takes its place.
    beside: Option<(PathBuf, String)>,
    /// Why the last try failed.
    why: Option<String>,
}

impl Waiting {
    /// The cloud has the oldest one under this name, with this stamp. The next one goes over it, and so does this one when a program
    /// saves it here once more in this moment.
    fn went_in(&mut self, name: &Path, stamp: &str) {
        for s in self.saves.iter_mut().take(2).filter(|_| name == self.own) {
            s.set_over(s.over.iter().flatten().filter(|o| *o != stamp).cloned().chain([stamp.into()]).collect());
        }
    }

    /// Whether the oldest one may take the place of the file with this name and stamp: one that it was made from, or that a later one
    /// was.
    fn may_replace(&self, name: &Path, stamp: &str) -> bool {
        if name != self.own {
            return self.beside.as_ref().is_some_and(|(n, s)| n == name && s == stamp);
        }
        let first = self.saves.front();
        first.is_some_and(|f| f.may_replace(stamp) || f.upload && self.saves.iter().skip(1).any(|s| s.may_replace(stamp)))
    }
}

/// All that waits, by its path in the drive.
fn all_waiting(places: &[PathBuf]) -> BTreeMap<PathBuf, Waiting> {
    let mut out: BTreeMap<PathBuf, Waiting> = BTreeMap::new();
    for (_, saved, base) in batches(places) {
        for rel in files_in(&base) {
            let from = base.join(&rel);
            if !saved && rel.ends_with(HALF) {
                // the version before was cut off while it copied this one: the file itself is still where it was
                let _ = fs::remove_file(from);
                continue;
            }
            let (len, at) = fs::symlink_metadata(&from).map_or((0, 0), |m| (m.len(), m.modified().map_or(0, seconds)));
            let mut save = Save { from, base: base.clone(), upload: !saved, len, at, over: Some(vec![]), sent: None };
            let here = save.from.strip_prefix(save.place()).unwrap_or(&rel).to_string_lossy();
            if let Some(n) = note(&save.from).filter(|n| n.at.as_ref().map_or(!saved, |at| *at == here)) {
                save.over = n.over;
            }
            let w = out.entry(rel).or_insert_with_key(|rel| Waiting { own: rel.clone(), ..Waiting::default() });
            w.saves.push_back(save);
        }
    }
    out
}

/// A waiting file as it was when it was looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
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

    fn stamp(&self) -> String {
        stamp(self.len as i64, seconds(self.at))
    }
}

/// A file as rclone sees it.
struct There {
    len: i64,
    at: i64,
    sum: Option<String>,
}

/// What there is to do with a waiting file.
enum Next {
    /// The cloud has it, with this stamp.
    Done(String),
    /// It is to be uploaded, with these settings of rclone.
    Send(&'static str),
}

/// A file on its way into the cloud.
struct Going {
    rel: PathBuf,
    name: PathBuf,
    job: OsString,
    seen: Seen,
    /// rclone reads this very file, whatever gets its name.
    _file: File,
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
    /// How many could not go in when that was last told: told again only when it is more.
    left: usize,
    /// The same for how many are on their way.
    sent: usize,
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

    /// The notification's text; None when there is nothing new to say. `left`: how many did not go in, and why.
    fn words(&self, left: usize, why: &BTreeSet<&str>, place: &str) -> Option<String> {
        let mut out = vec![];
        match self.saved {
            0 => {}
            1 => out.push(format!("{} is in the drive now. You saved it while the drive was off.", self.name)),
            n => out.push(format!("{n} files are in the drive now. You saved them while it was off.")),
        }
        if self.beside > 0 {
            out.push(format!("{} got \"conflict\" in the name: the drive had something else of that name.", files(self.beside)));
        }
        if left > self.left {
            let (n, why, are) =
                (files(left), why.iter().copied().collect::<Vec<_>>().join(", "), if left == 1 { "It is" } else { "They are" });
            out.push(format!("{n} could not go in yet ({why}). {are} kept in {place} and tried again."));
        }
        (!out.is_empty()).then(|| out.join(" "))
    }
}

fn files(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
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
    let mark = format!(" (conflict from {})", datetime(at).replace(':', "."));
    let (rel, stem, ext) = (rel.to_path_buf(), stem.to_string(), ext.to_string());
    (0..).map(move |n| {
        let end = match n {
            0 => return rel.clone(),
            1 => format!("{mark}{ext}"),
            n => format!("{mark} ({n}){ext}"),
        };
        rel.with_file_name(format!("{}{end}", &stem[..stem.floor_char_boundary(255 - end.len())]))
    })
}

/// The path as the drive in `folder` spells it. A Mac writes an accent as a letter of its own: rclone's mount finds such a file or
/// folder by the usual spelling too, but in the cloud that would make a second one. Which one it found shows by its size and time.
fn spelled(folder: &Path, rel: &Path) -> io::Result<PathBuf> {
    let mut out = PathBuf::new();
    for part in rel {
        let dir = folder.join(&out);
        let mut name = part.to_os_string();
        if let Some(found) = if part.is_ascii() { None } else { fileops::there(&dir.join(part))? } {
            let all = fs::read_dir(&dir)?.map(|e| e.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>()?;
            let is = |m: fs::Metadata| m.is_dir() == found.is_dir() && m.len() == found.len() && m.mtime() == found.mtime();
            let mut like = all.iter().filter(|n| !n.is_ascii() && fs::symlink_metadata(dir.join(n)).is_ok_and(is));
            if let (false, Some(n), None) = (all.contains(&name), like.next(), like.next()) {
                name.clone_from(n);
            }
        }
        out.push(name);
    }
    Ok(out)
}

/// The files below `folder` that a program has open for writing.
fn being_written(folder: &Path) -> HashSet<PathBuf> {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    let list = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let written = |handle: PathBuf| {
        let rel = fs::read_link(&handle).ok()?.strip_prefix(&folder).ok()?.to_path_buf();
        let info = fs::read_to_string(handle.to_string_lossy().replacen("/fd/", "/fdinfo/", 1)).unwrap_or_default();
        let flags = info.lines().find_map(|l| i32::from_str_radix(l.strip_prefix("flags:")?.trim(), 8).ok());
        // one that cannot be told counts as well
        flags.is_none_or(|f| f & libc::O_ACCMODE != libc::O_RDONLY).then_some(rel)
    };
    list("/proc".into()).flat_map(|p| list(p.join("fd"))).filter_map(written).collect()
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

/// Whether a part of the file was never written. An earlier version also set aside files whose parts were not all here, and dropped the
/// records that said so: rclone leaves a hole in the file where a part is missing.
fn has_hole(f: &File, len: u64) -> bool {
    // SAFETY: a plain call on an open handle
    let hole = unsafe { libc::lseek(f.as_raw_fd(), 0, libc::SEEK_HOLE) };
    // every file ends in one
    u64::try_from(hole).is_ok_and(|at| at < len)
}

/// Opens a waiting file in the folder it was found in. A folder on the way that is a link by now leads out of the waiting place: what
/// is behind it is no waiting file.
fn open_waiting(save: &Save) -> io::Result<(File, Seen)> {
    let file = File::options().read(true).custom_flags(libc::O_NOFOLLOW).open(&save.from)?;
    let seen = at_rest(&file)?;
    let there = real_folder(save)?.meta(save.from.file_name().unwrap_or_default())?;
    if there.id != seen.id {
        return Err(io::Error::other("changed meanwhile"));
    }
    Ok((file, seen))
}

/// The folder a waiting file is in, with no link between it and the waiting place.
fn real_folder(save: &Save) -> io::Result<Dir> {
    let folder = save.from.parent().and_then(|d| d.strip_prefix(save.place()).ok()).unwrap_or(Path::new(""));
    Dir::root(save.place())?.open(folder).map_err(|e| match e.kind() {
        ErrorKind::NotFound => e,
        kind => io::Error::new(kind, dir::why(&e)),
    })
}

/// Deletes a waiting file that is in the cloud, if it still is the file that was looked at and no program writes it. A program may
/// save in this very moment. So the file is taken to where none looks for it, and deleted when it is the right one there. That is a
/// waiting folder as well: a run that is cut off here leaves nothing behind that is not found again.
fn remove(save: &Save, seen: &Seen) -> io::Result<()> {
    let name = save.base.file_name().unwrap_or_default().to_string_lossy();
    let base = fileops::unique_path(save.place(), &format!("{name} out"))?;
    let out = Save { from: base.join(save.from.strip_prefix(&save.base).unwrap_or(&save.from)), base, ..save.clone() };
    fs::create_dir_all(out.from.parent().unwrap_or(&out.base))?;
    let done =
        fs::rename(&save.from, &out.from).and_then(|()| seen.still(&open_waiting(&out)?.1)).and_then(|()| fs::remove_file(&out.from));
    if done.is_err() {
        // when something has its name by now, it waits where it is
        let _ = fileops::rename_no_replace(&out.from, &save.from);
    }
    prune(&out.from, &out.base);
    done?;
    prune(&save.from, &save.base);
    Ok(())
}

/// One run of `bring_in`.
struct Run<'a, D> {
    drive: &'a D,
    /// The first waiting place.
    place: &'a Path,
    /// Everything that is not in, the paths of it whose turn it is, and the files on their way.
    files: BTreeMap<PathBuf, Waiting>,
    todo: VecDeque<PathBuf>,
    going: Vec<Going>,
    /// How many failed in a row, and how long the next pause is.
    failed: usize,
    retry: Duration,
    tally: Tally,
    /// Whether it was told that files are on their way, and what became of them.
    started: bool,
    told: bool,
    /// How long it has waited, and when it asked for the mount's changes last.
    waited: Duration,
    asked: Duration,
}

/// Sends everything that waits in `places` into the cloud, and tells the person what became of it. What the cloud does not take is
/// tried again after longer and longer pauses, for as long as the drive is on; the rest waits for the next start.
pub fn bring_in(places: &[PathBuf], drive: &impl Drive) {
    let Some(place) = places.first() else { return };
    let _ = fs::create_dir_all(place);
    // one run at a time: a second one waits here for the first
    let _lock = File::open(place).and_then(|f| f.lock().map(|()| f));
    // a program that opens a file in the moment `at_rest` looks at it must not end this one
    // SAFETY: ignoring a signal touches no memory
    unsafe { libc::signal(libc::SIGIO, libc::SIG_IGN) };
    if let Err(e) = keep_taken(places) {
        eprintln!("cannot keep what was set aside: {e}");
    }
    let files = all_waiting(places);
    // big files last, so that they hold up no small one
    let mut todo: Vec<PathBuf> = files.keys().cloned().collect();
    todo.sort_by_key(|rel| files[rel].saves.iter().map(|s| s.len).sum::<u64>());
    let (todo, going, tally) = (todo.into(), vec![], Tally::load(place));
    let (failed, retry, waited, asked) = (0, RETRY_FIRST, Duration::ZERO, Duration::ZERO);
    Run { drive, place, files, todo, going, failed, retry, tally, started: false, told: false, waited, asked }.all();
    for p in places {
        let _ = fs::remove_dir(p);
    }
}

impl<D: Drive> Run<'_, D> {
    /// None when the drive went away before everything was in it.
    fn all(&mut self) -> Option<()> {
        // nothing is on its way into a drive that is not there
        if !self.drive.mounted() {
            return None;
        }
        // what a run that was killed had on its way could come in after a newer save of the same file
        self.stop_all();
        let mut pause = SOON;
        loop {
            let mut moved = false;
            for i in (0..self.going.len()).rev() {
                let Some(done) = self.ended(&self.going[i].job) else { continue };
                let g = self.going.swap_remove(i);
                moved = true;
                if let (Ok(_), Some(w)) = (&done, self.files.get_mut(&g.rel)) {
                    w.saves[0].sent = Some(g.seen);
                    w.went_in(&g.name, &g.seen.stamp());
                }
                let done = done.and_then(|_| self.bring(&g.rel));
                self.after(g.rel, done);
            }
            while self.going.len() < TOGETHER && self.failed < self.todo.len().min(FAILURES) {
                let rel = self.todo.pop_front()?;
                let done = self.bring(&rel);
                self.after(rel, done);
                moved = true;
            }
            if !self.going.is_empty() {
                // while the cloud refuses that is no news
                if self.waited >= RETRY_FIRST && self.retry == RETRY_FIRST {
                    self.tell_start();
                }
                pause = if moved { SOON } else { (pause * 3 / 2).min(LOOK) };
                self.wait(pause)?;
            } else if self.todo.is_empty() {
                self.tell();
                return Some(());
            } else if self.failed >= self.todo.len().min(FAILURES) {
                // the failure of a drive that went away is none of the files'
                if !self.drive.mounted() {
                    return None;
                }
                // what is over in a moment is no news
                if !self.told && self.waited >= RETRY_FIRST {
                    self.tell();
                }
                self.wait(self.retry)?;
                self.retry = (self.retry * 2).min(RETRY_MOST);
                self.failed = 0;
            }
        }
    }

    /// What follows a step with a path: `done` says whether its oldest save is in the drive or on its way, or why neither.
    fn after(&mut self, rel: PathBuf, done: io::Result<bool>) {
        let Some(w) = self.files.get_mut(&rel) else { return };
        let gone = |s: &Save| fs::symlink_metadata(&s.from).is_err_and(|e| e.kind() == ErrorKind::NotFound);
        match done {
            Ok(false) => return,
            Ok(true) => (self.failed, self.retry) = (0, RETRY_FIRST),
            // somebody took it out of here
            Err(_) if w.saves.front().is_none_or(gone) => {}
            Err(e) => {
                eprintln!("not in the drive yet: {}: {e}", rel.display());
                // what is in the way of an older save holds up no newer one: its turn comes at the next start
                if e.kind() == CLOUD || w.saves.len() == 1 {
                    w.why = Some(if e.kind() == CLOUD { REFUSED.into() } else { fileops::reason(&e) });
                    if e.kind() != ErrorKind::Unsupported {
                        self.failed += 1;
                        self.todo.push_back(rel);
                    }
                    return;
                }
            }
        }
        w.saves.pop_front();
        if !w.saves.is_empty() {
            return self.todo.push_front(rel);
        }
        self.files.remove(&rel);
        self.tally.save(self.place);
    }

    /// Finds out where the oldest save of a path goes, and sends it there. True when it is there already, and gone from here.
    fn bring(&mut self, rel: &Path) -> io::Result<bool> {
        let Some(save) = self.files.get(rel).and_then(|w| w.saves.front()).cloned() else { return Ok(true) };
        let kind = fs::symlink_metadata(&save.from)?.file_type();
        let own = spelled(self.drive.folder(), rel).map_err(|e| cloud_error(&e.to_string()))?;
        if let Some(w) = self.files.get_mut(rel) {
            w.own.clone_from(&own);
        }
        if kind.is_dir() {
            real_folder(&save)?;
            // one that cannot be read is no empty one
            fs::read_dir(&save.from)?;
            self.call("operations/mkdir", &[("fs", OsStr::new(DRIVE)), ("remote", own.as_os_str())])?;
            self.show(&own)?;
            fs::remove_dir(&save.from)?;
            prune(&save.from, &save.base);
            return Ok(true);
        }
        if !kind.is_file() {
            return Err(io::Error::new(ErrorKind::Unsupported, "links cannot be kept there"));
        }
        let (file, seen) = open_waiting(&save)?;
        if save.upload && note(&save.from).is_none() && has_hole(&file, seen.len) {
            return Err(io::Error::new(ErrorKind::Unsupported, "a part is missing"));
        }
        let (name, how) = match self.look(rel, &own, &file, &seen)? {
            (name, Next::Done(stamp)) => return self.in_the_cloud(rel, &save, &seen, name, &stamp).map(|()| true),
            (name, Next::Send(how)) => (name, how),
        };
        if save.sent == Some(seen) {
            // once more, and there would be a conflict copy more each time
            return Err(io::Error::new(ErrorKind::Unsupported, "the drive did not keep it as it is"));
        }
        let (own_files, handle) = (own_files(), file.as_raw_fd().to_string());
        let with = [
            ("srcFs", OsStr::new(&own_files)),
            ("srcRemote", OsStr::new(&handle)),
            ("dstFs", OsStr::new(DRIVE)),
            ("dstRemote", name.as_os_str()),
            ("_config", OsStr::new(how)),
        ];
        // without an answer it may be on its way all the same
        let job = self.start("operations/copyfile", &with).inspect_err(|_| self.stop_all())?;
        self.going.push(Going { rel: rel.to_path_buf(), name, job, seen, _file: file });
        Ok(false)
    }

    /// The cloud has the oldest save of a path: it goes from here, and is counted. A file counts once, however often it was saved.
    fn in_the_cloud(&mut self, rel: &Path, save: &Save, seen: &Seen, name: PathBuf, stamp: &str) -> io::Result<()> {
        let Some(w) = self.files.get_mut(rel) else { return Ok(()) };
        w.went_in(&name, stamp);
        remove(save, seen)?;
        if !save.upload && !std::mem::replace(&mut w.saved, true) {
            self.tally.saved += 1;
            self.tally.name = rel.file_name().unwrap_or_default().to_string_lossy().into_owned();
        }
        if name != w.own && w.beside.replace((name, stamp.into())).is_none() {
            self.tally.beside += 1;
        }
        Ok(())
    }

    /// Where a waiting file goes, so that nothing in the drive is lost: the first of its names where the cloud has this very file already,
    /// or nothing, or a file that it may replace. The answers are the cloud's.
    fn look(&mut self, rel: &Path, own: &Path, file: &File, seen: &Seen) -> io::Result<(PathBuf, Next)> {
        let beside = self.files.get(rel).and_then(|w| w.beside.clone()).map(|(name, _)| name);
        for name in [own.to_path_buf()].into_iter().chain(beside).chain(names(own, seen.at).skip(1)) {
            let there = self.stat(DRIVE, name.as_os_str())?;
            let Some(w) = self.files.get_mut(rel) else { break };
            // when rclone's record did not say what a change was made from: what the cloud has at the first look, if it is not newer
            for s in w.saves.iter_mut().filter(|s| name == own && s.over.is_none()) {
                s.set_over(there.iter().filter(|t| t.at <= s.at).map(|t| stamp(t.len, t.at)).collect());
            }
            let same = match &there {
                Some(t) => self.same(rel, &name, t, file, seen)?,
                None => false,
            };
            // after an upload that failed: one to the name of a folder always does
            let folder = there.is_none() && self.files.get(rel).is_some_and(|w| w.why.is_some()) && self.is_folder(&name)?;
            if same {
                self.show(&name)?;
            }
            // Asked last. Who opens the file from now on finds the one the cloud has, and what was saved before waits in rclone's queue
            let busy = self.changes()?.contains(&name) || being_written(self.drive.folder()).contains(&name);
            let Some(w) = self.files.get(rel) else { break };
            match there {
                Some(_) if same && busy => return Err(io::Error::other("it is being changed in the drive")),
                Some(t) if same => return Ok((name, Next::Done(stamp(t.len, t.at)))),
                // rclone skips a file of the same size and time
                Some(t) if !busy && w.may_replace(&name, &stamp(t.len, t.at)) => return Ok((name, Next::Send(r#"{"IgnoreTimes":true}"#))),
                // and stops when something is there by now
                None if !folder && !busy => return Ok((name, Next::Send(r#"{"Immutable":true}"#))),
                _ => {}
            }
        }
        Err(ErrorKind::NotFound.into())
    }

    /// Whether the cloud's file is this very one: by the checksum when the cloud has one, else by size and time.
    fn same(&mut self, rel: &Path, name: &Path, there: &There, file: &File, seen: &Seen) -> io::Result<bool> {
        if there.len != seen.len as i64 {
            return Ok(false);
        }
        if there.sum.is_some() {
            let here = self.stat(&own_files(), OsStr::new(&file.as_raw_fd().to_string()))?;
            seen.still(&at_rest(file)?)?;
            return Ok(here.is_some_and(|h| h.sum == there.sum));
        }
        // a change that kept the size and time of the file it was made from looks like that one until it is uploaded
        let w = self.files.get(rel);
        let new = w.is_some_and(|w| w.saves.front().is_some_and(|s| s.sent == Some(*seen)) || !w.may_replace(name, &seen.stamp()));
        Ok(new && stamp(there.len, there.at) == seen.stamp())
    }

    /// Asks rclone for a file. None only when it is not there: an error is no answer.
    fn stat(&mut self, fs: &str, name: &OsStr) -> io::Result<Option<There>> {
        // without "filesOnly" rclone takes an error for a file that is not there
        let opt = r#"{"filesOnly":true,"noMimeType":true,"showHash":true,"hashTypes":["sha1"]}"#;
        let answer = self.call("operations/stat", &[("fs", OsStr::new(fs)), ("remote", name), ("opt", OsStr::new(opt))])?;
        if answer.get("item") == Some(&Value::Null) {
            return Ok(None);
        }
        let read = |item: &Value| {
            let sum = item.get("Hashes").and_then(|h| h.get("sha1")?.as_str()).filter(|s| !s.is_empty()).map(str::to_lowercase);
            Some(There { len: item.get("Size")?.as_i64()?, at: read_date(item.get("ModTime")?.as_str()?)?, sum })
        };
        answer.get("item").and_then(read).map(Some).ok_or_else(|| cloud_error("rclone's answer says nothing of the file"))
    }

    /// Whether the cloud has a folder of that name.
    fn is_folder(&mut self, name: &Path) -> io::Result<bool> {
        match self.call("operations/list", &[("fs", OsStr::new(DRIVE)), ("remote", name.as_os_str())]) {
            Err(e) if e.to_string().contains("directory not found") => Ok(false),
            answer => answer.map(|_| true),
        }
    }

    /// Makes the mounted folder show what the cloud has under a name, in folders that may be new.
    fn show(&self, name: &Path) -> io::Result<()> {
        let all = name.ancestors().filter(|p| !p.as_os_str().is_empty()).enumerate();
        let all: Vec<(String, &OsStr)> = all.map(|(i, p)| (format!("file{i}"), p.as_os_str())).collect();
        self.ask("vfs/forget", &all.iter().map(|(key, p)| (key.as_str(), *p)).collect::<Vec<_>>()).map(|_| ())
    }

    /// The files of the drive that the mount has to upload. A waiting one replaces nothing that was saved there after it.
    fn changes(&mut self) -> io::Result<HashSet<PathBuf>> {
        self.asked = self.waited;
        let answer = self.ask("vfs/queue", &[])?;
        let queue = answer.get("queue").and_then(Value::as_array).ok_or_else(|| cloud_error("rclone's answer has no queue"))?;
        let names: HashSet<PathBuf> = queue.iter().filter_map(|i| i.get("name")?.as_str()).map(PathBuf::from).collect();
        for s in self.files.values_mut().filter(|w| names.contains(&w.own)).flat_map(|w| &mut w.saves) {
            s.set_over(vec![]);
            s.sent = None;
        }
        for g in self.going.iter().filter(|g| names.contains(&g.name)) {
            let _ = self.ask("job/stop", &[("jobid", &g.job)]);
        }
        Ok(names)
    }

    /// Asks rclone for something that takes its time, and waits for the answer.
    fn call(&mut self, call: &str, with: &[(&str, &OsStr)]) -> io::Result<Value> {
        let job = self.start(call, with)?;
        let (mut pause, until) = (SOON, self.waited + ANSWER);
        loop {
            if let Some(done) = self.ended(&job) {
                return done;
            }
            // a big file here may take longer to be read
            if self.waited > until && with.iter().any(|(_, v)| *v == DRIVE) {
                let _ = self.ask("job/stop", &[("jobid", &job)]);
                return Err(cloud_error("the cloud does not answer"));
            }
            self.wait(pause).ok_or_else(|| cloud_error("the drive went away"))?;
            pause = (pause * 3 / 2).min(LOOK);
        }
    }

    /// Lets rclone begin with something, and returns its number.
    fn start(&self, call: &str, with: &[(&str, &OsStr)]) -> io::Result<OsString> {
        let answer = self.ask(call, &[with, &[("_async", OsStr::new("true")), ("_group", OsStr::new(GROUP))]].concat())?;
        let job = answer.get("jobid").and_then(Value::as_u64).map(|n| n.to_string().into());
        job.ok_or_else(|| cloud_error("rclone's answer has no number"))
    }

    /// What came of it; None while rclone is at it.
    fn ended(&self, job: &OsStr) -> Option<io::Result<Value>> {
        let answer = match self.ask("job/status", &[("jobid", job)]) {
            Ok(answer) => answer,
            Err(e) => return Some(Err(e)),
        };
        let is = |what: &str| answer.get(what).and_then(Value::as_bool);
        match (is("finished"), is("success")) {
            (Some(false), _) => None,
            (_, Some(true)) => Some(Ok(answer.get("output").cloned().unwrap_or_default())),
            _ => Some(Err(cloud_error(answer.get("error").and_then(Value::as_str).unwrap_or("rclone does not say why")))),
        }
    }

    fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> io::Result<Value> {
        self.drive.ask(call, with).map_err(|e| cloud_error(&e))
    }

    fn stop_all(&self) {
        let _ = self.ask("job/stopgroup", &[("group", OsStr::new(GROUP))]);
    }

    /// None when the drive went away.
    fn wait(&mut self, time: Duration) -> Option<()> {
        let until = self.waited + time;
        while self.waited < until {
            let step = (until - self.waited).min(LOOK);
            self.drive.wait(step);
            self.waited += step;
            if self.waited >= self.asked + LOOK {
                if !self.drive.mounted() {
                    return None;
                }
                let _ = self.changes();
            }
        }
        Some(())
    }

    /// The files that are not in yet, and the place where the first one waits.
    fn not_in(&self) -> (Vec<&Waiting>, String) {
        let files: Vec<&Waiting> = self.files.values().filter(|w| w.saves.front().is_some_and(|s| !s.from.is_dir())).collect();
        let place = files.first().and_then(|w| w.saves.front()).map_or(self.place, Save::place);
        (files, short(place))
    }

    /// Says that files are on their way, once, when that takes longer. It is tried again with the next look when there is no desktop yet.
    fn tell_start(&mut self) {
        if self.started || self.told {
            return;
        }
        let (left, place) = self.not_in();
        let n = left.len();
        let (is, they_are) = if n == 1 { ("is", "it is") } else { ("are", "they are") };
        // what was on its way or refused at the last start already is no news
        self.started = n <= self.tally.left.max(self.tally.sent)
            || self.drive.tell(&format!("{} {is} being uploaded to the drive. Until that is done {they_are} kept in {place}.", files(n)));
        if self.started {
            self.tally.sent = n;
            self.tally.save(self.place);
        }
    }

    /// Says what became of the files: once nothing moves any more, and what came after that at the end. What could not be told is kept,
    /// for the next look or the next start.
    fn tell(&mut self) {
        let (files, place) = self.not_in();
        let left = files.len();
        let why = files.iter().filter_map(|w| w.why.as_deref()).collect();
        self.told = self.tally.words(left, &why, &place).is_none_or(|text| self.say(&text));
        if self.told {
            self.tally = Tally { left, sent: self.tally.sent.min(left), ..Tally::default() };
        }
        self.tally.save(self.place);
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

/// The files this program has open, as a folder of rclone's.
fn own_files() -> String {
    format!(":local,copy_links=true:/proc/{}/fd", std::process::id())
}

// ---------------------------------------------------------------- what the window shows

/// The files that were set aside in `place`, by their paths in the drive.
fn set_aside_in(place: &Path) -> Vec<PathBuf> {
    let batches = fs::read_dir(place).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
    let files = |b: PathBuf| files_in(&b).into_iter().filter(move |rel| fs::symlink_metadata(b.join(rel)).is_ok_and(|m| !m.is_dir()));
    batches.flat_map(files).collect()
}

/// The paths in the drive of what waits in `places`, until it is uploaded.
pub fn waiting_names(places: &[PathBuf]) -> HashSet<PathBuf> {
    places.iter().flat_map(|p| set_aside_in(p)).collect()
}

/// Whether this file of the drive waits in `places`, or something of this folder.
pub fn waits(places: &[PathBuf], rel: &Path) -> bool {
    let mut batches = places.iter().filter_map(|p| fs::read_dir(p).ok()).flatten().flatten();
    batches.any(|b| fs::symlink_metadata(b.path().join(rel)).is_ok())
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
    let aside = places.iter().map(|p| (set_aside_in(p).into_iter().filter(|rel| names.insert(rel.clone())).count(), p.as_path()));
    let mut out = NotIn { files: cached, at: None };
    for (n, at) in aside.chain([(here, folder)]).filter(|(n, _)| *n > 0) {
        out.files += n;
        out.at.get_or_insert_with(|| at.to_path_buf());
    }
    out
}

#[cfg(test)]
#[path = "../tests/rclone/mod.rs"]
mod rclone;

#[cfg(test)]
mod tests {
    use super::rclone::Rclone;
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::slice::from_ref;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("minos-held-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn day(n: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(n * 86_400)
    }

    fn write_at(p: &Path, text: &str, at: SystemTime) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
        File::options().write(true).open(p).unwrap().set_modified(at).unwrap();
    }

    fn write(p: &Path, text: &str) {
        write_at(p, text, day(20));
    }

    /// Saves a file as most programs do: a new one, renamed over the old one.
    fn save(p: &Path, text: &str) {
        write_at(&p.with_extension("new"), text, day(21));
        fs::rename(p.with_extension("new"), p).unwrap();
    }

    fn read(p: &Path) -> String {
        fs::read_to_string(p).unwrap_or_else(|e| format!("{}: {e}", p.display()))
    }

    /// Every file below `dir` with what is in it: "Docs/a.txt=text".
    fn all_in(dir: &Path) -> Vec<String> {
        let files = files_in(dir).into_iter().filter(|f| !dir.join(f).is_dir());
        files.map(|f| format!("{}={}", f.display(), read(&dir.join(&f)))).collect()
    }

    type Then = Box<dyn FnOnce(&Fake)>;

    /// The drive with a stand-in for rclone (its cloud is a folder too), and a clock that does not wait.
    struct Fake {
        root: PathBuf,
        place: PathBuf,
        folder: PathBuf,
        rclone: RefCell<Rclone>,
        /// How long the drive stays on.
        until: Cell<Duration>,
        /// Whether rclone's control connection is there.
        answers: Cell<bool>,
        desktop: Cell<bool>,
        clock: Cell<Duration>,
        told: RefCell<Vec<String>>,
        /// What was asked for, with the time.
        asked: RefCell<Vec<(u64, String)>>,
        /// What somebody else does right before the call that begins with this text, and after so many seconds, once for each.
        before: RefCell<Vec<(&'static str, Then)>>,
        later: RefCell<Vec<(u64, Then)>>,
    }

    impl Fake {
        fn new(name: &str) -> Fake {
            let root = tmp(name);
            let (folder, cloud) = (root.join("ProtonDrive"), root.join("cloud"));
            fs::create_dir_all(&folder).unwrap();
            fs::create_dir_all(&cloud).unwrap();
            Fake {
                place: root.join("place"),
                rclone: RefCell::new(Rclone::new(&cloud, &folder)),
                root,
                folder,
                until: Cell::new(Duration::from_secs(8 * 3600)),
                answers: Cell::new(true),
                desktop: Cell::new(true),
                clock: Default::default(),
                told: Default::default(),
                asked: Default::default(),
                before: Default::default(),
                later: Default::default(),
            }
        }

        /// Puts a file into the cloud, as another computer does, and shows it here.
        fn in_cloud(&self, rel: &str, text: &str, at: SystemTime) {
            write_at(&self.root.join("cloud").join(rel), text, at);
            write_at(&self.folder.join(rel), text, at);
        }

        /// A change that rclone did not upload, as its cache keeps it. `from`: the file of the cloud it was made to.
        fn unsent(&self, rel: &str, text: &str, at: SystemTime, from: &str) {
            write_at(&self.root.join("vfs").join(rel), text, at);
            let parts = if text.is_empty() { "null".into() } else { format!(r#"[{{"Pos":0,"Size":{}}}]"#, text.len()) };
            let record = format!(r#"{{"Size":{},"Rs":{parts},"Fingerprint":"{from}","Dirty":true}}"#, text.len());
            write(&self.root.join("vfsMeta").join(rel), &record);
        }

        fn park(&self) -> usize {
            park(&self.root.join("vfs"), &self.root.join("vfsMeta"), from_ref(&self.place)).unwrap()
        }

        /// A file that was saved while the drive was off and is set aside.
        fn saved(&self, rel: &str, text: &str) -> PathBuf {
            let p = self.place.join("saved 2026-12-20 10-00-00").join(rel);
            write(&p, text);
            p
        }

        /// Once the drive is on, until everything is in it or it goes off. Returns what was told.
        fn bring_in(&self) -> Vec<String> {
            self.clock.take();
            self.asked.take();
            bring_in(from_ref(&self.place), self);
            self.told.take()
        }

        fn before(&self, call: &'static str, then: impl FnOnce(&Fake) + 'static) {
            self.before.borrow_mut().push((call, Box::new(then)));
        }

        fn later(&self, seconds: u64, then: impl FnOnce(&Fake) + 'static) {
            self.later.borrow_mut().push((seconds, Box::new(then)));
        }

        fn cloud(&self) -> Vec<String> {
            let mut all = all_in(&self.root.join("cloud"));
            all.sort();
            all
        }

        /// What waits, but the note of what is to be told.
        fn waits(&self) -> Vec<String> {
            let mut all: Vec<String> = all_in(&self.place).into_iter().filter(|f| !f.starts_with(TALLY)).collect();
            all.iter_mut().for_each(|f| *f = f.split_once('/').unwrap().1.to_string());
            all
        }

        /// The names under which files were sent, with the time of each.
        fn sent(&self) -> Vec<(u64, String)> {
            let asked = self.asked.borrow();
            asked.iter().filter_map(|(at, call)| Some((*at, call.strip_prefix("operations/copyfile ")?.to_string()))).collect()
        }

        /// The end of a sentence that says why something waits.
        fn kept(&self) -> String {
            format!("kept in {} and tried again.", self.place.display())
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            if !std::thread::panicking() {
                let _ = fs::remove_dir_all(&self.root);
            }
        }
    }

    impl Drive for Fake {
        fn folder(&self) -> &Path {
            &self.folder
        }
        fn mounted(&self) -> bool {
            self.clock.get() < self.until.get()
        }
        fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> Result<Value, String> {
            if !self.answers.get() {
                return Err("no answer from rclone: No such file or directory (os error 2)".into());
            }
            let with: rclone::With = with.iter().map(|(k, v)| (k.to_string(), v.to_os_string())).collect();
            let name = ["dstRemote", "remote", "file0"].iter().find_map(|k| with.get(*k)).cloned().unwrap_or_default();
            let what = format!("{call} {}", name.to_string_lossy());
            let first = self.before.borrow().iter().position(|(call, _)| what.starts_with(call));
            if let Some(i) = first {
                let (_, then) = self.before.borrow_mut().remove(i);
                then(self);
            }
            self.asked.borrow_mut().push((self.clock.get().as_secs(), what));
            self.rclone.borrow_mut().ask(call, &with)
        }
        fn wait(&self, time: Duration) {
            self.clock.set(self.clock.get() + time);
            let due = |(at, _): &(u64, Then)| self.clock.get() >= Duration::from_secs(*at);
            let first = self.later.borrow().iter().position(due);
            if let Some(i) = first {
                let (_, then) = self.later.borrow_mut().remove(i);
                then(self);
            }
        }
        fn tell(&self, text: &str) -> bool {
            if self.desktop.get() {
                self.told.borrow_mut().push(text.to_string());
            }
            self.desktop.get()
        }
    }

    // ---- before rclone starts

    #[test]
    fn every_waiting_upload_is_set_aside_and_only_that() {
        let d = Fake::new("park");
        // one is enough: rclone can lose it at the next start
        d.unsent("Docs/one.txt", "one", day(20), "");
        d.unsent("Docs/empty", "", day(20), "");
        // rclone has fetched and changed only a part of these: the rest of the file is zeros here
        for (name, record) in [
            ("a", r#"{"Size":6,"Rs":[{"Pos":0,"Size":2}],"Dirty":true}"#),
            ("b", r#"{"Size":6,"Rs":[{"Pos":0,"Size":2},{"Pos":3,"Size":3}],"Dirty":true}"#),
            ("c", r#"{"Size":6,"Rs":null,"Dirty":true}"#),
            // written on before it was fetched
            ("d", r#"{"Size":5,"Rs":[{"Pos":0,"Size":4}],"Dirty":true}"#),
            // uploaded already
            ("e", r#"{"Size":6,"Rs":[{"Pos":0,"Size":6}],"Dirty":false}"#),
        ] {
            write(&d.root.join("vfs/parts").join(name), "a part");
            write(&d.root.join("vfsMeta/parts").join(name), record);
        }
        // nothing can be taken out of this folder (but by root)
        d.unsent("Locked/a.txt", "locked", day(20), "");
        let mode = |m| fs::set_permissions(d.root.join("vfs/Locked"), fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let done = park(&d.root.join("vfs"), &d.root.join("vfsMeta"), from_ref(&d.place));
        mode(0o755);
        assert!(done.is_err() && d.waits() == ["Docs/empty=", "Docs/one.txt=one"], "{done:?} {:?}", d.waits());
        let left = ["Locked/a.txt", "parts/a", "parts/b", "parts/c", "parts/d", "parts/e"].map(PathBuf::from);
        let files = |dir: &str| files_in(&d.root.join(dir)).into_iter().filter(|f| !f.ends_with("Docs")).collect::<Vec<_>>();
        assert_eq!((files("vfs"), files("vfsMeta")), (left.to_vec(), left.to_vec()), "with its record");
    }

    #[test]
    fn a_save_that_rclone_had_no_time_to_note_waits_and_goes_in_beside() {
        let d = Fake::new("behind");
        // the drive was stopped right after each one: rclone's record is from when the file was opened, or from the save before
        for (name, text, record) in [
            ("longer", "a longer text", r#""Size":6,"Rs":[{"Pos":0,"Size":6}]"#),
            ("new", "a text", r#""Size":0,"Rs":null"#),
            ("shorter", "text", r#""Size":6,"Rs":[{"Pos":0,"Size":6}]"#),
        ] {
            d.in_cloud(name, "old", day(10));
            write(&d.root.join("vfs").join(name), text);
            let from = r#""Fingerprint":"3,1970-01-11 00:00:00 +0000 UTC""#;
            write(&d.root.join("vfsMeta").join(name), &format!(r#"{{{record},{from},"Dirty":true}}"#));
        }
        assert_eq!(d.park(), 3);
        assert_eq!(d.bring_in(), ["3 files got \"conflict\" in the name: the drive had something else of that name."]);
        // a crash may have cut the save off: half a file is no reason to replace a whole one
        let beside = |name: &str, text: &str| [format!("{name} (conflict from 1970-01-21 00.00)={text}"), format!("{name}=old")];
        assert_eq!(d.cloud(), [beside("longer", "a longer text"), beside("new", "a text"), beside("shorter", "text")].concat());
    }

    #[test]
    fn what_is_set_aside_later_sorts_behind_what_waits() {
        let d = Fake::new("dated");
        for text in ["first", "second", "third"] {
            d.unsent("a.txt", text, day(20), "");
            assert_eq!(d.park(), 1);
        }
        // the clock was wrong when this one was set aside
        fs::create_dir_all(d.place.join("uploads 2036-01-01 00-00-00")).unwrap();
        fs::rename(d.place.join(&files_in(&d.place)[2]), d.place.join("uploads 2036-01-01 00-00-00/a.txt")).unwrap();
        d.unsent("a.txt", "fourth", day(20), "");
        assert_eq!(d.park(), 1);
        assert_eq!(d.waits(), ["a.txt=first", "a.txt=second", "a.txt=third", "a.txt=fourth"]);
        // of the same time, what was saved in the folder came after the uploads
        d.saved("b.txt", "saved");
        write(&d.place.join("uploads 2026-12-20 10-00-00/b.txt"), "upload");
        let all = all_waiting(from_ref(&d.place));
        let texts = |rel: &str| all[Path::new(rel)].saves.iter().map(|s| read(&s.from)).collect::<Vec<_>>();
        assert_eq!((texts("a.txt").join(" "), texts("b.txt").join(" ")), ("first second third fourth".into(), "upload saved".into()));
    }

    #[test]
    fn three_starts_in_a_row_lose_nothing() {
        let d = Fake::new("starts");
        let places = from_ref(&d.place);
        write(&d.folder.join("Docs/a.txt"), "a");
        for _ in 0..3 {
            assert!(take_folder(&d.folder, places).unwrap());
            assert_eq!(fs::read_dir(&d.folder).unwrap().count(), 0, "rclone finds an empty folder");
            put_back(&d.folder, places);
            assert_eq!((all_in(&d.folder), d.place.exists()), (vec!["Docs/a.txt=a".into()], false));
        }
        // something new is saved during the start: both wait for the next one
        take_folder(&d.folder, places).unwrap();
        write(&d.folder.join("Docs/a.txt"), "new");
        put_back(&d.folder, places);
        assert_eq!(all_in(&d.folder), ["Docs/a.txt=new"]);
        assert!(take_folder(&d.folder, places).unwrap());
        assert!(!take_folder(&d.folder, places).unwrap(), "nothing in it");
        assert_eq!(d.waits(), ["Docs/a.txt=new", "Docs/a.txt=a"]);
    }

    #[test]
    fn a_linked_folder_is_set_aside_and_stays_linked() {
        let root = tmp("link");
        let (place, disk, link) = (root.join("place"), root.join("disk/ProtonDrive"), root.join("ProtonDrive"));
        write(&disk.join("a.txt"), "a");
        symlink(&disk, &link).unwrap();
        assert!(take_folder(&link, from_ref(&place)).unwrap());
        assert!(link.is_symlink() && disk.is_dir() && !disk.join("a.txt").exists());
        put_back(&link, from_ref(&place));
        assert!(link.is_symlink() && read(&disk.join("a.txt")) == "a");
        let beside = root.canonicalize().unwrap().join("disk/.ProtonDrive waiting");
        assert_eq!(waiting_places(&link)[1], beside, "on the disk the folder is on");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_is_never_copied_to_be_set_aside() {
        let (root, shm) = (tmp("disks"), PathBuf::from(format!("/dev/shm/minos-held-{}", std::process::id())));
        if fs::create_dir_all(&shm).is_err() || fs::metadata(&shm).unwrap().dev() == fs::metadata(&root).unwrap().dev() {
            let _ = (fs::remove_dir(&root), fs::remove_dir(&shm));
            return eprintln!("skipped: no second disk");
        }
        let a = shm.join("cache/a.txt");
        write(&a, "a");
        let id = fs::metadata(&a).unwrap().ino();
        // the first place is on another disk
        set_aside(&a, &[root.join("place"), shm.join("place")], Path::new("uploads 1/a.txt")).unwrap();
        assert_eq!((fs::metadata(shm.join("place/uploads 1/a.txt")).unwrap().ino(), root.join("place").exists()), (id, false));
        write(&a, "a");
        assert!(set_aside(&a, &[root.join("place")], Path::new("uploads 1/a.txt")).is_err());
        assert_eq!((read(&a), root.join("place").exists()), ("a".into(), false));
        // ~/.cache is emptied by cleaning tools, so what is there waits there only when it is a disk of its own
        let (all, cache) = (waiting_places(Path::new("/home/u/ProtonDrive")), dirs::cache_dir().unwrap());
        assert_eq!(all.iter().map(|p| p.starts_with(&cache)).collect::<Vec<_>>(), [false, false, true], "{all:?}");
        let _ = (fs::remove_dir_all(&root), fs::remove_dir_all(&shm));
    }

    // ---- into the cloud

    #[test]
    fn all_that_waits_goes_into_the_cloud_and_is_shown_in_the_drive() {
        let d = Fake::new("all");
        for i in 0..45 {
            d.unsent(&format!("Docs/New/f{i}.txt"), &format!("file {i}"), day(20), "");
        }
        d.park();
        d.saved("Docs/a.txt", "a");
        d.saved("b", "b");
        fs::create_dir_all(d.place.join("saved 2026-12-20 10-00-00/Empty/Folder")).unwrap();
        fs::set_permissions(d.saved("read only", "r"), fs::Permissions::from_mode(0o444)).unwrap();
        assert_eq!(d.bring_in(), ["3 files are in the drive now. You saved them while it was off."]);
        assert_eq!((d.cloud().len(), d.place.exists()), (48, false));
        assert_eq!(files_in(&d.folder), files_in(&d.root.join("cloud")), "the mounted folder shows them at once, and the empty one");
        assert_eq!(fs::metadata(d.root.join("cloud/b")).unwrap().modified().unwrap(), day(20), "with its own time");
    }

    #[test]
    fn a_waiting_file_goes_only_once_the_cloud_has_it() {
        let could_not = |d: &Fake, why: &str| format!("1 file could not go in yet ({why}). It is {}", d.kept());
        // an upload that fails, one that the cloud keeps otherwise, a cloud that says nothing, and one that says nothing after the upload
        type Change = fn(&Fake);
        let cases: [(&str, Change, &str); 4] = [
            ("refuses", |d| d.rclone.borrow_mut().refuses = Some("no space left"), REFUSED),
            ("spoils", |d| d.rclone.borrow_mut().spoils = true, "the drive did not keep it as it is"),
            ("down", |d| d.rclone.borrow_mut().down = Some("server error"), REFUSED),
            (
                "silent",
                |d| {
                    // the first look, the upload, and the next look
                    d.before("operations/copyfile", |d| {
                        d.before("operations/stat", |d| d.rclone.borrow_mut().down = Some("server error"));
                    });
                },
                REFUSED,
            ),
        ];
        for (name, change, why) in cases {
            let d = Fake::new(name);
            change(&d);
            d.saved("a.txt", "a");
            assert_eq!(d.bring_in(), [could_not(&d, why)], "{name}");
            assert_eq!(d.waits(), ["a.txt=a"], "{name}");
            // as soon as the cloud has it
            d.rclone.replace(Rclone::new(&d.root.join("cloud"), &d.folder));
            fs::remove_dir_all(d.root.join("cloud")).unwrap();
            assert_eq!(d.bring_in(), ["a.txt is in the drive now. You saved it while the drive was off."], "{name}");
            assert_eq!((d.cloud(), d.place.exists()), (vec!["a.txt=a".into()], false), "{name}");
        }
    }

    #[test]
    fn an_upload_replaces_the_file_it_was_made_from_and_no_other() {
        let d = Fake::new("madefrom");
        // rclone knows what was in the cloud when a file was changed, but not when it was new or renamed over the old one
        let from = "7,1970-01-06 00:00:00.5 +0000 UTC,abcdef";
        for (name, there, at) in [("a", "from me", day(5)), ("b", "another", day(5)), ("c", "older", day(5)), ("d", "newer", day(30))] {
            d.in_cloud(name, there, at);
        }
        // a.txt went back to an old time: that says nothing
        d.unsent("a", "mine a", day(2), from);
        d.unsent("b", "mine b", day(20), "7,1970-01-07 00:00:00 +0000 UTC");
        for name in ["c", "d", "e"] {
            d.unsent(name, &format!("mine {name}"), day(20), "");
        }
        d.park();
        // saved while the drive was off: whoever did that did not see what is there
        d.in_cloud("f", "older", day(5));
        d.saved("f", "mine f");
        let beside = |n: usize| format!("{n} files got \"conflict\" in the name: the drive had something else of that name.");
        assert_eq!(d.bring_in(), [format!("f is in the drive now. You saved it while the drive was off. {}", beside(3))]);
        let conflict = "(conflict from 1970-01-21 00.00)";
        let want = [
            "a=mine a".into(),
            format!("b {conflict}=mine b"),
            "b=another".into(),
            "c=mine c".into(),
            format!("d {conflict}=mine d"),
            "d=newer".into(),
            "e=mine e".into(),
            format!("f {conflict}=mine f"),
            "f=older".into(),
        ];
        assert_eq!((d.cloud(), d.place.exists()), (want.to_vec(), false));
    }

    /// An error of the cloud is no answer: nothing is decided for good by it.
    #[test]
    fn a_wrong_answer_at_the_first_start_costs_no_file_its_name() {
        let d = Fake::new("noanswer");
        d.in_cloud("a.txt", "old", day(4));
        d.unsent("a.txt", "edit", day(20), "");
        d.park();
        d.rclone.borrow_mut().down = Some("server error");
        assert_eq!(d.bring_in().len(), 1);
        d.rclone.borrow_mut().down = None;
        assert!(d.bring_in().is_empty());
        assert_eq!(d.cloud(), ["a.txt=edit"]);
    }

    #[test]
    fn the_persons_own_older_saves_never_come_back_as_conflict_copies() {
        // the cloud refuses everything at three starts, and each time the file is saved again. Then it has the old one, or another one
        for (there, want) in
            [("old", vec!["a.txt=save 3"]), ("another", vec!["a (conflict from 1970-01-21 00.00).txt=save 3", "a.txt=another"])]
        {
            let d = Fake::new(&format!("older{there}"));
            d.in_cloud("a.txt", "old", day(4));
            d.rclone.borrow_mut().refuses = Some("no space left");
            for (i, from) in ["3,1970-01-05 00:00:00 +0000 UTC", "", "3,1970-01-05 00:00:00 +0000 UTC"].iter().enumerate() {
                // the times do not say which one was last
                d.unsent("a.txt", &format!("save {}", i + 1), day(22 - i as u64), from);
                d.park();
                assert_eq!(d.bring_in().len(), usize::from(i == 0), "told once");
            }
            d.rclone.borrow_mut().refuses = None;
            d.in_cloud("a.txt", there, day(4));
            assert_eq!(d.bring_in().len(), usize::from(there != "old"));
            let found: Vec<String> = d.cloud().iter().map(|f| f.replace("01-23", "01-21").replace("01-22", "01-21")).collect();
            assert_eq!((found, d.place.exists()), (want.iter().map(|s| s.to_string()).collect(), false));
        }
    }

    #[test]
    fn an_edit_of_the_drives_file_keeps_its_name_behind_one_saved_while_it_was_off() {
        let d = Fake::new("mixed");
        d.in_cloud("a.txt", "old", day(4));
        d.saved("a.txt", "off");
        d.unsent("a.txt", "edit", day(21), "3,1970-01-05 00:00:00 +0000 UTC");
        d.park();
        d.bring_in();
        assert_eq!(d.cloud(), ["a (conflict from 1970-01-21 00.00).txt=off", "a.txt=edit"]);
    }

    #[test]
    fn what_is_saved_in_the_drive_meanwhile_is_not_replaced() {
        type Change = fn(&Fake);
        // before the upload: rclone has a change to upload, or did that already, or a program has the file open
        let queued: Change = |d| d.rclone.borrow_mut().queue = vec!["a.txt".into()];
        let sent: Change = |d| d.in_cloud("a.txt", "went back", day(4));
        for (n, change) in [queued, sent].into_iter().enumerate() {
            let d = Fake::new(&format!("meanwhile{n}"));
            d.in_cloud("a.txt", "the old one", day(4));
            d.unsent("a.txt", "edit", day(20), "11,1970-01-05 00:00:00 +0000 UTC");
            d.park();
            change(&d);
            d.bring_in();
            assert_eq!(read(&d.root.join("cloud/a (conflict from 1970-01-21 00.00).txt")), "edit", "{n}");
            assert_eq!(d.cloud().len(), 2, "{n}");
        }
        // open for reading is nothing: such a program sees the new file. This one is open for writing until the end of the test
        for write in [false, true] {
            let d = Fake::new(&format!("open{write}"));
            d.in_cloud("a.txt", "old", day(4));
            d.unsent("a.txt", "edit", day(20), "3,1970-01-05 00:00:00 +0000 UTC");
            d.park();
            let _program = File::options().read(true).write(write).open(d.folder.join("a.txt")).unwrap();
            d.bring_in();
            assert_eq!(d.cloud().len(), 1 + usize::from(write), "{:?}", d.cloud());
        }
    }

    #[test]
    fn an_upload_is_stopped_when_the_file_is_saved_in_the_drive() {
        let d = Fake::new("stopped");
        d.in_cloud("a.txt", "old", day(4));
        d.unsent("a.txt", "edit", day(20), "3,1970-01-05 00:00:00 +0000 UTC");
        d.park();
        d.rclone.borrow_mut().slow = 1000;
        // rclone waits 5 s before it uploads a change: Minos looks more often
        d.later(4, |d| d.rclone.borrow_mut().queue = vec!["a.txt".into()]);
        d.later(9, |d| {
            d.in_cloud("a.txt", "saved now", day(21));
            d.rclone.borrow_mut().queue.clear();
            d.rclone.borrow_mut().slow = 0;
        });
        d.bring_in();
        assert_eq!(d.cloud(), ["a (conflict from 1970-01-21 00.00).txt=edit", "a.txt=saved now"]);
        let stopped = d.asked.borrow().iter().find(|(_, call)| call == "job/stop ").map(|(at, _)| *at);
        assert!(stopped.is_some_and(|at| at < 9), "{stopped:?}");
    }

    #[test]
    fn a_file_that_is_changed_in_the_drive_after_its_upload_waits_until_that_is_uploaded() {
        let d = Fake::new("after");
        let a = d.saved("a.txt", "a");
        d.before("vfs/forget a.txt", |d| d.rclone.borrow_mut().queue = vec!["a.txt".into()]);
        d.later(20, move |d| {
            assert_eq!(read(&a), "a", "the change may still get lost");
            d.in_cloud("a.txt", "a, and more", day(21));
            d.rclone.borrow_mut().queue.clear();
        });
        assert_eq!(d.bring_in().len(), 1);
        // it was in the cloud, but that is not known any more
        assert_eq!(d.cloud(), ["a (conflict from 1970-01-21 00.00).txt=a", "a.txt=a, and more"]);
    }

    #[test]
    fn the_same_file_is_not_sent_again() {
        let d = Fake::new("same");
        // a run that was cut off before it removed the file here, and a copy with another time
        d.in_cloud("a.txt", "the same", day(20));
        d.in_cloud("b.txt", "the same", day(4));
        d.saved("a.txt", "the same");
        d.saved("b.txt", "the same");
        d.bring_in();
        assert_eq!((d.sent().len(), d.cloud().len(), d.place.exists()), (0, 2, false));
        // of the same size only
        d.saved("b.txt", "THE SAME");
        d.bring_in();
        assert_eq!((d.sent().len(), d.cloud().len()), (1, 3));
    }

    /// A copy with "conflict" in its name says nothing of the file that has the own name, though that one has the same size and time.
    #[test]
    fn what_went_in_beside_replaces_nothing_under_the_own_name() {
        let d = Fake::new("collision");
        d.in_cloud("a.txt", "another", day(21));
        d.unsent("a.txt", "save  1", day(21), "3,1970-01-05 00:00:00 +0000 UTC");
        d.park();
        d.unsent("a.txt", "save  2", day(21), "3,1970-01-05 00:00:00 +0000 UTC");
        d.park();
        d.bring_in();
        assert_eq!(d.cloud(), ["a (conflict from 1970-01-22 00.00).txt=save  2", "a.txt=another"]);
        assert!(!d.place.exists());
    }

    /// Finding 1: an edit that keeps the size and time of the file it was made to looks like that one when the cloud has no checksums.
    #[test]
    fn an_edit_of_the_same_size_and_time_is_no_file_that_the_cloud_has() {
        for no_sums in [false, true] {
            let d = Fake::new(&format!("size{no_sums}"));
            d.rclone.borrow_mut().no_sums = no_sums;
            d.in_cloud("a.txt", "version 1", day(4));
            d.unsent("a.txt", "version 2", day(4), "9,1970-01-05 00:00:00 +0000 UTC");
            d.park();
            d.bring_in();
            assert_eq!((d.cloud(), d.sent().len(), d.place.exists()), (vec!["a.txt=version 2".into()], 1, false), "{no_sums}");
        }
    }

    #[test]
    fn a_folder_in_the_way_costs_a_file_only_its_name() {
        let d = Fake::new("folder");
        d.in_cloud("Notes/x.txt", "x", day(4));
        d.saved("Notes", "my notes");
        let told = "Notes is in the drive now. You saved it while the drive was off. 1 file got \"conflict\" in the name: the drive had \
                    something else of that name.";
        assert_eq!(d.bring_in(), [told]);
        assert_eq!(d.cloud(), ["Notes (conflict from 1970-01-21 00.00)=my notes", "Notes/x.txt=x"]);
    }

    /// (That the drive's own spelling is taken where only that one is there shows with the real mount only: it finds a file by both.)
    #[test]
    fn a_name_that_is_there_as_it_is_or_not_at_all_stays() {
        let d = Fake::new("accents");
        let (usual, mac) = (Path::new("Caf\u{e9}/a"), Path::new("Cafe\u{301}/a"));
        for rel in [usual, mac] {
            assert_eq!(spelled(&d.folder, rel).unwrap(), rel);
        }
        write(&d.folder.join(usual), "same");
        write(&d.folder.join(mac), "same");
        for rel in [usual, mac] {
            assert_eq!(spelled(&d.folder, rel).unwrap(), rel);
        }
    }

    // ---- how it goes on

    #[test]
    fn some_go_at_a_time_and_the_big_ones_last() {
        let d = Fake::new("order");
        d.rclone.borrow_mut().slow = 3;
        // the files take no room: they are all hole
        for (name, len) in [("0 big", 5 << 20), ("1", 3), ("2", 2), ("3", 4), ("4", 5), ("5", 1)] {
            File::options().write(true).open(d.saved(name, "")).unwrap().set_len(len).unwrap();
        }
        d.bring_in();
        assert_eq!(d.sent().into_iter().map(|(_, name)| name).collect::<Vec<_>>(), ["5", "2", "1", "3", "4", "0 big"]);
        let asked = d.asked.borrow();
        let at = |what: &str, n: usize| asked.iter().enumerate().filter(|(_, (_, c))| c.starts_with(what)).nth(n).unwrap().0;
        assert!(at("operations/copyfile", 3) < at("job/status", 9) && at("operations/copyfile", 4) > at("vfs/forget", 0), "{asked:?}");
        assert_eq!(asked[0].1, "job/stopgroup ", "what a run that was killed had on its way");
    }

    #[test]
    fn the_pauses_grow_to_half_an_hour_while_the_cloud_refuses() {
        let d = Fake::new("pauses");
        d.rclone.borrow_mut().refuses = Some("no space left");
        for i in 0..70 {
            d.saved(&format!("f{i:02}"), "text");
        }
        let told = format!("70 files could not go in yet ({REFUSED}). They are {}", d.kept());
        assert_eq!(d.bring_in(), [told]);
        let sent = d.sent();
        // some at each try, others the next time
        let mut tries: Vec<u64> = sent.iter().map(|(at, _)| *at).collect();
        tries.dedup();
        let pauses: Vec<u64> = tries.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!(pauses[..8], [30, 60, 120, 240, 480, 960, 1800, 1800], "{tries:?}");
        assert!(sent.len() < tries.len() * (FAILURES + TOGETHER), "{} in {} tries", sent.len(), tries.len());
        assert_eq!(sent.iter().take(20).map(|(_, name)| name).collect::<BTreeSet<_>>().len(), 20);
        // it is no news at the next start, and one file more is
        assert!(d.bring_in().is_empty());
        d.saved("one more", "text");
        assert_eq!(d.bring_in().len(), 1);
        d.rclone.borrow_mut().refuses = None;
        assert_eq!(d.bring_in(), ["71 files are in the drive now. You saved them while it was off."]);
    }

    /// An older unit has no control connection.
    #[test]
    fn without_an_answer_of_rclone_nothing_is_touched_and_that_is_told_once() {
        let d = Fake::new("noconnection");
        d.answers.set(false);
        d.unsent("Docs/a.txt", "a", day(20), "");
        d.park();
        d.saved("b.txt", "b");
        assert_eq!(d.bring_in(), [format!("2 files could not go in yet ({REFUSED}). They are {}", d.kept())]);
        assert!(d.bring_in().is_empty() && files_in(&d.folder).is_empty());
        assert_eq!(d.waits(), ["b.txt=b", "Docs/a.txt=a"]);
    }

    #[test]
    fn a_file_that_cannot_go_in_does_not_stop_the_others() {
        use std::io::Write;
        let d = Fake::new("others");
        let link = d.saved("link", "");
        fs::remove_file(&link).unwrap();
        symlink("/etc/hostname", &link).unwrap();
        // the folder was taken while a program wrote a file in it: it goes on writing the same file
        let mut program = File::options().append(true).open(d.saved("film.part", "the first half")).unwrap();
        d.saved("a.txt", "a");
        d.later(20, |d| assert!(d.told.borrow().is_empty(), "what is over in a moment is no news"));
        d.later(200, move |_| program.write_all(b" and the second").unwrap());
        let why = "links cannot be kept there, still open in a program";
        let told = [
            format!(
                "a.txt is in the drive now. You saved it while the drive was off. 2 files could not go in yet ({why}). They are {}",
                d.kept()
            ),
            "film.part is in the drive now. You saved it while the drive was off.".into(),
        ];
        assert_eq!(d.bring_in(), told);
        assert_eq!(d.cloud(), ["a.txt=a", "film.part=the first half and the second"]);
        assert!(link.is_symlink() && d.bring_in().is_empty(), "the link stays, and is no news");
    }

    #[test]
    fn a_drive_that_goes_off_leaves_the_rest_and_the_next_run_tells_all() {
        let d = Fake::new("away");
        d.rclone.borrow_mut().slow = 20;
        for i in 0..30 {
            d.saved(&format!("f{i:02}"), &format!("file {i}"));
        }
        d.until.set(Duration::from_secs(60));
        assert!(d.bring_in().iter().all(|t| t.contains("being uploaded")), "not half of it");
        assert!(!d.waits().is_empty() && !d.cloud().is_empty());
        d.until.set(Duration::from_secs(3600));
        assert_eq!(d.bring_in(), ["30 files are in the drive now. You saved them while it was off."]);
        assert_eq!((d.cloud().len(), d.place.exists()), (30, false));
        // off from the start: nothing is asked for
        d.saved("a", "a");
        d.until.set(Duration::ZERO);
        assert!(d.bring_in().is_empty() && d.asked.borrow().is_empty());
        assert_eq!(d.waits(), ["a=a"]);
    }

    #[test]
    fn what_takes_longer_is_told_once() {
        let d = Fake::new("slow");
        d.unsent("a.txt", "a", day(20), "");
        d.park();
        d.rclone.borrow_mut().slow = 1000;
        d.until.set(Duration::from_secs(600));
        let told = format!("1 file is being uploaded to the drive. Until that is done it is kept in {}.", d.place.display());
        assert_eq!(d.bring_in(), [told]);
        assert!(d.bring_in().is_empty(), "the same at the next start is no news");
        assert_eq!(d.waits(), ["a.txt=a"]);
    }

    #[test]
    fn it_is_told_once_there_is_a_desktop() {
        let d = Fake::new("desktop");
        d.desktop.set(false);
        d.saved("a.txt", "a");
        d.later(5, |d| d.desktop.set(true));
        assert_eq!(d.bring_in(), ["a.txt is in the drive now. You saved it while the drive was off."]);
        // none at all: the next start tells it
        d.desktop.set(false);
        d.saved("b.txt", "b");
        assert!(d.bring_in().is_empty());
        assert_eq!(d.cloud(), ["a.txt=a", "b.txt=b"]);
        d.desktop.set(true);
        assert_eq!(d.bring_in(), ["b.txt is in the drive now. You saved it while the drive was off."]);
        assert!(!d.place.exists());
    }

    #[test]
    fn a_second_run_waits_for_the_first() {
        let d = Fake::new("lock");
        let a = d.saved("a.txt", "a");
        let first = File::open(&d.place).unwrap();
        first.lock().unwrap();
        let place = d.place.clone();
        let second = std::thread::spawn(move || {
            struct Off;
            impl Drive for Off {
                fn folder(&self) -> &Path {
                    Path::new("/nonexistent")
                }
                fn mounted(&self) -> bool {
                    false
                }
                fn ask(&self, _: &str, _: &[(&str, &OsStr)]) -> Result<Value, String> {
                    Err(String::new())
                }
                fn wait(&self, _: Duration) {}
                fn tell(&self, _: &str) -> bool {
                    true
                }
            }
            bring_in(&[place], &Off)
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(!second.is_finished() && a.is_file());
        drop(first);
        second.join().unwrap();
    }

    // ---- what waits is changed here meanwhile

    #[test]
    fn a_file_that_is_saved_again_while_it_is_uploaded_goes_in_again_under_its_name() {
        for (n, how) in [write, save].into_iter().enumerate() {
            let d = Fake::new(&format!("resaved{n}"));
            let a = d.saved("a.txt", "first");
            d.before("operations/stat", move |d| d.before("job/status", move |_| how(&a, "saved again")));
            d.bring_in();
            assert_eq!((d.cloud(), d.place.exists()), (vec!["a.txt=saved again".into()], false), "{n}");
        }
    }

    #[test]
    fn a_file_is_deleted_only_as_the_one_that_was_uploaded() {
        let d = Fake::new("remove");
        write(&d.place.join("saved 2026-12-20 10-00-00/Docs/a.txt"), "first");
        let a = all_waiting(from_ref(&d.place)).pop_first().unwrap().1.saves[0].clone();
        let seen = open_waiting(&a).unwrap().1;
        // a program has it open for writing
        let program = File::options().append(true).open(&a.from).unwrap();
        assert_eq!(remove(&a, &seen).unwrap_err().to_string(), "still open in a program");
        drop(program);
        // the same size and time, but another file
        fs::rename(&a.from, d.root.join("first")).unwrap();
        write_at(&a.from, "other", seen.at);
        assert_eq!(remove(&a, &seen).unwrap_err().to_string(), "changed meanwhile");
        assert_eq!(d.waits(), ["Docs/a.txt=other"], "back under its name");
        fs::rename(d.root.join("first"), &a.from).unwrap();
        remove(&a, &seen).unwrap();
        assert!(!a.from.exists() && files_in(&d.place).is_empty());
    }

    #[test]
    fn a_folder_that_became_a_link_leads_nowhere() {
        let d = Fake::new("swapped");
        let docs = d.root.join("Documents");
        write(&docs.join("two.txt"), "a private file of another folder");
        let z = d.saved("z/two.txt", "two").parent().unwrap().to_path_buf();
        fs::remove_dir_all(&z).unwrap();
        symlink(&docs, &z).unwrap();
        let mut run = all_waiting(from_ref(&d.place));
        // as it was found before
        let w = run.entry("z/two.txt".into()).or_default();
        let base = d.place.join("saved 2026-12-20 10-00-00");
        w.saves.push_back(Save { from: base.join("z/two.txt"), base, upload: false, len: 3, at: 0, over: None, sent: None });
        assert_eq!(open_waiting(&w.saves[0]).unwrap_err().to_string(), "it is a link to somewhere else");
        assert_eq!(all_in(&docs), ["two.txt=a private file of another folder"]);
    }

    /// Finding 3: rclone's record of one file says nothing of another one that somebody put here with the note of it.
    #[test]
    fn a_note_counts_only_for_the_file_it_was_written_for() {
        let d = Fake::new("notes");
        d.in_cloud("a.txt", "old", day(4));
        d.in_cloud("b.txt", "old", day(4));
        d.unsent("a.txt", "edit", day(20), "3,1970-01-05 00:00:00 +0000 UTC");
        d.park();
        // moved in the waiting place, and in the drive's folder while that is off
        let a = d.place.join(&files_in(&d.place)[0]);
        fs::rename(&a, a.with_file_name("b.txt")).unwrap();
        fs::create_dir_all(d.place.join("saved 2036-12-20 10-00-00")).unwrap();
        d.unsent("c.txt", "edit c", day(20), "3,1970-01-05 00:00:00 +0000 UTC");
        d.park();
        let c = d.place.join(files_in(&d.place).into_iter().find(|f| f.ends_with("c.txt")).unwrap());
        fs::rename(&c, d.place.join("saved 2036-12-20 10-00-00/a.txt")).unwrap();
        d.bring_in();
        let conflict = "(conflict from 1970-01-21 00.00).txt";
        assert_eq!(d.cloud(), [format!("a {conflict}=edit c"), "a.txt=old".into(), format!("b {conflict}=edit"), "b.txt=old".into()]);
    }

    #[test]
    fn what_the_version_before_set_aside_goes_in() {
        use std::io::{Seek, SeekFrom, Write};
        let d = Fake::new("before");
        let with_note = |rel: &str, text: &str, note: &str| {
            let p = d.place.join("uploads 2026-12-20 10-00").join(rel);
            write(&p, text);
            let (path, name) = (CString::new(p.as_os_str().as_bytes()).unwrap(), NOTE);
            // SAFETY: both strings end in NUL, and the text is as long as said
            assert_eq!(unsafe { libc::setxattr(path.as_ptr(), name.as_ptr(), note.as_ptr().cast(), note.len(), 0) }, 0);
        };
        // made from what the cloud has, and one that was in the drive but never in the cloud (finding 4)
        d.in_cloud("a.txt", "old", day(4));
        with_note("a.txt", "edit", r#"{"over":["3,1970-01-05 00:00:00"],"was":null}"#);
        d.in_cloud("b.txt", "old", day(4));
        with_note("b.txt", "edit", r#"{"over":["3,1970-01-05 00:00:00"],"was":[4,1700000000000000000,"b.txt"]}"#);
        d.in_cloud("c.txt", "old", day(4));
        with_note("c.txt", "edit", r#"{"over":null,"was":null}"#);
        // a file that was moved into another folder has no note that counts
        d.in_cloud("d.txt", "old", day(4));
        with_note("d.txt", "edit", r#"{"over":["3,1970-01-05 00:00:00"],"was":null}"#);
        fs::create_dir_all(d.place.join("saved 2026-12-20 10-00")).unwrap();
        fs::rename(d.place.join("uploads 2026-12-20 10-00/d.txt"), d.place.join("saved 2026-12-20 10-00/d.txt")).unwrap();
        // copies that were cut off, here and in rclone's cache
        write(&d.place.join("uploads 2026-12-20 10-00").join(HALF), "half of ");
        d.unsent(HALF, "half of ", day(20), "");
        // uploads that lack a part, from the version before and from the first one
        let old = d.root.join("minos-parked-uploads");
        fs::create_dir_all(old.join("Docs/empty")).unwrap();
        write(&old.join("Docs/whole.txt"), "whole");
        for p in [old.join("Docs/part.bin"), d.place.join("incomplete 2026-12-20 10-00/part.bin")] {
            write(&p, "");
            let mut f = File::options().write(true).open(p).unwrap();
            f.seek(SeekFrom::Start(1 << 20)).unwrap();
            f.write_all(b"the end").unwrap();
        }
        assert_eq!((move_old(&old, from_ref(&d.place)).unwrap(), old.exists()), (2, false));
        assert_eq!(move_old(&old, from_ref(&d.place)).unwrap(), 0);
        // and what it had not told yet
        write(&d.place.join(TALLY), r#"{"saved":3,"name":"x","beside":1,"incomplete":1,"left":0,"sent":0}"#);
        assert_eq!(d.park(), 0);
        let told = "4 files are in the drive now. You saved them while it was off. 2 files got \"conflict\" in the name: the drive had \
                    something else of that name. 2 files could not go in yet (a part is missing). They are ";
        assert_eq!(d.bring_in(), [told.to_string() + &d.kept()]);
        let want =
            ["Docs/whole.txt=whole", "a.txt=edit", "b.txt=edit", "c.txt=edit", "d (conflict from 1970-01-21 00.00).txt=edit", "d.txt=old"];
        assert_eq!(d.cloud(), want);
        assert_eq!(d.waits().len(), 2, "{:?}", d.waits());
        assert!(d.root.join("cloud/Docs/empty").is_dir());
    }

    // ---- what the window shows

    #[test]
    fn what_is_not_in_the_drive_is_counted_wherever_it_is() {
        let d = Fake::new("count");
        let not_in = |files, at: Option<&PathBuf>| NotIn { files, at: at.cloned() };
        let count_all = |cached| not_in_drive(from_ref(&d.place), &d.folder, count(&d.folder), cached);
        assert_eq!(count_all(0), not_in(0, None));
        assert_eq!(count_all(2), not_in(2, None), "changes in rclone's cache are in no folder to be shown");
        write(&d.folder.join("Docs/a.txt"), "a");
        fs::create_dir_all(d.folder.join("Empty")).unwrap();
        assert_eq!(count_all(2), not_in(3, Some(&d.folder)));
        d.saved("Docs/b.txt", "b");
        write(&d.place.join(TALLY), "{}");
        assert_eq!(count_all(0), not_in(2, Some(&d.place)), "not the note of what is to be told");
        // set aside twice, it is one file still
        write(&d.place.join("uploads 2026-12-19 10-00-00/Docs/b.txt"), "an older one");
        assert_eq!(count_all(0), not_in(2, Some(&d.place)));
        let waits = |rel: &str| waits(from_ref(&d.place), Path::new(rel));
        assert!(waits("Docs/b.txt") && waits("Docs") && !waits("Docs/a.txt") && !waits("Empty"));
        // a change in rclone's cache of a file that waits as well is no second one
        d.unsent("Docs/b.txt", "b", day(20), "");
        d.unsent("c.txt", "c", day(20), "");
        assert_eq!(only_in_cache(&d.root.join("vfsMeta"), from_ref(&d.place)), 1);
    }

    #[test]
    fn times_are_read_as_rclone_writes_them() {
        for (text, want) in [
            ("1970-01-01T00:00:00Z", "1970-01-01 00:00:00"),
            ("2026-12-08T14:21:05.123456789+01:00", "2026-12-08 13:21:05"),
            ("2026-12-08T14:21:05-07:30", "2026-12-08 21:51:05"),
            ("2028-02-29T23:59:59.5Z", "2028-02-29 23:59:59"),
            ("2028-12-31T23:30:00-01:00", "2029-01-01 00:30:00"),
            ("2100-03-01T00:00:00Z", "2100-03-01 00:00:00"),
        ] {
            assert_eq!(read_date(text).map(date).as_deref(), Some(want), "{text}");
        }
        assert_eq!(["", "2026-12-08", "2026-12-08T14:21:05+0"].map(read_date), [None; 3]);
        assert_eq!(stamp(12, 0), "12,1970-01-01 00:00:00", "as in its records");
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
    }
}
