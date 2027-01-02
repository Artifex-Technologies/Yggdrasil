//! Files that wait to go into a cloud drive: Proton Drive, or one that Settings added (drives.rs has what is each one's own).
//!
//! **Uploads.** rclone's `--vfs-cache-mode full` keeps every unfinished upload in its cache and goes on with it at the next start. So the
//! drive shows it from the first moment, and there it stays. But rclone would put it over whatever the cloud has by then. So before the
//! mount starts, `park` asks the cloud about each one, and sets aside only what the cloud has something against, or did not tell; and of
//! a crowd of new files all but the newest, because rclone looks them up one by one before it is ready. The rest is held back once the
//! drive is on, and the cloud is asked again right before each one goes up ([`Run::let_go`]).
//!
//! **Files saved while the drive was off.** Its folder is an ordinary one then, and rclone refuses to mount over one that is not
//! empty: one file saved there kept the drive off for good. `take_folder` sets the whole folder aside.
//!
//! Both happen before rclone starts (`minos-cloud park-uploads`, ExecStartPre), by a rename: nothing is copied. After a start that
//! failed the folder's files go back to where they were saved (`put_back`, ExecStopPost). Once the drive is on (`minos-cloud
//! resume-uploads`, ExecStartPost), `bring_in` first makes the uploads right that stayed ([`Run::settle`]). Then it sends what was set
//! aside straight into the cloud. It asks the mount's own rclone to do that, by its control connection: one program, one sign-in, and
//! what it answers comes from the cloud and not from its cache.
//!
//! **When a waiting file is deleted.** Only when the cloud, asked just then, has exactly this file, and the mount has nothing waiting
//! to be written over it ([`Run::look`], the same before an upload and after it).
//!
//! **What an upload may replace.** Copies of Minos, `cp -p` and restored backups keep an old time, so the times of two files do not
//! say which one was saved last. An upload replaces only the very file it was made from ([`NOTE`]), and nothing that was saved in the
//! drive meanwhile. In every other case it goes in beside it, with "conflict" in its name. An error of the cloud is no answer.
//!
//! What this cannot tell is said in docs/keys/minos.md, "What it cannot tell".

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use yggdrasil_clouddrives as cd;
use yggdrasil_trash::dir::{self, Dir, FileId};

use crate::fmt::{self, datetime, seconds};
use crate::{cloud, fileops, later};

/// In a waiting place, each with the date it was set aside: uploads, uploads that lack a part and never go in, and files saved while
/// the drive was off. Of the same date they go in in this order.
const UPLOADS: &str = "uploads";
const INCOMPLETE: &str = "incomplete";
pub const SAVED: &str = "saved";
/// In a waiting place: what was not told yet.
const TALLY: &str = "brought-in";

/// Where files wait for the drive at `folder`: in the data folder, which cleaning tools leave alone and backups keep. What is on another
/// disk waits there, beside the drive's folder or beside rclone's cache: setting it aside is a rename and never copies gigabytes.
pub fn waiting_places(folder: &Path) -> Vec<PathBuf> {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    let beside = folder.file_name().map(|n| folder.with_file_name(format!(".{} waiting", n.to_string_lossy())));
    let cache = cloud::cache_root().map(|c| c.with_file_name("minos-proton-waiting"));
    dirs::data_dir().map(|d| d.join(cd::PROTON_WAITING)).into_iter().chain(beside).chain(cache).collect()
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

/// "2026-12-08 13:21:05" (UTC), of whole seconds: the cloud may keep no more.
fn date(at: i64) -> String {
    format!("{}:{:02}", fmt::date(at), at.rem_euclid(60))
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

// ---------------------------------------------------------------- what is set aside

/// The date and kind in the name of such a folder.
fn batch(p: &Path) -> Option<(String, &'static str)> {
    let (kind, date) = p.file_name()?.to_str()?.split_once(' ')?;
    Some((date.to_string(), [UPLOADS, INCOMPLETE, SAVED].into_iter().find(|k| *k == kind)?))
}

/// The folders of all that was set aside, the oldest first, each with its date and kind.
fn batches(places: &[PathBuf]) -> Vec<(String, &'static str, PathBuf)> {
    let all = places.iter().filter_map(|p| fs::read_dir(p).ok()).flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
    let mut all: Vec<_> = all.filter_map(|p| batch(&p).map(|(date, kind)| (date, kind, p))).collect();
    all.sort_by_key(|(date, kind, _)| (date.clone(), *kind == SAVED));
    all
}

/// The date for what is set aside now, "2026-12-22 18-50-07" (UTC): it sorts behind all that waits, whatever the clock says.
fn dated(places: &[PathBuf]) -> String {
    let after = batches(places).pop().map_or(String::new(), |(last, ..)| last + "+");
    date(seconds(SystemTime::now())).replace(':', "-").max(after)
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
    /// The files of the drive that this one may replace ([`There::is`]). None: what the cloud has at the first look, when that is
    /// older.
    over: Option<Vec<String>>,
    /// Where it waited when this was written, from the waiting place on. A file that somebody moved or copied away with its attributes
    /// is another one.
    at: String,
    /// Why it is not in the drive yet. It is for the person alone: nothing is decided by it.
    why: Option<Why>,
}

/// Why the last try to send a waiting file failed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Why {
    /// In the words of rclone or its cloud (`cloud`), or in those of this computer.
    pub text: String,
    pub cloud: bool,
    /// Whether it is not tried again before the next start.
    pub last: bool,
}

impl Why {
    fn new(e: &io::Error) -> Why {
        let (cloud, last) = (e.kind() == CLOUD, e.kind() == ErrorKind::Unsupported);
        let mut text = if cloud { e.to_string() } else { fileops::reason(e) };
        // a disk has little room for notes, and what the file may replace is in this one too
        text.truncate(text.floor_char_boundary(500));
        Why { text, cloud, last }
    }
}

/// Why a link does not go in.
const NO_LINKS: &str = "links can't be stored there";

const NOTE: &CStr = c"user.minos.waiting";

fn note(file: &Path) -> Option<Note> {
    let path = CString::new(file.as_os_str().as_bytes()).ok()?;
    // more than ext4 has room for
    let mut text = vec![0; 8 << 10];
    // (of a link itself: what it leads to is somebody's file elsewhere)
    // SAFETY: both strings end in NUL, and the buffer is as long as said
    let len = unsafe { libc::lgetxattr(path.as_ptr(), NOTE.as_ptr(), text.as_mut_ptr().cast(), text.len()) };
    serde_json::from_slice(text.get(..usize::try_from(len).ok()?)?).ok()
}

/// Writes the note of a file that waits, or is going to, at `at`. On a disk that keeps none there is a conflict copy more.
fn set_note(file: &Path, at: &Path, over: Option<Vec<String>>) {
    put_note(file, &Note { over, at: at.to_string_lossy().into_owned(), why: None });
}

fn put_note(file: &Path, note: &Note) {
    let Ok(path) = CString::new(file.as_os_str().as_bytes()) else { return };
    let text = serde_json::to_vec(note).unwrap_or_default();
    // SAFETY: both strings end in NUL, and the text is as long as said
    unsafe { libc::lsetxattr(path.as_ptr(), NOTE.as_ptr(), text.as_ptr().cast(), text.len(), 0) };
}

// ---------------------------------------------------------------- before rclone starts

/// How long the cloud may take in all to be asked about the uploads, and to sign in before that. The mount looks up each one that stays
/// once more, and one after the other: that takes `TOGETHER` times as long at the most. Proton Drive's unit gives it the time, and of
/// another drive only as many stay as there is time for ([`Drive::step`]).
const LOOK_AHEAD: Duration = Duration::from_secs(60);

/// How long it may take in all to ask about folders.
const LOOK_FOLDERS: Duration = Duration::from_secs(30);

/// So many new files stay with rclone, the newest ones.
const NEW: usize = 50;

/// An upload that stays with rclone, and the files of the cloud that it may replace ([`There::is`]): what `park` saw there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stay {
    pub name: String,
    over: Vec<String>,
}

fn record(meta_dir: &Path, rel: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(meta_dir.join(rel)).ok()?).ok()
}

/// The paths (relative to the remote's root) of the cache records marked as waiting to upload.
pub fn waiting(meta_dir: &Path) -> Vec<PathBuf> {
    files_in(meta_dir).into_iter().filter(|rel| record(meta_dir, rel).is_some_and(|r| r["Dirty"] == true)).collect()
}

/// An upload that rclone's cache holds.
pub struct Pending {
    pub rel: PathBuf,
    /// The file of the cloud that was changed, as rclone's record names it. None when the file is new, and when it was saved as most
    /// programs do, renamed over the old one.
    from: Option<String>,
    /// Whether all its parts are here. rclone fetches the others before it uploads it.
    whole: bool,
    /// Whether the record is from after the save: rclone writes it when a change begins and when it ends.
    noted: bool,
    at: i64,
}

impl Pending {
    fn new(data_dir: &Path, meta_dir: &Path, rel: PathBuf) -> Option<Pending> {
        let record = record(meta_dir, &rel);
        if record.as_ref().is_some_and(|r| r["Dirty"] != true) {
            return None;
        }
        let data = File::open(data_dir.join(&rel)).ok()?;
        let m = data.metadata().ok().filter(|m| m.is_file())?;
        let (len, at) = (m.len(), written(&m));
        let Some(record) = record else {
            // rclone was stopped while it wrote the record, and it throws away what has none. A film that was only watched has holes
            return (len > 0 && !has_hole(&data, len)).then_some(Pending { rel, from: None, whole: true, noted: false, at });
        };
        let from = record["Fingerprint"].as_str().filter(|f| !f.is_empty()).map(String::from);
        let size = record["Size"].as_u64().unwrap_or(u64::MAX);
        let whole = cloud::here_from_start(&record).unwrap_or(0) >= size.min(len);
        Some(Pending { rel, from, whole, noted: size == len, at })
    }

    /// Takes it out of rclone's cache.
    fn set_aside(&self, data_dir: &Path, meta_dir: &Path, places: &[PathBuf], to: &Path) -> io::Result<()> {
        set_aside(&data_dir.join(&self.rel), places, to)?;
        // after the data: rclone drops a record that has none
        let _ = fs::remove_file(meta_dir.join(&self.rel));
        Ok(())
    }

    /// Takes it into the cache `to`, which no rclone has at work, nor this one. The file and its record get a second name there before they
    /// lose the first one, so at any moment one of the two caches has both. Of a file without its record, or a record without its file,
    /// rclone deletes the rest, and that is never the last of it.
    fn carry(&self, (data_dir, meta_dir): (&Path, &Path), to: (&Path, &Path)) -> io::Result<()> {
        let [data, new] = [data_dir, to.0].map(|dir| dir.join(&self.rel));
        let [meta, note] = [meta_dir, to.1].map(|dir| dir.join(&self.rel));
        // (it is the same one when this was cut off before)
        if !is_one(&data, &new) {
            if Pending::new(to.0, to.1, self.rel.clone()).is_some() {
                return Err(ErrorKind::AlreadyExists.into());
            }
            // a copy of what the cloud has, or the record that was there first
            for old in [&new, &note] {
                fs::remove_file(old).or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
            }
            for dir in [&new, &note].into_iter().filter_map(|p| p.parent()) {
                fs::create_dir_all(dir)?;
            }
            match fs::hard_link(&meta, &note) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            fs::hard_link(&data, &new).inspect_err(|_| drop(fs::remove_file(&note)))?;
        }
        forget(data_dir, meta_dir, &self.rel)
    }

    /// What the cloud has against it: None when it stays with rclone, else the kind it is set aside as and what it may replace. `there`
    /// is what the cloud said (None: nothing), `new` how many new files stay.
    fn against(&self, there: Option<Option<There>>, new: &mut usize) -> Option<(&'static str, Option<Vec<String>>)> {
        let from = || self.from.iter().cloned().collect::<Vec<_>>();
        match there {
            // a crash may have cut the save off, and half a file replaces nothing
            _ if self.whole && !self.noted => Some((UPLOADS, Some(vec![]))),
            None => self.whole.then(|| (UPLOADS, self.from.as_ref().map(|_| from()))),
            Some(Some(t)) if self.from.as_ref().map_or(self.whole && t.at < self.at, |f| t.is(f)) => None,
            // the missing parts would come from another file, or from none
            Some(t) if !self.whole => (t.is_some() || self.from.is_some()).then_some((INCOMPLETE, Some(vec![]))),
            Some(Some(_)) => Some((UPLOADS, Some(from()))),
            Some(None) if self.from.is_some() => None,
            Some(None) => {
                *new += 1;
                (*new > NEW).then_some((UPLOADS, Some(vec![])))
            }
        }
    }
}

/// Whether both are names of one file. A file with one name is not: a folder on the way to it is a link then.
fn is_one(a: &Path, b: &Path) -> bool {
    let id = |p: &Path| fs::symlink_metadata(p).ok().filter(|m| m.nlink() > 1).map(|m| (m.dev(), m.ino()));
    id(a).is_some_and(|a| id(b) == Some(a))
}

/// Takes a file and its record out of rclone's cache. The record first: one that stays alone would be counted as an upload for good.
fn forget(data_dir: &Path, meta_dir: &Path, rel: &Path) -> io::Result<()> {
    for base in [meta_dir, data_dir] {
        let gone = base.join(rel);
        fs::remove_file(&gone).or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
        prune(&gone, base);
    }
    Ok(())
}

/// The uploads that rclone's cache in `data_dir` and `meta_dir` holds.
pub fn pending(data_dir: &Path, meta_dir: &Path) -> Vec<Pending> {
    files_in(data_dir).into_iter().filter_map(|rel| Pending::new(data_dir, meta_dir, rel)).collect()
}

/// When a waiting file was written here, whatever date it carries: the file system knows when it made the file.
fn written(m: &fs::Metadata) -> i64 {
    m.created().or(m.modified()).map_or(0, seconds)
}

/// Looks at each upload that rclone's cache in `data_dir` and `meta_dir` holds, and asks the cloud about it with the rclone that `ask`
/// starts, when there is something to ask. What the cloud has something against is set aside, and so is what it said nothing of and what
/// the mount would have no time for; the rest stays with rclone. Returns how many were set aside, which ones stay, and how long the mount
/// may take to look those up.
/// An error means that the mount must not start: without a sign-in nothing was touched, and an upload that cannot be set aside would
/// replace something.
pub fn park<D: Drive>(
    data_dir: &Path,
    meta_dir: &Path,
    places: &[PathBuf],
    ask: impl FnOnce() -> io::Result<D>,
) -> io::Result<(usize, Vec<Stay>, Duration)> {
    let mut all = pending(data_dir, meta_dir);
    // first what stays also without an answer, then edits and the last saves: a program may have those open. Of a save that was cut off
    // there is nothing to ask
    let lost = |p: &Pending| p.whole && !p.noted;
    all.sort_by_key(|p| (lost(p), p.whole, p.from.is_none(), std::cmp::Reverse(p.at)));
    let asked = all.iter().take_while(|p| !lost(p)).count();
    let (mut there, mut traits) = (vec![], Traits::default());
    // for the mount to look them up again: for each, in all, and what it has
    let [mut each, mut took, mut most] = [Duration::ZERO; 3];
    if asked > 0 {
        let drive = ask()?;
        let mut run = Run::new(&drive, Path::new(""));
        // the rest of the step is for the end of this rclone, and of the mount's for all that it does besides
        let left = |limit: Duration| limit.min((drive.step() * 3 / 4).saturating_sub(drive.now()));
        most = drive.step() / 2;
        // one question first: each would sign in for itself
        run.sign_in(left(LOOK_AHEAD))?;
        let names: Vec<PathBuf> = all[..asked].iter().map(|p| run.traits.listed(&p.rel)).collect();
        let names: Vec<&OsStr> = names.iter().map(|name| name.as_os_str()).collect();
        let start = drive.now();
        there = run.stats(drive.remote(), &run.traits.sum.clone(), &names, left(LOOK_AHEAD));
        let (together, told) = (TOGETHER.min(names.len()) as u32, there.iter().filter(|t| t.is_ok()).count().max(1) as u32);
        (each, took) = (run.answered.saturating_sub(start) * together / told, (drive.now() - start) * together);
        // where somebody made a folder rclone would try to upload the file for ever, and the drive could not show what is in the folder
        let none: Vec<usize> = (0..names.len()).filter(|i| matches!(there[*i], Ok(None))).take(NEW).collect();
        let folders = run.folders(&none.iter().map(|i| names[*i]).collect::<Vec<_>>(), left(LOOK_FOLDERS));
        for i in none.into_iter().zip(folders).filter_map(|(i, folder)| folder.then_some(i)) {
            there[i] = Ok(Some(There { len: -1, at: i64::MAX, sum: None }));
        }
        traits = run.traits;
    }
    let (batch, mut there, mut new) = (dated(places), there.into_iter(), 0);
    let (mut aside, mut stay, mut stays) = (0, HashSet::new(), vec![]);
    for p in &all {
        // what the mount would have no time to look up counts as not told
        let fits = !p.whole || each * (stay.len() as u32 + 1) <= most;
        let there = there.next().and_then(Result::ok).filter(|_| fits);
        let has = there.as_ref().map(|there| there.iter().map(There::name).collect());
        let against = p.against(there, &mut new);
        // of two that are one file there rclone would put one over the other
        let twin = against.is_none() && !stay.insert(traits.name(&p.rel));
        let Some((kind, over)) = against.or(twin.then(|| (if p.whole { UPLOADS } else { INCOMPLETE }, Some(vec![])))) else {
            let over = has.unwrap_or_else(|| p.from.iter().cloned().collect());
            stays.push(Stay { name: p.rel.to_string_lossy().into_owned(), over });
            continue;
        };
        let to = Path::new(&format!("{kind} {batch}")).join(&p.rel);
        // before the move: a file that waits without a note would get "conflict" in its name
        set_note(&data_dir.join(&p.rel), &to, over);
        p.set_aside(data_dir, meta_dir, places, &to)?;
        aside += 1;
    }
    Ok((aside, stays, took.min(most)))
}

/// Takes the uploads out of the cache `from` into the cache `to`, each given as its folder of files and its folder of records. No rclone may
/// have one of the two at work. Nothing is copied, so a full disk does not matter much. What cannot go there, because another save of the
/// same file waits there or the disk gives no file a second name, is set aside. Returns how many stay where they are, and why the last one
/// does: nothing is lost then, and the next start tries again.
pub fn take_over(from: (&Path, &Path), to: (&Path, &Path), places: &[PathBuf]) -> (usize, Option<io::Error>) {
    let (batch, mut stay) = (dated(places), (0, None));
    for p in pending(from.0, from.1) {
        let Err(e) = p.carry(from, to) else { continue };
        // one with parts missing could not go in from there. It is set aside only when its name will not get free
        let taken = matches!(e.kind(), ErrorKind::AlreadyExists | ErrorKind::NotADirectory | ErrorKind::IsADirectory);
        let aside = if p.whole || taken {
            let to = Path::new(&format!("{} {batch}", if p.whole { UPLOADS } else { INCOMPLETE })).join(&p.rel);
            let over = if p.whole && p.noted { p.from.clone().map(|f| vec![f]) } else { Some(vec![]) };
            set_note(&from.0.join(&p.rel), &to, over);
            p.set_aside(from.0, from.1, places, &to)
        } else {
            Err(e)
        };
        if let Err(e) = aside {
            stay = (stay.0 + 1, Some(e));
        }
    }
    // one that was cut off before, and that the other drive sent since: two rclones would write into the one file
    for rel in files_in(from.0).into_iter().filter(|rel| is_one(&from.0.join(rel), &to.0.join(rel))) {
        let _ = forget(from.0, from.1, &rel);
    }
    stay
}

/// The first of `to` that is on the disk of `from`, so that a rename gets there.
pub fn out_to<'a>(from: &Path, to: &'a [PathBuf]) -> Option<&'a PathBuf> {
    // what is not there yet will be on the disk of the folder it gets into
    let disk = |p: &Path| p.ancestors().find_map(|p| fs::metadata(p).ok()).map(|m| m.dev());
    to.iter().find(|to| disk(to) == disk(from))
}

/// Moves all that waits for a drive that is removed to where the person finds it, in the folders `to`: rclone, and this program, would
/// upload it to whatever has the drive's name next. Nothing is copied, deleted or replaced. Returns where it went.
pub fn move_out(data_dir: &Path, meta_dir: &Path, places: &[PathBuf], to: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    let batch = dated(places);
    for p in pending(data_dir, meta_dir) {
        let kind = if p.whole { UPLOADS } else { INCOMPLETE };
        p.set_aside(data_dir, meta_dir, places, &Path::new(&format!("{kind} {batch}")).join(&p.rel))?;
    }
    keep_taken(places)?;
    let mut out = vec![];
    for (.., base) in batches(places) {
        let dir = out_to(&base, to).ok_or_else(|| io::Error::other("there's no folder for it on its disk"))?;
        fs::create_dir_all(dir)?;
        fileops::move_to_free_name(&base, dir, &base.file_name().unwrap_or_default().to_string_lossy())?;
        if !out.contains(dir) {
            out.push(dir.clone());
        }
    }
    for place in places {
        let _ = (fs::remove_file(place.join(TALLY)), fs::remove_dir(place));
    }
    Ok(out)
}

/// Deletes the copies in rclone's cache of what the cloud has: only those of which the record says that nothing in them waits.
pub fn forget_copies(data_dir: &Path, meta_dir: &Path) {
    for rel in files_in(meta_dir) {
        let (copy, note) = (data_dir.join(&rel), meta_dir.join(&rel));
        let clean = record(meta_dir, &rel).is_some_and(|r| r["Dirty"] == false);
        if clean && fs::remove_file(&copy).map_or_else(|e| e.kind() == ErrorKind::NotFound, |()| true) {
            let _ = fs::remove_file(&note);
            prune(&copy, data_dir);
            prune(&note, meta_dir);
        }
    }
}

