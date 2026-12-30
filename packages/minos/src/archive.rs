//! Archives through 7-Zip: browse ZIP / 7z / RAR / TAR / ISO and more like folders, extract,
//! and create. One external tool (`7zz` or `7z`) handles every format, instead of a Rust crate
//! per format; 7-Zip reads RAR but cannot create it.
//!
//! An archive is addressed by a plain path: `/home/me/photos.zip/2024/july` means the folder
//! `2024/july` inside the file `/home/me/photos.zip`. [`split`] tells the two parts apart, so the
//! rest of the app (history, breadcrumbs, tabs) needs no special case.
//!
//! Everything runs 7-Zip with an argument list (never through a shell), puts `--` before names so
//! a file called `-x` cannot become an option, and extracts only into folders we choose.
//!
//! Extract goes through Heimdall's file guard (`heimdall-fileguard extract`) for the formats it unpacks itself (ZIP and
//! tar, plain or compressed): it runs sandboxed, counts what it really unpacks against bomb limits, cleans names and has
//! each file checked (ClamAV included), and on a refusal keeps nothing. It unpacks into a new folder only, so the result
//! is unpacked into a hidden folder inside the destination and then moved into place, a name that is taken getting
//! "name (2)" as 7-Zip's own renaming did. 7z, RAR and the rest still go to 7-Zip, as when the file guard is not installed.
//! Which of the two it is goes by the name and by what 7-Zip takes the file for ([`Listing`]): either is enough for the guard.
//! What is pasted or opened (opening.rs) out of an archive goes the same way (YGG-527): of one file the guard unpacks only that
//! one (`--file`, HEI-118), of several items the whole archive, once, because its virus scanner alone takes seconds to start.
//!
//! A compressed tar is shown as what is in the tar (YGG-576): one 7-Zip unpacks it into a pipe and another reads the list from that. An
//! RPM package or a .deb shows the archives it is made of, which are opened once they are taken out.
//!
//! Three answers of the guard are kept apart: a refusal (a verdict on the archive, see [`Refusal`]), a failure to do the work
//! (a full disk: no verdict, only an error), and files it unpacked that the virus scanner did not check in full (a note).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::fileops::{self, Progress};
use crate::flush::Drive;
use crate::hidden::{self, Draft};
use crate::listing::Entry;

/// Extensions treated as archives. Office files (docx, xlsx) are zip inside but are documents to
/// their users, so they are not listed.
pub const EXTENSIONS: &[&str] = &[
    "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "tzst", "lzma", "iso", "cab", "arj", "lzh", "wim", "cpio",
    "rpm", "deb", "jar", "apk", "z", "cbz", "cbr",
];

pub fn is_archive_name(p: &Path) -> bool {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
}

/// What the listings found at paths named like an archive. The window asks with every step inside an archive and must not wait for
/// a slow drive each time (YGG-378), so for a drive that may stall it is whether a file was there (`x.zip` can be a folder too). Any
/// other drive is asked each time, and here is only that it can be: what was there once may be something else by now.
static LOOKED: Mutex<BTreeMap<PathBuf, Option<bool>>> = Mutex::new(BTreeMap::new());

/// Where nothing is (`file` is None), nothing is remembered.
fn remember(a: &Path, file: Option<bool>, slow: bool) {
    let Ok(mut looked) = LOOKED.lock() else { return };
    match file {
        Some(file) => looked.insert(a.to_path_buf(), slow.then_some(file)),
        None => looked.remove(a),
    };
}

/// `split` by what the drive says now, for the thread that lists a folder.
pub fn split_anew(path: &Path) -> Option<(PathBuf, String)> {
    split_by(path, |a| {
        let file = std::fs::metadata(a).ok().map(|m| m.is_file());
        remember(a, file, crate::places::may_stall(a));
        file == Some(true)
    })
}

/// What the listing of a folder says of the archives, and of the folders named like one, in it. `slow`: its drive may stall.
pub fn note_listed(listed: &[Entry], slow: bool) {
    for e in listed.iter().filter(|e| slow && is_archive_name(&e.path)) {
        remember(&e.path, Some(!e.is_dir), true);
    }
}

/// `(archive file, folder inside it)` when `path` is inside an archive; `inner` is "" for the top. Of a slow drive that has not
/// said yet, the name has to do.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    let known = |a: &Path| LOOKED.lock().ok().and_then(|l| l.get(a).copied());
    split_by(path, |a| match known(a) {
        Some(Some(file)) => file,
        Some(None) => a.is_file(),
        None => crate::places::may_stall(a) || a.is_file(),
    })
}

fn split_by(path: &Path, is_file: impl Fn(&Path) -> bool) -> Option<(PathBuf, String)> {
    let archive = path.ancestors().find(|a| is_archive_name(a) && is_file(a))?;
    let inner = path.strip_prefix(archive).ok()?.components().filter_map(|c| match c {
        Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
        _ => None,
    });
    Some((archive.to_path_buf(), inner.collect::<Vec<_>>().join("/")))
}

/// Whether `path` is an item *inside* an archive (which is read-only here), as opposed to the archive file itself, which is an
/// ordinary file to move, copy, rename or delete. (`split` answers Some for the archive file too, with "" inside: that is the
/// archive's top when browsing it.) 2026-11-08: zip files could not be moved, cut, renamed or deleted for want of this.
pub fn inside(path: &Path) -> bool {
    item(path).is_some()
}

/// `(archive file, path in it)` of an item inside an archive. Only the folder it is in is asked about, so an item that is itself
/// named like an archive makes no drive answer.
pub fn item(path: &Path) -> Option<(PathBuf, String)> {
    let (archive, dir) = split(path.parent()?)?;
    let name = path.file_name()?.to_string_lossy();
    Some((archive, if dir.is_empty() { name.into_owned() } else { format!("{dir}/{name}") }))
}

/// Whether the file `path` is an archive to go into, by its name. (One inside another archive is a file to open.)
pub fn opens(path: &Path) -> bool {
    is_archive_name(path) && !inside(path)
}

/// The 7-Zip executable, if one is installed (`MINOS_7Z` names another, for tests).
pub fn find_7z() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MINOS_7Z") {
        return Some(PathBuf::from(p));
    }
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let names: &[&str] = if cfg!(windows) { &["7zz.exe", "7z.exe", "7za.exe"] } else { &["7zz", "7z", "7za", "7zr"] };
            let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
            if cfg!(windows) {
                dirs.push(PathBuf::from(r"C:\Program Files\7-Zip"));
                dirs.push(PathBuf::from(r"C:\Program Files (x86)\7-Zip"));
            }
            dirs.iter().flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| p.is_file())
        })
        .clone()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArcEntry {
    /// Slash-separated path inside the archive.
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub encrypted: bool,
    pub modified: Option<SystemTime>,
}

fn civil_to_epoch(y: i64, m: i64, d: i64, hh: i64, mm: i64, ss: i64) -> i64 {
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146_097 + doe - 719_468) * 86_400 + hh * 3600 + mm * 60 + ss
}

/// "2026-10-10 13:21:59.7960023" -> time. 7-Zip writes the time of this computer's zone, EAST seconds east of UTC, with what that is now
/// for a day in the other half of the year too, and sets the files it takes out by the same: so the list says what they get.
fn parse_time(s: &str, east: i64) -> Option<SystemTime> {
    let s = s.trim();
    let (date, time) = s.split_once(' ')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
    let t = time.split('.').next()?;
    let mut tp = t.split(':').map(|x| x.parse::<i64>().ok());
    let (h, mi, se) = (tp.next()??, tp.next()??, tp.next()??);
    let e = civil_to_epoch(y, mo, da, h, mi, se) - east;
    (e >= 0).then(|| UNIX_EPOCH + Duration::from_secs(e as u64))
}

/// Parse `7z l -slt -ba` output: blocks of `Key = Value` lines separated by blank lines.
pub fn parse_listing(text: &str) -> Vec<ArcEntry> {
    let mut out = Vec::new();
    let mut cur: BTreeMap<&str, &str> = BTreeMap::new();
    let east = crate::grouping::utc_offset();
    let flush = |cur: &mut BTreeMap<&str, &str>, out: &mut Vec<ArcEntry>| {
        if let Some(p) = cur.get("Path") {
            // a tar made of "./a" lists it so: without the "." there is no folder "." to go into, only a
            let path = p.replace('\\', "/").split('/').filter(|c| !matches!(*c, "" | ".")).collect::<Vec<_>>().join("/");
            if !path.is_empty() {
                let is_dir = cur.get("Folder") == Some(&"+") || cur.get("Attributes").is_some_and(|a| a.starts_with('D'));
                out.push(ArcEntry {
                    path,
                    size: cur.get("Size").and_then(|s| s.parse().ok()).unwrap_or(0),
                    is_dir,
                    encrypted: cur.get("Encrypted") == Some(&"+"),
                    modified: cur.get("Modified").and_then(|m| parse_time(m, east)),
                });
            }
        }
        cur.clear();
    };
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            flush(&mut cur, &mut out);
        } else if let Some((k, v)) = line.split_once(" = ") {
            // a name may begin or end with a space
            cur.insert(k.trim(), v);
        } else if let Some(k) = line.strip_suffix(" =") {
            cur.insert(k.trim(), "");
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// An archive as 7-Zip sees it.
#[derive(Clone, Default, Debug)]
pub(crate) struct Listing {
    /// What it takes the file for ("zip", "Rar5"), and so what it would unpack. The file's first bytes do not say that: it finds a ZIP
    /// under any name, also behind bytes of something else.
    pub(crate) kind: String,
    pub(crate) entries: Vec<ArcEntry>,
    /// Of an archive that is one compressed file: what that is called here.
    single: Option<String>,
    /// Of a compressed tar: `entries` are the tar's own, which take unpacking all of it to read. Otherwise it is a `single`.
    looked_in: bool,
}

impl Listing {
    /// A kind that the file guard unpacks: ZIP, tar, and tar or a single file compressed with gzip, xz, zstd or bzip2.
    fn guarded(&self) -> bool {
        matches!(self.kind.as_str(), "zip" | "tar" | "gzip" | "xz" | "zstd" | "bzip2")
    }

    /// A tar or a single file compressed as one stream. 7-Zip lists such an archive as the one file inside the stream (`x.tar`), and
    /// the size of a gzip one from its last four bytes: neither the file count nor the total of the listing says what unpacking will
    /// give, so both are unknown (of a tar that was `looked_in` they are known).
    pub(crate) fn stream(&self) -> bool {
        self.single.is_some()
    }

    /// A compressed tar that nobody has looked into.
    fn tar_unread(&self) -> bool {
        self.single.as_ref().is_some_and(|s| s.to_ascii_lowercase().ends_with(".tar"))
    }
}

/// The kinds 7-Zip has for one compressed file.
fn is_stream(kind: &str) -> bool {
    matches!(kind, "gzip" | "xz" | "zstd" | "bzip2" | "lzma" | "lzma86" | "Z")
}

/// The immediate children of `inner` (a folder inside the archive) as listing entries. Folders that
/// exist only implicitly (a file at `a/b/c.txt` with no `a` entry) are shown too.
pub fn children(archive: &Path, entries: &[ArcEntry], inner: &str) -> Vec<Entry> {
    let prefix = if inner.is_empty() { String::new() } else { format!("{}/", inner.trim_matches('/')) };
    let mut seen: BTreeMap<String, Entry> = BTreeMap::new();
    for e in entries {
        let Some(rest) = e.path.strip_prefix(&prefix) else { continue };
        if rest.is_empty() {
            continue;
        }
        let (name, nested) = match rest.split_once('/') {
            Some((first, _)) => (first.to_string(), true),
            None => (rest.to_string(), false),
        };
        let is_dir = nested || e.is_dir;
        let virt = archive.join(format!("{prefix}{name}"));
        let slot = seen.entry(name.clone()).or_insert_with(|| Entry {
            hidden: name.starts_with('.'),
            name,
            path: virt,
            is_dir,
            size: 0,
            modified: None,
            created: None,
            usage: None,
            tags: vec![],
        });
        if !nested && !e.is_dir {
            slot.size = e.size;
            slot.modified = e.modified;
        } else if !nested {
            slot.modified = e.modified;
        }
        slot.is_dir |= is_dir;
    }
    seen.into_values().collect()
}

/// The distinct first path components of every entry: what extracting would put in the target folder.
pub fn top_level_names(entries: &[ArcEntry]) -> BTreeSet<String> {
    entries.iter().filter_map(|e| e.path.split('/').next()).filter(|s| !s.is_empty()).map(String::from).collect()
}

fn command(args: Vec<std::ffi::OsString>, cwd: Option<&Path>) -> Result<Command, String> {
    let exe = find_7z().ok_or("7-Zip is not installed (Arch: pacman -S 7zip)")?;
    let mut c = Command::new(exe);
    c.args(args);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    Ok(c)
}

const NEEDS_PASSWORD: &str = "This archive needs a password (not supported yet)";

/// What to tell the user when 7-Zip failed, from what it printed.
fn failure(text: &str, err: &str) -> String {
    let all = format!("{text}\n{err}");
    if all.contains("Wrong password") || all.contains("Enter password") {
        return NEEDS_PASSWORD.into();
    }
    all.lines().find(|l| l.contains("ERROR") || l.contains("Error")).unwrap_or("7-Zip failed").trim().to_string()
}

/// The percentage in 7-Zip's progress output (`-bsp1`): one line it keeps rewriting with backspaces and carriage
/// returns, " 26% 3 + folder/file". Each new value is passed on once.
#[derive(Default)]
struct Percent {
    /// The piece the last read ended in.
    tail: Vec<u8>,
    last: Option<u8>,
}

impl Percent {
    fn feed(&mut self, chunk: &[u8], on: &mut dyn FnMut(u8)) {
        for &b in chunk {
            if matches!(b, 0x08 | b'\r' | b'\n') {
                self.tail.clear();
            } else {
                self.tail.push(b);
                if b == b'%' {
                    self.take(on);
                }
            }
        }
    }

    /// The piece so far is spaces, digits and the sign just read: a percentage (a "%" later in the piece is a file name).
    fn take(&mut self, on: &mut dyn FnMut(u8)) {
        let digits = &self.tail[..self.tail.len() - 1];
        let Some(n) = std::str::from_utf8(digits).ok().and_then(|t| t.trim_start().parse::<u8>().ok()) else { return };
        if n <= 100 && self.last != Some(n) {
            self.last = Some(n);
            on(n);
        }
    }
}

/// Runs 7-Zip for a long job: `on` hears the percentage while it works, and 100 when it finished well.
fn run_watched(mut args: Vec<std::ffi::OsString>, cwd: Option<&Path>, on: &mut dyn FnMut(u8)) -> Result<(), String> {
    use std::io::Read;
    args.insert(1, os("-bsp1"));
    let mut c = command(args, cwd)?;
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    // 7-Zip then takes away the archive it has not finished
    die_with_parent(&mut c, libc::SIGTERM);
    let mut child = c.spawn().map_err(|e| format!("cannot run 7-Zip: {e}"))?;
    let (mut out, mut err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    // its errors are read beside its output, so a full pipe never stalls it
    let errs = std::thread::spawn(move || {
        let mut t = String::new();
        let _ = err.read_to_string(&mut t);
        t
    });
    let (mut text, mut percent, mut buf) = (Vec::new(), Percent::default(), [0u8; 4096]);
    while let Ok(n) = out.read(&mut buf) {
        if n == 0 {
            break;
        }
        text.extend_from_slice(&buf[..n]);
        percent.feed(&buf[..n], on);
    }
    let status = child.wait().map_err(|e| format!("cannot run 7-Zip: {e}"))?;
    let err = errs.join().unwrap_or_default();
    if !status.success() {
        return Err(failure(&String::from_utf8_lossy(&text), &err));
    }
    if percent.last != Some(100) {
        on(100);
    }
    Ok(())
}

fn os(s: &str) -> std::ffi::OsString {
    s.into()
}

/// What is in an archive. The last one is remembered, so moving around inside it does not re-run 7-Zip every
/// click. Keyed by path, modification time and size, so a changed archive is re-read.
pub fn list_cached(archive: &Path) -> Result<Vec<ArcEntry>, String> {
    list_until(archive, &Progress::default())
}

/// `list_cached`, given up (as [`STOPPED`]) when `prog.cancel` is set.
pub fn list_until(archive: &Path, prog: &Progress) -> Result<Vec<ArcEntry>, String> {
    listing(archive, true, prog).map(|l| l.entries)
}

/// Whether listing `archive` means unpacking a lot: a compressed tar is read to its end for that.
pub fn long_to_list(archive: &Path) -> bool {
    const LOT: u64 = 64 << 20;
    let name = single_name(archive).to_ascii_lowercase();
    name.ends_with(".tar") && std::fs::metadata(archive).is_ok_and(|m| m.len() > LOT)
}

/// `list_until`, with what 7-Zip takes the archive for. `look_in`: a compressed tar is listed by what is in the tar.
pub(crate) fn listing(archive: &Path, look_in: bool, prog: &Progress) -> Result<Listing, String> {
    // the archive, its modification time and size, and what it holds
    type Listed = (PathBuf, Option<SystemTime>, u64, Listing);
    static CACHE: Mutex<Option<Listed>> = Mutex::new(None);
    let meta = std::fs::metadata(archive).ok();
    let key = (archive.to_path_buf(), meta.as_ref().and_then(|m| m.modified().ok()), meta.map(|m| m.len()).unwrap_or(0));
    if let Ok(g) = CACHE.lock() {
        if let Some((p, m, l, v)) = g.as_ref() {
            if (p, m, l) == (&key.0, &key.1, &key.2) && !(look_in && v.tar_unread() && !v.looked_in) {
                return Ok(v.clone());
            }
        }
    }
    let mut v = list(archive, prog)?;
    if look_in && v.tar_unread() {
        // (it may be no tar, whatever its name says: then it stays the one file)
        if let Some(entries) = list_tar(archive, prog)? {
            (v.entries, v.single) = (entries, None);
        }
        v.looked_in = true;
    }
    if let Ok(mut g) = CACHE.lock() {
        *g = Some((key.0, key.1, key.2, v.clone()));
    }
    Ok(v)
}

fn list(archive: &Path, prog: &Progress) -> Result<Listing, String> {
    // -spd: a "*" in the archive's name is a star, and does not stand for the ones beside it
    let args = vec![os("l"), os("-slt"), os("-spd"), os("-sccUTF-8"), os("--"), archive.into()];
    let ran = run_counting(command(args, None)?, "7-Zip", None, prog)?;
    if !ran.ok {
        return Err(failure(&ran.out, &ran.err));
    }
    // it tells about the archive first, and its comment can hold any lines: the first "Type" and the last line of dashes are 7-Zip's
    let (about, items) = ran.out.rsplit_once("\n----------\n").unwrap_or(("", &ran.out));
    let kind = about.lines().find_map(|l| l.strip_prefix("Type = ")).unwrap_or_default().to_string();
    // 7-Zip says the name the header of a .gz stores, and none for the other kinds
    let single = match kind.as_str() {
        k if is_stream(k) => Some(single_name(archive)),
        // the files of an RPM package are one compressed cpio archive, which 7-Zip has opened as well
        "Rpm" => {
            let last = |what| about.lines().rev().find_map(|l| l.strip_prefix(what));
            let payload = last("Path = ").filter(|p| *p != archive.to_string_lossy() && safe_inner(p) && !p.contains(['/', '\\']));
            last("Type = ").filter(|t| is_stream(t)).and(payload).map(|p| single_name(Path::new(p)))
        }
        _ => None,
    };
    let mut l = Listing { kind, entries: parse_listing(items), single, looked_in: false };
    if let Some(path) = l.single.clone() {
        let size = items.lines().find_map(|l| l.strip_prefix("Size = ")?.parse().ok()).unwrap_or(0);
        let modified = l.entries.first().and_then(|e| e.modified);
        l.entries = vec![ArcEntry { path, size, is_dir: false, encrypted: false, modified }];
    }
    Ok(l)
}

/// 7-Zip writing the file in a `Listing::stream` to its standard output.
fn unpacked_to_pipe(archive: &Path) -> Result<Command, String> {
    command(vec![os("x"), os("-so"), os("-spd"), os("--"), archive.into()], None)
}

/// What is in the tar in a compressed one; None when that is no tar, or an empty one. One 7-Zip unpacks it and another reads the
/// list from that, so nothing is written anywhere.
fn list_tar(archive: &Path, prog: &Progress) -> Result<Option<Vec<ArcEntry>>, String> {
    let read = command(vec![os("l"), os("-slt"), os("-sccUTF-8"), os("-si"), os("-ttar")], None)?;
    let ran = run_fed(Some(unpacked_to_pipe(archive)?), read, "7-Zip", None, prog)?;
    if ran.fed_badly {
        return Err(failure("", &ran.err));
    }
    let entries = ran.out.rsplit_once("\n----------\n").map(|(_, items)| parse_listing(items));
    Ok(entries.filter(|e| ran.ok && !e.is_empty()))
}

/// A name inside an archive is safe to extract by itself if it is relative and has no `..`.
pub fn safe_inner(inner: &str) -> bool {
    !inner.is_empty()
        && !inner.starts_with('/')
        && !inner.starts_with('\\')
        && !inner.split(['/', '\\']).any(|c| c == ".." || c.contains(':'))
}

fn out_dir(dest: &Path) -> std::ffi::OsString {
    let mut s = std::ffi::OsString::from("-o");
    s.push(dest.as_os_str());
    s
}

/// Heimdall's file guard: `heimdall-fileguard` on PATH (`MINOS_FILEGUARD` names another, for tests).
pub fn fileguard() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MINOS_FILEGUARD") {
        return Some(PathBuf::from(p));
    }
    std::env::var_os("PATH")?.to_str()?.split(':').map(|d| Path::new(d).join("heimdall-fileguard")).find(|p| p.is_file())
}