/// Sets aside what an earlier version kept in `old` (~/.cache/minos-parked-uploads). It is older than all else that waits. That version
/// also took files whose parts were not all here, and dropped the records that said so.
pub fn move_old(old: &Path, places: &[PathBuf]) -> io::Result<usize> {
    let all = files_in(old);
    let first = format!("0 {}", dated(&[]));
    for rel in &all {
        let from = old.join(rel);
        let part = File::open(&from).is_ok_and(|f| f.metadata().is_ok_and(|m| m.is_file() && has_hole(&f, m.len())));
        set_aside(&from, places, &Path::new(&format!("{} {first}", if part { INCOMPLETE } else { UPLOADS })).join(rel))?;
        prune(&from, old);
    }
    Ok(all.len())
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
            fileops::move_to_free_name(&taken, place, &format!("{SAVED} {}", dated(places)))?;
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
const WRITE_BACK: Duration = Duration::from_secs(5);
const SOON: Duration = Duration::from_millis(10);

/// The kind of checksum by which a file is compared that the cloud has none of.
const READ: &str = "sha256";

/// How long an answer of the cloud may take.
const ANSWER: Duration = Duration::from_secs(5 * 60);

/// How long it may take to open an upload that stayed with rclone, and all of them, and how long rclone keeps them back by itself. That
/// is said again before it is over ([`HOLD_ON`]), and when this program is ended they go up after it.
const OPEN: Duration = Duration::from_secs(10);
const OPEN_ALL: Duration = Duration::from_secs(120);
const HOLD: Duration = Duration::from_secs(600);
const HOLD_ON: Duration = Duration::from_secs(60);
const _: () = assert!(OPEN_ALL.as_secs() + OPEN.as_secs() < HOLD.as_secs());

/// Uploads that are no more than this together may go up at once, however many they are.
const SMALL: u64 = 1 << 20;

/// After so many failures in a row there is a pause, then one twice as long.
const FAILURES: usize = 5;
const RETRY_FIRST: Duration = Duration::from_secs(30);
const RETRY_MOST: Duration = Duration::from_secs(30 * 60);

/// The name for all that this program asks of rclone.
const GROUP: &str = "minos";

/// The kind of an error that is the cloud's or rclone's, and not of something here.
const CLOUD: ErrorKind = ErrorKind::NetworkUnreachable;
const REFUSED: &str = "the drive rejected them or didn't respond";
/// Why a file waits that another cloud than Proton Drive took. It is not sent once more.
const NOT_AS_SENT: &str = "it was uploaded, but the drive has no copy that matches it";
/// So long it is looked for before that is said: some clouds show a file only a while after they took it.
const SHOWN: Duration = Duration::from_secs(3 * 60);
const NOT_YET: ErrorKind = ErrorKind::WouldBlock;

fn cloud_error(what: &str) -> io::Error {
    io::Error::new(CLOUD, what)
}

/// What a cloud can do.
#[derive(Clone, Default)]
pub struct Traits {
    /// The kind of checksum it has: of several the first, which is also the one in the records of rclone's cache. "": none.
    sum: String,
    /// Whether it keeps the time of a file. One that does not cannot say whether its file is the one that was changed here.
    times: bool,
    /// Whether "Notes.txt" and "notes.txt" are one file there.
    fold: bool,
    /// Whether it is known to keep a file as it was sent.
    keeps: bool,
}

impl Traits {
    pub fn proton() -> Traits {
        Traits { sum: "sha1".into(), times: true, fold: false, keeps: true }
    }

    /// From rclone's answer to "operations/fsinfo".
    fn read(info: &Value) -> Traits {
        // what rclone says of a cloud without times: a hundred years
        const NO_TIMES: u64 = 100 * 365 * 24 * 3600 * 1_000_000_000;
        Traits {
            sum: info["Hashes"][0].as_str().unwrap_or_default().into(),
            times: info["Precision"].as_u64().is_some_and(|p| p < NO_TIMES),
            fold: info["Features"]["CaseInsensitive"] == true,
            keeps: false,
        }
    }

    /// The path as rclone writes it in its lists: some clouds find a file only by that name. Each control character is a symbol there. One
    /// of those that is in the name itself is quoted with the sign ‛, and so is the wide slash. Where that sign quotes nothing, it is
    /// there twice.
    fn listed(&self, name: &Path) -> PathBuf {
        const QUOTE: char = '\u{201b}';
        let quoted = |c: &char| matches!(*c, QUOTE | '\u{2400}'..='\u{241f}' | '\u{2421}' | '\u{ff0f}');
        let Some(text) = name.to_str().filter(|_| !self.keeps) else { return name.into() };
        let (mut out, mut chars) = (String::new(), text.chars().peekable());
        while let Some(c) = chars.next() {
            match c {
                '\0'..='\x1f' => out.extend(char::from_u32(0x2400 + c as u32)),
                '\x7f' => out.push('\u{2421}'),
                QUOTE => out.extend([QUOTE, chars.next_if(quoted).unwrap_or(QUOTE)]),
                c => out.push(c),
            }
        }
        out.into()
    }

    /// The one name for all that are the same file there.
    fn name(&self, name: &Path) -> PathBuf {
        let name = self.listed(name);
        if self.fold {
            name.to_string_lossy().to_lowercase().into()
        } else {
            name
        }
    }

    /// All that waits, by that name.
    fn names(&self, all: BTreeMap<PathBuf, Waiting>) -> BTreeMap<PathBuf, Waiting> {
        if !self.fold {
            return all;
        }
        let mut out: BTreeMap<PathBuf, Waiting> = BTreeMap::new();
        for (own, w) in all {
            out.entry(self.name(&own)).or_insert(Waiting { own, ..Waiting::default() }).saves.extend(w.saves);
        }
        for w in out.values_mut() {
            w.saves.make_contiguous().sort_by_key(|s| batch(&s.base).map(|(date, kind)| (date, kind == SAVED)));
        }
        out
    }
}

/// The drive and the computer around it, as `bring_in` needs them.
pub trait Drive {
    /// Where the drive is mounted.
    fn folder(&self) -> &Path;
    /// The drive, as rclone calls it.
    fn remote(&self) -> &str {
        "proton:"
    }
    /// What its cloud can. None: rclone is asked.
    fn traits(&self) -> Option<Traits> {
        Some(Traits::proton())
    }
    /// Whether rclone has it mounted there, or is there at all.
    fn mounted(&self) -> bool;
    /// How long systemd gives each step of its unit. Proton Drive's has ten minutes, which nothing here needs.
    fn step(&self) -> Duration {
        Duration::from_secs(600)
    }
    /// Asks this rclone. An error is what it said, or why there was no answer.
    fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> Result<Value, String>;
    /// How long this has been going on.
    fn now(&self) -> Duration;
    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }
    /// The files that the person wants to be sent now: those that came since this was last asked. `wait` ends early for them.
    fn wanted(&self) -> Vec<PathBuf> {
        vec![]
    }
    /// Shows a notification; false while there is no desktop to show it.
    fn tell(&self, text: &str) -> bool;
}

/// One waiting save of a file, or a folder that holds nothing.
#[derive(Clone)]
struct Save {
    from: PathBuf,
    /// The folder of everything set aside with it.
    base: PathBuf,
    /// UPLOADS, SAVED or INCOMPLETE.
    kind: &'static str,
    len: u64,
    /// When it was written here.
    at: i64,
    /// What it may replace, as in its note.
    over: Option<Vec<String>>,
    /// As what it was uploaded in this run, and when.
    sent: Option<(Seen, Duration)>,
    why: Option<Why>,
}

impl Save {
    fn set_over(&mut self, over: Vec<String>) {
        if self.over.as_ref() != Some(&over) {
            self.over = Some(over);
            self.put_note();
        }
    }

    fn set_why(&mut self, why: Option<Why>) {
        if self.why != why {
            self.why = why;
            self.put_note();
        }
    }

    fn put_note(&self) {
        let at = self.from.strip_prefix(self.place()).unwrap_or(&self.from).to_string_lossy().into_owned();
        put_note(&self.from, &Note { over: self.over.clone(), at, why: self.why.clone() });
    }

    fn may_replace(&self, there: &There) -> bool {
        self.over.iter().flatten().any(|o| there.is(o))
    }

    /// The name under which this run or an earlier one uploaded it as it is now. Of Proton Drive that is not noted.
    fn sent_as(&self, seen: &Seen) -> Option<PathBuf> {
        let sent = seen.sent("");
        self.over.iter().flatten().find_map(|o| o.strip_prefix(&sent)).map(PathBuf::from)
    }

    /// Since when it is looked for in the cloud: what an earlier run sent, since the beginning of this one.
    fn sent_at(&self) -> Duration {
        self.sent.map_or(Duration::ZERO, |(_, at)| at)
    }

    /// The waiting place it is in.
    fn place(&self) -> &Path {
        self.base.parent().unwrap_or(&self.base)
    }
}

/// What waits for one path of the drive.
#[derive(Default)]
struct Waiting {
    /// The oldest first, as they go in.
    saves: VecDeque<Save>,
    /// Its path as the drive spells it.
    own: PathBuf,
    /// Why the last try failed.
    why: Option<String>,
}