/// A name that stands for a format the file guard unpacks itself: ZIP (which .jar, .apk and .cbz files are too), tar, and tar or a
/// single file compressed with gzip, xz, zstd or bzip2.
pub fn guarded_format(p: &Path) -> bool {
    let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let endings = [".zip", ".jar", ".apk", ".cbz", ".tar", ".tgz", ".txz", ".tzst", ".tbz2", ".gz", ".xz", ".zst", ".bz2"];
    endings.iter().any(|e| n.ends_with(e))
}

/// Whether Heimdall is sure to check what comes out of `archive`, by its name alone (see `take_out`).
pub fn checked(archive: &Path) -> bool {
    guarded_format(archive) && fileguard().is_some()
}

/// The name of the one file in a `Listing::stream`, by the archive's own as the file guard gives it: `notes.txt` for notes.txt.gz,
/// `pack.tar` for pack.tgz. The guard checks the file under this name (a program that is called a .pdf is refused), so it gets no
/// other one afterwards.
fn single_name(archive: &Path) -> String {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ending) = name.rsplit_once('.').unwrap_or((&name, ""));
    match ending.to_ascii_lowercase().as_str() {
        _ if stem.is_empty() => format!("{name}.out"),
        "tgz" | "txz" | "tbz2" | "tzst" => format!("{stem}.tar"),
        "gz" | "xz" | "zst" | "bz2" | "lzma" | "z" => stem.to_string(),
        _ => format!("{name}.out"),
    }
}

/// What the tool printed, whether it ended well, and its exit code (None when a signal ended it).
struct Ran {
    ok: bool,
    code: Option<i32>,
    out: String,
    err: String,
    /// The program that wrote what this one reads failed (`run_fed`): `err` is what that one said.
    fed_badly: bool,
}

/// Stops the program and everything it started (it runs as the leader of its own process group).
fn kill_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    // SAFETY: kill(2) with the negated id of the group the child leads; it touches no memory.
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = child.kill();
    let _ = child.wait();
}

/// The bytes and files under `dir` (links are not followed). Run by the worker, never by the window.
fn tree_size(dir: &Path) -> (u64, u64) {
    let (mut bytes, mut files) = (0u64, 0u64);
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                todo.push(e.path());
            } else {
                bytes += m.len();
                files += 1;
            }
        }
    }
    (bytes, files)
}

/// Runs `c` (`what` names it in errors) and, while it works, writes how much has come out into `watched` to `prog` about
/// twice a second (a big tree is measured less often: never more than a quarter of the time is spent measuring). Cancel
/// kills it and everything it started; the error is then [`STOPPED`].
fn run_counting(c: Command, what: &str, watched: Option<&Path>, prog: &Progress) -> Result<Ran, String> {
    run_fed(None, c, what, watched, prog)
}

/// `run_counting` of a program that reads what `feeder` writes to its standard output.
fn run_fed(feeder: Option<Command>, c: Command, what: &str, watched: Option<&Path>, prog: &Progress) -> Result<Ran, String> {
    use std::io::Read;
    use std::process::Stdio;
    let start = |mut c: Command, input: Stdio| {
        c.stdin(input).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        die_with_parent(&mut c, libc::SIGKILL);
        c.spawn().map_err(|e| format!("cannot run {what}: {e}"))
    };
    // both pipes are read beside the wait, so a full pipe never stalls it
    let read = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let mut feeder = feeder.map(|f| start(f, Stdio::null())).transpose()?;
    // (the end of the pipe goes to the program alone: when that is gone, the feeder has nobody to write to and ends)
    let input = feeder.as_mut().and_then(|f| f.stdout.take()).map_or_else(Stdio::null, Stdio::from);
    let fed_err = feeder.as_mut().and_then(|f| f.stderr.take()).map(|e| read(Box::new(e)));
    let mut child = match start(c, input) {
        Ok(child) => child,
        Err(e) => {
            feeder.iter_mut().for_each(kill_group);
            return Err(e);
        }
    };
    let (out, err) = (read(Box::new(child.stdout.take().expect("piped"))), read(Box::new(child.stderr.take().expect("piped"))));
    let mut next = Instant::now() + Duration::from_millis(500);
    // looked at often at first, so a small file is not kept waiting
    let mut nap = Duration::from_millis(2);
    let status = loop {
        if prog.cancel.load(Relaxed) {
            kill_group(&mut child);
            feeder.iter_mut().for_each(kill_group);
            return Err(STOPPED.into());
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(format!("cannot run {what}: {e}")),
        }
        if let Some(watched) = watched.filter(|_| Instant::now() >= next) {
            let took = Instant::now();
            let (bytes, files) = tree_size(watched);
            prog.done_bytes.store(bytes, Relaxed);
            prog.done_files.store(files, Relaxed);
            next = Instant::now() + Duration::from_millis(500).max(took.elapsed() * 4);
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(50));
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    // a signal ended it when nobody read on, which is no failure of its own
    let fed_badly = feeder.is_some_and(|mut f| f.wait().is_ok_and(|s| s.code().is_some_and(|c| c != 0)));
    let err = if fed_badly { fed_err.and_then(|e| e.join().ok()).unwrap_or_default() } else { err };
    Ok(Ran { ok: status.success() && !fed_badly, code: status.code(), out, err, fed_badly })
}

/// The program `c` starts gets `signal` when the thread that starts it ends: when Minos is killed or quits mid-extraction, the
/// tool does not go on unpacking alone in its own process group (it would never be asked to stop). It refuses to start
/// when Minos is already gone.
fn die_with_parent(c: &mut Command, signal: libc::c_int) {
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: prctl and getppid only, in the child between fork and exec (async-signal-safe)
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(c, move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, signal as libc::c_ulong) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (c, signal);
}

/// Why Heimdall's file guard refused an archive, from the fields of its `--json` document (HEI-99), for a window to explain
/// and, for a limit that another run may pass, to offer Allow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// `bomb`, `escape`, `trick`, `scan` or `other` (never `write`: that is no refusal, see `guard_extract`).
    pub kind: String,
    /// For a bomb that is a limit: `size` (the archive in all), `file-size` (one file in it), `ratio` or `entries`.
    pub limit: Option<String>,
    /// What had been counted when the limit was crossed (bytes, times the packed size, or files; not the final size: the
    /// guard stops there) and what the limit allowed.
    pub value: u64,
    pub max: u64,
    /// Another run with `--allow-large` might pass this limit.
    pub allowable: bool,
    /// The guard's own words.
    pub why: String,
    /// What the whole archive unpacks to by Minos's own reading of its listing, when that can be trusted (not for a
    /// compressed tar, see `Listing::stream`), for the size to show.
    pub listed: Option<u64>,
}

/// A size in 1024-based units, labelled so: "512 MiB", "7.2 GiB", "900 KiB", "12 bytes".
pub fn binary_size(b: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KiB", "MiB", "GiB", "TiB"];
    let (mut v, mut u) = (b as f64, 0);
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        return format!("{b} bytes");
    }
    let n = format!("{v:.1}");
    format!("{} {}", n.strip_suffix(".0").unwrap_or(&n), UNITS[u])
}

impl Refusal {
    /// The refusal in the guard's document, when it holds one.
    fn from_json(v: &serde_json::Value, listed: Option<u64>) -> Option<Self> {
        let why = v.get("refused")?.as_str()?.to_string();
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        Some(Self {
            kind: text("kind").unwrap_or_else(|| "other".into()),
            limit: text("limit"),
            value: v.get("value").and_then(|x| x.as_u64()).unwrap_or(0),
            max: v.get("max").and_then(|x| x.as_u64()).unwrap_or(0),
            allowable: v.get("allowable").and_then(|x| x.as_bool()).unwrap_or(false),
            why,
            listed,
        })
    }

    /// Allow is offered only for a bomb that is a size, ratio or entries limit another run may pass.
    pub fn can_allow(&self) -> bool {
        self.kind == "bomb" && self.allowable && matches!(self.limit.as_deref(), Some("size" | "file-size" | "ratio" | "entries"))
    }

    /// The reason in plain words. The guard's `value` is where it stopped counting, not what the archive unpacks to, so it is
    /// never shown as a size; Minos's own total from the listing is, when it has one and it is over the limit.
    pub fn plain(&self) -> String {
        let why = self.why.trim_end_matches('.');
        let max = binary_size(self.max);
        match (self.kind.as_str(), self.limit.as_deref()) {
            ("bomb", Some("size")) => match self.listed.filter(|&t| t > self.max) {
                Some(t) => format!("This archive unpacks to {}, over the {max} limit", binary_size(t)),
                None => format!("This archive is over the {max} limit"),
            },
            ("bomb", Some("file-size")) => format!("One file in this archive is over the {max} limit"),
            ("bomb", Some("ratio")) => format!("This archive unpacks to more than {} times its own size", self.max),
            ("bomb", Some("entries")) => format!("This archive holds more than the {} files and folders allowed", self.max),
            ("bomb", _) => format!("This archive looks like a decompression bomb: {why}"),
            ("escape", _) => format!("This archive has a name that would unpack outside its folder: {why}"),
            ("trick", _) => format!("This archive is built to confuse unpacking tools: {why}"),
            ("scan", _) => format!("A file inside this archive was refused by Heimdall's checks: {why}"),
            _ => format!("Heimdall would not unpack this archive: {why}"),
        }
    }
}

/// How the reasons begin that are no verdict on the archive but a failure to do the work, in a Heimdall from before HEI-102:
/// it calls them "other", like a damaged archive. A newer one says `write`.
const OLDER_GUARD_FAILURES: &[&str] = &[
    "the files could not be written",
    "the folder could not be opened",
    "the sandboxed check could not start",
    "xz is not installed",
    "xz could not start",
    "zstd is not installed",
    "zstd could not start",
    "bzip2 is not installed",
    "bzip2 could not start",
];

/// What to do when the disk has no room for what is unpacked.
const MAKE_ROOM: &str = "Free some space on that disk, or unpack it on one with more room";

/// Why the guard could not do the work, in plain words, from its reason `why`: without the system's error number, without the
/// name of the hidden folder `fresh`, and with what to do when it was for want of room.
fn could_not_unpack(why: &str, fresh: &Path) -> String {
    let (text, errno) = match why.strip_suffix(')').and_then(|w| w.rsplit_once(" (os error ")) {
        Some((text, n)) => (text, n.parse::<i32>().ok()),
        None => (why, None),
    };
    let cause = text.rsplit_once(": ").map_or(text, |(_, c)| c);
    let hidden = |s: &str| fresh.file_name().is_some_and(|n| s.contains(&*n.to_string_lossy()));
    let full = match errno {
        Some(libc::ENOSPC) => Some("the disk is full"),
        Some(libc::EDQUOT) => Some("your quota on that disk is used up"),
        // the guard's own count of the free space, before and while it writes (HEI-100)
        _ if cause.contains(" and there is room for ") || cause.starts_with("the disk is nearly full") => Some(cause),
        _ => None,
    };
    if let Some(full) = full {
        return format!("Heimdall's file guard could not unpack it: {full}. {MAKE_ROOM}");
    }
    if hidden(cause) {
        return "Heimdall's file guard could not make its working folder there".into();
    }
    if hidden(text) {
        return format!("Heimdall's file guard could not make its working folder there: {cause}");
    }
    format!("Heimdall's file guard could not unpack it: {text}")
}

/// What the guard unpacked, by the paths in the hidden folder.
#[derive(Default)]
struct Unpacked {
    /// The one file it was asked for, under the name it gave it.
    one: Option<PathBuf>,
    /// The files the virus scanner did not check in full (`not_fully_scanned`).
    unscanned: Vec<PathBuf>,
    /// What it did not unpack, by the path in the archive, and why (`left_out`).
    left_out: Vec<(String, String)>,
}

/// The path in the hidden folder `fresh` of a file in the guard's document: what comes after that folder's own name, since the
/// guard names it with the links in front of it followed.
fn path_in(fresh: &Path, file: &serde_json::Value) -> Option<PathBuf> {
    let mut parts = Path::new(file.get("path")?.as_str()?).components();
    parts.find(|c| Some(c.as_os_str()) == fresh.file_name())?;
    Some(parts.as_path().to_path_buf())
}

/// The files the virus scanner did not check in full, from the guard's document: their paths in `fresh`. `"scan": "partial"`
/// (HEI-100) counts also a file it gave no answer for among others it did; an older Heimdall has only each file's own
/// "not-fully-scanned". Without a scanner every file is "unavailable" and nothing is partial.
fn not_fully_scanned(said: &serde_json::Value, fresh: &Path) -> Vec<PathBuf> {
    let partial = said.get("scan").and_then(|s| s.as_str()) == Some("partial");
    said.get("files")
        .and_then(|f| f.as_array())
        .into_iter()
        .flatten()
        .filter(|f| match f.get("clamav").and_then(|c| c.as_str()) {
            Some("not-fully-scanned") => true,
            Some("unavailable") => partial,
            _ => false,
        })
        .filter_map(|f| path_in(fresh, f))
        .collect()
}

/// What the guard never unpacks (links, devices, encrypted files), from its document: the path in the archive, and why.
fn left_out(said: &serde_json::Value) -> Vec<(String, String)> {
    let word = |s: &serde_json::Value, k| s.get(k).and_then(|w| w.as_str()).map(str::to_string);
    let skipped = said.get("skipped").and_then(|s| s.as_array()).into_iter().flatten();
    skipped.filter_map(|s| Some((word(s, "name")?, word(s, "reason").unwrap_or_default()))).collect()
}

/// The error of a guard from before HEI-118 that was asked for one file: it does not know `--file`, says how it is used and ends
/// with 2, without a document and without having made the folder.
const NO_FILE_OPTION: &str = "Heimdall's file guard cannot take out one file by itself";

/// Unpacks `archive` through the file guard into `fresh`, a folder it makes (it must not exist): all of it, or only `file`, by
/// its path in the archive. A refusal (a bomb, a name climbing out, a file a check refused) leaves nothing and comes back as the
/// error, and as `prog.refused` for a window to explain; `listed` is the total of what is unpacked by the archive's listing, for
/// that window. A failure that is no refusal (exit 2: the archive cannot be read, the folder cannot be made; `write`: a full
/// disk, a sandbox that could not start) is only the error, in plain words (`could_not_unpack`). `allow_large` runs it with
/// `--allow-large`, for this run only.
fn guard_extract(
    guard: &Path,
    archive: &Path,
    fresh: &Path,
    prog: &Progress,
    allow_large: bool,
    listed: Option<u64>,
    file: Option<&str>,
) -> Result<Unpacked, String> {
    let mut c = Command::new(guard);
    c.arg("extract").arg("--json");
    if allow_large {
        c.arg("--allow-large");
    }
    if let Some(file) = file {
        c.arg("--file").arg(file);
    }
    c.arg("--").arg(archive).arg(fresh);
    let ran = run_counting(c, "Heimdall's file guard", Some(fresh), prog)?;
    if file.is_some() && ran.code == Some(2) && ran.out.trim().is_empty() {
        return Err(NO_FILE_OPTION.into());
    }
    let said: serde_json::Value = serde_json::from_str(&ran.out).unwrap_or_default();
    if let Some(why) = said.get("refused").and_then(|r| r.as_str()) {
        let failed = match said.get("kind").and_then(|k| k.as_str()).unwrap_or("other") {
            "write" => true,
            "other" => OLDER_GUARD_FAILURES.iter().any(|f| why.starts_with(f)),
            _ => false,
        };
        if ran.code == Some(1) && !failed {
            if let (Some(r), Ok(mut slot)) = (Refusal::from_json(&said, listed), prog.refused.lock()) {
                *slot = Some(r);
            }
            return Err(format!("Heimdall refused it: {why}"));
        }
        return Err(could_not_unpack(why, fresh));
    }
    // done only when its document is there whole and says so: a damaged one may have lost a refusal
    let one = file.and_then(|_| path_in(fresh, said.get("files")?.get(0)?));
    if ran.ok && said.is_object() && said["refused"].is_null() && one.is_some() == file.is_some() {
        return Ok(Unpacked { one, unscanned: not_fully_scanned(&said, fresh), left_out: left_out(&said) });
    }
    Err(ran
        .err
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| "Heimdall's file guard failed".into()))
}

/// Unpacks `archive` (all of it, or the items `inner`) with 7-Zip into `fresh`.
fn sevenzip_extract(archive: &Path, inner: &[&str], fresh: &Path, prog: &Progress) -> Result<(), String> {
    // -spd: a "*" in a name is a star, and does not stand for other names
    let mut args = vec![os("x"), os("-y"), os("-aou"), os("-spd"), out_dir(fresh), os("--"), archive.into()];
    // it knows an item only by the very name in the archive, which in a tar made of "./a" is that (a name it does not find is no error)
    args.extend(inner.iter().flat_map(|i| [os(i), os(&format!("./{i}"))]));
    let ran = run_counting(command(args, None)?, "7-Zip", Some(fresh), prog)?;
    if ran.ok {
        Ok(())
    } else {
        Err(failure(&ran.out, &ran.err))
    }
}

/// What is in a compressed tar (all of it, or the items `inner`), unpacked with 7-Zip into `fresh`.
fn sevenzip_tar(archive: &Path, inner: &[&str], fresh: &Path, prog: &Progress) -> Result<(), String> {
    let mut args = vec![os("x"), os("-y"), os("-aou"), os("-spd"), os("-si"), os("-ttar"), out_dir(fresh), os("--")];
    args.extend(inner.iter().flat_map(|i| [os(i), os(&format!("./{i}"))]));
    let ran = run_fed(Some(unpacked_to_pipe(archive)?), command(args, None)?, "7-Zip", Some(fresh), prog)?;
    if ran.ok {
        Ok(())
    } else {
        Err(failure(&ran.out, &ran.err))
    }
}

/// The one file in a `Listing::stream`, unpacked with 7-Zip into `fresh` as `name`: 7-Zip knows it by another one than the list shows.
fn sevenzip_single(archive: &Path, name: &str, fresh: &Path, prog: &Progress) -> Result<(), String> {
    sevenzip_extract(archive, &[], fresh, prog)?;
    let made = std::fs::read_dir(fresh).and_then(|mut d| d.next().transpose()).map_err(|e| crate::fileops::reason(&e))?;
    let made = made.ok_or("7-Zip failed")?;
    std::fs::rename(made.path(), fresh.join(name)).map_err(|e| crate::fileops::reason(&e))
}

/// Moves `from` to `to`'s folder under `to`'s name, or "name (2)" when that is taken (never over anything, see
/// `fileops::move_unpacked`); where it went.
fn move_free(prog: &Progress, from: &Path, to: &Path) -> Result<PathBuf, String> {
    let dir = to.parent().ok_or("no folder")?;
    crate::fileops::make_dirs(prog, dir).map_err(|e| why(&e))?;
    let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("no name")?;
    crate::fileops::move_unpacked(prog, from, dir, &name).map_err(|e| match e.kind() {
        std::io::ErrorKind::Interrupted => why(&e),
        _ => format!("{}: {e}", to.display()),
    })
}

/// Why something could not be put in its place: [`STOPPED`] when Cancel ended the waiting for that.
fn why(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::Interrupted {
        return STOPPED.into();
    }
    crate::fileops::reason(e)
}

/// Refuses an allowed (large) extraction that does not fit: `need` from the listing (0 when unknown, then it goes ahead
/// and the guard stops at a full disk as before), `free` on the destination.
fn fits(need: u64, free: Option<u64>, dest: &Path) -> Result<(), String> {
    match free {
        Some(free) if need > free => Err(format!(
            "Not enough free space: it unpacks to {}, and {} has {} free. {MAKE_ROOM}",
            binary_size(need),
            dest.display(),
            binary_size(free)
        )),
        _ => Ok(()),
    }
}

/// What an extraction that is stopped by Cancel returns as its error.
pub const STOPPED: &str = "Stopped";

/// What becomes of what is taken out of an archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Put {
    /// Extract here: it goes into the folder as it is in the archive.
    Here,
    /// Extract to a new folder: one in the folder, named after the archive; what is a single folder or file already gets none.
    NewFolder,
    /// Paste: into the folder, each item by itself, without the folders it is in there.
    Paste,
    /// A double-click: a read-only copy of one file, to be opened (opening.rs).
    Open,
}

/// One extraction out of one archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractSpec {
    pub archive: PathBuf,
    /// The items to take out, by their paths in the archive; none: all of it.
    pub inner: Vec<String>,
    pub put: Put,
    /// The folder they go into (for `Put::Open` the one that holds the folders of all opened copies).
    pub dest: PathBuf,
    /// Run Heimdall's file guard with `--allow-large`: set only when the person allowed this one extraction after a refusal.
    pub allow_large: bool,
}

/// What came out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Out {
    /// Where it is: the one item, or the folder all of it went into.
    pub at: PathBuf,
    /// For `Put::Open`: the copies opened earlier that somebody had changed, where they are kept now.
    pub kept: Vec<PathBuf>,
}

impl ExtractSpec {
    /// All of an archive, into the folder it is in.
    pub fn all(archive: PathBuf, put: Put) -> Self {
        let dest = archive.parent().unwrap_or(Path::new("")).to_path_buf();
        Self { archive, inner: vec![], put, dest, allow_large: false }
    }

    /// The archive's file name.
    pub fn name(&self) -> String {
        self.archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.archive.display().to_string())
    }

    /// What is taken out: the one item's name, "5 items", or none for all of the archive.
    pub fn items(&self) -> Option<String> {
        match self.inner.as_slice() {
            [] => None,
            [one] => Some(one.rsplit('/').next().unwrap_or(one).to_string()),
            more => Some(format!("{} items", more.len())),
        }
    }
}

/// What of `paths` is inside archives, as one extraction for each archive (into `dest`, or into the folder the archive is in),
/// and the paths that are not.
pub fn out_of_archives(paths: &[PathBuf], put: Put, dest: Option<&Path>) -> (Vec<ExtractSpec>, Vec<PathBuf>) {
    let (mut specs, mut others): (Vec<ExtractSpec>, _) = (vec![], vec![]);
    for p in paths {
        let Some((archive, inner)) = item(p) else {
            others.push(p.clone());
            continue;
        };
        match specs.iter_mut().find(|s| s.archive == archive) {
            Some(s) => s.inner.push(inner),
            None => {
                let mut x = ExtractSpec { inner: vec![inner], ..ExtractSpec::all(archive, put) };
                x.dest = dest.map_or(x.dest, Path::to_path_buf);
                specs.push(x);
            }
        }
    }
    (specs, others)
}

/// Whether the path `e` in an archive is the item `i` or in it.
fn under(e: &str, i: &str) -> bool {
    e.strip_prefix(i).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The files of a listing that are one of the items `inner` or in one (no items: all of them).
fn files_under<'a>(list: &'a [ArcEntry], inner: &[&str]) -> Vec<&'a ArcEntry> {
    list.iter().filter(|e| !e.is_dir && (inner.is_empty() || inner.iter().any(|i| under(&e.path, i)))).collect()
}

/// The new folder's name for what comes out of an archive: `pack` for pack.zip and pack.tar.gz.
fn folder_name(archive: &Path) -> String {
    let stem = archive.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "extracted".into());
    stem.strip_suffix(".tar").filter(|s| !s.is_empty()).map(str::to_string).unwrap_or(stem)
}

/// Takes everything or some items out of an archive, as `x` says, and tells `prog` how it goes: the totals from the archive's
/// listing first (`scanning` while that is read; left at 0 when it cannot be), then the bytes and files unpacked so far. The work
/// is unpacked into a hidden folder inside `x.dest` (made if needed; through Heimdall's file guard for what it unpacks, by the
/// archive's name or by what 7-Zip takes it for, and then never past it; else 7-Zip) and then moved into place, a name that is
/// taken getting "name (2)" (never over anything; a move that fails partway names what was already moved). `prog.cancel` stops it,
/// the reading of the listing too: the tool and what it started are killed, that folder is removed, nothing else is touched, and
/// the error is [`STOPPED`]. The hidden folder goes in any case, and on any failure so does `x.dest` when this call made it and
/// nothing is in it. Hidden folders a killed Minos left in `x.dest` are cleared first; an allowed (large) run whose listed total
/// does not fit on that filesystem is refused before it starts. The files the virus scanner did not check in full are left in
/// `prog.unscanned`, by where they were put, and what the guard did not unpack in `prog.left_out`. What comes back is where it went: the one item that came out, or the folder.
pub(crate) fn take_out(guard: Option<&Path>, x: &ExtractSpec, prog: &Progress) -> Result<PathBuf, String> {
    let (archive, dest) = (x.archive.as_path(), x.dest.as_path());
    let inner: Vec<&str> = x.inner.iter().map(|i| i.trim_end_matches(['/', '\\'])).collect();
    if let Some(bad) = inner.iter().find(|i| !safe_inner(i)) {
        return Err(format!("refusing unsafe name inside archive: {bad}"));
    }
    prog.scanning.store(true, Relaxed);
    let by_name = guarded_format(archive);
    // a compressed tar is not unpacked twice, once for its list, where the guard unpacks all of it anyway
    let look_in = !inner.is_empty() || !by_name || guard.is_none();
    let list = match listing(archive, look_in, prog) {
        // the guard may unpack it all the same; how much that is stays unknown
        Err(_) if by_name => Listing::default(),
        l => l?,
    };
    let guard = guard.filter(|_| by_name || list.guarded());
    prog.checked.store(guard.is_some(), Relaxed);
    let (all, wanted) = (files_under(&list.entries, &[]), files_under(&list.entries, &inner));
    // one file by itself: the guard unpacks only that one
    let alone = match (inner.as_slice(), wanted.as_slice()) {
        ([one], [e]) if guard.is_some() && e.path == *one => Some(e.path.clone()),
        _ => None,
    };
    // what the bar counts to: all of the archive when the guard unpacks all of it. A compressed tar's listing is one .tar with a
    // size that may have wrapped: unknown, and the bar only moves
    let count = |files: &[&ArcEntry]| {
        let files = if list.stream() { &[] } else { files };
        let bytes = files.iter().map(|e| e.size).sum::<u64>();
        prog.total_bytes.store(bytes, Relaxed);
        prog.total_files.store(files.len() as u64, Relaxed);
        bytes
    };
    let bytes = count(if guard.is_some() && alone.is_none() { &all } else { &wanted });
    prog.scanning.store(false, Relaxed);
    // the guard leaves out what is encrypted, and only empty folders would come out
    if guard.is_some() && wanted.iter().any(|e| e.encrypted) {
        return Err(NEEDS_PASSWORD.into());
    }
    let made = crate::fileops::make_dirs(prog, dest).map_err(|e| why(&e))?;
    // what a Minos killed mid-extraction left here
    hidden::clean(dest);
    let stage = hidden::path(dest, None).map_err(|e| crate::fileops::reason(&e))?;
    // an allowed run may unpack far more than the ordinary limits: refused at once when the listing says it cannot fit
    let room = if x.allow_large { fits(bytes, crate::places::space(dest).map(|(_, free)| free), dest) } else { Ok(()) };
    let unpacked = room.and_then(|()| match guard {
        None if list.single.is_some() => {
            let name = list.single.as_deref().unwrap_or_default();
            sevenzip_single(archive, name, &stage, prog).map(|()| Unpacked::default())
        }
        None if list.looked_in => sevenzip_tar(archive, &inner, &stage, prog).map(|()| Unpacked::default()),
        None => sevenzip_extract(archive, &inner, &stage, prog).map(|()| Unpacked::default()),
        Some(g) => {
            let run = |file, bytes| guard_extract(g, archive, &stage, prog, x.allow_large, Some(bytes).filter(|&b| b > 0), file);
            match run(alone.as_deref(), bytes) {
                // an older Heimdall: the whole archive, with the same checks, and the file is picked from that
                Err(e) if e == NO_FILE_OPTION => run(None, count(&all)),
                r => r,
            }
        }
    });
    // what was moved into place: its path in the hidden folder, and where it went
    let mut moved: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let r = unpacked.and_then(|u| {
        // where each item is in the hidden folder
        let items = match u.one.or(alone.map(PathBuf::from)) {
            Some(one) => vec![one],
            None => inner.iter().map(PathBuf::from).collect(),
        };
        put_down(prog, x, &stage, items, &mut moved).map(|at| (at, u.unscanned, u.left_out))
    });
    let _ = std::fs::remove_dir_all(&stage);
    if let Ok(mut slot) = prog.unpacked.lock() {
        // some of it can be there though it ended early
        *slot = match &r {
            Ok((at, ..)) if at != dest => vec![at.clone()],
            _ if made && !moved.is_empty() => vec![dest.to_path_buf()],
            _ => moved.values().cloned().collect(),
        };
    }
    match &r {
        Ok((_, unscanned, left_out)) => {
            let asked = |name: &str| inner.is_empty() || inner.iter().any(|i| under(name, i));
            if let Ok(mut slot) = prog.left_out.lock() {
                *slot = left_out.iter().filter(|(name, _)| asked(name)).cloned().collect();
            }
            if let Ok(mut slot) = prog.unscanned.lock() {
                // one that was not moved is gone with the hidden folder: only some items were asked for
                *slot = unscanned.iter().filter_map(|f| landed(f, &moved)).collect();
            }
            prog.done_bytes.store(prog.total_bytes.load(Relaxed), Relaxed);
            // the listing has what was left out, too
            let files = prog.total_files.load(Relaxed).saturating_sub(left_out.len() as u64);
            prog.total_files.store(files, Relaxed);
            prog.done_files.store(files, Relaxed);
        }
        Err(_) if made => {
            // a folder this call made: gone again when nothing came of it (remove_dir only removes an empty folder)
            let _ = std::fs::remove_dir(dest);
        }
        Err(_) => {}
    }
    r.map(|(at, ..)| at)
}