/// All that waits, by its path in the drive.
fn all_waiting(places: &[PathBuf]) -> BTreeMap<PathBuf, Waiting> {
    let mut out: BTreeMap<PathBuf, Waiting> = BTreeMap::new();
    for (_, kind, base) in batches(places) {
        for rel in files_in(&base) {
            let from = base.join(&rel);
            let (len, at) = fs::symlink_metadata(&from).map_or((0, 0), |m| (m.len(), written(&m)));
            let mut save = Save { from, base: base.clone(), kind, len, at, over: Some(vec![]), sent: None, why: None };
            let here = save.from.strip_prefix(save.place()).unwrap_or(&rel).to_string_lossy();
            if let Some(n) = note(&save.from).filter(|n| n.at == here) {
                (save.over, save.why) = (n.over, n.why);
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
        Err(io::Error::other("the file changed in the meantime"))
    }

    /// That it was uploaded as it is under `name`, for its note. No file of the cloud is called that ([`There::is`]).
    fn sent(&self, name: &str) -> String {
        let at = self.at.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_else(|e| e.duration());
        format!("sent {} {} {name}", self.len, at.as_nanos())
    }
}

/// The name in such a note.
fn sent_name(note: &str) -> Option<&Path> {
    note.strip_prefix("sent ")?.splitn(3, ' ').nth(2).map(Path::new)
}

/// A file as rclone sees it.
struct There {
    len: i64,
    at: i64,
    sum: Option<String>,
}

impl There {
    /// Whether a record or a note means this file: "12,2026-12-08 13:21:05.5 +0000 UTC,<checksum>". It may have no checksum, or one of
    /// another kind.
    fn is(&self, name: &str) -> bool {
        let mut parts = name.splitn(3, ',');
        let (len, at, sum) = (parts.next(), parts.next().and_then(|at| at.get(..19)), parts.next().unwrap_or_default());
        let another = self.sum.as_ref().is_some_and(|s| s.len() == sum.len() && s != sum);
        len == Some(&self.len.to_string()) && at == Some(&date(self.at)) && !another
    }

    fn name(&self) -> String {
        format!("{},{},{}", self.len, date(self.at), self.sum.as_deref().unwrap_or_default())
    }
}

/// An upload that stayed with rclone.
struct Held {
    /// Its number in rclone's queue, how big it is, and how often it failed.
    id: u64,
    len: u64,
    tries: u64,
    name: PathBuf,
    /// The files of the cloud that it may replace.
    over: Vec<String>,
    /// Whether it was let go: nothing holds it back any more.
    free: bool,
    /// While what another computer saved there is copied to a name beside it: rclone's number for that, the name, and which file it is.
    copy: Option<(OsString, PathBuf, String)>,
    /// When the cloud is asked about it next, or when it was let go, and how long the pause after that is.
    at: Duration,
    pause: Duration,
}

impl Held {
    fn later(&mut self, now: Duration) {
        (self.at, self.pause) = (now + self.pause, (self.pause * 2).min(ANSWER));
    }
}

/// A waiting file that is being looked at.
struct Look {
    rel: PathBuf,
    save: Save,
    file: File,
    seen: Seen,
    /// Where it may go, and the names after that.
    name: PathBuf,
    names: Box<dyn Iterator<Item = PathBuf>>,
}

impl Look {
    /// Whether this run uploaded it as it is.
    fn sent(&self) -> bool {
        self.save.sent.is_some_and(|(seen, _)| seen == self.seen)
    }
}

/// What becomes of a file that was looked at.
enum Next {
    /// The cloud has it, and it is gone from here.
    Done,
    /// It is on its way, with this number.
    Sent(OsString),
    /// It has to take the next name.
    Beside,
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

    /// The notification's text; None when there is nothing new to say. `left`: how many did not go in, and why. `sent`: how many of them
    /// were uploaded, and are not there as they were sent.
    fn words(&self, left: usize, sent: usize, why: &BTreeSet<&str>, place: &str) -> Option<String> {
        let mut out = vec![];
        match self.saved {
            0 => {}
            1 => out.push(format!("{} is now in the drive. You saved it while the drive was disconnected.", self.name)),
            n => out.push(format!("{n} files are now in the drive. You saved them while it was disconnected.")),
        }
        if self.beside > 0 {
            out.push(format!(
                "{} got \"conflict\" in the name because the drive already had something else with that name.",
                files(self.beside)
            ));
        }
        if left > self.left && left > sent {
            let n = left - sent;
            let (n, why, are) = (files(n), why.iter().copied().collect::<Vec<_>>().join(", "), if n == 1 { "It's" } else { "They're" });
            out.push(format!("{n} couldn't be uploaded yet ({why}). {are} kept in {place} and will be tried again."));
        }
        if left > self.left && sent > 0 {
            let [were, it, it_is, copy_is] =
                if sent == 1 { ["was", "it", "it's", "copy is"] } else { ["were", "them", "they're", "copies are"] };
            out.push(format!(
                "{} {were} uploaded, but the drive changed {it}, or {it_is} no longer there. Your own {copy_is} in {place}. Delete {it} \
                 if you don't need {it}.",
                files(sent)
            ));
        }
        (!out.is_empty()).then(|| out.join(" "))
    }
}

fn files(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

/// A path as the person knows it, with ~ for the home folder.
pub fn short(p: &Path) -> String {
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

/// The path of a save with the capitals that the drive in `folder` has of it.
fn with_capitals(folder: &Path, save: &Save) -> PathBuf {
    let lower = |n: &OsStr| n.to_string_lossy().to_lowercase();
    let mut out = PathBuf::new();
    for part in save.from.strip_prefix(&save.base).unwrap_or(&save.from) {
        let all: Vec<OsString> = fs::read_dir(folder.join(&out)).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
        let like = if all.iter().any(|n| n == part) { None } else { all.into_iter().find(|n| lower(n) == lower(part)) };
        out.push(like.as_deref().unwrap_or(part));
    }
    out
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
            return Err(io::Error::other("still open in an app"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    lease(libc::F_UNLCK);
    let m = f.metadata()?;
    Ok(Seen { id: (m.dev(), m.ino()), len: m.len(), at: m.modified()? })
}

/// Whether a part of the file was never written: rclone leaves a hole where a part is missing.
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
        return Err(io::Error::other("the file changed in the meantime"));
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
    traits: Traits,
    /// The first waiting place.
    place: &'a Path,
    /// Everything that is not in, the paths of it whose turn it is, and the files on their way with rclone's number for each.
    files: BTreeMap<PathBuf, Waiting>,
    /// Older saves that cannot go in as they are. They hold up no newer one: their turn comes at the next start.
    stuck: Vec<Waiting>,
    todo: VecDeque<PathBuf>,
    going: Vec<(Look, OsString)>,
    /// What was uploaded and the cloud does not show yet, with the time when it is looked for again.
    later: Vec<(Duration, PathBuf)>,
    /// The uploads that stayed with rclone, until they are up.
    kept: HashSet<PathBuf>,
    /// Those of them that are looked after, the small ones first, when that is next, and when rclone was last told to hold them back.
    held: Vec<Held>,
    due: Duration,
    holding: Duration,
    /// Whether something may be on its way that nobody waits for: what a run that was killed had sent, or what rclone gave no answer to.
    unsure: bool,
    /// How many failed in a row, how long the next pause is, and when this one is over.
    failed: usize,
    retry: Duration,
    again: Duration,
    tally: Tally,
    /// Whether it was told that files are on their way, and what became of them.
    started: bool,
    told: bool,
    /// When it asked for the mount's changes last, and when the last answer to one of its [`Self::calls`] came.
    asked: Duration,
    answered: Duration,
}

/// Sends everything that waits in `places` into the cloud, and tells the person what became of it. What the cloud does not take is
/// tried again after longer and longer pauses, for as long as the drive is on; the rest waits for the next start. The uploads `stay` are
/// with the mount's rclone.
pub fn bring_in(places: &[PathBuf], stay: &[Stay], drive: &impl Drive) {
    let Some(place) = places.first() else { return };
    let _ = fs::create_dir_all(place);
    // one run at a time: a second one waits here for the first
    let _lock = File::open(place).and_then(|f| f.lock().map(|()| f));
    // a program that opens a file in the moment `at_rest` looks at it must not end this one
    // SAFETY: ignoring a signal touches no memory
    unsafe { libc::signal(libc::SIGIO, libc::SIG_IGN) };
    let mut run = Run::new(drive, place);
    // nothing is on its way into a drive that is not there
    if drive.mounted() {
        if !stay.is_empty() {
            run.settle(stay);
        }
        if let Err(e) = keep_taken(places) {
            eprintln!("cannot keep what was set aside: {e}");
        }
        if run.learn().is_some() {
            (run.files, run.tally) = (run.traits.names(all_waiting(places)), Tally::load(place));
            run.all();
        }
    }
    for p in places {
        let _ = fs::remove_dir(p);
    }
}

impl<'a, D: Drive> Run<'a, D> {
    fn new(drive: &'a D, place: &'a Path) -> Run<'a, D> {
        let (files, stuck, todo, going, later, kept, held, tally) = Default::default();
        let (failed, retry, started, told) = (0, RETRY_FIRST, false, false);
        let [due, holding, again, asked, answered] = [Duration::ZERO; 5];
        let traits = drive.traits().unwrap_or_default();
        let unsure = true;
        Run {
            drive,
            traits,
            place,
            files,
            stuck,
            todo,
            going,
            later,
            kept,
            held,
            due,
            holding,
            unsure,
            failed,
            retry,
            again,
            tally,
            started,
            told,
            asked,
            answered,
        }
    }

    /// Lets rclone sign in, and keeps what it says of a cloud that is not known.
    fn sign_in(&mut self, limit: Duration) -> io::Result<()> {
        let info = self.calls("operations/fsinfo", &[vec![("fs", OsStr::new(self.drive.remote()))]], limit).remove(0)?;
        self.traits = self.drive.traits().unwrap_or_else(|| Traits::read(&info));
        Ok(())
    }

    /// Finds out what the cloud can, when that is not known. None when the drive went away before there was an answer.
    fn learn(&mut self) -> Option<()> {
        let mut pause = RETRY_FIRST;
        while self.drive.traits().is_none() {
            let Err(e) = self.sign_in(LOOK_AHEAD) else { break };
            eprintln!("rclone does not say what the cloud can: {e}");
            self.wait(pause)?;
            pause = (pause * 2).min(RETRY_MOST);
        }
        Some(())
    }

    /// Makes the uploads right that stayed with rclone. What rclone 1.76.1 kept from its last run it shows with the old length once it
    /// is up, and the next line added to it cuts the file: unless it was opened in the drive before it goes up. The unit makes rclone
    /// wait with them until that is done. One that is on its way already must not be opened: the drive is told to look again when it
    /// is up, and so it is for all others (one that a program has open all the time is not right before that).
    ///
    /// Nor may one that a program saves just now: when a new file is renamed over one that is being opened, rclone can bring the old text
    /// back. The `stay` uploads it kept have the first numbers.
    ///
    /// From then on they are held back until [`Self::let_go`].
    fn settle(&mut self, stay: &[Stay]) {
        let kept = |run: &Self| run.queue().map(|q| q.into_iter().filter(|q| q.id <= stay.len() as u64).collect::<Vec<_>>());
        let hold = |q: &Vec<cloud::QueueItem>| q.iter().filter(|q| !q.uploading).for_each(|q| self.expiry(q.id, HOLD));
        let mut queue = kept(self).inspect(hold).and_then(|_| kept(self)).unwrap_or_default();
        self.holding = self.drive.now();
        let until = self.drive.now() + OPEN_ALL;
        for q in queue.iter().filter(|q| !q.uploading) {
            let file = self.drive.folder().join(&q.name);
            // it may be gone by now, and one that is not all here may keep the cloud waiting
            if self.drive.now() < until {
                let _ = later::ask(OPEN, move || File::open(file).and_then(|mut f| f.read(&mut [0])), || {});
            }
        }
        queue.sort_by_key(|q| q.size);
        self.kept = queue.iter().map(|q| PathBuf::from(&q.name)).collect();
        let may = |name: &str| stay.iter().find(|s| s.name == name).map(|s| s.over.clone()).unwrap_or_default();
        let held = |q: cloud::QueueItem| Held {
            id: q.id,
            len: q.size,
            // rclone counts a try when it begins
            tries: q.tries.saturating_sub(q.uploading.into()),
            over: may(&q.name),
            name: q.name.into(),
            free: q.uploading,
            copy: None,
            at: Duration::ZERO,
            pause: RETRY_FIRST,
        };
        self.held = queue.into_iter().map(held).collect();
    }

    /// When rclone is to begin with an upload of its queue.
    fn expiry(&self, id: u64, time: Duration) {
        let (id, time) = (id.to_string(), time.as_secs().to_string());
        let _ = self.ask("vfs/queue-set-expiry", &[("id", OsStr::new(&id)), ("expiry", OsStr::new(&time))]);
    }

    /// Lets the uploads go up that stayed with rclone: a few at a time and the small ones first, each right after the cloud said that it
    /// has nothing there, or a file that this one may replace. What another computer saved there meanwhile is copied to a name beside it
    /// first, in the cloud: rclone has the upload and nobody can send it elsewhere, but nothing is lost under that name. While there is
    /// no answer, or no such copy, the upload waits. Returns when there is more to do.
    fn let_go(&mut self) -> Option<Duration> {
        if self.drive.now() >= self.due && !self.held.is_empty() {
            let next = match self.queue() {
                Ok(queue) => self.let_go_of(&queue),
                Err(_) => LOOK,
            };
            self.due = self.drive.now() + next;
        }
        (!self.held.is_empty()).then(|| self.due.saturating_sub(self.drive.now()))
    }

    fn let_go_of(&mut self, queue: &[cloud::QueueItem]) -> Duration {
        // what is gone is up, or was deleted. What got another name, or is on its way though nobody let it go, was changed in the drive
        let found = |h: &Held| queue.iter().find(|q| q.id == h.id && Path::new(&q.name) == h.name && (h.free || !q.uploading));
        self.held.retain(|h| found(h).is_some());
        for i in 0..self.held.len() {
            let now = self.drive.now();
            let waits = found(&self.held[i]).filter(|q| self.held[i].free && !q.uploading).map(|q| q.tries);
            if let Some(tries) = waits.filter(|tries| *tries > self.held[i].tries || now >= self.held[i].at + HOLD_ON) {
                // it failed, and rclone would try again for as long as it takes, or other uploads are still before it. The cloud may
                // have something else there by then
                self.expiry(self.held[i].id, HOLD);
                self.held[i].free = false;
                if tries > self.held[i].tries {
                    self.held[i].tries = tries;
                    self.held[i].later(now);
                }
            }
            let Some((job, ..)) = &self.held[i].copy else { continue };
            let Some(done) = self.ended(job) else { continue };
            let Some((_, to, file)) = self.held[i].copy.take() else { continue };
            if let Err(e) = done {
                eprintln!("no copy of what another computer saved: {}: {e}", self.held[i].name.display());
                self.held[i].later(now);
                continue;
            }
            let _ = self.show(&to);
            self.held[i].over.push(file);
            self.tally.beside += 1;
            self.tally.save(self.place);
        }
        let now = self.drive.now();
        let on_its_way = |h: &&Held| h.free || h.copy.is_some();
        let (mut n, mut len) = self.held.iter().filter(on_its_way).fold((0, 0), |(n, len), h| (n + 1, len + h.len));
        let next = (0..self.held.len()).filter(|i| !on_its_way(&&self.held[*i]) && self.held[*i].at <= now);
        let fits = next.take_while(|i| {
            (n, len) = (n + 1, len + self.held[*i].len);
            n <= TOGETHER || len <= SMALL
        });
        let fits: Vec<(usize, PathBuf)> = fits.map(|i| (i, self.traits.listed(&self.held[i].name))).collect();
        let (remote, sum) = (self.drive.remote(), self.traits.sum.clone());
        let there = self.stats(remote, &sum, &fits.iter().map(|(_, name)| name.as_os_str()).collect::<Vec<_>>(), LOOK_AHEAD);
        for ((i, name), there) in fits.into_iter().zip(there) {
            if let Err(e) = there.and_then(|there| self.let_go_over(i, &name, there)) {
                eprintln!("an upload waits: {}: {e}", name.display());
                let now = self.drive.now();
                self.held[i].later(now);
            }
        }
        if self.held.iter().any(|h| on_its_way(&h)) {
            return LOOK;
        }
        let now = self.drive.now();
        self.held.iter().map(|h| h.at.saturating_sub(now)).min().unwrap_or_default().max(SOON)
    }

    /// Lets one of them go when the cloud has nothing there, or a file that it may replace. Otherwise that one is copied first.
    fn let_go_over(&mut self, i: usize, name: &Path, there: Option<There>) -> io::Result<()> {
        if let Some(t) = there.filter(|t| !self.held[i].over.iter().any(|o| t.is(o)) && !self.is_own(&self.held[i], t)) {
            match self.copy_beside(name, &t)? {
                Some((job, to)) => self.held[i].copy = Some((job, to, t.name())),
                None => self.held[i].over.push(t.name()),
            }
            return Ok(());
        }
        // as long as after every other save: a program may be at work on it right now
        self.expiry(self.held[i].id, WRITE_BACK);
        (self.held[i].free, self.held[i].at) = (true, self.drive.now());
        Ok(())
    }

    /// Whether the cloud has there what came of this upload, though rclone says that it failed.
    fn is_own(&self, h: &Held, there: &There) -> bool {
        let is = |m: fs::Metadata| m.len() as i64 == there.len && m.modified().is_ok_and(|at| seconds(at) == there.at);
        h.tries > 0 && fs::metadata(self.drive.folder().join(&h.name)).is_ok_and(is)
    }

    /// Begins to copy the file `there` of the cloud to the first free name beside it. None when such a copy is there already.
    fn copy_beside(&mut self, name: &Path, there: &There) -> io::Result<Option<(OsString, PathBuf)>> {
        // a document of the cloud's own, or a file of a cloud without times: nothing says later that it is still the one that was copied
        if there.at == i64::MAX {
            return Err(io::Error::other("another computer saved something there"));
        }
        self.stop_old()?;
        let (remote, sum) = (self.drive.remote(), self.traits.sum.clone());
        let at = Duration::from_secs(there.at.unsigned_abs());
        let at = if there.at < 0 { SystemTime::UNIX_EPOCH - at } else { SystemTime::UNIX_EPOCH + at };
        for to in names(name, at).skip(1) {
            match self.stats(remote, &sum, &[to.as_os_str()], LOOK_AHEAD).remove(0)? {
                Some(t) if t.name() == there.name() => return Ok(None),
                Some(_) => {}
                None => {
                    let with = [
                        ("srcFs", OsStr::new(remote)),
                        ("srcRemote", name.as_os_str()),
                        ("dstFs", OsStr::new(remote)),
                        ("dstRemote", to.as_os_str()),
                        ("_config", OsStr::new(r#"{"Immutable":true}"#)),
                    ];
                    let job = self.start("operations/copyfile", &with).inspect_err(|_| self.unsure = true)?;
                    return Ok(Some((job, to)));
                }
            }
        }
        unreachable!("there is always one more name")
    }

    /// None when the drive went away before everything was in it.
    fn all(&mut self) -> Option<()> {
        // big files last, so that they hold up no small one
        self.todo = self.files.keys().cloned().collect();
        self.todo.make_contiguous().sort_by_key(|rel| self.files[rel].saves.iter().map(|s| s.len).sum::<u64>());
        let mut pause = SOON;
        loop {
            // what ended and what is next is looked at in the same moment
            let mut looks = vec![];
            for i in (0..self.going.len()).rev() {
                let Some(done) = self.ended(&self.going[i].1) else { continue };
                let (l, _) = self.going.swap_remove(i);
                match done {
                    // rclone looks for what it uploaded, and some clouds do not show it then, or only under another name
                    Err(e) if self.traits.keeps || !e.to_string().contains("object not found") => self.after(l.rel, Err(e)),
                    _ => {
                        self.arrived(&l);
                        looks.push(l.rel);
                    }
                }
            }
            if self.failed > 0 && self.failed >= self.todo.len().min(FAILURES) {
                self.again = self.drive.now() + self.retry;
                (self.failed, self.retry) = (0, (self.retry * 2).min(RETRY_MOST));
            }
            let now = self.drive.now();
            if now >= self.again {
                let room = TOGETHER.saturating_sub(self.going.len() + looks.len()).min(self.todo.len());
                looks.extend(self.todo.drain(..room));
            }
            looks.extend(self.later.extract_if(.., |(at, _)| *at <= now).map(|(_, rel)| rel).take(TOGETHER));
            pause = if looks.is_empty() { (pause * 3 / 2).min(LOOK) } else { SOON };
            self.look(looks);
            let held = self.let_go();
            let now = self.drive.now();
            // until then it is not known what there is to tell
            let later = self.later.iter().map(|(at, _)| at.saturating_sub(now)).min();
            if !self.going.is_empty() {
                // while the cloud refuses that is no news
                if now >= RETRY_FIRST && self.retry == RETRY_FIRST {
                    self.tell_start();
                }
            } else if self.todo.is_empty() {
                if later.is_none() {
                    self.tell();
                    if self.kept.is_empty() {
                        return Some(());
                    }
                }
            } else if self.again <= now {
                continue;
            } else if !self.told && later.is_none() && now >= RETRY_FIRST {
                // what is over in a moment is no news, and the failure of a drive that went away is none of the files'
                self.drive.mounted().then(|| self.tell())?;
            }
            // until something may have ended, an upload that stayed may be up, or the pause is over
            let time = if !self.going.is_empty() {
                pause
            } else if self.todo.is_empty() {
                self.every()
            } else {
                self.again - now
            };
            self.wait([later, held].into_iter().flatten().fold(time, Duration::min))?;
        }
    }

    /// A file was uploaded. When a program saves it here once more in this moment, that goes over it.
    fn arrived(&mut self, l: &Look) {
        let Some(w) = self.files.get_mut(&l.rel) else { return };
        let this = (w.own == l.name).then(|| There { len: l.seen.len as i64, at: seconds(l.seen.at), sum: None }.name());
        // Proton Drive keeps what it gets. Any other cloud may not, and then nobody may send it again and again
        let sent = (!self.traits.keeps).then(|| l.seen.sent(&l.name.to_string_lossy()));
        let s = &mut w.saves[0];
        s.sent = Some((l.seen, self.drive.now()));
        s.set_over(s.over.iter().flatten().cloned().chain(this).chain(sent).collect());
    }

    /// What follows when a path was looked at: `done` says whether its oldest save is in the drive, or why not.
    fn after(&mut self, rel: PathBuf, done: io::Result<()>) {
        let Some(w) = self.files.get_mut(&rel) else { return };
        let gone = |s: &Save| fs::symlink_metadata(&s.from).is_err_and(|e| e.kind() == ErrorKind::NotFound);
        match done {
            Ok(()) => (self.failed, self.retry, self.again) = (0, RETRY_FIRST, Duration::ZERO),
            // somebody took it out of here
            Err(_) if w.saves.front().is_none_or(gone) => {}
            Err(e) if e.kind() == NOT_YET => {
                // less and less often, and at the end of that time
                let (now, sent) = (self.drive.now(), w.saves[0].sent_at());
                let pause = (now - sent).min((sent + SHOWN).saturating_sub(now)).max(LOOK);
                return self.later.push((now + pause, rel));
            }
            Err(e) => {
                eprintln!("not in the drive yet: {}: {e}", rel.display());
                let why = Some(if e.kind() == CLOUD { REFUSED.into() } else { fileops::reason(&e) });
                let stuck = e.kind() != CLOUD && w.saves.len() > 1;
                let noted = Why::new(&e);
                w.saves[0].set_why(Some(Why { last: noted.last || stuck, ..noted }));
                if !stuck {
                    w.why = why;
                    if e.kind() != ErrorKind::Unsupported {
                        self.failed += 1;
                        self.todo.push_back(rel);
                    }
                    return;
                }
                self.stuck.push(Waiting { saves: w.saves.iter().take(1).cloned().collect(), why, ..Waiting::default() });
            }
        }
        w.saves.pop_front();
        if w.saves.is_empty() {
            self.files.remove(&rel);
        } else {
            self.todo.push_front(rel);
        }
    }

    /// Opens the oldest save of a path. None when it was a folder that holds nothing: the cloud has it now.
    fn open(&mut self, rel: &Path) -> io::Result<Option<Look>> {
        let Some(save) = self.files.get(rel).and_then(|w| w.saves.front()).cloned() else { return Ok(None) };
        let kind = fs::symlink_metadata(&save.from)?.file_type();
        let name = if self.traits.fold { with_capitals(self.drive.folder(), &save) } else { rel.to_path_buf() };
        let name = self.traits.listed(&spelled(self.drive.folder(), &name).map_err(|e| cloud_error(&e.to_string()))?);
        if let Some(w) = self.files.get_mut(rel) {
            w.own.clone_from(&name);
        }
        if kind.is_dir() {
            real_folder(&save)?;
            // one that cannot be read is no empty one
            fs::read_dir(&save.from)?;
            self.calls("operations/mkdir", &[vec![("fs", OsStr::new(self.drive.remote())), ("remote", name.as_os_str())]], ANSWER)
                .remove(0)?;
            self.show(&name)?;
            fs::remove_dir(&save.from)?;
            prune(&save.from, &save.base);
            return Ok(None);
        }
        if !kind.is_file() || save.kind == INCOMPLETE {
            let why = if kind.is_file() { "a part is missing" } else { NO_LINKS };
            return Err(io::Error::new(ErrorKind::Unsupported, why));
        }
        let (file, seen) = open_waiting(&save)?;
        let names = Box::new(names(&name, seen.at).skip(1));
        // one that was uploaded is nowhere else than where it was sent
        let name = save.sent_as(&seen).unwrap_or(name);
        Ok(Some(Look { rel: rel.to_path_buf(), save, file, seen, name, names }))
    }

    /// Finds out where the oldest saves of some paths go, so that nothing in the drive is lost, and sends them there: to the first of
    /// its names where the cloud has nothing, or a file that it may replace. One that the cloud has there already goes from here. The
    /// answers are the cloud's.
    fn look(&mut self, rels: Vec<PathBuf>) {
        if !rels.is_empty() {
            if let Err(e) = self.stop_old() {
                return rels.into_iter().for_each(|rel| self.after(rel, Err(cloud_error(&e.to_string()))));
            }
        }
        let mut all = vec![];
        for rel in rels {
            match self.open(&rel) {
                Ok(Some(look)) => all.push(look),
                done => self.after(rel, done.map(|_| ())),
            }
        }
        while !all.is_empty() {
            let (asked, mut found) = (self.drive.now(), vec![]);
            let there = self.in_cloud(&all.iter().collect::<Vec<_>>());
            for (l, there) in std::mem::take(&mut all).into_iter().zip(there) {
                match there.and_then(|there| Ok((self.same(&l, there.as_ref())?, there))) {
                    Ok(f) => found.push((l, f)),
                    Err(e) => self.after(l.rel, Err(e)),
                }
            }
            // one of them may have been read there for minutes, and another computer saves a file meanwhile
            if !self.traits.keeps && self.drive.now() - asked > LOOK {
                let now = self.in_cloud(&found.iter().map(|(l, _)| l).collect::<Vec<_>>());
                for ((l, (same, there)), now) in std::mem::take(&mut found).into_iter().zip(now) {
                    match now {
                        Ok(now) if same || now.as_ref().map(There::name) == there.as_ref().map(There::name) => found.push((l, (same, now))),
                        now => self.after(l.rel, Err(now.err().unwrap_or_else(|| cloud_error("changed meanwhile")))),
                    }
                }
            }
            // Asked last, and in this order: what a program closes in between is in rclone's queue by then. Who opens a file from now
            // on finds the one the cloud has.
            let open: HashSet<PathBuf> = being_written(self.drive.folder()).iter().map(|name| self.traits.name(name)).collect();
            let changes = self.changes();
            for (mut l, (same, there)) in found {
                let changes = changes.as_ref().map_err(|e| cloud_error(&e.to_string()));
                let name = self.traits.name(&l.name);
                let busy = changes.map(|c| c.contains(&name) || open.contains(&name));
                match busy.and_then(|busy| self.step(&l, there, same, busy)) {
                    Ok(Next::Done) => self.after(l.rel, Ok(())),
                    Ok(Next::Sent(job)) => self.going.push((l, job)),
                    Ok(Next::Beside) => {
                        l.name = l.names.next().unwrap_or_default();
                        all.push(l);
                    }
                    Err(e) => self.after(l.rel, Err(e)),
                }
            }
        }
    }

    /// Nothing is sent again before rclone said that it is not on its way any more.
    fn stop_old(&mut self) -> io::Result<()> {
        if self.unsure {
            self.ask("job/stopgroup", &[("group", OsStr::new(GROUP))])?;
            self.unsure = false;
        }
        Ok(())
    }

    /// What the cloud has under the names of these files.
    fn in_cloud(&mut self, all: &[&Look]) -> Vec<io::Result<Option<There>>> {
        let (remote, sum) = (self.drive.remote(), self.traits.sum.clone());
        self.stats(remote, &sum, &all.iter().map(|l| l.name.as_os_str()).collect::<Vec<_>>(), ANSWER)
    }

    /// What there is to do with a file whose name has `there` in the cloud.
    fn step(&mut self, l: &Look, there: Option<There>, same: bool, busy: bool) -> io::Result<Next> {
        let Some(w) = self.files.get(&l.rel) else { return Ok(Next::Done) };
        // the own name is for the last save that may have it. The older ones go in beside that: nothing says that it was made from them
        let may = |s: &Save| there.as_ref().map_or(s.kind != INCOMPLETE, |t| s.may_replace(t));
        let free = if l.name == w.own { w.saves.iter().rposition(may) == Some(0) } else { there.is_none() };
        // of a folder with that name the cloud says only that it is no file
        let folder = there.is_none() && self.drive.folder().join(&l.name).is_dir();
        if same && busy {
            Err(io::Error::other("it's being changed in the drive"))
        } else if same {
            self.in_the_cloud(l).map(|()| Next::Done)
        } else if l.save.sent_as(&l.seen).is_some() {
            // once more, and there would be a conflict copy more each time. When something else is there by now it is over
            let yet = there.is_none_or(|t| l.save.may_replace(&t)) && self.drive.now() - l.save.sent_at() < SHOWN;
            Err(io::Error::new(if yet { NOT_YET } else { ErrorKind::Unsupported }, NOT_AS_SENT))
        } else if busy || folder || !free {
            Ok(Next::Beside)
        } else {
            // rclone skips a file of the same size and time, and stops when something is there by now
            let how = if there.is_some() { r#""IgnoreTimes":true"# } else { r#""Immutable":true"# };
            // What a cloud changes rclone would take away again there, and what was there before is gone by then. Without the size and
            // the time it takes any file there for this one, unless it is to look at none of them
            let keep = if self.traits.keeps { "" } else { r#","IgnoreTimes":true,"IgnoreSize":true,"IgnoreChecksum":true"# };
            self.send(l, &format!("{{{how}{keep}}}")).map(Next::Sent)
        }
    }

    fn send(&mut self, l: &Look, how: &str) -> io::Result<OsString> {
        if l.sent() {
            // once more, and there would be a conflict copy more each time
            return Err(io::Error::new(ErrorKind::Unsupported, "the drive didn't keep it unchanged"));
        }
        let (own_files, handle) = (own_files(), l.file.as_raw_fd().to_string());
        let with = [
            ("srcFs", OsStr::new(&own_files)),
            ("srcRemote", OsStr::new(&handle)),
            ("dstFs", OsStr::new(self.drive.remote())),
            ("dstRemote", l.name.as_os_str()),
            ("_config", OsStr::new(how)),
        ];
        // without an answer it may be on its way all the same
        self.start("operations/copyfile", &with).inspect_err(|_| self.unsure = true)
    }

    /// The cloud has the oldest save of a path: it goes from here, and is counted.
    fn in_the_cloud(&mut self, l: &Look) -> io::Result<()> {
        remove(&l.save, &l.seen)?;
        if l.save.kind == SAVED {
            self.tally.saved += 1;
            self.tally.name = l.save.from.file_name().unwrap_or_default().to_string_lossy().into_owned();
        }
        self.tally.beside += usize::from(self.files.get(&l.rel).is_some_and(|w| w.own != l.name));
        self.tally.save(self.place);
        Ok(())
    }

    /// Whether the cloud has this very file `there`: by the checksum when it has one, else it is read there. Of Proton Drive, which keeps
    /// what it gets, size and time are enough. The drive shows it then.
    fn same(&mut self, l: &Look, there: Option<&There>) -> io::Result<bool> {
        let Some(w) = self.files.get_mut(&l.rel) else { return Ok(false) };
        let own = l.name == w.own;
        // what a change was made from when that was not known: what the cloud has at the first look, if it is older
        for s in w.saves.iter_mut().filter(|s| own && s.over.is_none()) {
            s.set_over(there.iter().filter(|t| t.at < s.at).map(|t| t.name()).collect());
        }
        let Some(t) = there.filter(|t| t.len == l.seen.len as i64) else { return Ok(false) };
        let same = if t.sum.is_some() || !self.traits.keeps {
            let (kind, sum) = match &t.sum {
                Some(sum) => (self.traits.sum.clone(), Some(sum.clone())),
                None => (READ.to_string(), self.read_back(&l.name)?),
            };
            // a big file here takes its time to be read
            let here = self.stats(&own_files(), &kind, &[OsStr::new(&l.file.as_raw_fd().to_string())], ANSWER * 100).remove(0)?;
            l.seen.still(&at_rest(&l.file)?)?;
            here.is_some_and(|h| h.sum.is_some() && h.sum == sum)
        } else {
            // a change that kept the size and time of the file it was made from looks like that one until it is uploaded
            let new = l.sent() || !own || !w.saves[0].may_replace(t);
            new && t.at == seconds(l.seen.at)
        };
        if same {
            self.show(&l.name)?;
        }
        Ok(same)
    }

    /// The checksum of what the cloud gives back when rclone reads a file there.
    fn read_back(&mut self, name: &Path) -> io::Result<Option<String>> {
        let with = [
            ("fs", self.drive.remote().as_ref()),
            ("remote", name.as_os_str()),
            ("hashType", READ.as_ref()),
            ("download", "true".as_ref()),
        ];
        let answer = self.calls("operations/hashsumfile", &[with.to_vec()], ANSWER * 100).remove(0)?;
        Ok(answer["hash"].as_str().filter(|s| !s.is_empty()).map(str::to_lowercase))
    }

    /// Asks rclone for files and their checksums of this `kind`, `limit` in all. None only for one that is not there: an error is no
    /// answer.
    fn stats(&mut self, fs: &str, kind: &str, names: &[&OsStr], limit: Duration) -> Vec<io::Result<Option<There>>> {
        // without "filesOnly" rclone takes an error for a file that is not there
        let kinds = if kind.is_empty() { String::new() } else { format!("\"{kind}\"") };
        let opt = format!(r#"{{"filesOnly":true,"noMimeType":true,"showHash":true,"hashTypes":[{kinds}]}}"#);
        let all: Vec<_> = names.iter().map(|name| vec![("fs", OsStr::new(fs)), ("remote", *name), ("opt", opt.as_ref())]).collect();
        let times = self.traits.times;
        let read = |item: &Value| {
            let sum = item["Hashes"][kind].as_str().filter(|s| !s.is_empty()).map(str::to_lowercase);
            let (len, at) = (item["Size"].as_i64()?, read_date(item["ModTime"].as_str()?)?);
            // what has no length is a document of the cloud's own, that no file can replace
            Some(There { len, at: if times && len >= 0 { at } else { i64::MAX }, sum })
        };
        let there = |answer: Value| match answer.get("item") {
            Some(Value::Null) => Ok(None),
            item => item.and_then(read).map(Some).ok_or_else(|| cloud_error("rclone's answer doesn't mention the file")),
        };
        self.calls("operations/stat", &all, limit).into_iter().map(|answer| answer.and_then(there)).collect()
    }

    /// Which of these names are folders in the cloud: `stats` says only that they are no files.
    fn folders(&mut self, names: &[&OsStr], limit: Duration) -> Vec<bool> {
        let opt = OsStr::new(r#"{"dirsOnly":true,"noMimeType":true}"#);
        let all: Vec<_> = names.iter().map(|name| vec![("fs", OsStr::new(self.drive.remote())), ("remote", *name), ("opt", opt)]).collect();
        self.calls("operations/stat", &all, limit).into_iter().map(|a| a.is_ok_and(|a| a["item"].is_object())).collect()
    }

    /// Makes the mounted folder show what the cloud has under a name, in folders that may be new.
    fn show(&self, name: &Path) -> io::Result<()> {
        let all = name.ancestors().filter(|p| !p.as_os_str().is_empty()).enumerate();
        let all: Vec<(String, &OsStr)> = all.map(|(i, p)| (format!("file{i}"), p.as_os_str())).collect();
        self.ask("vfs/forget", &all.iter().map(|(key, p)| (key.as_str(), *p)).collect::<Vec<_>>()).map(|_| ())
    }

    fn queue(&self) -> io::Result<Vec<cloud::QueueItem>> {
        Ok(cloud::queue_items(&self.ask("vfs/queue", &[])?))
    }

    /// The files of the drive that the mount has to upload. A waiting one replaces nothing that was saved there after it.
    fn changes(&mut self) -> io::Result<HashSet<PathBuf>> {
        self.asked = self.drive.now();
        let names: HashSet<PathBuf> = self.queue()?.iter().map(|q| self.traits.name(Path::new(&q.name))).collect();
        let named = |name: &Path| names.contains(&self.traits.name(name));
        for s in self.files.values_mut().filter(|w| named(&w.own)).flat_map(|w| &mut w.saves) {
            // what went in beside it is there all the same
            let beside = s.over.iter().flatten().filter(|o| sent_name(o).is_some_and(|name| !named(name)));
            let beside: Vec<String> = beside.cloned().collect();
            if beside.is_empty() {
                s.sent = None;
            }
            s.set_over(beside);
        }
        for (_, job) in self.going.iter().filter(|(l, _)| named(&l.name)) {
            let _ = self.ask("job/stop", &[("jobid", job)]);
        }
        let mut kept = std::mem::take(&mut self.kept);
        kept.retain(|name| named(name) || self.show(name).is_err());
        self.kept = kept;
        if self.asked >= self.holding + HOLD_ON {
            self.holding = self.asked;
            self.held.iter().filter(|h| !h.free).for_each(|h| self.expiry(h.id, HOLD));
        }
        Ok(names)
    }

    /// Asks rclone for things that take their time, `TOGETHER` at once, and waits for the answers, `limit` at the most.
    fn calls(&mut self, call: &str, all: &[Vec<(&str, &OsStr)>], limit: Duration) -> Vec<io::Result<Value>> {
        let mut out: Vec<_> = all.iter().map(|_| Err(cloud_error("the cloud isn't responding"))).collect();
        let (mut jobs, mut next, mut pause, until) = (vec![], 0, SOON, self.drive.now() + limit);
        while (next < all.len() || !jobs.is_empty()) && self.drive.now() < until {
            while jobs.len() < TOGETHER && next < all.len() {
                match self.start(call, &all[next]) {
                    Ok(job) => jobs.push((next, job)),
                    Err(e) => out[next] = Err(e),
                }
                next += 1;
            }
            let before = jobs.len();
            jobs.retain(|(i, job)| self.ended(job).map(|done| out[*i] = done).is_none());
            if jobs.len() < before {
                (pause, self.answered) = (SOON, self.drive.now());
            } else if self.wait(pause).is_none() {
                break;
            } else {
                pause = (pause * 3 / 2).min(LOOK);
            }
        }
        for (_, job) in jobs {
            let _ = self.ask("job/stop", &[("jobid", &job)]);
        }
        out
    }

    /// Lets rclone begin with something, and returns its number.
    fn start(&self, call: &str, with: &[(&str, &OsStr)]) -> io::Result<OsString> {
        let answer = self.ask(call, &[with, &[("_async", OsStr::new("true")), ("_group", OsStr::new(GROUP))]].concat())?;
        answer["jobid"].as_u64().map(|n| n.to_string().into()).ok_or_else(|| cloud_error("rclone's answer has no number"))
    }

    /// What came of it; None while rclone is at it, and that it may be when it does not answer.
    fn ended(&self, job: &OsStr) -> Option<io::Result<Value>> {
        let answer = match self.ask("job/status", &[("jobid", job)]) {
            Ok(answer) => answer,
            // it remembers for a minute what has ended
            Err(e) => return e.to_string().contains("job not found").then_some(Err(e)),
        };
        match (answer["finished"].as_bool(), answer["success"].as_bool()) {
            (Some(false), _) => None,
            (_, Some(true)) => Some(Ok(answer["output"].clone())),
            _ => Some(Err(cloud_error(answer["error"].as_str().unwrap_or("rclone didn't say why")))),
        }
    }

    fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> io::Result<Value> {
        self.drive.ask(call, with).map_err(|e| cloud_error(&e))
    }

    /// How often rclone is asked for the changes its mount has to upload. It does that 5 s after a file was saved in the drive, so none
    /// is missed while something is on its way. Nor is one while the cloud did not say yet what a save was made from: only the queue
    /// tells then that somebody put an older version into the drive. Otherwise that is no hurry, and it is asked less and less often.
    fn every(&self) -> Duration {
        if self.going.is_empty() && self.files.values().flat_map(|w| &w.saves).all(|s| s.over.is_some()) {
            (self.drive.now() / 10).clamp(LOOK, if self.held.is_empty() { ANSWER } else { HOLD_ON })
        } else {
            LOOK
        }
    }

    /// The person wants these to be sent now: the pauses after the last failures are over for them. Nothing else is left out: the cloud is
    /// asked about each one first.
    fn hurry(&mut self, names: Vec<PathBuf>) {
        let (now, queue) = (self.drive.now(), self.queue().unwrap_or_default());
        for name in names {
            let item = queue.iter().find(|q| Path::new(&q.name) == name && !q.uploading);
            let held = self.held.iter().position(|h| h.name == name);
            match (item, held) {
                (Some(q), Some(i)) if self.held[i].copy.is_none() => {
                    self.expiry(q.id, HOLD);
                    let h = &mut self.held[i];
                    (h.free, h.tries, h.at, h.pause) = (false, q.tries, now, RETRY_FIRST);
                    self.due = now;
                }
                // one that was changed in the drive since goes up as every other save there
                (Some(q), None) => self.expiry(q.id, Duration::ZERO),
                _ => {}
            }
            let name = if self.traits.fold { self.traits.name(&name) } else { name };
            let Some(i) = self.todo.iter().position(|rel| *rel == name) else { continue };
            self.todo.remove(i);
            if let Some(s) = self.files.get_mut(&name).and_then(|w| w.saves.front_mut()) {
                s.set_why(None);
            }
            self.todo.push_front(name);
            (self.failed, self.retry, self.again) = (0, RETRY_FIRST, Duration::ZERO);
        }
    }

    /// None when the drive went away. It ends early when the person wants something to be sent now.
    fn wait(&mut self, time: Duration) -> Option<()> {
        let until = self.drive.now() + time;
        while self.drive.now() < until {
            self.drive.wait(until.saturating_sub(self.drive.now()).min(self.every()));
            let wanted = self.drive.wanted();
            if !wanted.is_empty() {
                self.hurry(wanted);
                return Some(());
            }
            if self.drive.now() >= self.asked + self.every() {
                self.drive.mounted().then_some(())?;
                if !(self.files.is_empty() && self.kept.is_empty()) {
                    let _ = self.changes();
                }
            }
        }
        Some(())
    }

    /// The files that are not in yet, and the place where the first one waits.
    fn not_in(&self) -> (Vec<&Waiting>, String) {
        let files: Vec<&Waiting> =
            self.files.values().chain(&self.stuck).filter(|w| w.saves.front().is_some_and(|s| !s.from.is_dir())).collect();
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
        let (is, they_are) = if n == 1 { ("is", "it's") } else { ("are", "they're") };
        // what was on its way or refused at the last start already is no news
        self.started = n <= self.tally.left.max(self.tally.sent)
            || self
                .drive
                .tell(&format!("{} {is} being uploaded to the drive. Until that's finished, {they_are} kept in {place}.", files(n)));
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
        let mut why: BTreeSet<&str> = files.iter().filter_map(|w| w.why.as_deref()).collect();
        let sent = if why.remove(NOT_AS_SENT) { files.iter().filter(|w| w.why.as_deref() == Some(NOT_AS_SENT)).count() } else { 0 };
        self.told = self.tally.words(left, sent, &why, &place).is_none_or(|text| self.say(&text));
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

/// The files that were set aside in `place`: the folder of each one, and its path in the drive.
fn all_aside(place: &Path) -> impl Iterator<Item = (PathBuf, PathBuf)> {
    let batches = fs::read_dir(place).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
    let files = |b: PathBuf| files_in(&b).into_iter().map(move |rel| (b.clone(), rel));
    batches.flat_map(files).filter(|(b, rel)| fs::symlink_metadata(b.join(rel)).is_ok_and(|m| !m.is_dir()))
}

/// A file that was set aside.
pub struct Aside {
    /// Its path in the drive, and where it is.
    pub rel: PathBuf,
    pub file: PathBuf,
    /// Why the last try failed.
    pub why: Option<Why>,
    /// Whether all its parts are here.
    pub whole: bool,
    /// Whether it is a link: that never goes in, and nothing can be noted on it.
    pub link: bool,
}

/// All files that were set aside in `places`.
pub fn aside(places: &[PathBuf]) -> Vec<Aside> {
    let all = places.iter().flat_map(|place| all_aside(place).map(move |(base, rel)| (place, base, rel)));
    let aside = |(place, base, rel): (&PathBuf, PathBuf, PathBuf)| {
        let file = base.join(&rel);
        let at = file.strip_prefix(place).unwrap_or(&file).to_string_lossy();
        let link = fs::symlink_metadata(&file).is_ok_and(|m| m.is_symlink());
        let never = || link.then(|| Why { text: NO_LINKS.into(), cloud: false, last: true });
        let why = note(&file).filter(|n| n.at == at).and_then(|n| n.why).or_else(never);
        let whole = batch(&base).is_none_or(|(_, kind)| kind != INCOMPLETE);
        Aside { rel, why, whole, link, file }
    };
    all.map(aside).collect()
}

/// The files below `dir`, by their paths in it.
pub fn files_below(dir: &Path) -> Vec<PathBuf> {
    let file = |rel: &PathBuf| fs::symlink_metadata(dir.join(rel)).is_ok_and(|m| !m.is_dir());
    files_in(dir).into_iter().filter(file).collect()
}

// ---------------------------------------------------------------- what is not to be uploaded any more

/// Moves a waiting file to its path in the first of the folders `to` that is on its disk, or to a free name beside that. It is one
/// rename: nothing is copied, deleted or replaced, and whoever else is about to take the file gets it or does not. Returns where it is.
fn keep(file: &Path, rel: &Path, to: &[PathBuf]) -> io::Result<PathBuf> {
    if !fs::symlink_metadata(file)?.is_file() {
        return Err(io::Error::other("it isn't a file"));
    }
    let dir = out_to(file, to).ok_or_else(|| io::Error::other("there's no folder for it on its disk"))?;
    let at = dir.join(rel);
    let folder = at.parent().unwrap_or(dir);
    fs::create_dir_all(folder)
        .and_then(|()| fileops::move_to_free_name(file, folder, &rel.file_name().unwrap_or_default().to_string_lossy()))
        .inspect_err(|_| prune(&at, dir))
}

/// The same of a file that was set aside in `places`. It may be on its way right now: then the cloud gets it, and it is here as well.
pub fn keep_aside(places: &[PathBuf], file: &Path, to: &[PathBuf]) -> io::Result<PathBuf> {
    let found = aside(places).into_iter().find(|a| a.file == file).ok_or(ErrorKind::NotFound)?;
    if !found.whole {
        return Err(io::Error::other("a part is missing"));
    }
    let at = keep(file, &found.rel, to)?;
    if let Some(place) = places.iter().find(|p| file.starts_with(p)) {
        prune(file, place);
    }
    Ok(at)
}

impl Pending {
    /// Whether the cache has all of it, and that is known to be what was saved.
    pub fn sure(&self) -> bool {
        self.whole && self.noted
    }
}

/// The same of an upload in rclone's cache, which no rclone may have at work.
pub fn keep_cached(data_dir: &Path, meta_dir: &Path, rel: &Path, to: &[PathBuf]) -> io::Result<PathBuf> {
    let p = Pending::new(data_dir, meta_dir, rel.into()).ok_or(ErrorKind::NotFound)?;
    if !p.sure() {
        return Err(io::Error::other("Minos can't tell if all of it is on your computer"));
    }
    let data = data_dir.join(rel);
    let at = keep(&data, rel, to)?;
    // after the data: rclone drops a record that has none
    let _ = fs::remove_file(meta_dir.join(rel));
    prune(&data, data_dir);
    prune(&meta_dir.join(rel), meta_dir);
    Ok(at)
}

/// The paths in the drive of what waits in `places`, until it is uploaded.
pub fn waiting_names(places: &[PathBuf]) -> HashSet<PathBuf> {
    places.iter().flat_map(|p| all_aside(p)).map(|(_, rel)| rel).collect()
}

/// Whether this file of the drive waits in `places` to be uploaded, or something of this folder.
pub fn waits(places: &[PathBuf], rel: &Path) -> bool {
    let mut batches = places.iter().filter_map(|p| fs::read_dir(p).ok()).flatten().flatten();
    batches.any(|b| !b.file_name().as_bytes().starts_with(INCOMPLETE.as_bytes()) && fs::symlink_metadata(b.path().join(rel)).is_ok())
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
    use std::time::UNIX_EPOCH;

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
        /// The drive as rclone calls it.
        remote: &'static str,
        /// The uploads that stayed with rclone.
        stay: RefCell<Vec<Stay>>,
        /// How long the drive stays on.
        until: Cell<Duration>,
        /// Whether rclone's control connection is there.
        answers: Cell<bool>,
        desktop: Cell<bool>,
        clock: Cell<Duration>,
        /// What goes by whenever somebody looks at the clock.
        tick: Cell<Duration>,
        told: RefCell<Vec<String>>,
        /// What was asked for, with the time.
        asked: RefCell<Vec<(u64, String)>>,
        /// What somebody else does right before the call that begins with this text, right after its answer, and after so many seconds,
        /// once for each.
        before: RefCell<Vec<(&'static str, Then)>>,
        after: RefCell<Vec<(&'static str, Then)>>,
        later: RefCell<Vec<(u64, Then)>>,
        /// The calls whose answer gets lost, once for each.
        lost: RefCell<Vec<&'static str>>,
        /// What the person wants to be sent now.
        wanted: RefCell<Vec<PathBuf>>,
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
                remote: "proton:",
                root,
                folder,
                stay: Default::default(),
                until: Cell::new(Duration::from_secs(8 * 3600)),
                answers: Cell::new(true),
                desktop: Cell::new(true),
                clock: Default::default(),
                tick: Default::default(),
                told: Default::default(),
                asked: Default::default(),
                before: Default::default(),
                after: Default::default(),
                later: Default::default(),
                lost: Default::default(),
                wanted: Default::default(),
            }
        }

        /// A drive of another cloud: `can` says what is different there.
        fn other(name: &str, can: impl FnOnce(&mut Rclone)) -> Fake {
            let mut d = Fake::new(name);
            d.remote = "work:";
            d.rclone.borrow_mut().name = "work".into();
            can(&mut d.rclone.borrow_mut());
            d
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

        /// Before the drive is on. Returns what stays with rclone.
        fn park(&self) -> io::Result<Vec<String>> {
            let parked = park(&self.root.join("vfs"), &self.root.join("vfsMeta"), from_ref(&self.place), || Ok(Ahead(self)))?;
            self.stay.replace(parked.1);
            Ok(waiting(&self.root.join("vfsMeta")).iter().map(|rel| rel.display().to_string()).collect())
        }

        /// Uploads that stay with rclone, and what each may replace.
        fn stays(&self, names: &[&str], over: &[&str]) {
            let over: Vec<String> = over.iter().map(|o| o.to_string()).collect();
            self.stay.replace(names.iter().map(|name| Stay { name: name.to_string(), over: over.clone() }).collect());
            self.rclone.borrow_mut().queue = names.iter().map(|name| name.to_string()).collect();
        }

        /// An upload that was set aside, and what it may replace.
        fn upload(&self, rel: &str, text: &str, at: SystemTime, over: Option<&[&str]>) -> PathBuf {
            let base = Path::new(UPLOADS).with_file_name(format!("{UPLOADS} {}", dated(from_ref(&self.place))));
            let p = self.place.join(&base).join(rel);
            write_at(&p, text, at);
            set_note(&p, &base.join(rel), over.map(|o| o.iter().map(|o| o.to_string()).collect()));
            p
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
            bring_in(from_ref(&self.place), &self.stay.take(), self);
            self.told.take()
        }

        fn before(&self, call: &'static str, then: impl FnOnce(&Fake) + 'static) {
            self.before.borrow_mut().push((call, Box::new(then)));
        }

        fn after(&self, call: &'static str, then: impl FnOnce(&Fake) + 'static) {
            self.after.borrow_mut().push((call, Box::new(then)));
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

        fn count_asked(&self, call: &str) -> usize {
            self.asked.borrow().iter().filter(|(_, c)| c.starts_with(call)).count()
        }

        /// The names under which files were sent, with the time of each.
        fn sent(&self) -> Vec<(u64, String)> {
            let asked = self.asked.borrow();
            asked.iter().filter_map(|(at, call)| Some((*at, call.strip_prefix("operations/copyfile ")?.to_string()))).collect()
        }

        /// What is told of so many files that were uploaded and are not in the cloud as they are here.
        fn not_as_sent(&self, n: usize) -> String {
            let at = self.place.display();
            match n {
                1 => format!(
                    "1 file was uploaded, but the drive changed it, or it's no longer there. Your own copy is in {at}. Delete it if you don't need it."
                ),
                n => format!(
                    "{n} files were uploaded, but the drive changed them, or they're no longer there. Your own copies are in {at}. Delete them if you don't need them."
                ),
            }
        }

        /// The end of a sentence that says why something waits.
        fn kept(&self) -> String {
            format!("kept in {} and will be tried again.", self.place.display())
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
        fn remote(&self) -> &str {
            self.remote
        }
        fn traits(&self) -> Option<Traits> {
            (self.remote == "proton:").then(Traits::proton)
        }
        fn mounted(&self) -> bool {
            self.clock.get() < self.until.get()
        }
        fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> Result<Value, String> {
            if !self.answers.get() {
                return Err("no answer from rclone: No such file or directory (os error 2)".into());
            }
            let with: rclone::With = with.iter().map(|(k, v)| (k.to_string(), v.to_os_string())).collect();
            let name = ["dstRemote", "remote", "file0", "expiry"].iter().find_map(|k| with.get(*k)).cloned().unwrap_or_default();
            let what = format!("{call} {}", name.to_string_lossy());
            let now = |hooks: &RefCell<Vec<(&'static str, Then)>>| {
                let first = hooks.borrow().iter().position(|(call, _)| what.starts_with(call));
                if let Some((_, then)) = first.map(|i| hooks.borrow_mut().remove(i)) {
                    then(self);
                }
            };
            now(&self.before);
            self.asked.borrow_mut().push((self.clock.get().as_secs(), what.clone()));
            let answer = self.rclone.borrow_mut().ask(call, &with);
            now(&self.after);
            let lost = self.lost.borrow().iter().position(|call| what.starts_with(call));
            match lost.map(|i| self.lost.borrow_mut().remove(i)) {
                Some(_) => Err("no answer from rclone: timed out".into()),
                None => answer,
            }
        }
        fn now(&self) -> Duration {
            self.clock.set(self.clock.get() + self.tick.get());
            self.clock.get()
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
        fn wanted(&self) -> Vec<PathBuf> {
            self.wanted.take()
        }
        fn tell(&self, text: &str) -> bool {
            if self.desktop.get() {
                self.told.borrow_mut().push(text.to_string());
            }
            self.desktop.get()
        }
    }

    /// The rclone that asks the cloud before the mount is there: it has no drive.
    struct Ahead<'a>(&'a Fake);

    impl Drive for Ahead<'_> {
        fn folder(&self) -> &Path {
            unreachable!()
        }
        fn remote(&self) -> &str {
            self.0.remote()
        }
        fn traits(&self) -> Option<Traits> {
            self.0.traits()
        }
        fn step(&self) -> Duration {
            Duration::from_secs(if self.traits().is_some() { 600 } else { 90 })
        }
        fn mounted(&self) -> bool {
            true
        }
        fn ask(&self, call: &str, with: &[(&str, &OsStr)]) -> Result<Value, String> {
            assert!(call.starts_with("operations/") || call.starts_with("job/"), "{call}");
            self.0.ask(call, with)
        }
        fn now(&self) -> Duration {
            self.0.now()
        }
        fn wait(&self, time: Duration) {
            self.0.wait(time)
        }
        fn tell(&self, _: &str) -> bool {
            unreachable!()
        }
    }

    // ---- before rclone starts

    const OLD: &str = "3,1970-01-05 00:00:00 +0000 UTC";

    /// Whoever opens such a file in the first moment finds the last save in it.
    #[test]
    fn an_upload_stays_with_rclone_unless_the_cloud_has_something_against_it() {
        let d = Fake::new("stay");
        // the cloud has what each was made from, or what is older when that is not known, or nothing
        for name in ["edit", "Docs/edit", "saved by rename", "put back", "another", "same size"] {
            d.in_cloud(name, "old", day(4));
        }
        for name in ["edit", "Docs/edit", "deleted there"] {
            d.unsent(name, "an edit", day(20), OLD);
        }
        // a version that the person put back has the date it always had: when it was written here counts
        d.unsent("put back", "an old version", day(2), "");
        for name in ["saved by rename", "new", "empty"] {
            d.unsent(name, if name == "empty" { "" } else { "my text" }, day(20), "");
        }
        // another one by now, one that is newer than the save, and one that only the checksum tells apart
        d.unsent("another", "an edit", day(20), "3,1970-01-06 00:00:00 +0000 UTC");
        d.in_cloud("newer", "from another computer", day(40_000));
        d.unsent("newer", "my text", day(20), "");
        // and one of the same second: which was first is not known
        d.unsent("same second", "my text", day(20), "");
        let second = written(&fs::metadata(d.root.join("vfs/same second")).unwrap()) as u64;
        d.in_cloud("same second", "from another computer", UNIX_EPOCH + Duration::from_secs(second));
        d.unsent("same size", "an edit", day(20), "3,1970-01-05 00:00:00 +0000 UTC,0123456789abcdef");
        // uploaded already
        d.unsent("up", "text", day(20), "");
        write(&d.root.join("vfsMeta/up"), r#"{"Size":4,"Rs":[{"Pos":0,"Size":4}],"Dirty":false}"#);
        assert_eq!(d.park().unwrap(), ["Docs/edit", "deleted there", "edit", "empty", "new", "put back", "saved by rename"]);
        let mut aside = d.waits();
        aside.sort();
        assert_eq!(aside, ["another=an edit", "newer=my text", "same second=my text", "same size=an edit"]);
        assert_eq!(d.count_asked("operations/fsinfo"), 1, "one sign-in: {:?}", d.asked);
        // what was set aside is not with rclone any more, and goes in beside
        assert!(d.park().is_ok() && d.waits().len() == 4 && !d.root.join("vfs/another").exists());
        assert_eq!(d.bring_in(), ["4 files got \"conflict\" in the name because the drive already had something else with that name."]);
    }

    #[test]
    fn an_upload_with_a_part_missing_stays_only_with_the_file_the_part_is_from() {
        let d = Fake::new("parts");
        let part = |name: &str, record: &str| {
            write(&d.root.join("vfs").join(name), "a part");
            write(&d.root.join("vfsMeta").join(name), &format!(r#"{{{record},"Fingerprint":"{OLD}","Dirty":true}}"#));
        };
        let records = [
            r#""Size":6,"Rs":[{"Pos":0,"Size":2}]"#,
            r#""Size":6,"Rs":[{"Pos":0,"Size":2},{"Pos":3,"Size":3}]"#,
            r#""Size":6,"Rs":null"#,
            // written on before it was fetched
            r#""Size":5,"Rs":[{"Pos":0,"Size":4}]"#,
        ];
        for (i, record) in records.iter().enumerate() {
            part(&format!("{i}"), record);
            d.in_cloud(&format!("{i}"), "old", day(4));
        }
        part("another", records[0]);
        d.in_cloud("another", "another one", day(4));
        part("gone", records[0]);
        d.in_cloud("no answer", "old", day(4));
        part("no answer", records[0]);
        d.rclone.borrow_mut().silent = vec!["no answer"];
        // rclone would send a mixture of two files, or zeros
        assert_eq!(d.park().unwrap(), ["0", "1", "2", "3", "no answer"]);
        let told = format!("2 files couldn't be uploaded yet (a part is missing). They're {}", d.kept());
        assert_eq!((d.waits(), d.bring_in()), (vec!["another=a part".into(), "gone=a part".into()], vec![told]));
        // an edit of the same file that is whole goes in all the same, under its name
        d.upload("another", "a whole one", day(20), Some(&["11,1970-01-05 00:00:00"]));
        d.bring_in();
        assert_eq!((read(&d.root.join("cloud/another")), d.waits().len()), ("a whole one".into(), 2));
        assert!(!waits(from_ref(&d.place), Path::new("another")), "the drive's file is not being uploaded");
    }

    #[test]
    fn a_save_that_rclone_had_no_time_to_note_goes_in_beside() {
        let d = Fake::new("behind");
        // the drive was stopped right after each one: rclone's record is from when the file was opened, or from the save before, or
        // it was just being written
        for (name, text, record) in [
            ("longer", "a longer text", r#"{"Size":6,"Rs":[{"Pos":0,"Size":6}],"Fingerprint":"OLD","Dirty":true}"#),
            ("new", "a text", r#"{"Size":0,"Rs":null,"Fingerprint":"OLD","Dirty":true}"#),
            ("shorter", "text", r#"{"Size":6,"Rs":[{"Pos":0,"Size":6}],"Fingerprint":"OLD","Dirty":true}"#),
            ("torn", "all of it", ""),
        ] {
            d.in_cloud(name, "old", day(4));
            write(&d.root.join("vfs").join(name), text);
            write(&d.root.join("vfsMeta").join(name), &record.replace("OLD", OLD));
        }
        // rclone's own: a film that is watched is fetched part by part
        File::create(d.root.join("vfs/film")).unwrap().set_len(1 << 20).unwrap();
        assert!(d.park().unwrap().is_empty() && d.asked.borrow().is_empty() && d.root.join("vfs/film").exists());
        assert_eq!(d.bring_in(), ["4 files got \"conflict\" in the name because the drive already had something else with that name."]);
        // a crash may have cut the save off: half a file is no reason to replace a whole one
        let beside = |name: &str, text: &str| [format!("{name} (conflict from 1970-01-21 00.00)={text}"), format!("{name}=old")];
        let want = [("longer", "a longer text"), ("new", "a text"), ("shorter", "text"), ("torn", "all of it")];
        assert_eq!(d.cloud(), want.map(|(name, text)| beside(name, text)).concat());
    }

    #[test]
    fn without_a_sign_in_nothing_is_touched() {
        let d = Fake::new("nosignin");
        // nothing waits: rclone is not even started
        d.rclone.borrow_mut().down = Some("no network");
        assert!(d.park().unwrap().is_empty() && d.asked.borrow().is_empty());
        for name in ["a", "b", "c"] {
            d.unsent(name, "text", day(20), "");
        }
        assert!(d.park().unwrap_err().to_string().contains("no network"));
        assert_eq!((d.count_asked("operations/"), waiting(&d.root.join("vfsMeta")).len(), d.place.exists()), (1, 3, false), "asked once");
    }

    #[test]
    fn what_the_cloud_does_not_tell_is_set_aside() {
        let d = Fake::new("notell");
        for name in ["a", "b", "c"] {
            d.in_cloud(name, "old", day(4));
        }
        d.unsent("a", "an edit", day(20), OLD);
        d.unsent("b", "an edit", day(20), OLD);
        d.unsent("c", "saved by rename", day(20), "");
        d.unsent("d", "new", day(20), "");
        d.rclone.borrow_mut().silent = vec!["b", "c"];
        assert_eq!(d.park().unwrap(), ["a", "d"]);
        assert!(d.clock.get() < Duration::from_secs(70), "{:?}", d.clock);
        // each goes where it belongs once there is an answer
        d.rclone.borrow_mut().silent.clear();
        assert!(d.bring_in().is_empty());
        assert_eq!(d.cloud(), ["a=old", "b=an edit", "c=saved by rename"]);
        // one that cannot be set aside would replace something: the drive stays off (but root can do everything)
        d.unsent("Locked/a", "an edit", day(20), "3,1970-01-06 00:00:00 +0000 UTC");
        d.in_cloud("Locked/a", "old", day(4));
        let mode = |m| fs::set_permissions(d.root.join("vfs/Locked"), fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let done = d.park();
        mode(0o755);
        if unsafe { libc::geteuid() } != 0 {
            assert!(done.is_err() && d.root.join("vfs/Locked/a").exists(), "{done:?}");
        }
    }

    /// rclone would try for ever to upload a file where another computer made a folder, and the drive could not show what is in that.
    #[test]
    fn an_upload_with_a_folder_in_its_way_goes_in_beside_it() {
        let d = Fake::new("folder-ahead");
        for (name, from) in [("Notes", ""), ("Docs/Plan", OLD)] {
            d.in_cloud(&format!("{name}/x.txt"), "x", day(4));
            d.unsent(name, "mine", day(20), from);
        }
        d.unsent("new", "mine", day(20), "");
        d.unsent("silent", "mine", day(20), "");
        d.rclone.borrow_mut().silent = vec!["silent"];
        assert_eq!(d.park().unwrap(), ["new"]);
        d.rclone.borrow_mut().silent.clear();
        assert_eq!(d.bring_in(), ["2 files got \"conflict\" in the name because the drive already had something else with that name."]);
        let beside = |name: &str| format!("{name} (conflict from 1970-01-21 00.00)=mine");
        assert_eq!(
            d.cloud(),
            [beside("Docs/Plan"), "Docs/Plan/x.txt=x".into(), beside("Notes"), "Notes/x.txt=x".into(), "silent=mine".into()]
        );
    }

    /// The mount looks up each upload that stayed once more, one after the other, before it says that it is ready.
    #[test]
    fn the_uploads_wait_for_as_long_as_the_mount_takes_to_look_them_up() {
        for (n, want) in [(1, 60), (2, 120), (9, 240)] {
            let d = Fake::new(&format!("lookups{n}"));
            (0..n).for_each(|i| d.unsent(&i.to_string(), "an edit", day(20), OLD));
            d.rclone.borrow_mut().silent = vec!["0"];
            let (vfs, meta) = (d.root.join("vfs"), d.root.join("vfsMeta"));
            let took = park(&vfs, &meta, from_ref(&d.place), || Ok(Ahead(&d))).unwrap().2.as_secs();
            assert!((want..want + 13).contains(&took), "{n}: {took} s");
        }
    }

    /// The unit of another drive has the minute and a half that systemd gives each of its steps.
    #[test]
    fn a_start_of_another_drive_does_not_take_longer_than_systemd_waits() {
        let d = Fake::other("time", |r| r.silent = vec!["work:"]);
        d.unsent("a", "an edit", day(20), OLD);
        assert_eq!(d.park().unwrap_err().to_string(), "the cloud isn't responding");
        assert!(d.clock.take() < Duration::from_secs(75) && !d.place.exists(), "without a sign-in nothing is touched");
        // the sign-in took most of the time
        d.later(50, |d| d.rclone.borrow_mut().silent = vec!["a"]);
        d.in_cloud("b", "old", day(4));
        d.unsent("b", "an edit", day(20), OLD);
        assert_eq!((d.park().unwrap(), d.waits()), (vec!["b".into()], vec!["a=an edit".into()]));
        assert!(d.clock.take() < Duration::from_secs(75));
    }

    /// The mount would not be ready in time: it looks up what stays, one after the other.
    #[test]
    fn of_the_uploads_of_another_drive_as_many_stay_as_the_mount_can_look_up() {
        let names: Vec<String> = (0..100).map(|i| format!("{i:02}")).collect();
        let park = |d: &Fake, tick: u64| {
            for name in &names {
                d.in_cloud(name, "old", day(4));
                d.unsent(name, "an edit", day(20), OLD);
            }
            d.tick.set(Duration::from_secs(tick));
            let (vfs, meta) = (d.root.join("vfs"), d.root.join("vfsMeta"));
            let (aside, stay, took) = park(&vfs, &meta, from_ref(&d.place), || Ok(Ahead(d))).unwrap();
            d.tick.take();
            (aside, stay.len(), took.as_secs())
        };
        let (aside, stay, took) = park(&Fake::new("manyproton"), 1);
        assert!(aside == 0 && stay == 100 && took > 45, "Proton Drive's has ten minutes: {took}");
        // the cloud tells of all in time, or of a few
        for (tick, want) in [(1, 15..30), (4, 1..10)] {
            let d = Fake::other(&format!("many{tick}"), |_| {});
            let (aside, stay, took) = park(&d, tick);
            assert!(aside + stay == 100 && want.contains(&stay) && took <= 45, "{stay} stay, {took} s");
            // the others go in once the drive is on, over what they were made from
            assert!(d.bring_in().is_empty());
            assert_eq!(d.cloud().iter().filter(|f| f.ends_with("=an edit")).count(), aside, "{:?}", d.cloud());
            assert_eq!(d.cloud().len(), 100);
        }
    }

    #[test]
    fn of_a_crowd_of_new_files_the_last_ones_stay_and_so_do_all_edits() {
        let d = Fake::new("crowd");
        for i in 0..70 {
            if i == 30 {
                // when a file was written here is told by the second
                std::thread::sleep(Duration::from_millis(1100));
            }
            d.unsent(&format!("new {i:02}"), "new", day(20), "");
            d.unsent(&format!("edit {i:02}"), "an edit", day(20), OLD);
            d.in_cloud(&format!("edit {i:02}"), "old", day(4));
        }
        d.in_cloud("part", "old", day(4));
        write(&d.root.join("vfs/part"), "a part");
        write(&d.root.join("vfsMeta/part"), &format!(r#"{{"Size":6,"Rs":null,"Fingerprint":"{OLD}","Dirty":true}}"#));
        let stay = d.park().unwrap();
        let new: Vec<&String> = stay.iter().filter(|n| n.starts_with("new")).collect();
        assert_eq!((new.len(), stay.len()), (50, 121));
        assert!((30..70).all(|i| new.contains(&&format!("new {i}"))), "the last saves: {new:?}");
        let asked = d.asked.borrow().iter().filter_map(|(_, c)| c.strip_prefix("operations/stat ").map(String::from)).collect::<Vec<_>>();
        assert_eq!(asked.len(), 141 + 50, "a folder can be in the way of those that stay");
        assert!(asked[0] == "part" && asked[1..71].iter().all(|n| n.starts_with("edit")), "there may be no time for all: {asked:?}");
        assert!(d.bring_in().is_empty() && d.cloud().iter().filter(|f| f.starts_with("new")).count() == 20);
    }

    #[test]
    fn what_is_set_aside_later_sorts_behind_what_waits() {
        let d = Fake::new("dated");
        for text in ["first", "second", "third"] {
            d.upload("a.txt", text, day(20), None);
        }
        // the clock was wrong when this one was set aside
        fs::create_dir_all(d.place.join("uploads 2036-01-01 00-00-00")).unwrap();
        fs::rename(d.place.join(&files_in(&d.place)[2]), d.place.join("uploads 2036-01-01 00-00-00/a.txt")).unwrap();
        d.upload("a.txt", "fourth", day(20), None);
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
        fs::set_permissions(&d.folder, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(take_folder(&d.folder, places).unwrap());
        assert_eq!(fs::metadata(&d.folder).unwrap().permissions().mode() & 0o777, 0o700, "nobody else may look into the new one either");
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

    /// The computer goes off after any of its steps, and the next start goes on: nothing is lost, and nothing is there twice.
    #[test]
    fn an_upload_that_was_half_taken_over_is_taken_over_whole() {
        for step in 0..=4 {
            let d = Fake::new(&format!("over{step}"));
            let (vfs, meta, own) = (d.root.join("vfs"), d.root.join("vfsMeta"), d.root.join("own"));
            let to = (own.join("vfs"), own.join("vfsMeta"));
            d.unsent("Docs/edit.txt", "an edit", day(20), OLD);
            write(&vfs.join("torn.txt"), "without its record");
            write(&vfs.join("seen.txt"), "seen");
            write(&meta.join("seen.txt"), r#"{"Size":4,"Dirty":false}"#);
            let rel = "Docs/edit.txt";
            for dir in [&to.0, &to.1] {
                fs::create_dir_all(dir.join("Docs")).unwrap();
            }
            match step {
                // the cloud had it before, and the drive has a copy of that
                4 => {
                    write(&to.0.join(rel), "old");
                    write(&to.1.join(rel), r#"{"Size":3,"Dirty":false}"#);
                }
                _ => {
                    let steps: [&dyn Fn(); 3] = [
                        &|| fs::hard_link(meta.join(rel), to.1.join(rel)).unwrap(),
                        &|| fs::hard_link(vfs.join(rel), to.0.join(rel)).unwrap(),
                        &|| fs::remove_file(meta.join(rel)).unwrap(),
                    ];
                    steps[..step].iter().for_each(|s| s());
                }
            }
            let (stay, why) = take_over((&vfs, &meta), (&to.0, &to.1), from_ref(&d.place));
            assert!(stay == 0 && why.is_none() && !d.place.exists(), "{step}: {why:?}");
            assert_eq!(all_in(&to.0), ["Docs/edit.txt=an edit", "torn.txt=without its record"], "{step}");
            assert_eq!(waiting(&to.1), [Path::new(rel)], "{step}");
            assert_eq!((all_in(&vfs), files_in(&meta)), (vec!["seen.txt=seen".into()], vec!["seen.txt".into()]), "{step}");
        }
    }

    /// Somebody made the one folder a link to the other: each file is in both, and has one name only.
    #[test]
    fn of_two_caches_that_are_one_folder_nothing_is_deleted() {
        let d = Fake::new("over-linked");
        let (vfs, meta, own) = (d.root.join("vfs"), d.root.join("vfsMeta"), d.root.join("own"));
        d.unsent("edit.txt", "an edit", day(20), OLD);
        write(&vfs.join("seen.txt"), "seen");
        write(&meta.join("seen.txt"), r#"{"Size":4,"Dirty":false}"#);
        std::os::unix::fs::symlink(&d.root, &own).unwrap();
        assert_eq!(take_over((&vfs, &meta), (&own.join("vfs"), &own.join("vfsMeta")), from_ref(&d.place)).0, 0);
        assert_eq!((all_in(&vfs), waiting_names(from_ref(&d.place)).len()), (vec!["seen.txt=seen".into()], 1));
    }

    /// The other drive was the first to start after that, and sent it. Two rclones would write into the one file then.
    #[test]
    fn an_upload_that_went_up_when_it_was_half_taken_over_is_not_left_in_both_caches() {
        let d = Fake::new("over-sent");
        let (vfs, meta, own) = (d.root.join("vfs"), d.root.join("vfsMeta"), d.root.join("own"));
        let to = (own.join("vfs"), own.join("vfsMeta"));
        d.unsent("edit.txt", "an edit", day(20), OLD);
        write(&vfs.join("seen.txt"), "seen");
        write(&meta.join("seen.txt"), r#"{"Size":4,"Dirty":false}"#);
        for (from, to) in [(&vfs, &to.0), (&meta, &to.1)] {
            fs::create_dir_all(to).unwrap();
            fs::hard_link(from.join("edit.txt"), to.join("edit.txt")).unwrap();
        }
        // rclone writes its record into the same file
        fs::write(meta.join("edit.txt"), r#"{"Size":7,"Dirty":false}"#).unwrap();
        assert_eq!(take_over((&vfs, &meta), (&to.0, &to.1), from_ref(&d.place)).0, 0);
        assert_eq!((all_in(&vfs), files_in(&meta)), (vec!["seen.txt=seen".into()], vec!["seen.txt".into()]));
        assert_eq!((all_in(&to.0), waiting(&to.1)), (vec!["edit.txt=an edit".into()], vec![]));
    }

    #[test]
    fn an_upload_that_finds_another_one_of_its_name_is_set_aside() {
        let d = Fake::new("over-twice");
        let (vfs, meta, own) = (d.root.join("vfs"), d.root.join("vfsMeta"), d.root.join("own"));
        let to = (own.join("vfs"), own.join("vfsMeta"));
        for name in ["both.txt", "folder", "part.bin", "missing.bin"] {
            d.unsent(name, "the old place", day(20), OLD);
        }
        for name in ["part.bin", "missing.bin"] {
            write(&meta.join(name), &format!(r#"{{"Size":13,"Rs":[{{"Pos":0,"Size":2}}],"Fingerprint":"{OLD}","Dirty":true}}"#));
        }
        for name in ["both.txt", "part.bin", "folder/in it"] {
            write(&to.0.join(name), "the own one");
            write(&to.1.join(name), r#"{"Size":11,"Rs":[{"Pos":0,"Size":11}],"Dirty":true}"#);
        }
        let take = |places: &[PathBuf]| take_over((&vfs, &meta), (&to.0, &to.1), places);
        // nowhere to set them aside, as on a full disk: they stay where they are
        let before = all_in(&vfs);
        let (stay, why) = take(&[]);
        assert!(stay == 3 && why.is_some());
        assert_eq!(all_in(&vfs), before.iter().filter(|f| !f.starts_with("missing")).cloned().collect::<Vec<_>>());
        assert_eq!(waiting(&meta).len(), 3);
        assert_eq!(take(from_ref(&d.place)).0, 0);
        assert!(all_in(&vfs).is_empty() && files_in(&meta).is_empty());
        let aside: BTreeSet<PathBuf> = waiting_names(from_ref(&d.place)).into_iter().collect();
        assert_eq!(aside, ["both.txt", "folder", "part.bin"].map(PathBuf::from).into());
        let own = ["both.txt=the own one", "folder/in it=the own one", "missing.bin=the old place", "part.bin=the own one"];
        assert_eq!(all_in(&to.0), own);
        // both saves are in the cloud in the end
        let note = |kind: &str| {
            note(&batches(from_ref(&d.place)).iter().find(|b| b.1 == kind).unwrap().2.join(if kind == UPLOADS {
                "both.txt"
            } else {
                "part.bin"
            }))
        };
        assert_eq!((note(UPLOADS).unwrap().over, note(INCOMPLETE).unwrap().over), (Some(vec![OLD.into()]), Some(vec![])));
    }

    /// A drive that is removed leaves nothing behind that another one of its name would upload.
    #[test]
    fn what_waits_is_moved_out_whole() {
        let d = Fake::new("out");
        let (vfs, meta, places) = (d.root.join("vfs"), d.root.join("vfsMeta"), from_ref(&d.place));
        let to = [d.root.join("Cloud/work (not uploaded)")];
        assert!(move_out(&vfs, &meta, places, &to).unwrap().is_empty() && !d.root.join("Cloud").exists());
        d.unsent("Docs/edit.txt", "an edit", day(20), OLD);
        write(&vfs.join("part.bin"), "a part");
        write(&meta.join("part.bin"), &format!(r#"{{"Size":6,"Rs":[{{"Pos":0,"Size":2}}],"Fingerprint":"{OLD}","Dirty":true}}"#));
        write(&vfs.join("torn.txt"), "all of it");
        // in the cloud already, or fetched from there
        d.unsent("up.txt", "text", day(20), "");
        write(&meta.join("up.txt"), r#"{"Size":4,"Rs":[{"Pos":0,"Size":4}],"Dirty":false}"#);
        d.saved("Docs/saved.txt", "saved");
        write(&d.place.join(TALLY), r#"{"saved":3}"#);
        // what a start that failed took and could not put back
        write(&d.folder.join("last.txt"), "last");
        take_folder(&d.folder, places).unwrap();
        assert_eq!(pending(&vfs, &meta).len(), 3);
        assert_eq!(move_out(&vfs, &meta, places, &to).unwrap(), to);
        // "uploads 2026-12-23 18-50-07/Docs/edit.txt": without the date
        let moved = || {
            let all = all_in(&to[0]).into_iter().map(|f| format!("{} {}", f.split_once(' ').unwrap().0, f.split_once('/').unwrap().1));
            all.collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>()
        };
        let all = ["incomplete part.bin=a part", "saved Docs/saved.txt=saved", "saved last.txt=last", "uploads Docs/edit.txt=an edit"];
        assert_eq!(moved(), [&all[..], &["uploads torn.txt=all of it"]].concat());
        assert_eq!((all_in(&vfs), d.place.exists(), waiting(&meta).len()), (vec!["up.txt=text".into()], false, 0));
        // a second time, and of the same date: nothing that was moved before is replaced
        d.saved("Docs/saved.txt", "another");
        assert_eq!(move_out(&vfs, &meta, places, &to).unwrap(), to);
        assert!(moved().len() == 6 && moved().contains(&"saved Docs/saved.txt=another".into()), "{:?}", moved());
    }

    #[test]
    fn what_waits_on_another_disk_is_moved_there() {
        let (root, shm) = (tmp("outdisks"), PathBuf::from(format!("/dev/shm/minos-out-{}", std::process::id())));
        if fs::create_dir_all(&shm).is_err() || fs::metadata(&shm).unwrap().dev() == fs::metadata(&root).unwrap().dev() {
            let _ = (fs::remove_dir(&root), fs::remove_dir(&shm));
            return eprintln!("skipped: no second disk");
        }
        let (places, to) = ([root.join("place"), shm.join("place")], [root.join("out"), shm.join("out")]);
        write(&places[1].join("saved 2026-12-20 10-00-00/a.txt"), "a");
        assert_eq!(out_to(&places[1], &to), Some(&to[1]), "said before");
        assert_eq!(move_out(&root.join("vfs"), &root.join("vfsMeta"), &places, &to).unwrap(), [shm.join("out")]);
        assert_eq!((all_in(&shm), to[0].exists()), (vec!["out/saved 2026-12-20 10-00-00/a.txt=a".into()], false));
        // nowhere to go: it stays where it is, and the drive with it
        write(&places[1].join("saved 2026-12-20 10-00-00/a.txt"), "a");
        assert!(move_out(&root.join("vfs"), &root.join("vfsMeta"), &places, &to[..1]).is_err());
        assert_eq!((all_in(&places[1]).len(), to[0].exists()), (1, false));
        let _ = (fs::remove_dir_all(&root), fs::remove_dir_all(&shm));
    }

    // ---- into the cloud

    #[test]
    fn all_that_waits_goes_into_the_cloud_and_is_shown_in_the_drive() {
        let d = Fake::new("all");
        for i in 0..45 {
            d.upload(&format!("Docs/New/f{i}.txt"), &format!("file {i}"), day(20), None);
        }
        d.saved("Docs/a.txt", "a");
        d.saved("b", "b");
        fs::create_dir_all(d.place.join("saved 2026-12-20 10-00-00/Empty/Folder")).unwrap();
        fs::set_permissions(d.saved("read only", "r"), fs::Permissions::from_mode(0o444)).unwrap();
        assert_eq!(d.bring_in(), ["3 files are now in the drive. You saved them while it was disconnected."]);
        assert_eq!((d.cloud().len(), d.place.exists()), (48, false));
        assert_eq!(files_in(&d.folder), files_in(&d.root.join("cloud")), "the mounted folder shows them at once, and the empty one");
        assert_eq!(fs::metadata(d.root.join("cloud/b")).unwrap().modified().unwrap(), day(20), "with its own time");
    }

    #[test]
    fn a_waiting_file_goes_only_once_the_cloud_has_it() {
        let could_not = |d: &Fake, why: &str| format!("1 file couldn't be uploaded yet ({why}). It's {}", d.kept());
        // an upload that fails, one that the cloud keeps otherwise, a cloud that says nothing, and one that says nothing after the upload
        type Change = fn(&Fake);
        let cases: [(&str, Change, &str); 4] = [
            ("refuses", |d| d.rclone.borrow_mut().refuses = Some("no space left"), REFUSED),
            ("spoils", |d| d.rclone.borrow_mut().spoils = true, "the drive didn't keep it unchanged"),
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
            assert_eq!(d.bring_in(), ["a.txt is now in the drive. You saved it while the drive was disconnected."], "{name}");
            assert_eq!((d.cloud(), d.place.exists()), (vec!["a.txt=a".into()], false), "{name}");
        }
    }

    #[test]
    fn an_upload_replaces_the_file_it_was_made_from_and_no_other() {
        let d = Fake::new("madefrom");
        for (name, there, at) in [("a", "from me", day(5)), ("b", "another", day(5)), ("c", "older", day(5)), ("d", "newer", day(40_000))] {
            d.in_cloud(name, there, at);
        }
        // a went back to an old time: that says nothing. A checksum of another kind neither
        d.upload("a", "mine a", day(2), Some(&["7,1970-01-06 00:00:00.5 +0000 UTC,abcdef"]));
        d.upload("b", "mine b", day(20), Some(&["7,1970-01-07 00:00:00 +0000 UTC"]));
        // what these were made from is not known
        for name in ["c", "d", "e"] {
            d.upload(name, &format!("mine {name}"), day(20), None);
        }
        // saved while the drive was off: whoever did that did not see what is there
        d.in_cloud("f", "older", day(5));
        d.saved("f", "mine f");
        let beside =
            |n: usize| format!("{n} files got \"conflict\" in the name because the drive already had something else with that name.");
        assert_eq!(d.bring_in(), [format!("f is now in the drive. You saved it while the drive was disconnected. {}", beside(3))]);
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

    /// The date of a scan is the one of the old photo.
    #[test]
    fn a_file_from_before_1970_is_known_as_well() {
        let d = Fake::new("photo");
        let old = UNIX_EPOCH - Duration::from_secs(460_468_795);
        let from = "3,1955-05-30 12:00:05 +0000 UTC";
        d.in_cloud("stays", "old", old);
        d.unsent("stays", "an edit", old, from);
        assert_eq!(d.park().unwrap(), ["stays"]);
        d.in_cloud("photo", "old", old);
        d.upload("photo", "an edit", old, Some(&[from]));
        d.upload("another", "an edit", old, None);
        d.bring_in();
        assert_eq!(d.cloud(), ["another=an edit", "photo=an edit", "stays=old"]);
    }

    /// An error of the cloud is no answer: nothing is decided for good by it.
    #[test]
    fn a_wrong_answer_at_the_first_start_costs_no_file_its_name() {
        let d = Fake::new("noanswer");
        d.in_cloud("a.txt", "old", day(4));
        d.upload("a.txt", "edit", day(20), None);
        d.rclone.borrow_mut().down = Some("server error");
        assert_eq!(d.bring_in().len(), 1);
        d.rclone.borrow_mut().down = None;
        assert!(d.bring_in().is_empty());
        assert_eq!(d.cloud(), ["a.txt=edit"]);
    }

    /// Whoever wrote a later save may not have seen the one before: the drive showed the cloud's version while that waited.
    #[test]
    fn an_older_save_is_replaced_only_by_one_that_was_made_from_it() {
        const CONFLICT: &str = "a (conflict from 1970-01-21 00.00)";
        let from = |over: &'static [&'static str]| Some(over);
        let (monday, tuesday) = ("text of Monday", "text of Tuesday");
        // what the cloud has, what each save may replace (None: it was saved while the drive was off), and what the cloud has at the end
        for (name, there, first, second, want) in [
            ("both", "old", from(&[OLD]), from(&[OLD]), [format!("{CONFLICT}={monday}"), format!("a={tuesday}")]),
            ("new", "", from(&[]), from(&[]), [format!("{CONFLICT}={monday}"), format!("a={tuesday}")]),
            // the one that may not have the name leaves it to the one that may, whichever was first
            ("off", "old", from(&[OLD]), None, [format!("{CONFLICT}={tuesday}"), format!("a={monday}")]),
            ("on", "old", None, from(&[OLD]), [format!("{CONFLICT}={monday}"), format!("a={tuesday}")]),
        ] {
            let d = Fake::new(&format!("older-{name}"));
            if !there.is_empty() {
                d.in_cloud("a", there, day(4));
            }
            for (text, over) in [(monday, first), (tuesday, second)] {
                match over {
                    Some(_) => drop(d.upload("a", text, day(20), over)),
                    None => write(&d.place.join(format!("{SAVED} {}", dated(from_ref(&d.place)))).join("a"), text),
                }
            }
            let told = d.bring_in();
            assert_eq!((d.cloud(), d.place.exists()), (want.to_vec(), false), "{name}");
            assert!(told.len() == 1 && told[0].contains("1 file got \"conflict\" in the name"), "{name}: {told:?}");
        }
        // the first one is in the cloud already (a run was cut off), and the second was made from it
        let d = Fake::new("older-made");
        d.in_cloud("a", monday, day(20));
        d.upload("a", monday, day(20), Some(&[OLD]));
        d.upload("a", tuesday, day(20), Some(&["14,1970-01-21 00:00:00 +0000 UTC"]));
        assert!(d.bring_in().is_empty());
        assert_eq!((d.cloud(), d.sent().len()), (vec![format!("a={tuesday}")], 1));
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
            d.upload("a.txt", "edit", day(20), Some(&["11,1970-01-05 00:00:00 +0000 UTC"]));
            change(&d);
            d.bring_in();
            assert_eq!(read(&d.root.join("cloud/a (conflict from 1970-01-21 00.00).txt")), "edit", "{n}");
            assert_eq!(d.cloud().len(), 2, "{n}");
        }
        // open for reading is nothing: such a program sees the new file. This one is open for writing until the end of the test
        for write in [false, true] {
            let d = Fake::new(&format!("open{write}"));
            d.in_cloud("a.txt", "old", day(4));
            d.upload("a.txt", "edit", day(20), Some(&[OLD]));
            let _program = File::options().read(true).write(write).open(d.folder.join("a.txt")).unwrap();
            d.bring_in();
            assert_eq!(d.cloud().len(), 1 + usize::from(write), "{:?}", d.cloud());
        }
    }

    /// What such a save was made from only the cloud can say. rclone has the older version, that somebody puts there, in its queue for
    /// some seconds, and afterwards nothing tells it from the file that was there all the time.
    #[test]
    fn an_older_version_put_back_while_the_cloud_is_silent_is_not_replaced() {
        for at in [70, 1000, 9000] {
            let d = Fake::new(&format!("putback{at}"));
            d.in_cloud("a.txt", "old", day(4));
            d.upload("a.txt", "edit", day(20), None);
            d.rclone.borrow_mut().silent = vec!["a.txt"];
            d.later(at, |d| d.rclone.borrow_mut().queue = vec!["a.txt".into()]);
            d.later(at + 6, |d| {
                d.in_cloud("a.txt", "put back", day(3));
                d.rclone.borrow_mut().queue.clear();
                d.rclone.borrow_mut().silent.clear();
            });
            d.bring_in();
            assert_eq!(d.cloud(), ["a (conflict from 1970-01-21 00.00).txt=edit", "a.txt=put back"], "{at}");
        }
    }

    /// First the open files, then rclone's queue: what a program closes in between is in the queue by then.
    #[test]
    fn a_file_that_a_program_closes_in_this_moment_is_seen() {
        let d = Fake::new("closes");
        d.in_cloud("a.txt", "old", day(4));
        d.upload("a.txt", "edit", day(20), Some(&[OLD]));
        let program = File::options().append(true).open(d.folder.join("a.txt")).unwrap();
        d.after("vfs/queue", |d| {
            drop(program);
            d.rclone.borrow_mut().queue = vec!["a.txt".into()];
        });
        assert_eq!(d.bring_in().len(), 1);
        assert_eq!(d.cloud(), ["a (conflict from 1970-01-21 00.00).txt=edit", "a.txt=old"], "rclone puts the program's file there");
    }

    #[test]
    fn an_upload_is_stopped_when_the_file_is_saved_in_the_drive() {
        let d = Fake::new("stopped");
        d.in_cloud("a.txt", "old", day(4));
        d.upload("a.txt", "edit", day(20), Some(&[OLD]));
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
        d.upload("a.txt", "save  1", day(21), Some(&[OLD]));
        d.upload("a.txt", "save  2", day(21), Some(&[OLD]));
        d.bring_in();
        let beside = |n: &str, i: usize| format!("a (conflict from 1970-01-22 00.00){n}.txt=save  {i}");
        assert_eq!(d.cloud(), [beside(" (2)", 2), beside("", 1), "a.txt=another".into()]);
        assert!(!d.place.exists());
    }

    /// An edit that keeps the size and time of the file it was made to looks like that one when the cloud has no checksums.
    #[test]
    fn an_edit_of_the_same_size_and_time_is_no_file_that_the_cloud_has() {
        for no_sums in [false, true] {
            let d = Fake::new(&format!("size{no_sums}"));
            d.rclone.borrow_mut().no_sums = no_sums;
            d.in_cloud("a.txt", "version 1", day(4));
            d.upload("a.txt", "version 2", day(4), Some(&["9,1970-01-05 00:00:00 +0000 UTC"]));
            d.bring_in();
            assert_eq!((d.cloud(), d.sent().len(), d.place.exists()), (vec!["a.txt=version 2".into()], 1, false), "{no_sums}");
        }
    }

    #[test]
    fn a_folder_in_the_way_costs_a_file_only_its_name() {
        let d = Fake::new("folder");
        d.in_cloud("Notes/x.txt", "x", day(4));
        d.saved("Notes", "my notes");
        let told = "Notes is now in the drive. You saved it while the drive was disconnected. 1 file got \"conflict\" in the name because the drive already had something else with that name.";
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
        assert!(at("job/stopgroup", 0) < at("operations/", 0), "what a run that was killed had on its way: {asked:?}");
    }

    #[test]
    fn the_pauses_grow_to_half_an_hour_while_the_cloud_refuses() {
        let d = Fake::new("pauses");
        d.rclone.borrow_mut().refuses = Some("no space left");
        for i in 0..70 {
            d.saved(&format!("f{i:02}"), "text");
        }
        let told = format!("70 files couldn't be uploaded yet ({REFUSED}). They're {}", d.kept());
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
        assert_eq!(d.bring_in(), ["71 files are now in the drive. You saved them while it was disconnected."]);
    }

    /// A film takes hours, and what a program had open for a moment does not wait for that.
    #[test]
    fn the_pause_goes_by_while_a_big_file_is_on_its_way() {
        let d = Fake::new("starve");
        d.rclone.borrow_mut().slow = 1000;
        d.saved("film", "a film");
        let open: Vec<File> = (0..6).map(|i| File::options().append(true).open(d.saved(&format!("{i}"), "s")).unwrap()).collect();
        d.later(100, |d| {
            d.rclone.borrow_mut().slow = 1;
            drop(open);
        });
        d.later(600, |d| assert_eq!(d.cloud().len(), 6, "{:?}", d.sent()));
        d.until.set(Duration::from_secs(1000));
        d.bring_in();
        // the tries do not come one after the other either
        assert!(d.sent().len() == 7 && d.count_asked("vfs/queue") < 400, "{:?}", d.count_asked("vfs/queue"));
    }

    #[test]
    fn rclone_is_left_alone_as_far_as_that_goes() {
        let d = Fake::new("light");
        for i in 0..40 {
            d.upload(&format!("{i}"), "text", day(20), Some(&[]));
        }
        d.bring_in();
        // one look at the open files and the queue serves four files: before their upload, and after it
        assert!(d.cloud().len() == 40 && d.count_asked("vfs/queue") <= 25, "{:?}", d.asked);
        // and one that cannot go in for hours is no reason to ask every three seconds
        let _open = File::options().append(true).open(d.upload("open", "text", day(20), Some(&[]))).unwrap();
        d.bring_in();
        assert!(d.count_asked("vfs/queue") < 250, "in 8 hours: {}", d.count_asked("vfs/queue"));
    }

    /// An answer that got lost says nothing: rclone may well be at it still.
    #[test]
    fn nothing_is_sent_again_while_it_may_be_on_its_way() {
        let d = Fake::new("lost");
        d.rclone.borrow_mut().slow = 5;
        d.upload("a", "first", day(20), Some(&[]));
        d.before("operations/copyfile", |d| *d.lost.borrow_mut() = vec!["job/status"; 5]);
        d.bring_in();
        assert_eq!((d.sent().len(), d.cloud()), (1, vec!["a=first".into()]));
        // the answer to the upload itself: first rclone has to say that it is stopped
        d.upload("b", "second", day(20), Some(&[]));
        d.lost.replace(vec!["operations/copyfile", "job/stopgroup"]);
        d.before("operations/copyfile", |d| d.lost.borrow_mut().push("job/stopgroup"));
        d.bring_in();
        let calls: Vec<String> =
            d.asked.borrow().iter().map(|(_, call)| call.clone()).filter(|c| c.contains("group") || c.contains("copy")).collect();
        let (stop, send) = ("job/stopgroup ", "operations/copyfile b");
        assert_eq!(calls, [stop, stop, send, stop, stop, send]);
        assert_eq!(d.cloud(), ["a=first", "b=second"]);
    }

    // ---- the uploads that stay with rclone

    /// rclone 1.76.1 shows a file that waited in its cache with the old length once it is up, unless it was opened before.
    #[test]
    fn an_upload_that_stayed_is_opened_before_it_goes_up_and_the_drive_looks_again_after_it() {
        let d = Fake::new("settle");
        let fifo = |name: &str| {
            let path = CString::new(d.folder.join(name).as_os_str().as_bytes()).unwrap();
            // SAFETY: the string ends in NUL
            assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        };
        for name in ["waits", "on its way", "saved now"] {
            fifo(name);
        }
        let (tell, opened) = std::sync::mpsc::channel();
        // (this opens it once somebody opens it to read)
        let program = File::options();
        let path = d.folder.join("waits");
        std::thread::spawn(move || drop((program.clone().write(true).open(path), tell.send(()))));
        // the last one was saved since the drive is on: a program may be about to rename it, and rclone does not stand both at once
        d.stays(&["waits", "gone", "on its way"], &[]);
        d.rclone.borrow_mut().queue.push("saved now".into());
        d.rclone.borrow_mut().uploading = vec!["on its way".into()];
        d.in_cloud("other", "old", day(4));
        d.upload("other", "edit", day(20), Some(&[OLD]));
        d.before("operations/", move |d| {
            opened.recv_timeout(Duration::from_secs(20)).expect("opened before anything else");
            for name in ["on its way", "saved now"] {
                let reader = File::options().write(true).custom_flags(libc::O_NONBLOCK).open(d.folder.join(name));
                assert_eq!(reader.map_err(|e| e.raw_os_error()).err(), Some(Some(libc::ENXIO)), "{name}: that could lose it");
            }
        });
        d.later(30, |d| {
            assert_eq!(d.count_asked("vfs/forget waits"), 0);
            d.rclone.borrow_mut().queue.clear();
        });
        d.bring_in();
        let asked: Vec<String> =
            d.asked.borrow().iter().map(|(_, c)| c.clone()).filter(|c| c.starts_with("vfs/") && c != "vfs/queue ").collect();
        let time = |t: &str| format!("vfs/queue-set-expiry {t}");
        assert_eq!(asked[..4], [time("600"), time("600"), time("5"), time("5")]);
        let told = |name: &str| asked.iter().filter(|c| **c == format!("vfs/forget {name}")).count();
        assert_eq!(["waits", "gone", "on its way", "saved now"].map(told), [1, 1, 1, 0], "{asked:?}");
        assert_eq!(d.cloud(), ["other=edit"]);
    }

    /// A line on which every one of them hangs costs two minutes, not one after the other.
    #[test]
    fn uploads_that_cannot_be_opened_do_not_hold_up_the_rest() {
        let d = Fake::new("hang");
        let names = ["a", "b", "c", "d"];
        let (tell, opened) = std::sync::mpsc::channel();
        for name in names {
            let path = d.folder.join(name);
            let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
            // SAFETY: the string ends in NUL
            assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
            let tell = tell.clone();
            // (this goes on once somebody opens it to read)
            std::thread::spawn(move || drop((File::options().write(true).open(path), tell.send(name))));
        }
        d.stays(&names, &[]);
        d.tick.set(Duration::from_secs(50));
        d.before("operations/stat", |d| d.tick.set(Duration::ZERO));
        d.later(30, move |d| {
            let mut all: Vec<&str> = std::iter::from_fn(|| opened.recv_timeout(Duration::from_millis(500)).ok()).collect();
            all.sort();
            assert_eq!(all, ["a", "b"]);
            // lets the other two go
            for name in ["c", "d"] {
                File::options().read(true).custom_flags(libc::O_NONBLOCK).open(d.folder.join(name)).unwrap();
            }
            d.rclone.borrow_mut().queue.clear();
        });
        d.bring_in();
        assert_eq!(d.count_asked("vfs/queue-set-expiry 5"), 4, "all go up");
    }

    /// No letter waits behind the films.
    #[test]
    fn the_small_ones_of_the_uploads_that_stayed_go_up_first() {
        let d = Fake::new("settle-order");
        for (name, len) in [("film", 5000), ("letter", 5), ("picture", 500)] {
            d.in_cloud(name, &"x".repeat(len), day(4));
        }
        d.stays(&["film", "letter", "picture"], &["x"]);
        for (i, len) in [5000, 5, 500].into_iter().enumerate() {
            d.stay.borrow_mut()[i].over = vec![format!("{len},1970-01-05 00:00:00 +0000 UTC")];
        }
        d.later(30, |d| d.rclone.borrow_mut().queue.clear());
        d.bring_in();
        let names = |time: &str| {
            let all = d.rclone.borrow().expiry.clone();
            all.into_iter().filter(|(_, t)| t == time).map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!((names("600").len(), names("5")), (3, ["letter", "picture", "film"].map(String::from).to_vec()));
    }

    #[test]
    fn an_older_save_goes_in_beside_the_one_that_stayed() {
        let d = Fake::new("both");
        d.upload("a", "of yesterday", day(20), Some(&[]));
        d.unsent("a", "of today", day(21), "");
        assert_eq!(d.park().unwrap(), ["a"]);
        d.rclone.borrow_mut().queue = vec!["a".into()];
        d.later(10, |d| {
            d.in_cloud("a", "of today", day(21));
            d.rclone.borrow_mut().queue.clear();
        });
        assert_eq!(d.bring_in().len(), 1);
        assert_eq!(d.cloud(), ["a (conflict from 1970-01-21 00.00)=of yesterday", "a=of today"]);
    }

    /// A letter that another computer saves while rclone still has the uploads of the last time.
    #[test]
    fn what_another_computer_saves_before_an_upload_that_stayed_goes_up_is_kept_beside_it() {
        for other in [false, true] {
            let name = format!("meantime{other}");
            let d = if other { Fake::other(&name, |_| {}) } else { Fake::new(&name) };
            for name in ["edit", "new", "same"] {
                if name != "new" {
                    d.in_cloud(name, "old", day(4));
                }
                d.unsent(name, "mine", day(20), if name == "new" { "" } else { OLD });
            }
            assert_eq!(d.park().unwrap(), ["edit", "new", "same"]);
            d.rclone.borrow_mut().queue = ["edit", "new", "same"].map(String::from).to_vec();
            for name in ["edit", "new"] {
                d.in_cloud(name, "theirs", day(22));
            }
            // rclone puts them there once they are let go
            d.later(20, |d| {
                let free: Vec<String> = d.rclone.borrow().expiry.iter().filter(|(_, t)| t == "5").map(|(name, _)| name.clone()).collect();
                free.iter().for_each(|name| d.in_cloud(name, "mine", day(20)));
                d.rclone.borrow_mut().queue.retain(|name| !free.contains(name));
            });
            assert_eq!(d.bring_in(), ["2 files got \"conflict\" in the name because the drive already had something else with that name."]);
            let beside = |name: &str| format!("{name} (conflict from 1970-01-23 00.00)=theirs");
            assert_eq!(d.cloud(), [beside("edit"), "edit=mine".into(), beside("new"), "new=mine".into(), "same=mine".into()]);
            assert_eq!(all_in(&d.folder).len(), 5, "the drive shows the copies: {:?}", all_in(&d.folder));
        }
    }

    /// An upload that was let go is asked about once more when rclone could not send it, and waits while nothing else can be done.
    #[test]
    fn an_upload_that_stayed_waits_until_what_is_there_is_safe() {
        let free = |d: &Fake| d.rclone.borrow().expiry.iter().filter(|(_, t)| t == "5").count();
        let d = Fake::new("unsafe");
        d.in_cloud("a", "theirs", day(22));
        d.stays(&["a"], &[OLD]);
        d.rclone.borrow_mut().refuses = Some("quota exceeded");
        d.later(4000, move |d| {
            assert_eq!(free(d), 0, "the only file of the other computer would be gone");
            let held: Vec<u64> = d.asked.borrow().iter().filter(|(_, c)| c == "vfs/queue-set-expiry 600").map(|(at, _)| *at).collect();
            assert!(held.windows(2).all(|t| t[1] - t[0] < 600) && held.last().is_some_and(|at| *at > 3400), "{held:?}");
            d.rclone.borrow_mut().refuses = None;
            d.after("vfs/queue-set-expiry 5", |d| d.rclone.borrow_mut().uploading = vec!["a".into()]);
        });
        // rclone fails to send it, and the other computer saves once more
        d.later(4400, move |d| {
            assert_eq!(free(d), 1);
            // (in the second of the file that is here)
            write_at(&d.root.join("cloud/a"), "theirs again", day(22));
            (d.rclone.borrow_mut().tries, d.rclone.borrow_mut().uploading) = (1, vec![]);
            d.after("vfs/queue-set-expiry 5", |d| d.rclone.borrow_mut().uploading = vec!["a".into()]);
        });
        d.later(4800, move |d| {
            assert_eq!(free(d), 2);
            d.rclone.borrow_mut().queue.clear();
        });
        d.bring_in();
        let beside = "a (conflict from 1970-01-23 00.00)";
        assert_eq!(d.cloud(), [format!("{beside} (2)=theirs again"), format!("{beside}=theirs"), "a=theirs again".into()]);
    }

    /// rclone sends four at a time, and films that were saved since may be before it. Nor does one that was on its way at the start go up
    /// unasked when that fails.
    #[test]
    fn an_upload_that_is_let_go_and_does_not_get_up_is_asked_about_again() {
        for began in [false, true] {
            let d = Fake::new(&format!("behind{began}"));
            d.in_cloud("a", "old", day(4));
            d.stays(&["a"], &[OLD]);
            if began {
                (d.rclone.borrow_mut().uploading, d.rclone.borrow_mut().tries) = (vec!["a".into()], 1);
            }
            d.later(30, |d| {
                write_at(&d.root.join("cloud/a"), "theirs", day(22));
                d.rclone.borrow_mut().uploading.clear();
            });
            // (rclone tries again ten seconds after it failed)
            d.later(38, |d| assert_eq!(d.count_asked("vfs/queue-set-expiry 600"), 1));
            d.later(200, |d| d.rclone.borrow_mut().queue.clear());
            d.bring_in();
            assert_eq!(d.cloud(), ["a (conflict from 1970-01-23 00.00)=theirs", "a=theirs"], "{began}");
        }
    }

    /// Of many big ones the last waits for hours: it is not let go before its turn.
    #[test]
    fn the_uploads_that_stayed_are_let_go_a_few_at_a_time() {
        let d = Fake::new("turns");
        let names: Vec<String> = (0..9).map(|i| format!("{i}")).collect();
        for (i, name) in names.iter().enumerate() {
            write_at(&d.folder.join(name), "", day(4));
            // the first ones are small
            File::options().write(true).open(d.folder.join(name)).unwrap().set_len(if i < 2 { 10 } else { 2 << 20 }).unwrap();
        }
        d.stays(&names.iter().map(String::as_str).collect::<Vec<_>>(), &[]);
        let free = |d: &Fake| d.rclone.borrow().expiry.iter().filter(|(_, t)| t == "5").count();
        d.later(30, move |d| {
            assert_eq!(free(d), 4);
            // (the numbers of the others have to stay)
            d.rclone.borrow_mut().up = vec!["0".into(), "1".into(), "2".into()];
        });
        d.later(60, move |d| {
            assert_eq!(free(d), 7);
            d.rclone.borrow_mut().queue.clear();
        });
        d.bring_in();
    }

    /// An older unit has no control connection.
    #[test]
    fn without_an_answer_of_rclone_nothing_is_touched_and_that_is_told_once() {
        let d = Fake::new("noconnection");
        d.answers.set(false);
        d.upload("Docs/a.txt", "a", day(20), None);
        d.saved("b.txt", "b");
        assert_eq!(d.bring_in(), [format!("2 files couldn't be uploaded yet ({REFUSED}). They're {}", d.kept())]);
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
        let why = "links can't be stored there, still open in an app";
        let told = [
            format!(
                "a.txt is now in the drive. You saved it while the drive was disconnected. 2 files couldn't be uploaded yet ({why}). They're {}",
                d.kept()
            ),
            "film.part is now in the drive. You saved it while the drive was disconnected.".into(),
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
        assert_eq!(d.bring_in(), ["30 files are now in the drive. You saved them while it was disconnected."]);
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
        d.upload("a.txt", "a", day(20), None);
        d.rclone.borrow_mut().slow = 1000;
        d.until.set(Duration::from_secs(600));
        let told = format!("1 file is being uploaded to the drive. Until that's finished, it's kept in {}.", d.place.display());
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
        assert_eq!(d.bring_in(), ["a.txt is now in the drive. You saved it while the drive was disconnected."]);
        // none at all: the next start tells it
        d.desktop.set(false);
        d.saved("b.txt", "b");
        assert!(d.bring_in().is_empty());
        assert_eq!(d.cloud(), ["a.txt=a", "b.txt=b"]);
        d.desktop.set(true);
        assert_eq!(d.bring_in(), ["b.txt is now in the drive. You saved it while the drive was disconnected."]);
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
                fn now(&self) -> Duration {
                    Duration::ZERO
                }
                fn tell(&self, _: &str) -> bool {
                    true
                }
            }
            bring_in(&[place], &[], &Off)
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(!second.is_finished() && a.is_file());
        drop(first);
        second.join().unwrap();
    }

    // ---- other clouds than Proton Drive

    const CONFLICT: &str = "(conflict from 1970-01-21 00.00)";

    #[test]
    fn a_file_is_compared_by_the_kind_of_checksum_that_the_cloud_has() {
        let d = Fake::other("quickxor", |r| r.sums = "quickxor");
        for name in ["edit", "another", "stays"] {
            d.in_cloud(name, "old", day(4));
        }
        let [old, another] = [b"old", b"OLD"].map(|text| format!("{OLD},{}", rclone::sum("quickxor", text)));
        d.unsent("stays", "an edit", day(20), &old);
        d.unsent("another", "an edit", day(20), &another);
        assert_eq!((d.park().unwrap(), d.waits()), (vec!["stays".into()], vec!["another=an edit".into()]));
        d.upload("edit", "an edit", day(20), Some(&[&old]));
        d.saved("new", "new");
        d.bring_in();
        assert_eq!(
            d.cloud(),
            [format!("another {CONFLICT}=an edit"), "another=old".into(), "edit=an edit".into(), "new=new".into(), "stays=old".into()]
        );
        assert!(!d.place.exists() && d.count_asked("operations/hashsumfile") == 0);
    }

    /// Size and time say nothing of what is in it. So the file is read there.
    #[test]
    fn a_cloud_without_checksums_has_to_give_the_file_back() {
        for (name, no_times) in [("crypt", false), ("webdav", true)] {
            let d = Fake::other(name, |r| (r.no_sums, r.no_times) = (true, no_times));
            d.saved("a.txt", "a text");
            d.bring_in();
            assert_eq!((d.cloud(), d.place.exists()), (vec!["a.txt=a text".into()], false), "{name}");
            // what was sent by a run that was cut off is not sent again
            d.saved("a.txt", "a text");
            d.bring_in();
            assert_eq!((d.cloud().len(), d.sent().len(), d.place.exists()), (1, 0, false), "{name}");
            // of the same length and time only
            d.rclone.borrow_mut().swaps = true;
            d.saved("b.txt", "another");
            assert_eq!(d.bring_in(), [d.not_as_sent(1)]);
            assert_eq!(d.waits(), ["b.txt=another"], "{name}");
        }
    }

    /// SharePoint adds something to every Office file it gets. rclone would take the file away again for that, and with it the one that
    /// was there before.
    #[test]
    fn a_file_that_the_cloud_changes_is_there_once_and_waits_here() {
        let d = Fake::other("sharepoint", |r| r.spoils = true);
        d.in_cloud("a.docx", "old", day(4));
        d.upload("a.docx", "my report", day(20), Some(&[OLD]));
        d.saved("b.docx", "new");
        for told in [vec![d.not_as_sent(2)], vec![], vec![]] {
            assert_eq!(d.bring_in(), told);
            assert!(d.clock.get() < Duration::from_secs(10), "it is there, so nobody waits for it: {:?}", d.clock);
            assert_eq!(d.cloud(), ["a.docx=something else", "b.docx=something else"], "no copy more at each start");
            assert_eq!(d.waits(), ["b.docx=new", "a.docx=my report"]);
        }
        assert!(d.sent().is_empty(), "nothing goes up again");
        // a new save is another file
        d.rclone.borrow_mut().spoils = false;
        let b = d.place.join("saved 2026-12-20 10-00-00/b.docx");
        write_at(&b, "changed", day(22));
        d.bring_in();
        assert_eq!(d.waits(), ["a.docx=my report"]);
        assert_eq!(d.cloud(), ["a.docx=something else", "b (conflict from 1970-01-23 00.00).docx=changed", "b.docx=something else"]);
    }

    /// The file that had the name is deleted or renamed in the cloud while the new one goes in beside it.
    #[test]
    fn a_file_that_went_in_beside_another_is_found_when_that_one_is_gone() {
        let d = Fake::other("gone", |r| r.sums = "md5");
        for cut_off in [false, true] {
            d.in_cloud("a.txt", "old", day(21));
            d.saved("a.txt", "new");
            d.after("operations/copyfile", |d| {
                ["cloud/a.txt", "ProtonDrive/a.txt"].iter().for_each(|f| fs::remove_file(d.root.join(f)).unwrap())
            });
            if cut_off {
                d.until.set(Duration::from_millis(1));
            }
            d.bring_in();
            d.until.set(Duration::from_secs(8 * 3600));
            d.bring_in();
            assert_eq!((d.cloud(), d.waits(), d.sent().len()), (vec![format!("a {CONFLICT}.txt=new")], vec![], 0), "{cut_off}");
            fs::remove_file(d.root.join("cloud").join(format!("a {CONFLICT}.txt"))).unwrap();
        }
    }

    /// A film is read there once, however often it is looked for, and so is another one of its length that has its name.
    #[test]
    fn what_was_sent_is_looked_for_only_where_it_went() {
        let d = Fake::other("readonce", |r| (r.no_sums, r.lags) = (true, 2));
        d.in_cloud("film.mkv", "another", day(21));
        d.saved("film.mkv", "my film");
        d.bring_in();
        assert_eq!((d.cloud(), d.waits()), (vec![format!("film {CONFLICT}.mkv=my film"), "film.mkv=another".into()], vec![]));
        assert_eq!(d.count_asked("operations/hashsumfile"), 2, "{:?}", d.asked);
    }

    /// It went in beside, and somebody saves the file that has the name: the copy is there all the same.
    #[test]
    fn what_went_in_beside_is_not_sent_again_when_the_file_of_that_name_is_saved() {
        let d = Fake::other("besidesaved", |r| r.spoils = true);
        d.in_cloud("a.docx", "another", day(21));
        d.saved("a.docx", "mine");
        let there = [format!("a {CONFLICT}.docx=something else"), "a.docx=another".into()];
        assert_eq!((d.bring_in(), d.cloud()), (vec![d.not_as_sent(1)], there.to_vec()));
        d.rclone.borrow_mut().queue = vec!["a.docx".into()];
        d.later(20, |d| d.rclone.borrow_mut().queue.clear());
        for _ in 0..2 {
            d.bring_in();
            assert_eq!((d.sent(), d.cloud(), d.waits()), (vec![], there.to_vec(), vec!["a.docx=mine".into()]));
        }
    }

    /// Some clouds show a file only a while after they took it.
    #[test]
    fn an_upload_that_the_cloud_shows_later_is_waited_for() {
        let d = Fake::other("lags", |r| (r.sums, r.lags) = ("md5", 3));
        (0..200).for_each(|i| _ = d.saved(&format!("{i}.txt"), "text"));
        assert_eq!(d.bring_in(), ["200 files are now in the drive. You saved them while it was disconnected."]);
        assert_eq!((d.waits().len(), d.sent().len()), (0, 200));
        assert!(d.clock.get() < Duration::from_secs(60), "one waits for no other: {:?}", d.clock);
        // a cloud that takes its time to answer: not all of them are opened at once when they are due
        d.tick.set(Duration::from_millis(200));
        (0..60).for_each(|i| _ = d.saved(&format!("slow {i}.txt"), "text"));
        (0..400).for_each(|_| {
            d.before("operations/stat", |d| {
                let open = fs::read_dir("/proc/self/fd").unwrap().filter_map(|f| fs::read_link(f.unwrap().path()).ok());
                assert!(open.filter(|f| f.starts_with(&d.place)).count() <= 3 * TOGETHER);
            })
        });
        d.bring_in();
        assert!(d.waits().is_empty());
        d.tick.take();
        d.before.take();
        // it may show what was replaced for a while, too. `then` happens once the upload is there
        let uploaded = |then: fn(&Fake)| d.before("operations/copyfile", move |d| d.before("operations/stat", then));
        d.in_cloud("edit.txt", "old", day(4));
        d.upload("edit.txt", "edit", day(20), Some(&[OLD]));
        uploaded(|d| {
            let (at, was) = (d.root.join("cloud/edit.txt"), d.root.join("was"));
            fs::rename(&at, &was).unwrap();
            write_at(&at, "old", day(4));
            d.later(20, move |_| fs::rename(was, at).unwrap());
        });
        d.rclone.borrow_mut().lags = 0;
        assert_eq!((d.bring_in().len(), d.waits().len(), d.sent().len()), (0, 0, 1));
        // one that somebody moved there meanwhile is not looked for all day
        d.saved("b.txt", "b");
        uploaded(|d| fs::rename(d.root.join("cloud/b.txt"), d.root.join("cloud/moved.txt")).unwrap());
        assert_eq!(d.bring_in(), [d.not_as_sent(1)]);
        assert_eq!((d.waits(), d.sent().len()), (vec!["b.txt=b".to_string()], 1));
        let looks = d.count_asked("operations/stat");
        assert!(looks < 12 && (SHOWN..SHOWN + LOOK).contains(&d.clock.get()), "{looks} {:?}", d.clock);
        // the next run looks for it as well, and then the person hears of the others
        d.saved("c.txt", "c");
        d.rclone.borrow_mut().refuses = Some("no space left");
        let told = d.bring_in();
        assert!(told.len() == 1 && told[0].contains(REFUSED) && told[0].ends_with(&d.not_as_sent(1)), "{told:?}");
        assert!(d.asked.borrow().iter().all(|(_, call)| call != "operations/copyfile b.txt"));
    }

    /// rclone asks for each file that it uploaded, and there are clouds that do not show it then, or never.
    #[test]
    fn an_upload_that_rclone_does_not_find_afterwards_is_not_sent_again() {
        let d = Fake::other("misses", |r| (r.sums, r.misses, r.lags) = ("md5", true, 2));
        d.saved("a.txt", "a");
        assert_eq!(d.bring_in(), ["a.txt is now in the drive. You saved it while the drive was disconnected."]);
        assert_eq!((d.waits().len(), d.sent().len()), (0, 1));
        d.rclone.borrow_mut().lags = u32::MAX;
        d.saved("b.txt", "b");
        for (told, sent) in [(vec![d.not_as_sent(1)], 1), (vec![], 0)] {
            assert_eq!((d.bring_in(), d.sent().len(), d.waits()), (told, sent, vec!["b.txt=b".to_string()]));
        }
    }

    /// A Mac's own icon of a folder is called "Icon\r". Google Drive finds it only by the name that rclone lists it under.
    #[test]
    fn a_name_with_control_characters_is_given_as_rclone_writes_it() {
        let d = Fake::other("symbols", |r| r.symbols = true);
        d.saved("Icon\r", "an icon");
        d.saved("a\tb.txt", "a");
        d.bring_in();
        assert_eq!((d.cloud(), d.waits()), (vec!["Icon\u{240d}=an icon".into(), "a\u{2409}b.txt=a".into()], vec![]));
        // another computer changed it there: an upload would replace that
        d.unsent("Icon\r", "my icon", day(20), OLD);
        assert_eq!((d.park().unwrap().len(), d.waits()), (0, vec!["Icon\r=my icon".to_string()]));
        // one that a program saves in the drive has the name as it is
        d.rclone.borrow_mut().queue = vec!["a\tb.txt".into()];
        d.upload("a\tb.txt", "an edit", day(20), Some(&["1,1970-01-21 00:00:00 +0000 UTC"]));
        d.later(100, |d| d.rclone.borrow_mut().queue.clear());
        d.bring_in();
        assert!(d.cloud().contains(&"a\u{2409}b.txt=a".into()) && d.cloud().len() == 4, "{:?}", d.cloud());
    }

    /// rclone quotes with the sign ‛, so one that quotes nothing is there twice. The names on the right are what rclone 1.76.1 lists for a
    /// file that was saved in its mount under the one on the left.
    #[test]
    fn a_name_with_the_sign_rclone_quotes_with_is_given_as_rclone_writes_it() {
        for (name, there) in [
            ("‛90s", "‛‛90s"),
            ("‛‛90s", "‛‛90s"),
            ("‛‛‛90s", "‛‛‛‛90s"),
            ("rock ‛n‛", "rock ‛‛n‛‛"),
            ("‛／ ‛␀ ‛␟ ‛␡", "‛／ ‛␀ ‛␟ ‛␡"),
            ("‛␠ ‛＊ ‛．", "‛‛␠ ‛‛＊ ‛‛．"),
            ("‛␁‛r", "‛␁‛‛r"),
            ("‛\t", "‛‛␉"),
        ] {
            assert_eq!(Traits::default().listed(Path::new(name)), Path::new(there));
        }
        // the cloud says that it has nothing of the other name, and an upload would replace what is there
        let d = Fake::other("quotes", |r| r.symbols = true);
        d.in_cloud("‛‛90s.mp3", "theirs", day(10));
        d.saved("‛90s.mp3", "mine");
        d.bring_in();
        assert_eq!((d.cloud(), d.waits()), (vec![format!("‛‛90s {CONFLICT}.mp3=mine"), "‛‛90s.mp3=theirs".into()], vec![]));
    }

    /// Another computer saves it between the look and the upload.
    #[test]
    fn a_new_file_of_another_computer_is_not_replaced() {
        let other = |name, no_times| Fake::other(name, move |r| (r.sums, r.no_sums, r.no_times) = ("md5", no_times, no_times));
        for d in [Fake::new("between"), other("betweenother", false), other("betweennotimes", true)] {
            d.saved("a.txt", "mine");
            d.before("operations/copyfile", |d| write(&d.root.join("cloud/a.txt"), "theirs"));
            d.bring_in();
            assert_eq!(d.cloud(), [format!("a {CONFLICT}.txt=mine"), "a.txt=theirs".into()]);
        }
    }

    /// Without checksums a big file is read back for minutes, and the others wait for that. Another computer saves one of them.
    #[test]
    fn what_the_cloud_said_a_while_ago_is_asked_again_before_a_file_is_replaced() {
        let d = Fake::other("stale", |r| r.no_sums = true);
        d.in_cloud("letter.txt", "old", day(4));
        d.in_cloud("film.mkv", "my film", day(4));
        d.upload("film.mkv", "my film", day(20), Some(&[]));
        d.upload("letter.txt", "my edit", day(20), Some(&[OLD]));
        d.before("operations/hashsumfile", |d| {
            write_at(&d.root.join("cloud/letter.txt"), "theirs", day(22));
            d.clock.set(d.clock.get() + Duration::from_secs(60));
        });
        d.bring_in();
        assert_eq!(d.cloud(), ["film.mkv=my film".into(), format!("letter {CONFLICT}.txt=my edit"), "letter.txt=theirs".into()]);
        assert!(d.waits().is_empty());
    }

    /// Such a cloud cannot say whether its file is still the one that was changed here, or older.
    #[test]
    fn in_a_cloud_that_keeps_no_times_nothing_is_replaced() {
        let d = Fake::other("notimes", |r| (r.no_sums, r.no_times) = (true, true));
        for name in ["edit", "saved by rename", "set aside", "silent"] {
            d.in_cloud(name, "old", day(4));
        }
        d.unsent("edit", "an edit", day(20), "3");
        d.unsent("saved by rename", "my text", day(20), "");
        d.unsent("silent", "my text", day(20), "");
        d.unsent("new", "new", day(20), "");
        d.rclone.borrow_mut().silent = vec!["silent"];
        assert_eq!(d.park().unwrap(), ["new"]);
        d.rclone.borrow_mut().silent.clear();
        d.upload("set aside", "an edit", day(20), Some(&["3", "3,", OLD]));
        d.bring_in();
        let both = |name: &str, text: &str| [format!("{name} {CONFLICT}={text}"), format!("{name}=old")];
        let want = [both("edit", "an edit"), both("saved by rename", "my text"), both("set aside", "an edit"), both("silent", "my text")];
        assert_eq!((d.cloud(), d.place.exists()), (want.concat(), false));
    }

    /// "Notes.txt" and "notes.txt" are one file there, and two in the folder while the drive is off.
    #[test]
    fn where_capitals_do_not_count_no_file_goes_over_one_with_others() {
        let d = Fake::other("capitals", |r| r.fold = true);
        d.saved("Notes.txt", "first");
        d.saved("notes.txt", "second");
        d.saved("New/a.txt", "a");
        d.saved("new/b.txt", "b");
        d.bring_in();
        let mut texts: Vec<String> = d.cloud().iter().map(|f| f.split_once('=').unwrap().1.into()).collect();
        texts.sort();
        assert_eq!((texts.join(" "), d.place.exists()), ("a b first second".into(), false), "{:?}", d.cloud());

        // both may go over the same file, and what the second one was made from is not known
        let d = Fake::other("capitals2", |r| r.fold = true);
        d.in_cloud("Docs/Notes.txt", "old", day(4));
        d.upload("docs/notes.txt", "of Monday", day(20), Some(&[OLD]));
        d.upload("DOCS/Notes.txt", "of Tuesday", day(20), None);
        d.bring_in();
        assert_eq!(d.cloud(), [format!("Docs/Notes {CONFLICT}.txt=of Monday"), "Docs/Notes.txt=of Tuesday".into()]);
        assert_eq!(all_in(&d.folder), d.cloud(), "the drive shows them where it had the folder already");

        // somebody saves it in the drive meanwhile, with other capitals
        let d = Fake::other("capitals3", |r| r.fold = true);
        d.in_cloud("Notes.txt", "old", day(4));
        d.upload("Notes.txt", "an edit", day(20), Some(&[OLD]));
        d.rclone.borrow_mut().queue = vec!["notes.txt".into()];
        d.bring_in();
        assert_eq!(d.cloud(), [format!("Notes {CONFLICT}.txt=an edit"), "Notes.txt=old".into()]);
    }

    #[test]
    fn of_two_uploads_that_are_one_file_there_one_stays_with_rclone() {
        for fold in [false, true] {
            let d = Fake::other(&format!("capitals-park{fold}"), |r| r.fold = fold);
            d.in_cloud("Notes.txt", "old", day(4));
            d.unsent("Notes.txt", "an edit", day(20), OLD);
            d.unsent("notes.txt", "another", day(20), "");
            let (stay, aside) = (d.park().unwrap(), d.waits());
            let want: (&[&str], &[&str]) = if fold { (&["Notes.txt"], &["notes.txt=another"]) } else { (&["Notes.txt", "notes.txt"], &[]) };
            assert_eq!((stay, aside), (want.0.iter().map(|s| s.to_string()).collect(), want.1.iter().map(|s| s.to_string()).collect()));
        }
    }

    /// Google Drive can have two files of one name in a folder, and rclone finds one of them.
    #[test]
    fn of_two_files_of_one_name_the_one_that_is_found_counts() {
        let d = Fake::other("twins", |r| r.twin = Some(("a.txt", "the other one")));
        d.in_cloud("a.txt", "old", day(4));
        d.upload("a.txt", "my edit", day(20), Some(&["13,1970-01-05 00:00:00 +0000 UTC"]));
        for _ in 0..3 {
            d.bring_in();
            assert_eq!((d.cloud(), d.waits()), (vec!["a.txt=my edit".into()], vec!["a.txt=my edit".into()]), "not known to be there");
        }
    }

    /// Google's own documents have no length, and rclone cannot write over them.
    #[test]
    fn a_document_without_a_length_is_not_replaced() {
        let d = Fake::other("document", |r| r.document = "Report.docx");
        d.in_cloud("Report.docx", "a Google document", day(4));
        d.unsent("Report.docx", "my report", day(20), "");
        assert_eq!((d.park().unwrap().len(), d.waits()), (0, vec!["Report.docx=my report".into()]));
        d.upload("Report.docx", "another", day(20), None);
        d.bring_in();
        assert_eq!(d.cloud().len(), 3, "{:?}", d.cloud());
        assert_eq!(read(&d.root.join("cloud/Report.docx")), "a Google document");
    }

    #[test]
    fn a_cloud_that_may_only_be_read_costs_no_file() {
        let d = Fake::other("readonly", |r| r.refuses = Some("403 Forbidden"));
        d.in_cloud("a.txt", "old", day(4));
        d.upload("a.txt", "an edit", day(20), Some(&[OLD]));
        d.saved("b.txt", "new");
        assert_eq!(d.bring_in(), [format!("2 files couldn't be uploaded yet ({REFUSED}). They're {}", d.kept())]);
        assert_eq!((d.cloud(), d.waits()), (vec!["a.txt=old".into()], vec!["b.txt=new".into(), "a.txt=an edit".into()]));
        assert!(d.sent().len() < 50, "in 8 hours: {}", d.sent().len());
    }

    /// Nothing is decided before it is known what the cloud can.
    #[test]
    fn what_a_cloud_can_is_asked_until_there_is_an_answer() {
        let d = Fake::other("learn", |r| (r.down, r.sums) = (Some("no answer"), "md5"));
        d.saved("a.txt", "a");
        d.later(100, |d| d.rclone.borrow_mut().down = None);
        assert_eq!(d.bring_in().pop().as_deref(), Some("a.txt is now in the drive. You saved it while the drive was disconnected."));
        assert!(d.count_asked("operations/fsinfo") < 10 && d.count_asked("operations/stat") > 0);
        d.rclone.borrow_mut().down = Some("no answer");
        d.saved("b.txt", "b");
        d.until.set(Duration::from_secs(1000));
        assert!(d.bring_in().is_empty() && d.count_asked("operations/stat") == 0 && d.waits() == ["b.txt=b"]);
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
        assert_eq!(remove(&a, &seen).unwrap_err().to_string(), "still open in an app");
        drop(program);
        // the same size and time, but another file
        fs::rename(&a.from, d.root.join("first")).unwrap();
        write_at(&a.from, "other", seen.at);
        assert_eq!(remove(&a, &seen).unwrap_err().to_string(), "the file changed in the meantime");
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
        w.saves.push_back(Save { from: base.join("z/two.txt"), base, kind: SAVED, len: 3, at: 0, over: None, sent: None, why: None });
        assert_eq!(open_waiting(&w.saves[0]).unwrap_err().to_string(), "it's a link to somewhere else");
        assert_eq!(all_in(&docs), ["two.txt=a private file of another folder"]);
    }

    /// rclone's record of one file says nothing of another one that somebody put here with the note of it.
    #[test]
    fn a_note_counts_only_for_the_file_it_was_written_for() {
        let d = Fake::new("notes");
        d.in_cloud("a.txt", "old", day(4));
        d.in_cloud("b.txt", "old", day(4));
        // moved in the waiting place, and in the drive's folder while that is off
        let a = d.upload("a.txt", "edit", day(20), Some(&[OLD]));
        fs::rename(&a, a.with_file_name("b.txt")).unwrap();
        fs::create_dir_all(d.place.join("saved 2036-12-20 10-00-00")).unwrap();
        let c = d.upload("c.txt", "edit c", day(20), Some(&[OLD]));
        fs::rename(&c, d.place.join("saved 2036-12-20 10-00-00/a.txt")).unwrap();
        d.bring_in();
        let conflict = "(conflict from 1970-01-21 00.00).txt";
        assert_eq!(d.cloud(), [format!("a {conflict}=edit c"), "a.txt=old".into(), format!("b {conflict}=edit"), "b.txt=old".into()]);
    }

    /// Yggdrasil 1.1 kept uploads in ~/.cache/minos-parked-uploads, also those that lack a part.
    #[test]
    fn what_an_earlier_version_set_aside_is_older_than_all_else() {
        use std::io::{Seek, SeekFrom, Write};
        let d = Fake::new("before");
        let old = d.root.join("minos-parked-uploads");
        fs::create_dir_all(old.join("Docs/empty")).unwrap();
        write(&old.join("Docs/whole.txt"), "whole");
        for name in ["a.txt", "b.txt"] {
            write(&old.join(name), "the save of the first day");
        }
        d.upload("b.txt", "the last save", day(20), Some(&[]));
        for name in ["Docs/part.bin", "film.bin"] {
            write(&old.join(name), "");
            let mut f = File::options().write(true).open(old.join(name)).unwrap();
            f.seek(SeekFrom::Start(1 << 20)).unwrap();
            f.write_all(b"the end").unwrap();
        }
        // saved again since, and set aside before the old ones are moved
        for name in ["a.txt", "film.bin"] {
            d.in_cloud(name, "old", day(4));
            d.upload(name, "the last save", day(20), Some(&[OLD]));
        }
        assert_eq!((move_old(&old, from_ref(&d.place)).unwrap(), old.exists()), (6, false));
        assert_eq!(move_old(&old, from_ref(&d.place)).unwrap(), 0);
        // a program saves the file in the drive: what is said of it then is no word about its parts
        d.rclone.borrow_mut().queue = vec!["Docs/part.bin".into()];
        d.later(9, |d| d.rclone.borrow_mut().queue.clear());
        let told = "2 files got \"conflict\" in the name because the drive already had something else with that name. 2 files couldn't be \
                    uploaded yet (a part is missing). They're ";
        for told in [vec![told.to_string() + &d.kept()], vec![]] {
            assert_eq!(d.bring_in(), told);
            let both =
                |n: &str| [format!("{n} (conflict from 1970-01-21 00.00).txt=the save of the first day"), format!("{n}.txt=the last save")];
            let all = [&["Docs/whole.txt=whole".into()][..], &both("a"), &both("b"), &["film.bin=the last save".into()]].concat();
            assert_eq!(d.cloud(), all);
            assert_eq!(d.waits().len(), 2, "{:?}", d.waits());
        }
        assert!(d.root.join("cloud/Docs/empty").is_dir());
    }

    // ---- what the window shows, and what the person wants

    #[test]
    fn why_a_file_waits_is_noted_on_it_and_what_it_may_replace_stays() {
        let d = Fake::new("why");
        d.in_cloud("a.txt", "old", day(4));
        let (edit, link) = (d.upload("a.txt", "edit", day(20), Some(&[OLD])), d.saved("sub/link", ""));
        fs::remove_file(&link).unwrap();
        let private = d.root.join("private.txt");
        write(&private, "a file of another folder");
        symlink(&private, &link).unwrap();
        fs::create_dir_all(d.place.join("incomplete 2026-12-20 10-00-00")).unwrap();
        write(&d.place.join("incomplete 2026-12-20 10-00-00/part.mp4"), "half");
        d.rclone.borrow_mut().refuses = Some("storage quota exceeded");
        d.until.set(Duration::from_secs(100));
        d.bring_in();
        let all = aside(from_ref(&d.place));
        let of = |name: &str| all.iter().find(|a| a.rel == Path::new(name)).unwrap();
        let why = |text: &str, cloud, last| Some(Why { text: text.into(), cloud, last });
        assert_eq!(of("a.txt").why, why("storage quota exceeded", true, false));
        assert_eq!((&of("part.mp4").why, of("part.mp4").whole), (&why("a part is missing", false, true), false));
        assert!(of("a.txt").whole && all.len() == 3);
        assert_eq!((&of("sub/link").why, of("sub/link").link), (&why("links can't be stored there", false, true), true));
        assert!(note(&private).is_none(), "nothing is written on what a link leads to");
        assert_eq!(note(&edit).unwrap().over, Some(vec![OLD.to_string()]));
        // it still replaces that one and no other
        d.rclone.borrow_mut().refuses = None;
        d.until.set(Duration::from_secs(8 * 3600));
        d.bring_in();
        assert_eq!(d.cloud(), ["a.txt=edit"]);
    }

    /// Retry would do nothing for it, and say that it is sent again.
    #[test]
    fn an_older_save_that_waits_for_the_next_start_is_noted_as_such() {
        let d = Fake::new("stucknoted");
        let old = d.upload("a.txt", "Monday", day(20), None);
        d.upload("a.txt", "Tuesday", day(21), None);
        let _open = File::options().append(true).open(&old).unwrap();
        d.until.set(Duration::from_secs(100));
        d.bring_in();
        let all = aside(from_ref(&d.place));
        assert_eq!(all.iter().map(|a| a.file.clone()).collect::<Vec<_>>(), [old]);
        assert_eq!(all[0].why, Some(Why { text: "still open in an app".into(), cloud: false, last: true }));
    }

    #[test]
    fn a_file_that_the_person_wants_to_be_sent_now_goes_before_the_pause_is_over() {
        let d = Fake::new("now");
        d.upload("big", "a big one", day(20), None);
        d.upload("a", "a", day(20), None);
        d.rclone.borrow_mut().refuses = Some("no such host");
        // by then the pauses are half an hour long
        d.later(9300, |d| {
            d.rclone.borrow_mut().refuses = None;
            d.wanted.replace(vec!["gone".into(), "big".into()]);
        });
        d.bring_in();
        let sent = d.sent();
        let after: Vec<_> = sent.iter().filter(|(at, _)| *at >= 9300).cloned().collect();
        assert_eq!(after.iter().map(|(_, name)| &**name).collect::<Vec<_>>(), ["big", "a"]);
        // (the next try would be at 10890)
        assert!(after[0].0 <= 9300 + ANSWER.as_secs(), "{sent:?}");
        assert_eq!(d.cloud(), ["a=a", "big=a big one"]);
    }

    /// rclone alone would put it over what another computer saved.
    #[test]
    fn of_an_upload_that_stayed_the_cloud_is_asked_first_also_when_the_person_wants_it_now() {
        let d = Fake::new("nowstayed");
        d.in_cloud("a.txt", "old", day(4));
        d.stays(&["a.txt"], &[OLD]);
        d.rclone.borrow_mut().down = Some("no such host");
        d.later(3000, |d| {
            d.rclone.borrow_mut().down = None;
            write_at(&d.root.join("cloud/a.txt"), "another computer", day(22));
            d.asked.take();
            d.wanted.replace(vec!["a.txt".into()]);
        });
        d.later(3060, |d| d.rclone.borrow_mut().queue.clear());
        d.bring_in();
        let asked: Vec<String> = d.asked.borrow().iter().filter(|(at, _)| *at < 3060).map(|(_, c)| c.clone()).collect();
        let at = |call: &str| asked.iter().position(|c| c.starts_with(call)).unwrap_or_else(|| panic!("no {call}: {asked:?}"));
        assert!(at("vfs/queue-set-expiry 600") < at("operations/stat a.txt"), "{asked:?}");
        assert!(at("operations/copyfile a (conflict from") < at("vfs/queue-set-expiry 5"), "{asked:?}");
        assert!(!asked.iter().any(|c| c == "vfs/queue-set-expiry 0"), "{asked:?}");
        assert!(d.cloud().iter().any(|f| f.ends_with("=another computer") && f.contains("conflict")), "{:?}", d.cloud());
    }

    /// Nothing that a person has only once may get lost by it.
    #[test]
    fn a_file_that_is_not_to_be_uploaded_any_more_is_moved_to_the_person() {
        let d = Fake::new("keep");
        let (data, meta, out) = (d.root.join("vfs"), d.root.join("vfsMeta"), d.root.join("not uploaded"));
        let cached = |name: &str| keep_cached(&data, &meta, Path::new(name), from_ref(&out));
        let everything = || (all_in(&data), all_in(&meta), all_in(&d.place), all_in(&out));
        write(&out.join("Docs/a.txt"), "another one");
        d.unsent("Docs/a.txt", "my work", day(20), "");
        assert_eq!(cached("Docs/a.txt").unwrap(), out.join("Docs/a (2).txt"));
        assert_eq!(everything(), (vec![], vec![], vec![], vec!["Docs/a (2).txt=my work".to_string(), "Docs/a.txt=another one".into()]));

        // what is not certain to be a whole file that waits stays as it is
        let record = |name: &str, size: u32, have: u32, dirty: bool| {
            write(&data.join(name), "text");
            let record = format!(r#"{{"Size":{size},"Rs":[{{"Pos":0,"Size":{have}}}],"Fingerprint":"","Dirty":{dirty}}}"#);
            write(&meta.join(name), &record);
        };
        record("a copy", 4, 4, false);
        record("a part", 4, 2, true);
        record("cut off", 9, 4, true);
        write(&data.join("no record"), "text");
        let before = everything();
        for name in ["a copy", "a part", "cut off", "no record", "nothing"] {
            assert!(cached(name).is_err(), "{name}");
            assert_eq!(everything(), before, "{name}");
        }
        record("fine", 4, 4, true);
        assert!(keep_cached(&data, &meta, Path::new("fine"), &[]).is_err(), "there is no folder on its disk");
        assert!(data.join("fine").exists() && meta.join("fine").exists());

        let (file, other) = (d.upload("Docs/b.txt", "b", day(20), None), d.upload("c.txt", "c", day(20), None));
        let aside = |file: &Path| keep_aside(from_ref(&d.place), file, from_ref(&out));
        write(&d.place.join("incomplete 2026-12-20 10-00-00/part.mp4"), "half");
        let before = everything();
        for no in [d.place.join("incomplete 2026-12-20 10-00-00/part.mp4"), data.join("fine"), d.place.join("nothing")] {
            assert!(aside(&no).is_err(), "{}", no.display());
            assert_eq!(everything(), before);
        }
        assert_eq!(aside(&file).unwrap(), out.join("Docs/b.txt"));
        assert!(!file.parent().unwrap().exists() && other.exists() && read(&out.join("Docs/b.txt")) == "b");
    }

    /// It was on its way when the person stopped it: the cloud has it then, and this computer too.
    #[test]
    fn a_file_that_is_taken_out_while_it_is_sent_is_not_lost() {
        let d = Fake::new("keepsent");
        let file = d.upload("a.txt", "my work", day(20), None);
        let out = d.root.join("not uploaded");
        d.after("operations/copyfile", move |d| _ = keep_aside(from_ref(&d.place), &file, &[d.root.join("not uploaded")]).unwrap());
        assert!(d.bring_in().is_empty());
        assert_eq!((d.cloud(), all_in(&out), d.waits()), (vec!["a.txt=my work".into()], vec!["a.txt=my work".into()], vec![]));
    }

    #[test]
    fn what_is_set_aside_is_counted_once() {
        let d = Fake::new("count");
        let count = || waiting_names(from_ref(&d.place)).len();
        assert_eq!(count(), 0);
        d.saved("Docs/b.txt", "b");
        write(&d.place.join(TALLY), "{}");
        assert_eq!(count(), 1, "not the note of what is to be told");
        // set aside twice, it is one file still
        write(&d.place.join("uploads 2026-12-19 10-00-00/Docs/b.txt"), "an older one");
        assert_eq!(count(), 1);
        let waits = |rel: &str| waits(from_ref(&d.place), Path::new(rel));
        assert!(waits("Docs/b.txt") && waits("Docs") && !waits("Docs/a.txt") && !waits("Empty"));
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
            ("1955-05-30T13:00:05.5+01:00", "1955-05-30 12:00:05"),
        ] {
            assert_eq!(read_date(text).map(date).as_deref(), Some(want), "{text}");
        }
        assert_eq!(["", "2026-12-08", "2026-12-08T14:21:05+0"].map(read_date), [None; 3]);
        let there = There { len: 12, at: 0, sum: Some("ab".into()) };
        assert!([there.name().as_str(), "12,1970-01-01 00:00:00.5 +0000 UTC,cd1", "12,1970-01-01 00:00:00"].iter().all(|n| there.is(n)));
        assert!(!["", "12", "12,1970-01-01 00:00:00,cd", "12,1970-01-01 00:00:01", "1,1970-01-01 00:00:00"].iter().any(|n| there.is(n)));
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