/// Moves what was unpacked out of the hidden folder `stage` to where `x` wants it: the items of `x`, which are at `items` in there,
/// or everything when it names none. They keep the names they were unpacked under: the guard cleans what it writes. `moved` is told
/// what went where.
fn put_down(
    prog: &Progress,
    x: &ExtractSpec,
    stage: &Path,
    items: Vec<PathBuf>,
    moved: &mut BTreeMap<PathBuf, PathBuf>,
) -> Result<PathBuf, String> {
    let mut moves: Vec<(PathBuf, PathBuf)> = vec![];
    for (from, inner) in items.into_iter().zip(&x.inner) {
        let to = match std::fs::symlink_metadata(stage.join(&from)) {
            Ok(_) if x.put == Put::Paste => from.file_name().unwrap_or_default().into(),
            Ok(_) => from.clone(),
            Err(_) => return Err(format!("{inner} is not in the archive")),
        };
        moves.push((from, to));
    }
    if x.inner.is_empty() {
        let names = std::fs::read_dir(stage).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).map(|e| PathBuf::from(e.file_name()));
        moves.extend(names.map(|n| (n.clone(), n)));
        moves.sort();
    }
    let dest = match x.put {
        // by what came out: the listing of a compressed tar does not say it
        Put::NewFolder if !x.inner.is_empty() || moves.len() > 1 => {
            crate::fileops::make_folder(prog, &x.dest, &folder_name(&x.archive)).map_err(|e| why(&e))?
        }
        _ => x.dest.clone(),
    };
    for (from, to) in moves {
        match move_free(prog, &stage.join(&from), &dest.join(&to)) {
            Ok(went) => moved.insert(from, went),
            Err(e) if moved.is_empty() => {
                if dest != x.dest {
                    let _ = std::fs::remove_dir(&dest);
                }
                return Err(e);
            }
            Err(e) => {
                let there: Vec<_> = moved.values().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy()).collect();
                return Err(format!("{e} (already in {}: {})", dest.display(), there.join(", ")));
            }
        };
    }
    Ok(match moved.values().next() {
        Some(one) if moved.len() == 1 && dest == x.dest => one.clone(),
        _ => dest,
    })
}

/// Where the unpacked file `f` is now, when it or a folder it is in is among what was `moved`.
fn landed(f: &Path, moved: &BTreeMap<PathBuf, PathBuf>) -> Option<PathBuf> {
    let (from, to) = f.ancestors().find_map(|a| moved.get_key_value(a))?;
    Some(to.iter().chain(f.strip_prefix(from).ok()?).collect())
}

/// One extraction, through Heimdall's file guard when it is installed (see `fileguard`): `take_out`, or for a file to be opened
/// `opening::unpack`. A refusal is also left in `prog.refused`, the files the virus scanner did not check in full in
/// `prog.unscanned`.
pub fn extract_with_progress(x: &ExtractSpec, prog: &Progress) -> Result<Out, String> {
    let guard = fileguard();
    match x.put {
        Put::Open => crate::opening::unpack(guard.as_deref(), x, prog),
        _ => take_out(guard.as_deref(), x, prog).map(|at| Out { at, kept: vec![] }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZ,
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Format::Zip => "zip",
            Format::SevenZ => "7z",
        }
    }
}

/// Makes the archive `name` of `sources` in `dir`, or the next free name of its kind, once it is whole: which one. On a drive that can
/// be pulled out it is made when it is on it.
pub fn make(
    dir: &Path,
    name: &str,
    sources: &[PathBuf],
    format: Format,
    drive: Arc<dyn Drive>,
    on: &mut dyn FnMut(u8),
) -> Result<PathBuf, String> {
    let place = drive.place(dir);
    let draft = Draft::new(fileops::candidates(dir, name)).map_err(|e| fileops::reason(&e))?;
    if let Err(e) = create(draft.path(), sources, format, on) {
        return Err(draft.unnamed(e));
    }
    let made = draft.place(fileops::candidates(dir, name)).map_err(|e| fileops::reason(&e))?;
    fileops::write_out(place, &Progress::default(), drive).map(|()| made)
}

/// Compress `sources` (which must share one parent folder) into `dest_archive`. Names inside the
/// archive are relative to that parent, so no absolute paths leak into it. `on` hears the percentage done as it rises.
pub fn create(dest_archive: &Path, sources: &[PathBuf], format: Format, on: &mut dyn FnMut(u8)) -> Result<(), String> {
    let first = sources.first().ok_or("nothing to compress")?;
    let parent = first.parent().ok_or("cannot compress a drive root")?;
    let mut args = vec![os("a"), os(&format!("-t{}", format.ext())), os("-y"), os("--"), dest_archive.into()];
    for s in sources {
        if s.parent() != Some(parent) {
            return Err("selected items are in different folders".into());
        }
        args.push(s.file_name().ok_or("bad name")?.into());
    }
    run_watched(args, Some(parent), on)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const ZIP: &str = include_str!("../tests/fixtures/7z_list_zip.txt");
    const SEVENZ: &str = include_str!("../tests/fixtures/7z_list_7z.txt");

    fn names(v: &[Entry]) -> Vec<(String, bool)> {
        v.iter().map(|e| (e.name.clone(), e.is_dir)).collect()
    }

    /// An executable script `name` in `dir` with this body.
    pub(crate) fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        // another test's 7-Zip, started while the script was open for writing, holds that handle until its exec, and
        // running the script meanwhile fails with "Text file busy": run it once until that passes, and forget that call
        for _ in 0..200 {
            match Command::new(&p).arg("settle").output() {
                Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(10)),
                _ => break,
            }
        }
        let _ = std::fs::remove_file(dir.join("calls"));
        p
    }

    pub(crate) fn spec(archive: &Path, inner: &[&str], put: Put, dest: &Path) -> ExtractSpec {
        let inner = inner.iter().map(|i| i.to_string()).collect();
        ExtractSpec { archive: archive.into(), inner, put, dest: dest.into(), allow_large: false }
    }

    /// Extracts all (`inner` empty) or one item into its place under `dest`.
    fn extract_job(
        guard: Option<&Path>,
        archive: &Path,
        inner: &str,
        dest: &Path,
        prog: &Progress,
        allow_large: bool,
    ) -> Result<(), String> {
        let x = spec(archive, if inner.is_empty() { &[] } else { std::slice::from_ref(&inner) }, Put::Here, dest);
        take_out(guard, &ExtractSpec { allow_large, ..x }, prog).map(|_| ())
    }

    /// What all (`inner` empty) or one item unpacks to by the archive's listing: bytes and files.
    fn expected(archive: &Path, inner: &str) -> (u64, u64) {
        let list = list_cached(archive).unwrap();
        let files = files_under(&list, if inner.is_empty() { &[] } else { std::slice::from_ref(&inner) });
        (files.iter().map(|e| e.size).sum(), files.len() as u64)
    }

    /// A stand-in for `heimdall-fileguard extract --json -- ARCHIVE OUTDIR`: an archive named "bomb.zip" is refused, any
    /// other unpacks to `a.txt` and `sub/b.txt`; each call is written down beside it.
    fn stand_in(dir: &Path) -> PathBuf {
        script(
            dir,
            "fileguard",
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$4\" in *bomb.zip) echo '{{\"files\":[],\"skipped\":[],\"refused\":\"too large when unpacked\"}}'; exit 1;; esac\nmkdir \"$5\" && mkdir \"$5/sub\" && echo a > \"$5/a.txt\" && echo b > \"$5/sub/b.txt\"\necho '{{\"files\":[],\"skipped\":[],\"refused\":null}}'\n",
                dir.join("calls").display()
            ),
        )
    }

    /// A stand-in that unpacks eight files of 200000 bytes, one every 0.4 seconds, and writes its process id beside it.
    fn slow_guard(dir: &Path) -> PathBuf {
        script(
            dir,
            "slowguard",
            &format!(
                "#!/bin/sh\necho $$ > '{}'\nmkdir \"$5\" || exit 1\ni=1\nwhile [ $i -le 8 ]; do head -c 200000 /dev/zero > \"$5/f$i.bin\"; i=$((i+1)); sleep 0.4; done\necho '{{\"files\":[],\"skipped\":[],\"refused\":null}}'\n",
                dir.join("pid").display()
            ),
        )
    }

    /// A ZIP with one stored file whose headers say it unpacks to `claimed` bytes (the bytes are only `data`).
    pub(crate) fn zip_claiming(name: &str, data: &[u8], claimed: u32) -> Vec<u8> {
        let (n, len) = (name.as_bytes(), data.len() as u32);
        // CRC-32 (IEEE), bit by bit
        let crc = !data.iter().fold(!0u32, |mut c, &b| {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
            c
        });
        let mut z = vec![];
        let u16le = |v: u16| v.to_le_bytes();
        let u32le = |v: u32| v.to_le_bytes();
        z.extend(u32le(0x0403_4b50));
        for v in [20u16, 0, 0, 0, 0x21] {
            z.extend(u16le(v));
        }
        for v in [crc, len, claimed] {
            z.extend(u32le(v));
        }
        z.extend(u16le(n.len() as u16));
        z.extend(u16le(0));
        z.extend(n);
        z.extend(data);
        let cd = z.len() as u32;
        z.extend(u32le(0x0201_4b50));
        for v in [20u16, 20, 0, 0, 0, 0x21] {
            z.extend(u16le(v));
        }
        for v in [crc, len, claimed] {
            z.extend(u32le(v));
        }
        for v in [n.len() as u16, 0, 0, 0, 0] {
            z.extend(u16le(v));
        }
        z.extend(u32le(0));
        z.extend(u32le(0));
        z.extend(n);
        let cd_size = z.len() as u32 - cd;
        z.extend(u32le(0x0605_4b50));
        for v in [0u16, 0, 1, 1] {
            z.extend(u16le(v));
        }
        z.extend(u32le(cd_size));
        z.extend(u32le(cd));
        z.extend(u16le(0));
        z
    }

    #[test]
    fn extract_goes_through_the_file_guard_and_a_bomb_leaves_nothing() {
        let base = std::env::temp_dir().join(format!("minos-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        struct Gone(PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _gone = Gone(base.clone());
        let t = base.as_path();
        let guard = stand_in(t);
        let dest = t.join("Downloads");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("a.txt"), "mine").unwrap();
        extract_job(Some(&guard), &t.join("mod.zip"), "", &dest, &Progress::default(), false).unwrap();
        let calls = std::fs::read_to_string(t.join("calls")).unwrap();
        assert!(calls.starts_with("extract --json -- ") && calls.contains("mod.zip"), "{calls}");
        // a name taken already is kept; what came out gets a free name; the staging folder is gone
        assert_eq!(std::fs::read_to_string(dest.join("a.txt")).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(dest.join("a (2).txt")).unwrap(), "a\n");
        assert!(dest.join("sub/b.txt").is_file());
        let mut names: Vec<String> =
            std::fs::read_dir(&dest).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["a (2).txt", "a.txt", "sub"]);
        // one entry: only it, under its own path
        let one = t.join("one");
        extract_job(Some(&guard), &t.join("mod.tar.gz"), "sub/b.txt", &one, &Progress::default(), false).unwrap();
        assert!(one.join("sub/b.txt").is_file() && !one.join("a.txt").exists());
        // refused: the reason comes back and nothing is left
        let bombed = t.join("bombed");
        let e = extract_job(Some(&guard), &t.join("bomb.zip"), "", &bombed, &Progress::default(), false).unwrap_err();
        assert!(e.contains("Heimdall refused it: too large when unpacked"), "{e}");
        assert!(!bombed.exists(), "the folder it made is gone again");
        // 7z is not the guard's: 7-Zip still unpacks it (the guard is not called)
        let before = std::fs::read_to_string(t.join("calls")).unwrap().lines().count();
        let _ = extract_job(Some(&guard), &t.join("other.7z"), "", &t.join("x"), &Progress::default(), false);
        assert_eq!(std::fs::read_to_string(t.join("calls")).unwrap().lines().count(), before);
    }

    /// A stand-in that refuses with the guard's JSON (HEI-99): "bomb.zip" is a size bomb that `--allow-large` passes (then it
    /// unpacks one file), "slip.zip" is an escape; each call is written down beside it.
    fn refusing_guard(dir: &Path) -> PathBuf {
        script(
            dir,
            "refusing",
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nfor last; do :; done\ncase \"$*\" in\n*slip.zip*) echo '{{\"files\":[],\"skipped\":[],\"refused\":\"a name leaves the folder (zip slip)\",\"kind\":\"escape\"}}'; exit 1;;\n*--allow-large*bomb.zip*) mkdir \"$last\" && echo big > \"$last/big.bin\"; echo '{{\"files\":[],\"skipped\":[],\"refused\":null}}'; exit 0;;\n*bomb.zip*) echo '{{\"files\":[],\"skipped\":[],\"refused\":\"it unpacks to more than 512 MiB in all\",\"kind\":\"bomb\",\"limit\":\"size\",\"value\":7730941133,\"max\":536870912,\"allowable\":true}}'; exit 1;;\nesac\nexit 2\n",
                dir.join("calls").display()
            ),
        )
    }

    #[test]
    fn a_refused_bomb_is_explained_leaves_nothing_and_allow_runs_it_again_with_the_flag() {
        let s = Scratch::new("refused");
        let t = s.0.as_path();
        let guard = refusing_guard(t);
        let dest = t.join("out");
        let prog = Progress::default();
        // refused: the reason comes back structured, nothing is left (no staging folder, the folder it made stays empty)
        let e = extract_job(Some(&guard), &t.join("bomb.zip"), "", &dest, &prog, false).unwrap_err();
        assert!(e.starts_with("Heimdall refused it: it unpacks to more than 512 MiB"), "{e}");
        let r = prog.refused.lock().unwrap().take().expect("the refusal");
        assert!(r.can_allow());
        assert_eq!((r.kind.as_str(), r.limit.as_deref(), r.value, r.max), ("bomb", Some("size"), 7_730_941_133, 536_870_912));
        assert_eq!(r.plain(), "This archive is over the 512 MiB limit", "no listing here, and the guard's value is no size");
        assert!(!dest.exists(), "nothing left behind, not even the folder it made");
        assert!(!std::fs::read_to_string(t.join("calls")).unwrap().contains("--allow-large"));
        // allowed: the same extraction again, with the flag
        extract_job(Some(&guard), &t.join("bomb.zip"), "", &dest, &Progress::default(), true).unwrap();
        let calls = std::fs::read_to_string(t.join("calls")).unwrap();
        assert!(calls.lines().last().unwrap().starts_with("extract --json --allow-large -- "), "{calls}");
        assert!(dest.join("big.bin").is_file());
        // an escape: reason only, no Allow
        let prog = Progress::default();
        let e = extract_job(Some(&guard), &t.join("slip.zip"), "", &t.join("out2"), &prog, false).unwrap_err();
        assert!(e.contains("zip slip"), "{e}");
        let r = prog.refused.lock().unwrap().take().unwrap();
        assert!(!r.can_allow() && r.kind == "escape");
        assert!(!t.join("out2").exists());
    }

    /// A stand-in that gives the answer the real guard gave in `case` (fixtures/fileguard_answers.txt), `heimdall` "older" or
    /// "newer"; where that was a success it unpacks `holiday/notes.txt` and `holiday/film.mkv`.
    fn recorded(dir: &Path, heimdall: &str, case: &str) -> PathBuf {
        let start = format!("{heimdall} {case} ");
        let line = include_str!("../tests/fixtures/fileguard_answers.txt").lines().find_map(|l| l.strip_prefix(&start));
        let (exit, doc) = line.and_then(|l| l.split_once(' ')).unwrap_or_else(|| panic!("no answer for {start}"));
        script(
            dir,
            &format!("{heimdall}-{case}"),
            &format!(
                "#!/bin/sh\n[ \"$1\" = extract ] || exit 9\nfor last; do :; done\n[ {exit} = 0 ] && mkdir -p \"$last/holiday\" && echo n > \"$last/holiday/notes.txt\" && echo f > \"$last/holiday/film.mkv\"\nsed \"s|OUTDIR|$last|g\" <<'END'\n{doc}\nEND\nexit {exit}\n"
            ),
        )
    }

    /// YGG-515: a full disk, a sandbox or a decompressor that could not start and a folder that could not be made are no verdict
    /// on the archive, with a Heimdall that says so (`write`) and with an older one ("other", like a damaged archive).
    #[test]
    fn work_the_guard_could_not_do_is_no_refusal() {
        let s = Scratch::new("guard-fails");
        let t = s.0.as_path();
        let full =
            "Heimdall's file guard could not unpack it: the disk is full. Free some space on that disk, or unpack it on one with more room";
        let both = [
            ("full", full),
            ("sandbox", "Heimdall's file guard could not unpack it: the sandboxed check could not start: Resource temporarily unavailable"),
            ("xz", "Heimdall's file guard could not unpack it: xz is not installed, so this archive cannot be opened"),
            ("folder", "Heimdall's file guard could not make its working folder there: Read-only file system"),
        ];
        let newer = [
            (
                "room",
                "Heimdall's file guard could not unpack it: it unpacks to 4 MiB and there is room for 1 MiB on that disk. Free some space on that disk, or unpack it on one with more room",
            ),
            (
                "nearly-full",
                "Heimdall's file guard could not unpack it: the disk is nearly full (102 KiB are always left free). Free some space on that disk, or unpack it on one with more room",
            ),
        ];
        let cases = both.iter().flat_map(|c| [("older", c), ("newer", c)]).chain(newer.iter().map(|c| ("newer", c)));
        for (heimdall, (case, want)) in cases {
            let (guard, prog) = (recorded(t, heimdall, case), Progress::default());
            let e = extract_job(Some(&guard), &t.join("a.zip"), "", &t.join("out"), &prog, false).unwrap_err();
            assert_eq!(&e, want, "{heimdall} {case}");
            assert!(prog.refused.lock().unwrap().is_none(), "{heimdall} {case}: no pop-up");
            assert!(!t.join("out").exists(), "{heimdall} {case}: the folder it made is gone");
        }
        // no cause in its text: neither the hidden folder's name nor words meant for the command line are shown
        let taken = could_not_unpack("/d/.minos-tmp-1-0 already exists; give a new folder", Path::new("/d/.minos-tmp-1-0"));
        assert_eq!(taken, "Heimdall's file guard could not make its working folder there");
        // the same want of room in other words, and in the folder's own making
        let fresh = Path::new("/d/.minos-tmp-1-0");
        assert_eq!(could_not_unpack("/d/.minos-tmp-1-0 could not be made: No space left on device (os error 28)", fresh), full);
        let quota = could_not_unpack("the files could not be written: Disk quota exceeded (os error 122)", fresh);
        assert_eq!(quota, full.replace("the disk is full", "your quota on that disk is used up"));
        // a damaged archive is Heimdall's verdict: the pop-up explains it
        for heimdall in ["older", "newer"] {
            let (guard, prog) = (recorded(t, heimdall, "damaged"), Progress::default());
            let e = extract_job(Some(&guard), &t.join("a.zip"), "", &t.join("out"), &prog, false).unwrap_err();
            assert_eq!(e, "Heimdall refused it: not a readable ZIP file: no end record");
            assert_eq!(prog.refused.lock().unwrap().take().map(|r| r.kind), Some("other".into()));
            assert!(!t.join("out").exists());
        }
    }

    /// A ZIP of too many files (HEI-100): Allow only while `allowable` is true, which it is not past what `--allow-large` opens.
    #[test]
    fn a_zip_of_too_many_files_is_a_limit_and_allow_follows_the_guard() {
        let s = Scratch::new("guard-entries");
        let t = s.0.as_path();
        let too_many = "This archive holds more than the 10000 files and folders allowed";
        for (heimdall, case, want, allow) in [
            ("older", "many", too_many, true),
            ("newer", "many", too_many, true),
            ("newer", "very-many", too_many, false),
            // an older one took it for a damaged ZIP
            ("older", "very-many", "Heimdall would not unpack this archive: not a readable ZIP file: too many entries", false),
        ] {
            let (guard, prog) = (recorded(t, heimdall, case), Progress::default());
            extract_job(Some(&guard), &t.join("a.zip"), "", &t.join("out"), &prog, false).unwrap_err();
            let r = prog.refused.lock().unwrap().take().expect("a refusal");
            assert_eq!((r.plain().as_str(), r.can_allow()), (want, allow), "{heimdall} {case}");
        }
    }

    /// YGG-515: the files the virus scanner did not check in full are known by where they were put, with both Heimdalls; without
    /// a scanner there are none.
    #[test]
    fn files_not_fully_scanned_are_named_where_they_were_put() {
        let s = Scratch::new("partly-scanned");
        let t = s.0.as_path();
        for heimdall in ["older", "newer"] {
            let run = |case: &str, inner: &str, dest: &Path| {
                let (guard, prog) = (recorded(t, heimdall, case), Progress::default());
                extract_job(Some(&guard), &t.join("a.zip"), inner, dest, &prog, false).unwrap();
                assert!(prog.refused.lock().unwrap().is_none());
                prog.unscanned.into_inner().unwrap()
            };
            let d = t.join(heimdall);
            assert_eq!(run("partly-scanned", "", &d), [d.join("holiday/film.mkv")]);
            // the folder's name was taken this time
            assert_eq!(run("partly-scanned", "", &d), [d.join("holiday (2)/film.mkv")]);
            assert!(d.join("holiday (2)/film.mkv").is_file());
            // one entry: the file when it is that one or in it, not when it was left behind
            assert_eq!(run("partly-scanned", "holiday/film.mkv", &t.join("one")), [t.join("one/holiday/film.mkv")]);
            assert_eq!(run("partly-scanned", "holiday/", &t.join("folder")), [t.join("folder/holiday/film.mkv")]);
            assert!(run("partly-scanned", "holiday/notes.txt", &t.join("other")).is_empty());
            assert!(run("no-scanner", "", &t.join("none")).is_empty(), "nothing was scanned: that is not partly");
            for made in ["one", "folder", "other", "none"] {
                std::fs::remove_dir_all(t.join(made)).unwrap();
            }
        }
        // one the scanner gave no answer for, among others it did, counts too
        let said = serde_json::json!({"scan": "partial", "files": [
            {"path": "/r/.minos-tmp-1-0/a", "clamav": "clean"},
            {"path": "/r/.minos-tmp-1-0/b/c", "clamav": "unavailable"}
        ]});
        assert_eq!(not_fully_scanned(&said, Path::new("/link/.minos-tmp-1-0")), [Path::new("b/c")]);
    }

    #[test]
    fn a_move_that_fails_partway_names_what_was_already_moved() {
        let s = Scratch::new("partway");
        let t = s.0.as_path();
        // "a.txt" moves; the long name is taken, and with " (2)" it is too long for the filesystem
        let long = "z".repeat(253);
        let guard = script(
            t,
            "longguard",
            &format!("#!/bin/sh\nmkdir \"$5\" && echo a > \"$5/a.txt\" && echo z > \"$5/{long}\"\necho '{{\"refused\":null}}'\n"),
        );
        let dest = t.join("Downloads");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join(&long), "mine").unwrap();
        let e = extract_job(Some(&guard), &t.join("x.zip"), "", &dest, &Progress::default(), false).unwrap_err();
        assert!(e.ends_with(&format!("(already in {}: a.txt)", dest.display())), "{e}");
        assert_eq!(std::fs::read_to_string(dest.join(&long)).unwrap(), "mine");
        assert!(dest.join("a.txt").is_file());
    }

    #[test]
    fn the_refusal_names_the_limit_without_calling_the_guards_count_a_size() {
        let r = |limit: &str, value, max, listed| Refusal {
            kind: "bomb".into(),
            limit: Some(limit.into()),
            value,
            max,
            allowable: true,
            why: "w".into(),
            listed,
        };
        assert_eq!(r("size", 537_001_984, 512 << 20, None).plain(), "This archive is over the 512 MiB limit");
        assert_eq!(
            r("size", 537_001_984, 512 << 20, Some(7_730_941_133)).plain(),
            "This archive unpacks to 7.2 GiB, over the 512 MiB limit"
        );
        // a listing that says less than the limit (a header that lies) is not shown
        assert_eq!(r("size", 537_001_984, 512 << 20, Some(1 << 20)).plain(), "This archive is over the 512 MiB limit");
        assert_eq!(r("file-size", 300 << 20, 256 << 20, None).plain(), "One file in this archive is over the 256 MiB limit");
        assert!(r("file-size", 300 << 20, 256 << 20, None).can_allow());
        assert_eq!(r("ratio", 101, 100, None).plain(), "This archive unpacks to more than 100 times its own size");
        assert_eq!(r("entries", 10_001, 10_000, None).plain(), "This archive holds more than the 10000 files and folders allowed");
        assert_eq!(
            [binary_size(12), binary_size(900 << 10), binary_size(512 << 20), binary_size(1 << 30), binary_size(1536 << 20)],
            ["12 bytes", "900 KiB", "512 MiB", "1 GiB", "1.5 GiB"]
        );
    }

    #[test]
    fn an_allowed_run_that_does_not_fit_is_refused_before_it_starts() {
        let d = Path::new("/x");
        let e = fits(10 << 30, Some(5 << 30), d).unwrap_err();
        assert!(e.contains("it unpacks to 10 GiB, and /x has 5 GiB free. Free some space on that disk"), "{e}");
        assert!(fits(5 << 30, Some(5 << 30), d).is_ok());
        assert!(fits(0, Some(0), d).is_ok(), "an unknown total goes ahead");
        assert!(fits(1, None, d).is_ok(), "so does an unreadable filesystem");
    }

    #[test]
    fn the_tool_dies_with_the_thread_that_started_it() {
        let mut child = std::thread::spawn(|| {
            let mut c = Command::new("sleep");
            c.arg("30");
            die_with_parent(&mut c, libc::SIGKILL);
            c.spawn().unwrap()
        })
        .join()
        .unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(s) = child.try_wait().unwrap() {
                break s;
            }
            assert!(Instant::now() < end, "the tool outlived the thread that started it");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&status), Some(libc::SIGKILL));
    }

    /// Closing the window while it compresses left half an archive under the final name.
    #[test]
    fn quitting_while_compressing_leaves_no_half_archive() {
        if let Some(d) = std::env::var_os("MINOS_QUITS_IN") {
            let d = Path::new(&d);
            // as when the window is closed: the whole program ends, in the middle of it
            let _ = create(&d.join("x.zip"), &[d.join("a.txt")], Format::Zip, &mut |_| std::process::exit(0));
            panic!("7-Zip ended first");
        }
        let s = Scratch::new("quits");
        std::fs::write(s.0.join("a.txt"), "a").unwrap();
        // stopped by its signal, 7-Zip takes away what it wrote; killed, it cannot
        let body = "#!/bin/sh\n[ $# = 1 ] && exit\ntrap 'rm \"$6\"; exit 255' TERM\necho half > \"$6\"\necho ' 5%'\ni=0; while [ $i -lt 200 ]; do sleep 0.1; i=$((i+1)); done\n";
        let quits = Command::new(std::env::current_exe().unwrap())
            .args(["archive::tests::quitting_while_compressing_leaves_no_half_archive", "--exact"])
            .env("MINOS_QUITS_IN", &s.0)
            .env("MINOS_7Z", script(&s.0, "7zz", body))
            .output()
            .unwrap();
        assert!(quits.status.success(), "{quits:?}");
        let end = Instant::now() + Duration::from_secs(5);
        while s.0.join("x.zip").exists() {
            assert!(Instant::now() < end, "half an archive stays");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_compressed_tar_has_an_unknown_total() {
        // 7-Zip says 1 file, and a size that may have wrapped: the totals stay unknown
        let s = Scratch::new("progress-tgz");
        if made_up(&s.0).is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        made_by(&s.0, "tar czf pack.tar.gz -C src pack && cp pack.tar.gz pack.cbr");
        for name in ["pack.tar.gz", "pack.cbr"] {
            let tgz = s.0.join(name);
            let (prog, dest) = (Arc::new(Progress::default()), s.0.join("out"));
            let (seen, r) = watched(Some(slow_guard(&s.0)), &tgz, "", &dest, &prog);
            r.unwrap();
            assert_eq!((prog.total_bytes.load(Relaxed), prog.total_files.load(Relaxed)), (0, 0), "{name}");
            assert!(seen.iter().all(|s| s.1 == 0), "{name}");
        }
        // after a look into it they are known
        let (tgz, prog) = (s.0.join("pack.tar.gz"), Arc::new(Progress::default()));
        assert_eq!(expected(&tgz, ""), (1_600_000, 8));
        watched(Some(slow_guard(&s.0)), &tgz, "", &s.0.join("out"), &prog).1.unwrap();
        assert_eq!((prog.total_bytes.load(Relaxed), prog.total_files.load(Relaxed)), (1_600_000, 8));
    }

    /// A fresh folder under the temp dir, removed when dropped.
    pub(crate) struct Scratch(pub PathBuf);
    impl Scratch {
        pub(crate) fn new(what: &str) -> Self {
            let d = std::env::temp_dir().join(format!("minos-{what}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Scratch(d)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            // opened copies are in folders that cannot be written to
            let _ = Command::new("chmod").args(["-R", "u+w"]).arg(&self.0).status();
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Runs the extraction on a thread and reads what `prog` says every 20 ms until it ends: the readings and the result.
    fn watched(
        guard: Option<PathBuf>,
        archive: &Path,
        inner: &str,
        dest: &Path,
        prog: &Arc<Progress>,
    ) -> (Vec<(u64, u64)>, Result<(), String>) {
        let (a, i, d, p) = (archive.to_path_buf(), inner.to_string(), dest.to_path_buf(), prog.clone());
        let h = std::thread::spawn(move || extract_job(guard.as_deref(), &a, &i, &d, &p, false));
        let mut seen = vec![];
        while !h.is_finished() {
            seen.push((prog.done_bytes.load(Relaxed), prog.total_bytes.load(Relaxed)));
            std::thread::sleep(Duration::from_millis(20));
        }
        (seen, h.join().unwrap())
    }

    /// A made-up archive of eight files of 200000 bytes in a folder, made by 7-Zip; None when 7-Zip is not installed.
    fn made_up(d: &Path) -> Option<PathBuf> {
        find_7z()?;
        std::fs::create_dir_all(d.join("src/pack")).unwrap();
        for i in 1..=8 {
            std::fs::write(d.join(format!("src/pack/f{i}.bin")), vec![0u8; 200_000]).unwrap();
        }
        let zip = d.join("pack.zip");
        create(&zip, &[d.join("src/pack")], Format::Zip, &mut |_| {}).unwrap();
        Some(zip)
    }

    #[test]
    fn the_progress_rises_to_the_total_from_the_archives_own_listing() {
        let s = Scratch::new("progress-rises");
        let Some(zip) = made_up(&s.0) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let guard = slow_guard(&s.0);
        let (prog, dest) = (Arc::new(Progress::default()), s.0.join("out"));
        let (seen, r) = watched(Some(guard), &zip, "", &dest, &prog);
        r.unwrap();
        assert_eq!((prog.total_bytes.load(Relaxed), prog.total_files.load(Relaxed)), (1_600_000, 8), "the listing's sizes");
        assert!(!prog.scanning.load(Relaxed));
        let done: Vec<u64> = seen.iter().map(|s| s.0).filter(|&b| b > 0 || seen.len() > 1).collect();
        assert!(done.windows(2).all(|w| w[0] <= w[1]), "it only goes up: {done:?}");
        assert!(done.iter().any(|&b| b > 0 && b < 1_600_000), "readings on the way: {done:?}");
        assert!(done.iter().all(|&b| b <= 1_600_000));
        assert_eq!((prog.done_bytes.load(Relaxed), prog.done_files.load(Relaxed)), (1_600_000, 8), "100 percent when it ended");
        assert_eq!(std::fs::read_dir(dest.join("pack")).map(|d| d.count()).unwrap_or(0), 0, "the stand-in unpacked flat");
        assert!(
            dest.join("f8.bin").is_file()
                && !std::fs::read_dir(&dest).unwrap().any(|e| { e.unwrap().file_name().to_string_lossy().starts_with(".minos-tmp") })
        );
    }

    #[test]
    fn one_entrys_total_counts_only_what_is_under_it() {
        let s = Scratch::new("progress-entry");
        let Some(zip) = made_up(&s.0) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        assert_eq!(expected(&zip, ""), (1_600_000, 8));
        assert_eq!(expected(&zip, "pack"), (1_600_000, 8));
        assert_eq!(expected(&zip, "pack/f3.bin"), (200_000, 1));
        assert_eq!(expected(&zip, "pac"), (0, 0), "a name that only starts like a folder is not under it");
        // 7-Zip itself unpacks it and the counters end at the total
        let prog = Progress::default();
        extract_job(None, &zip, "", &s.0.join("seven"), &prog, false).unwrap();
        assert_eq!((prog.done_bytes.load(Relaxed), prog.total_bytes.load(Relaxed)), (1_600_000, 1_600_000));
        assert_eq!(std::fs::metadata(s.0.join("seven/pack/f8.bin")).unwrap().len(), 200_000);
    }

    #[test]
    fn one_folder_through_the_guard_counts_the_whole_archive_which_is_what_it_unpacks() {
        let s = Scratch::new("progress-guarded-entry");
        let Some(zip) = made_up(&s.0) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let (prog, dest) = (Arc::new(Progress::default()), s.0.join("out"));
        let (seen, r) = watched(Some(slow_guard(&s.0)), &zip, "pack", &dest, &prog);
        assert_eq!(r, Err("pack is not in the archive".into()), "the stand-in unpacked flat");
        assert_eq!((prog.total_bytes.load(Relaxed), prog.total_files.load(Relaxed)), (1_600_000, 8));
        assert!(seen.iter().all(|s| s.0 <= 1_600_000 && s.1 <= 1_600_000), "never more done than there is: {seen:?}");
    }

    #[test]
    fn an_encrypted_zip_says_it_needs_a_password_and_leaves_no_empty_folders() {
        let s = Scratch::new("guard-password");
        let Some(seven) = find_7z() else { return eprintln!("SKIPPED: 7-Zip not installed") };
        std::fs::create_dir_all(s.0.join("trip/photos")).unwrap();
        std::fs::write(s.0.join("trip/photos/a.txt"), "a").unwrap();
        let made = Command::new(seven).args(["a", "-tzip", "-psecret", "trip.zip", "trip"]).current_dir(&s.0).output().unwrap();
        assert!(made.status.success());
        let guard = stand_in(&s.0);
        for inner in ["", "trip", "trip/photos"] {
            let e = extract_job(Some(&guard), &s.0.join("trip.zip"), inner, &s.0.join("out"), &Progress::default(), false);
            assert_eq!(e, Err(NEEDS_PASSWORD.into()), "{inner:?}");
            assert!(!s.0.join("out").exists());
        }
        assert!(!s.0.join("calls").exists(), "the guard is not even started");
    }

    #[test]
    fn a_damaged_answer_of_the_guard_is_not_taken_for_done() {
        let s = Scratch::new("guard-damaged");
        for (i, answer) in ["", "{\"files\":[{\"clamav\":\"not-ful", "{\"refused\":{\"why\":\"x\"}}"].iter().enumerate() {
            let guard = script(&s.0, &format!("guard{i}"), &format!("#!/bin/sh\nfor last; do :; done\nmkdir \"$last\"\necho '{answer}'\n"));
            let e = extract_job(Some(&guard), &s.0.join("a.zip"), "", &s.0.join("out"), &Progress::default(), false);
            assert_eq!(e, Err("Heimdall's file guard failed".into()), "{answer}");
            assert!(!s.0.join("out").exists());
        }
    }

    #[test]
    fn an_archive_that_cannot_be_listed_has_an_unknown_total_and_still_counts_what_came_out() {
        let s = Scratch::new("progress-unknown");
        let zip = s.0.join("odd.zip");
        std::fs::write(&zip, b"not an archive").unwrap();
        let (prog, dest) = (Arc::new(Progress::default()), s.0.join("out"));
        let (seen, r) = watched(Some(slow_guard(&s.0)), &zip, "", &dest, &prog);
        r.unwrap();
        assert_eq!(prog.total_bytes.load(Relaxed), 0, "unknown");
        assert!(seen.iter().all(|s| s.1 == 0));
        assert!(seen.iter().any(|s| s.0 > 0), "the bytes that came out are still counted: {seen:?}");
        assert_eq!(prog.done_bytes.load(Relaxed), 0, "and with no total there is nothing to complete");
    }

    #[test]
    fn a_failure_keeps_its_reason_and_leaves_only_what_was_there() {
        let s = Scratch::new("progress-failed");
        let guard = stand_in(&s.0);
        let dest = s.0.join("Downloads");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("mine.txt"), "mine").unwrap();
        let prog = Progress::default();
        let e = extract_job(Some(&guard), &s.0.join("bomb.zip"), "", &dest, &prog, false).unwrap_err();
        assert!(e.contains("Heimdall refused it: too large when unpacked"), "{e}");
        assert_ne!(e, STOPPED);
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 1, "only the user's own file");
        assert!(dest.exists(), "a refusal keeps a folder that was there before");
    }

    #[test]
    fn cancel_kills_the_tool_and_removes_only_the_fresh_folder() {
        let s = Scratch::new("progress-cancel");
        let Some(zip) = made_up(&s.0) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let guard = slow_guard(&s.0);
        // into a folder the user already has: their file stays, the half-made staging folder goes
        let there = s.0.join("Downloads");
        std::fs::create_dir_all(&there).unwrap();
        std::fs::write(there.join("keep.txt"), "mine").unwrap();
        // and into a new folder: gone again
        let new = s.0.join("pack");
        for dest in [&there, &new] {
            let (a, d, g) = (zip.clone(), dest.clone(), guard.clone());
            let prog = Arc::new(Progress::default());
            let p = prog.clone();
            let h = std::thread::spawn(move || extract_job(Some(&g), &a, "", &d, &p, false));
            let t = Instant::now();
            while prog.done_bytes.load(Relaxed) == 0 {
                assert!(t.elapsed() < Duration::from_secs(20), "it never started");
                std::thread::sleep(Duration::from_millis(20));
            }
            prog.cancel.store(true, Relaxed);
            assert_eq!(h.join().unwrap(), Err(STOPPED.to_string()));
            let pid = std::fs::read_to_string(s.0.join("pid")).unwrap();
            assert!(!Path::new("/proc").join(pid.trim()).exists(), "the tool is gone");
        }
        assert_eq!(std::fs::read_to_string(there.join("keep.txt")).unwrap(), "mine");
        assert_eq!(std::fs::read_dir(&there).unwrap().count(), 1, "nothing of the half-made extraction is left");
        assert!(!new.exists(), "the folder it made is removed");
    }

    /// A stand-in for a file guard that knows `--file` (HEI-118): it writes down how it was called, and gives that one file, with
    /// the text "one"; the scanner did not check a film in full.
    pub(crate) fn one_file_guard(dir: &Path) -> PathBuf {
        script(
            dir,
            "onefile",
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in *--file*) ;; *) exit 9;; esac\nwhile [ \"$1\" != --file ]; do shift; done\nout=\"$5/$2\"\nmkdir -p \"$(dirname \"$out\")\" && echo one > \"$out\"\ncase \"$2\" in *film*) c=not-fully-scanned;; *) c=clean;; esac\necho \"{{\\\"files\\\":[{{\\\"path\\\":\\\"$out\\\",\\\"clamav\\\":\\\"$c\\\"}}],\\\"refused\\\":null}}\"\n",
                dir.join("calls").display()
            ),
        )
    }

    /// The files of `src`, packed by 7-Zip as `d/name`.
    pub(crate) fn packed(d: &Path, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let src = d.join(format!("src-{name}"));
        for (f, text) in files {
            std::fs::create_dir_all(src.join(f).parent().unwrap()).unwrap();
            std::fs::write(src.join(f), text).unwrap();
        }
        let tops: BTreeSet<_> = files.iter().map(|(f, _)| src.join(f.split('/').next().unwrap())).collect();
        let format = if name.ends_with(".7z") { Format::SevenZ } else { Format::Zip };
        create(&d.join(name), &tops.into_iter().collect::<Vec<_>>(), format, &mut |_| {}).unwrap();
        d.join(name)
    }

    /// YGG-527: one file is asked of the guard by itself, with the same checks; it lands in the folder when it is pasted, in its
    /// place when it is extracted, and what the scanner did not check in full is known.
    #[test]
    fn one_file_goes_through_the_guard_by_itself() {
        let s = Scratch::new("one-file");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let (guard, to) = (one_file_guard(&s.0), s.0.join("to"));
        let zip = packed(&s.0, "a.zip", &[("docs/note.txt", "n"), ("docs/film.mkv", "f"), ("top.txt", "t")]);
        let run = |inner: &str, put| {
            let prog = Progress::default();
            let at = take_out(Some(&guard), &spec(&zip, &[inner], put, &to), &prog).unwrap();
            assert_eq!(std::fs::read_to_string(&at).unwrap(), "one\n");
            assert_eq!((prog.total_files.load(Relaxed), prog.done_bytes.load(Relaxed)), (1, 1), "counted by itself");
            (at, prog.unscanned.into_inner().unwrap())
        };
        assert_eq!(run("docs/note.txt", Put::Paste), (to.join("note.txt"), vec![]));
        assert_eq!(run("docs/note.txt", Put::Paste), (to.join("note (2).txt"), vec![]), "never over the one that is there");
        assert_eq!(run("docs/film.mkv", Put::Here), (to.join("docs/film.mkv"), vec![to.join("docs/film.mkv")]));
        let calls = std::fs::read_to_string(s.0.join("calls")).unwrap();
        let first = format!("extract --json --file docs/note.txt -- {} {}/.minos-tmp-", zip.display(), to.display());
        assert!(calls.starts_with(&first), "{calls}");
        assert_eq!(calls.lines().count(), 3);
        // a success that names no file is none
        let silent = script(
            &s.0,
            "silent",
            "#!/bin/sh\n[ \"$1\" = extract ] || exit 9\nfor last; do :; done\nmkdir \"$last\"\necho '{\"files\":[],\"refused\":null}'\n",
        );
        let e = take_out(Some(&silent), &spec(&zip, &["top.txt"], Put::Paste, &to), &Progress::default());
        assert_eq!(e, Err("Heimdall's file guard failed".into()));
    }

    /// The files of `src`, packed in `d` by the shell line `made`.
    fn made_by(d: &Path, made: &str) {
        assert!(Command::new("sh").args(["-c", made]).current_dir(d).status().unwrap().success(), "{made}");
    }

    /// 7-Zip opens a ZIP, a tar and a compressed file under any name, also behind bytes of something else.
    #[test]
    fn what_the_guard_unpacks_goes_through_it_under_any_name() {
        let s = Scratch::new("any-name");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        packed(&s.0, "a.zip", &[("note.txt", "n")]);
        packed(&s.0, "real.7z", &[("note.txt", "n")]);
        made_by(
            &s.0,
            "cp src-a.zip/note.txt . && tar cf t.tar note.txt && tar czf t.tgz note.txt && gzip -nk note.txt && xz -k note.txt \
             && cp a.zip z.7z && cp a.zip z.rar && cp a.zip z.iso && cp a.zip z.cbr && cp t.tar t.7z && cp t.tgz tgz.cpio && cp note.txt.xz x.rar \
             && { printf PK00; cat a.zip; } > pk00.7z && { echo MZ; cat a.zip; } > stub.cbr && cp real.7z r.rar && cp real.7z r.cbr",
        );
        let to = s.0.join("to");
        let run = |guard: &Path, name: &str, inner: &[&str]| {
            let prog = Progress::default();
            let r = take_out(Some(guard), &spec(&s.0.join(name), inner, Put::Paste, &to), &prog);
            let _ = std::fs::remove_dir_all(&to);
            (r.is_ok(), std::fs::read_to_string(s.0.join("calls")).unwrap_or_default().lines().count())
        };
        let guard = stand_in(&s.0);
        for (n, name) in ["z.7z", "z.rar", "z.iso", "z.cbr", "t.7z", "tgz.cpio", "x.rar", "pk00.7z", "stub.cbr"].iter().enumerate() {
            assert_eq!(run(&guard, name, &[]), (true, n + 1), "all of {name}");
        }
        let guard = one_file_guard(&s.0);
        for (n, name) in ["z.7z", "z.rar", "z.iso", "z.cbr", "t.7z", "pk00.7z", "stub.cbr"].iter().enumerate() {
            assert_eq!(run(&guard, name, &["note.txt"]), (true, n + 1), "one file of {name}");
        }
        // what it does not unpack stays 7-Zip's
        for name in ["real.7z", "r.rar", "r.cbr"] {
            assert_eq!((run(&guard, name, &[]), run(&guard, name, &["note.txt"])), ((true, 7), (true, 7)), "{name}");
        }
    }

    /// What is named like a ZIP, a tar or a compressed file and is something else is refused, and 7-Zip does not get it.
    #[test]
    fn a_name_that_heimdall_vouches_for_is_never_unpacked_past_it() {
        let s = Scratch::new("vouched");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        packed(&s.0, "real.7z", &[("note.txt", "n")]);
        let refuses = "#!/bin/sh\necho '{\"files\":[],\"refused\":\"Heimdall does not open 7z archives\",\"kind\":\"other\"}'; exit 1\n";
        let guard = script(&s.0, "refuses", refuses);
        for ending in ["zip", "tar", "tar.gz", "jar", "apk", "cbz"] {
            let a = s.0.join(format!("a.{ending}"));
            std::fs::copy(s.0.join("real.7z"), &a).unwrap();
            for inner in [&[][..], &["note.txt"]] {
                let prog = Progress::default();
                let r = take_out(Some(&guard), &spec(&a, inner, Put::Paste, &s.0.join("to")), &prog);
                assert_eq!(r, Err("Heimdall refused it: Heimdall does not open 7z archives".into()), "{ending}");
                assert!(prog.refused.lock().unwrap().is_some() && !s.0.join("to").exists(), "{ending}: the pop-up says it");
            }
        }
    }

    /// The header of a .gz can store another name. In the list, opened and extracted, the file in it has the archive's own.
    #[test]
    fn the_file_in_a_gz_has_one_name() {
        let s = Scratch::new("gz-name");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        made_by(
            &s.0,
            "echo pdf > report.pdf && gzip report.pdf && mv report.pdf.gz download.gz && cp download.gz odd.cbr \
             && tar cf y.tar download.gz && gzip y.tar && mv y.tar.gz x.tgz",
        );
        let guard = one_file_guard(&s.0);
        for (name, one) in [("download.gz", "download"), ("odd.cbr", "odd.cbr.out"), ("x.tgz", "download.gz")] {
            let a = s.0.join(name);
            assert_eq!(names(&children(&a, &list_cached(&a).unwrap(), "")), [(one.to_string(), false)], "{name}");
            let _ = std::fs::remove_file(s.0.join("calls"));
            for (guard, inner) in [(Some(&guard), &[one][..]), (None, &[one]), (None, &[])] {
                let to = s.0.join("to");
                let r = take_out(guard.map(PathBuf::as_path), &spec(&a, inner, Put::Paste, &to), &Progress::default());
                assert_eq!(r, Ok(to.join(one)), "{name}, guarded {}, {inner:?}", guard.is_some());
                std::fs::remove_dir_all(&to).unwrap();
            }
            let calls = std::fs::read_to_string(s.0.join("calls")).unwrap();
            assert!(calls.starts_with(&format!("extract --json --file {one} -- ")), "{calls}");
        }
    }

    /// 7-Zip takes a "*" in the archive's own name for others beside it, unless it is told not to.
    #[test]
    fn an_archive_with_a_star_in_its_name_is_listed_alone() {
        let s = Scratch::new("star");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        packed(&s.0, "a!.7z", &[("other.txt", "o")]);
        std::fs::rename(packed(&s.0, "b.zip", &[("mine.txt", "m")]), s.0.join("a*.7z")).unwrap();
        let list = list_cached(&s.0.join("a*.7z")).unwrap();
        assert_eq!(list.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["mine.txt"]);
    }

    /// The comment of a ZIP is text of its maker, and 7-Zip prints it in front of the list.
    #[test]
    fn a_comment_lists_nothing() {
        let s = Scratch::new("comment");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let comment = b"\n----------\nPath = fake.txt\nSize = 3\n\n--\nType = 7z\n";
        let mut zip = zip_claiming("real.txt", b"r", 1);
        let end = zip.len() - 2;
        zip[end] = comment.len() as u8;
        zip.extend(comment);
        std::fs::write(s.0.join("a.cbr"), zip).unwrap();
        let list = list_cached(&s.0.join("a.cbr")).unwrap();
        assert_eq!(list.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["real.txt"]);
        let guard = stand_in(&s.0);
        take_out(Some(&guard), &spec(&s.0.join("a.cbr"), &[], Put::Here, &s.0.join("to")), &Progress::default()).unwrap();
        assert!(s.0.join("calls").exists(), "it is a ZIP all the same");
    }

    /// A Heimdall from before HEI-118 ends with 2 and its help on stderr when it is asked for one file. Then all of the archive
    /// goes through it, and the file is picked from that: 7-Zip is never asked to unpack.
    #[test]
    fn an_older_guard_unpacks_all_of_it_and_the_file_is_picked() {
        let s = Scratch::new("one-file-older");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let guard = script(
            &s.0,
            "older",
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in *--file*) echo 'usage: heimdall-fileguard extract' >&2; exit 2;; *bad.zip*) echo '{{\"refused\":\"a name leaves the folder (zip slip)\",\"kind\":\"escape\"}}'; exit 1;; esac\nmkdir \"$5\" && mkdir \"$5/docs\" && echo n > \"$5/docs/note.txt\" && echo t > \"$5/top.txt\" && echo one > \"$5/notes\"\necho '{{\"files\":[],\"refused\":null}}'\n",
                s.0.join("calls").display()
            ),
        );
        let files = [("docs/note.txt", "n"), ("top.txt", "t")];
        let (zip, bad, to) = (packed(&s.0, "a.zip", &files), packed(&s.0, "bad.zip", &files), s.0.join("to"));
        let run = |archive: &Path, inner: &str| {
            let prog = Progress::default();
            let r = take_out(Some(&guard), &spec(archive, &[inner], Put::Paste, &to), &prog);
            (r, prog.total_files.load(Relaxed), prog.refused.into_inner().unwrap().is_some())
        };
        assert_eq!(run(&zip, "docs/note.txt"), (Ok(to.join("note.txt")), 2, false), "all of it is counted");
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1, "only the one that was asked for");
        assert_eq!(run(&bad, "top.txt"), (Err("Heimdall refused it: a name leaves the folder (zip slip)".into()), 2, true));
        assert_eq!(std::fs::read_to_string(s.0.join("calls")).unwrap().lines().count(), 4);
        // of a compressed tar it gives what is in it, and so does the list; a file that is compressed by itself comes out too
        for (made, gz, name, want) in [
            ("tar czf pack.tar.gz top.txt", "pack.tar.gz", "top.txt", Ok(to.join("top.txt"))),
            ("cp top.txt notes && gzip notes", "notes.gz", "notes", Ok(to.join("notes"))),
        ] {
            assert!(Command::new("sh").args(["-c", made]).current_dir(s.0.join("src-a.zip")).status().unwrap().success());
            assert_eq!(run(&s.0.join("src-a.zip").join(gz), name).0, want, "{name}");
        }
    }

    /// Several items of one archive are one run of the guard over all of it: its virus scanner alone takes seconds to start.
    #[test]
    fn several_items_of_an_archive_are_unpacked_in_one_run() {
        let s = Scratch::new("several");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let zip = packed(&s.0, "mod.zip", &[("a.txt", "a"), ("sub/b.txt", "b"), ("c.txt", "c")]);
        let (guard, to, prog) = (stand_in(&s.0), s.0.join("to"), Progress::default());
        let at = take_out(Some(&guard), &spec(&zip, &["a.txt", "sub/b.txt"], Put::Paste, &to), &prog).unwrap();
        assert_eq!((at, prog.total_files.load(Relaxed)), (to.clone(), 3));
        assert!(to.join("a.txt").is_file() && to.join("b.txt").is_file());
        assert_eq!(std::fs::read_to_string(s.0.join("calls")).unwrap().lines().count(), 1);
        // for each archive one, and what is in none is told apart
        let paths = [zip.join("a.txt"), s.0.join("mine.txt"), zip.join("sub"), zip.clone(), s.0.join("x.zip/y")];
        let (specs, others) = out_of_archives(&paths, Put::Paste, Some(&to));
        assert_eq!(specs, [spec(&zip, &["a.txt", "sub"], Put::Paste, &to)]);
        assert_eq!(others, [paths[1].clone(), zip, paths[4].clone()], "a path in no archive that is there is an ordinary one");
        assert_eq!(out_of_archives(&paths[..1], Put::NewFolder, None).0[0].dest, s.0, "beside the archive");
    }

    /// Extract to a new folder: by what comes out, which the listing of a compressed tar does not say.
    /// Many a ZIP has a folder only as the start of its files' names, without an entry of its own.
    #[test]
    fn a_folder_that_only_its_files_name_comes_out() {
        let s = Scratch::new("bare");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let (zip, to) = (s.0.join("bare.zip"), s.0.join("to"));
        std::fs::write(&zip, zip_claiming("trip/photos/a.txt", b"a", 1)).unwrap();
        assert!(list_cached(&zip).unwrap().iter().all(|e| !e.is_dir), "only the file is listed");
        assert_eq!(take_out(None, &spec(&zip, &["trip"], Put::Paste, &to), &Progress::default()), Ok(to.join("trip")));
        assert!(to.join("trip/photos/a.txt").is_file());
        // a folder below another comes without that one, and a name that is taken gets a number
        for (n, name) in ["photos", "photos (2)"].into_iter().enumerate() {
            let at = take_out(None, &spec(&zip, &["trip/photos"], Put::Paste, &to), &Progress::default());
            assert_eq!(at, Ok(to.join(name)));
            assert!(to.join(name).join("a.txt").is_file());
            assert_eq!(std::fs::read_dir(&to).unwrap().count(), 2 + n);
        }
    }

    /// YGG-576: a compressed tar is shown, and taken out of, as the tar in it. What is no tar stays the one file.
    #[test]
    fn a_compressed_tar_shows_what_is_in_it() {
        let s = Scratch::new("tar-in");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        made_by(
            &s.0,
            "mkdir -p trip/photos && echo a > trip/photos/a.txt && echo bb > trip/b.txt && echo c > c.txt \
             && tar czf t.tar.gz trip c.txt && tar cJf T.TXZ ./trip ./c.txt && head -c 5000 /dev/urandom > noise \
             && gzip -c noise > noise.tar.gz && head -c 100 t.tar.gz > cut.tar.gz && printf '' | gzip > none.tgz",
        );
        for name in ["t.tar.gz", "T.TXZ"] {
            let (a, to) = (s.0.join(name), s.0.join(format!("to-{name}")));
            let list = list_cached(&a).unwrap();
            assert_eq!(names(&children(&a, &list, "")), [("c.txt".into(), false), ("trip".into(), true)], "{name}");
            assert_eq!(names(&children(&a, &list, "trip")), [("b.txt".into(), false), ("photos".into(), true)], "{name}");
            assert_eq!(list.iter().find(|e| e.path == "trip/b.txt").unwrap().size, 3);
            let take = |inner: &[&str], put| take_out(None, &spec(&a, inner, put, &to), &Progress::default());
            assert_eq!(take(&["trip/photos"], Put::Paste), Ok(to.join("photos")));
            assert_eq!(take(&["trip/b.txt"], Put::Paste), Ok(to.join("b.txt")));
            assert_eq!(std::fs::read_dir(&to).unwrap().count(), 2, "only what was asked for");
            assert_eq!(std::fs::read_to_string(to.join("photos/a.txt")).unwrap(), "a\n");
            assert_eq!(take(&[], Put::NewFolder), Ok(to.join(folder_name(&a))));
            assert!(to.join(folder_name(&a)).join("trip/photos/a.txt").is_file());
            // the guard is asked for the file by its path in the tar
            let r = take_out(Some(&one_file_guard(&s.0)), &spec(&a, &["trip/b.txt"], Put::Paste, &to), &Progress::default());
            assert_eq!(r, Ok(to.join("b (2).txt")));
            assert!(std::fs::read_to_string(s.0.join("calls")).unwrap().contains("--file trip/b.txt -- "));
        }
        for (name, one) in [("noise.tar.gz", "noise.tar"), ("none.tgz", "none.tar")] {
            let (a, to) = (s.0.join(name), s.0.join("whole"));
            assert_eq!(names(&children(&a, &list_cached(&a).unwrap(), "")), [(one.to_string(), false)], "{name}");
            assert_eq!(take_out(None, &spec(&a, &[], Put::Here, &to), &Progress::default()), Ok(to.join(one)));
        }
        assert_eq!(std::fs::read(s.0.join("whole/noise.tar")).unwrap(), std::fs::read(s.0.join("noise")).unwrap());
        let cut = list_cached(&s.0.join("cut.tar.gz"));
        assert!(cut.as_ref().is_err_and(|e| e.contains("Unexpected end of data")), "{cut:?}");
        let stop = Progress::default();
        stop.cancel.store(true, Relaxed);
        std::fs::copy(s.0.join("t.tar.gz"), s.0.join("u.tar.gz")).unwrap();
        assert_eq!(listing(&s.0.join("u.tar.gz"), true, &stop).unwrap_err(), STOPPED);
    }

    /// An RPM package of `payload`, compressed as `how`.
    fn rpm(how: &str, payload: &[u8]) -> Vec<u8> {
        let header = |tags: &[(u32, &[u8])]| {
            let (mut index, mut store) = (vec![], vec![]);
            for (tag, value) in tags {
                // a number is asked for as four bytes, words end with a zero
                let kind: u32 = if *tag == 1000 && value.len() == 4 { 4 } else { 6 };
                index.extend([*tag, kind, store.len() as u32, 1].iter().flat_map(|n| n.to_be_bytes()));
                store.extend_from_slice(value);
            }
            let sizes = [tags.len() as u32, store.len() as u32].map(u32::to_be_bytes).concat();
            [&[0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0], &sizes[..], &index, &store].concat()
        };
        let how = format!("{how}\0");
        let h =
            header(&[(1000, b"pack\0"), (1001, b"1\0"), (1002, b"1\0"), (1022, b"x86_64\0"), (1124, b"cpio\0"), (1125, how.as_bytes())]);
        let mut signed = header(&[(1000, &((h.len() + payload.len()) as u32).to_be_bytes())]);
        signed.resize(signed.len().next_multiple_of(8), 0);
        let mut lead = vec![0xed, 0xab, 0xee, 0xdb, 3, 0, 0, 0, 0, 1];
        lead.extend(b"pack-1-1");
        lead.resize(76, 0);
        lead.extend([0, 1, 0, 5]);
        lead.resize(96, 0);
        [lead, signed, h, payload.to_vec()].concat()
    }

    /// YGG-576: the files of an RPM package are one compressed cpio archive, which 7-Zip gives no name. The list was empty.
    #[test]
    fn an_rpm_package_shows_its_payload() {
        let s = Scratch::new("rpm");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        made_by(&s.0, "echo files > p && gzip -c p > p.gzip && xz -c p > p.xz");
        for how in ["gzip", "xz"] {
            let (a, to) = (s.0.join(format!("{how}.rpm")), s.0.join(how));
            std::fs::write(&a, rpm(how, &std::fs::read(s.0.join(format!("p.{how}"))).unwrap())).unwrap();
            let one = "pack-1-1.x86_64.cpio";
            assert_eq!(names(&children(&a, &list_cached(&a).unwrap(), "")), [(one.to_string(), false)], "{how}");
            for inner in [&[][..], &[one]] {
                assert_eq!(take_out(None, &spec(&a, inner, Put::Paste, &to), &Progress::default()), Ok(to.join(one)));
                assert_eq!(std::fs::read_to_string(to.join(one)).unwrap(), "files\n");
                std::fs::remove_dir_all(&to).unwrap();
            }
        }
    }

    /// YGG-576: links and the like are never unpacked by the guard. What was asked for and is not there is named.
    #[test]
    fn what_the_guard_left_out_is_known() {
        let s = Scratch::new("left-out");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let guard = script(
            &s.0,
            "leaves",
            "#!/bin/sh\nmkdir -p \"$5/sub\" && echo a > \"$5/a.txt\" && echo b > \"$5/sub/b.txt\"\necho '{\"files\":[],\"refused\":null,\"skipped\":[{\"name\":\"l\",\"reason\":\"a link\"},{\"name\":\"sub/m\",\"reason\":\"a device\"}]}'\n",
        );
        let zip = packed(&s.0, "a.zip", &[("a.txt", "a"), ("sub/b.txt", "b"), ("sub/c.txt", "c"), ("l", "l"), ("sub/m", "m")]);
        let left = |inner: &[&str]| {
            let prog = Progress::default();
            take_out(Some(&guard), &spec(&zip, inner, Put::Paste, &s.0.join("to")), &prog).unwrap();
            assert_eq!((prog.done_files.load(Relaxed), prog.total_files.load(Relaxed)), (3, 3), "what came out is counted");
            prog.left_out.into_inner().unwrap()
        };
        let (l, m) = (("l".to_string(), "a link".to_string()), ("sub/m".to_string(), "a device".to_string()));
        assert_eq!(left(&[]), [l, m.clone()]);
        assert_eq!(left(&["sub"]), [m], "of what was asked for alone");
    }

    #[test]
    fn a_new_folder_is_made_unless_one_thing_comes_out() {
        let s = Scratch::new("new-folder");
        let (guard, to) = (stand_in(&s.0), s.0.join("to"));
        let run =
            |name: &str, inner: &[&str]| take_out(Some(&guard), &spec(&s.0.join(name), inner, Put::NewFolder, &to), &Progress::default());
        assert_eq!(run("pack.tar.gz", &[]), Ok(to.join("pack")));
        assert!(to.join("pack/a.txt").is_file() && to.join("pack/sub/b.txt").is_file());
        assert_eq!(run("pack.zip", &[]), Ok(to.join("pack (2)")));
        assert_eq!(run("one.zip", &["sub"]), Ok(to.join("one")), "what was picked is in it too");
        assert!(to.join("one/sub/b.txt").is_file());
        // a single folder needs no other around it
        let one = script(
            &s.0,
            "single",
            "#!/bin/sh\nmkdir \"$5\" && mkdir \"$5/trip\" && echo a > \"$5/trip/a.txt\"\necho '{\"refused\":null}'\n",
        );
        let at = take_out(Some(&one), &spec(&s.0.join("t.zip"), &[], Put::NewFolder, &to), &Progress::default());
        assert_eq!(at, Ok(to.join("trip")));
        assert!(to.join("trip/a.txt").is_file() && !to.join("t").exists());
    }

    /// 7-Zip finds an item only by the very name in the archive, and a "*" in it is no wildcard.
    #[test]
    fn seven_zip_gives_the_very_item_that_was_asked_for() {
        let s = Scratch::new("very-names");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let out = |a: &Path, inner: &str| {
            let to = s.0.join("to");
            let r = take_out(None, &spec(a, &[inner], Put::Here, &to), &Progress::default());
            let all = tree_size(&to).1;
            let _ = std::fs::remove_dir_all(&to);
            (r.map(|at| at.strip_prefix(&to).unwrap().to_path_buf()), all)
        };
        let a = packed(&s.0, "a.7z", &[("a*b.txt", "star"), ("axb.txt", "x"), ("-x", "dash"), ("@list", "at"), (" lead", "space")]);
        for name in ["a*b.txt", "-x", "@list", " lead"] {
            assert!(list_cached(&a).unwrap().iter().any(|e| e.path == name), "{name:?} is listed as it is");
            assert_eq!(out(&a, name), (Ok(name.into()), 1), "{name}");
        }
        sevenzip_extract(&a, &["a*b.txt"], &s.0.join("star"), &Progress::default()).unwrap();
        assert_eq!(tree_size(&s.0.join("star")).1, 1, "nothing else is unpacked for it");
        assert_eq!(out(&a, "gone"), (Err("gone is not in the archive".into()), 0));
        // a tar made of "./docs" and a file compressed by itself, of which 7-Zip does not say the name
        std::fs::create_dir_all(s.0.join("docs")).unwrap();
        std::fs::write(s.0.join("docs/note.txt"), "n").unwrap();
        for (made, name, top, file) in [
            ("tar cf dot.tar ./docs", "dot.tar", ("docs", true), "docs/note.txt"),
            ("xz -k docs/note.txt && mv docs/note.txt.xz .", "note.txt.xz", ("note.txt", false), "note.txt"),
        ] {
            assert!(Command::new("sh").args(["-c", made]).current_dir(&s.0).status().unwrap().success());
            let a = s.0.join(name);
            assert_eq!(names(&children(&a, &list_cached(&a).unwrap(), "")), [(top.0.to_string(), top.1)], "{name}");
            assert_eq!(out(&a, file), (Ok(file.into()), 1), "{name}");
        }
    }

    /// YGG-378: the window asks what is inside an archive again and again. A drive that may stall is not asked for that: what the
    /// last listing found there counts, and where it found nothing the name.
    #[test]
    fn what_is_in_an_archive_is_told_without_its_drive() {
        let s = Scratch::new("looked");
        let (one, two) = (s.0.join("a.zip"), s.0.join("b.zip"));
        for (zip, folder) in [(&one, &two), (&two, &one)] {
            std::fs::write(zip, "PK").unwrap();
            std::fs::create_dir(folder).unwrap();
            note_listed(&crate::listing::read_dir(&s.0).unwrap(), true);
            // from here on it does not answer
            std::fs::remove_file(zip).unwrap();
            std::fs::remove_dir(folder).unwrap();
            assert_eq!((split(&zip.join("docs")), split(&folder.join("x"))), (Some((zip.clone(), "docs".into())), None));
            assert!(inside(&zip.join("docs")) && !inside(zip) && opens(zip) && !opens(&zip.join("in.zip")));
            assert_eq!(item(&zip.join("docs/in.zip")), Some((zip.clone(), "docs/in.zip".into())));
        }
        // it was asked for them again, and nothing was there
        assert_eq!((split_anew(&one), split_anew(&two)), (None, None));
        let looked = LOOKED.lock().unwrap();
        assert!(!looked.contains_key(&one) && !looked.contains_key(&two));
    }

    /// On a disk of this computer what is there now counts, whatever was there before: the archive that is gone, that is there
    /// again, and the folder that took its name.
    #[test]
    fn an_archive_that_went_and_came_back_is_one_again() {
        let s = Scratch::new("back");
        let (zip, note) = (s.0.join("a.zip"), s.0.join("a.zip/note.txt"));
        for _ in 0..2 {
            std::fs::write(&zip, "PK").unwrap();
            assert_eq!(split_anew(&zip), Some((zip.clone(), String::new())));
            assert!(inside(&note));
            std::fs::remove_file(&zip).unwrap();
            assert_eq!((split(&zip), split_anew(&zip), split(&zip)), (None, None, None), "gone");
        }
        std::fs::write(&zip, "PK").unwrap();
        assert_eq!((split(&zip), item(&note)), (Some((zip.clone(), String::new())), Some((zip.clone(), "note.txt".into()))), "back");
        std::fs::remove_file(&zip).unwrap();
        std::fs::create_dir(&zip).unwrap();
        assert_eq!((split(&zip), item(&note)), (None, None), "a folder now");
    }

    #[test]
    fn a_listing_can_be_given_up() {
        let s = Scratch::new("listing-stopped");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let (zip, prog) = (packed(&s.0, "a.zip", &[("a.txt", "a")]), Progress::default());
        prog.cancel.store(true, Relaxed);
        assert_eq!(list_until(&zip, &prog), Err(STOPPED.into()));
        assert_eq!(list_cached(&zip).unwrap().len(), 1, "that is not remembered");
        // taking something out waits for the listing first
        std::fs::write(&zip, zip_claiming("b.txt", b"b", 1)).unwrap();
        assert_eq!(take_out(None, &spec(&zip, &[], Put::Here, &s.0.join("to")), &prog), Err(STOPPED.into()));
        assert!(!s.0.join("to").exists());
    }

    #[test]
    fn an_extraction_that_waits_for_its_turn_can_be_stopped() {
        let s = Scratch::new("turn-stopped");
        if find_7z().is_none() {
            return eprintln!("SKIPPED: 7-Zip not installed");
        }
        let (zip, prog) = (packed(&s.0, "a.zip", &[("a.txt", "a")]), Progress::default());
        let turn = yggdrasil_trash::turn::Turn::at(&s.0).unwrap();
        let (out, start) = (s.0.join("out"), Instant::now());
        let stopped = std::thread::scope(|t| {
            let took = t.spawn(|| take_out(None, &spec(&zip, &[], Put::Here, &out), &prog));
            std::thread::sleep(Duration::from_millis(500));
            prog.stop();
            took.join().unwrap()
        });
        assert_eq!((stopped, out.exists()), (Err(STOPPED.into()), false));
        assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
        drop(turn);
    }

    #[test]
    fn extension_detection() {
        assert!(is_archive_name(Path::new("a.ZIP")));
        assert!(is_archive_name(Path::new("a.tar.gz")));
        assert!(is_archive_name(Path::new("a.rar")));
        assert!(!is_archive_name(Path::new("a.docx")));
        assert!(!is_archive_name(Path::new("zip")));
    }

    #[test]
    fn the_archive_file_itself_is_not_inside_it() {
        let d = std::env::temp_dir().join(format!("minos-inside-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let zip = d.join("Drivers 2.08.zip");
        std::fs::write(&zip, b"PK").unwrap();
        assert_eq!(split(&zip), Some((zip.clone(), String::new())), "browsing the archive's top");
        assert!(!inside(&zip), "the zip file itself moves, renames and deletes like any file");
        assert!(inside(&zip.join("setup/readme.txt")));
        assert!(!inside(&d.join("folder.zip.d/file")) && !inside(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn parses_real_zip_listing() {
        let e = parse_listing(ZIP);
        let paths: Vec<_> = e.iter().map(|x| x.path.as_str()).collect();
        assert!(paths.contains(&"docs/deep/big.txt"), "{paths:?}");
        assert!(paths.contains(&"readme.txt"));
        let big = e.iter().find(|x| x.path == "docs/deep/big.txt").unwrap();
        assert_eq!((big.size, big.is_dir), (5000, false));
        assert!(e.iter().find(|x| x.path == "docs").unwrap().is_dir);
        assert!(big.modified.is_some());
        assert!(e.iter().any(|x| x.path == "Música/canción.txt"), "unicode names survive");
    }

    #[test]
    fn parses_real_7z_listing_the_same_way() {
        let z = parse_listing(ZIP);
        let s = parse_listing(SEVENZ);
        let key = |v: &[ArcEntry]| {
            let mut k: Vec<_> = v.iter().map(|x| (x.path.clone(), x.size, x.is_dir)).collect();
            k.sort();
            k
        };
        assert_eq!(key(&z), key(&s));
    }

    #[test]
    fn children_of_the_top_and_of_a_subfolder() {
        let e = parse_listing(ZIP);
        let a = Path::new("/x/test.zip");
        let top = children(a, &e, "");
        assert!(names(&top).contains(&("readme.txt".into(), false)));
        assert!(names(&top).contains(&("docs".into(), true)));
        assert_eq!(top.iter().find(|x| x.name == "docs").unwrap().path, a.join("docs"));
        let docs = children(a, &e, "docs");
        assert_eq!(names(&docs).iter().filter(|(n, _)| n == "deep").count(), 1);
        let deep = children(a, &e, "docs/deep");
        assert_eq!(deep.len(), 1);
        assert_eq!(deep[0].size, 5000);
        assert!(children(a, &e, "nope").is_empty());
    }

    #[test]
    fn top_level_names_decide_whether_to_wrap_in_a_folder() {
        let many = parse_listing(ZIP);
        assert_eq!(top_level_names(&many).len(), 4); // docs, empty dir, Música, readme.txt
        let one = vec![
            ArcEntry { path: "trip/a.txt".into(), size: 1, is_dir: false, encrypted: false, modified: None },
            ArcEntry { path: "trip/sub/b.txt".into(), size: 1, is_dir: false, encrypted: false, modified: None },
        ];
        assert_eq!(top_level_names(&one).into_iter().collect::<Vec<_>>(), vec!["trip".to_string()]);
    }

    #[test]
    fn implicit_folders_are_shown() {
        let e = vec![ArcEntry { path: "a/b/c.txt".into(), size: 3, is_dir: false, encrypted: false, modified: None }];
        let top = children(Path::new("/z.zip"), &e, "");
        assert_eq!(names(&top), vec![("a".to_string(), true)]);
    }

    #[test]
    fn split_finds_the_archive_inside_a_path() {
        let d = std::env::temp_dir().join(format!("arc-split-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("real.zip.d")).unwrap();
        std::fs::write(d.join("a.zip"), "x").unwrap();
        assert_eq!(split(&d.join("a.zip")), Some((d.join("a.zip"), String::new())));
        assert_eq!(split(&d.join("a.zip").join("sub").join("deeper")), Some((d.join("a.zip"), "sub/deeper".into())));
        assert_eq!(split(&d.join("real.zip.d")), None);
        std::fs::create_dir_all(d.join("folder.zip")).unwrap(); // a FOLDER named like an archive
        assert_eq!(split(&d.join("folder.zip").join("x")), None);
    }

    #[test]
    fn unsafe_names_are_refused() {
        assert!(safe_inner("docs/a.txt"));
        assert!(!safe_inner("../evil"));
        assert!(!safe_inner("a/../../evil"));
        assert!(!safe_inner("/etc/passwd"));
        assert!(!safe_inner("C:\\x"));
        assert!(!safe_inner(""));
        let e = take_out(None, &spec(Path::new("/x.zip"), &["a", "../evil"], Put::Here, Path::new("/nowhere")), &Progress::default());
        assert_eq!(e, Err("refusing unsafe name inside archive: ../evil".into()));
    }

    #[test]
    fn time_parsing() {
        let t = parse_time("2026-10-10 13:21:59.7960023", 0).unwrap();
        assert_eq!(t.duration_since(UNIX_EPOCH).unwrap().as_secs(), 1_791_638_519);
        assert_eq!(parse_time("2026-10-10 06:21:59", -7 * 3600), Some(t));
        assert!(parse_time("garbage", 0).is_none());
        assert!(parse_time("", 0).is_none());
    }

    /// 7-Zip rewrites one line with backspaces; the percentage is read from it as it comes, also when a read ends in
    /// the middle of it.
    #[test]
    fn progress_is_read_from_the_line_7zip_keeps_rewriting() {
        let mut p = Percent::default();
        let mut seen = vec![];
        p.feed(b"Creating archive: out.zip\n\n  0%\x08\x08\x08\x08    \x08\x08\x08\x08 26% 3 + src/f3", &mut |n| seen.push(n));
        p.feed(b".bin\x08\x08\x08 5", &mut |n| seen.push(n));
        p.feed(b"3% 3 + src/f3.bin\r", &mut |n| seen.push(n));
        p.feed(b" 53% 3 + src/f3.bin\r\nFiles read from disk: 3\nEverything is Ok\n", &mut |n| seen.push(n));
        assert_eq!(seen, [0, 26, 53], "each new percentage once, none from other text");
        // a file name that looks like a percentage is not one
        let mut q = Percent::default();
        q.feed(b" 10% 1 + 99% done.txt\r", &mut |n| seen.push(n));
        assert_eq!(seen.last(), Some(&10));
    }

    /// Real 7-Zip round trip. Skipped (with a message) when 7-Zip is not installed.
    #[test]
    fn real_7zip_round_trip() {
        if find_7z().is_none() {
            eprintln!("SKIPPED: 7-Zip not installed");
            return;
        }
        let d = std::env::temp_dir().join(format!("arc-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/sub dir")).unwrap();
        std::fs::write(d.join("src/a.txt"), "alpha").unwrap();
        std::fs::write(d.join("src/sub dir/b.txt"), "bravo").unwrap();
        let sources = vec![d.join("src")];
        for (fmt, name) in [(Format::Zip, "t.zip"), (Format::SevenZ, "t.7z")] {
            let arc = d.join(name);
            let mut seen = vec![];
            create(&arc, &sources, fmt, &mut |n| seen.push(n)).unwrap();
            assert_eq!(seen.last(), Some(&100), "{name}: a finished archive reports 100%: {seen:?}");
            assert!(seen.windows(2).all(|w| w[0] < w[1]), "{name}: progress only goes up: {seen:?}");
            let l = list_cached(&arc).unwrap();
            assert!(l.iter().any(|e| e.path == "src/a.txt"), "{name}: {l:?}");
            assert!(l.iter().any(|e| e.path == "src/sub dir/b.txt"));
            // no absolute paths inside the archive
            assert!(l.iter().all(|e| !e.path.starts_with('/') && !e.path.contains(':')));
            let flat = d.join(format!("flat-{name}"));
            let one = take_out(None, &spec(&arc, &["src/sub dir/b.txt"], Put::Paste, &flat), &Progress::default()).unwrap();
            assert_eq!((one.as_path(), std::fs::read_to_string(&one).unwrap().as_str()), (flat.join("b.txt").as_path(), "bravo"));
            // 7-Zip itself, whether or not the file guard is installed here (its own test is above)
            extract_job(None, &arc, "", &d.join(format!("all-{name}")), &Progress::default(), false).unwrap();
            assert_eq!(std::fs::read_to_string(d.join(format!("all-{name}/src/a.txt"))).unwrap(), "alpha");
        }
        // a file whose name looks like an option must not be treated as one
        std::fs::write(d.join("-x"), "dash").unwrap();
        create(&d.join("dash.zip"), &[d.join("-x")], Format::Zip, &mut |_| {}).unwrap();
        assert!(list_cached(&d.join("dash.zip")).unwrap().iter().any(|e| e.path == "-x"));
        assert!(list_cached(&d.join("missing.zip")).is_err());
    }
}
