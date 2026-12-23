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
//! Three answers of the guard are kept apart: a refusal (a verdict on the archive, see [`Refusal`]), a failure to do the work
//! (a full disk: no verdict, only an error), and files it unpacked that the virus scanner did not check in full (a note).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::fileops::Progress;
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

/// A real file with an archive extension (so a folder named `x.zip` is still a folder).
pub fn is_archive_file(p: &Path) -> bool {
    is_archive_name(p) && p.is_file()
}

/// `(archive file, folder inside it)` when `path` is inside an archive; `inner` is "" for the top.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    for a in path.ancestors() {
        if is_archive_file(a) {
            let rel = path.strip_prefix(a).ok()?;
            let inner = rel
                .components()
                .filter_map(|c| match c {
                    Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/");
            return Some((a.to_path_buf(), inner));
        }
    }
    None
}

/// Whether `path` is an item *inside* an archive (which is read-only here), as opposed to the archive file itself, which is an
/// ordinary file to move, copy, rename or delete. (`split` answers Some for the archive file too, with "" inside: that is the
/// archive's top when browsing it.) 2026-11-08: zip files could not be moved, cut, renamed or deleted for want of this.
pub fn inside(path: &Path) -> bool {
    split(path).is_some_and(|(_, inner)| !inner.is_empty())
}

/// The 7-Zip executable, if one is installed.
pub fn find_7z() -> Option<&'static PathBuf> {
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
        .as_ref()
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

/// "2026-10-10 13:21:59.7960023" -> time (treated as UTC; 7-Zip does not say).
fn parse_time(s: &str) -> Option<SystemTime> {
    let s = s.trim();
    let (date, time) = s.split_once(' ')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
    let t = time.split('.').next()?;
    let mut tp = t.split(':').map(|x| x.parse::<i64>().ok());
    let (h, mi, se) = (tp.next()??, tp.next()??, tp.next()??);
    let e = civil_to_epoch(y, mo, da, h, mi, se);
    (e >= 0).then(|| UNIX_EPOCH + Duration::from_secs(e as u64))
}

/// Parse `7z l -slt -ba` output: blocks of `Key = Value` lines separated by blank lines.
pub fn parse_listing(text: &str) -> Vec<ArcEntry> {
    let mut out = Vec::new();
    let mut cur: BTreeMap<&str, &str> = BTreeMap::new();
    let flush = |cur: &mut BTreeMap<&str, &str>, out: &mut Vec<ArcEntry>| {
        if let Some(p) = cur.get("Path") {
            let path = p.replace('\\', "/").trim_matches('/').to_string();
            if !path.is_empty() {
                let is_dir = cur.get("Folder") == Some(&"+") || cur.get("Attributes").is_some_and(|a| a.starts_with('D'));
                out.push(ArcEntry {
                    path,
                    size: cur.get("Size").and_then(|s| s.parse().ok()).unwrap_or(0),
                    is_dir,
                    encrypted: cur.get("Encrypted") == Some(&"+"),
                    modified: cur.get("Modified").and_then(|m| parse_time(m)),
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
            cur.insert(k.trim(), v.trim());
        } else if let Some(k) = line.strip_suffix(" =") {
            cur.insert(k.trim(), "");
        }
    }
    flush(&mut cur, &mut out);
    out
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
pub fn top_level_names(entries: &[ArcEntry]) -> std::collections::BTreeSet<String> {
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

fn run(args: Vec<std::ffi::OsString>, cwd: Option<&Path>) -> Result<String, String> {
    let out = command(args, cwd)?.output().map_err(|e| format!("cannot run 7-Zip: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(text);
    }
    Err(failure(&text, &String::from_utf8_lossy(&out.stderr)))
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

/// `run` for a long job: `on` hears the percentage while 7-Zip works, and 100 when it finished well.
fn run_watched(mut args: Vec<std::ffi::OsString>, cwd: Option<&Path>, on: &mut dyn FnMut(u8)) -> Result<(), String> {
    use std::io::Read;
    args.insert(1, os("-bsp1"));
    let mut c = command(args, cwd)?;
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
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

/// `list`, remembering the last archive so moving around inside one does not re-run 7-Zip every
/// click. Keyed by path, modification time and size, so a changed archive is re-read.
pub fn list_cached(archive: &Path) -> Result<Vec<ArcEntry>, String> {
    use std::sync::Mutex;
    // the archive, its modification time and size, and what it holds
    type Listed = (PathBuf, Option<SystemTime>, u64, Vec<ArcEntry>);
    static CACHE: Mutex<Option<Listed>> = Mutex::new(None);
    let meta = std::fs::metadata(archive).ok();
    let key = (archive.to_path_buf(), meta.as_ref().and_then(|m| m.modified().ok()), meta.map(|m| m.len()).unwrap_or(0));
    if let Ok(g) = CACHE.lock() {
        if let Some((p, m, l, v)) = g.as_ref() {
            if (p, m, l) == (&key.0, &key.1, &key.2) {
                return Ok(v.clone());
            }
        }
    }
    let v = list(archive)?;
    if let Ok(mut g) = CACHE.lock() {
        *g = Some((key.0, key.1, key.2, v.clone()));
    }
    Ok(v)
}

pub fn list(archive: &Path) -> Result<Vec<ArcEntry>, String> {
    let text = run(vec![os("l"), os("-slt"), os("-ba"), os("-sccUTF-8"), os("--"), archive.into()], None)?;
    Ok(parse_listing(&text))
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

/// The formats the file guard unpacks itself: ZIP, tar, and tar or a single file compressed with gzip, xz, zstd or bzip2.
pub fn guarded_format(p: &Path) -> bool {
    let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    [".zip", ".tar", ".tgz", ".txz", ".tzst", ".tbz2", ".gz", ".xz", ".zst", ".bz2"].iter().any(|e| n.ends_with(e))
}

/// A tar or a single file compressed as one stream (gzip, xz, zstd, bzip2, lzma, compress). 7-Zip lists such an archive as
/// the one file inside the stream (`x.tar`), and its size from the stream's trailer, which gzip keeps modulo 4 GiB: neither
/// the file count nor the total of the listing says what unpacking will give, so both are unknown.
pub fn stream_compressed(p: &Path) -> bool {
    let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    [".gz", ".tgz", ".xz", ".txz", ".zst", ".tzst", ".bz2", ".tbz2", ".lzma", ".z"].iter().any(|e| n.ends_with(e))
}

/// What the tool printed, whether it ended well, and its exit code (None when a signal ended it).
struct Ran {
    ok: bool,
    code: Option<i32>,
    out: String,
    err: String,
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
fn run_counting(mut c: Command, what: &str, watched: &Path, prog: &Progress) -> Result<Ran, String> {
    use std::io::Read;
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    die_with_parent(&mut c);
    let mut child = c.spawn().map_err(|e| format!("cannot run {what}: {e}"))?;
    // both pipes are read beside the wait, so a full pipe never stalls it
    let read = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let (out, err) = (read(Box::new(child.stdout.take().expect("piped"))), read(Box::new(child.stderr.take().expect("piped"))));
    let mut next = Instant::now() + Duration::from_millis(500);
    let status = loop {
        if prog.cancel.load(Relaxed) {
            kill_group(&mut child);
            return Err(STOPPED.into());
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(format!("cannot run {what}: {e}")),
        }
        if Instant::now() >= next {
            let took = Instant::now();
            let (bytes, files) = tree_size(watched);
            prog.done_bytes.store(bytes, Relaxed);
            prog.done_files.store(files, Relaxed);
            next = Instant::now() + Duration::from_millis(500).max(took.elapsed() * 4);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Ok(Ran { ok: status.success(), code: status.code(), out: out.join().unwrap_or_default(), err: err.join().unwrap_or_default() })
}

/// The program `c` starts is killed when the thread that starts it ends: when Minos is killed or quits mid-extraction, the
/// tool does not go on unpacking alone in its own process group (it would never be asked to stop). It refuses to start
/// when Minos is already gone.
fn die_with_parent(c: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: prctl and getppid only, in the child between fork and exec (async-signal-safe)
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(c, move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong) != 0 {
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
    let _ = c;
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
    /// compressed tar, see `stream_compressed`), for the size to show.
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

/// The files the virus scanner did not check in full, from the guard's document: their paths in `fresh`. `"scan": "partial"`
/// (HEI-100) counts also a file it gave no answer for among others it did; an older Heimdall has only each file's own
/// "not-fully-scanned". Without a scanner every file is "unavailable" and nothing is partial.
fn not_fully_scanned(said: &serde_json::Value, fresh: &Path) -> Vec<PathBuf> {
    let partial = said.get("scan").and_then(|s| s.as_str()) == Some("partial");
    let text = |f: &serde_json::Value, k: &str| f.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
    said.get("files")
        .and_then(|f| f.as_array())
        .into_iter()
        .flatten()
        .filter(|f| match text(f, "clamav").as_str() {
            "not-fully-scanned" => true,
            "unavailable" => partial,
            _ => false,
        })
        .filter_map(|f| {
            // after the hidden folder's own name: the guard names it with the links in front of it followed
            let path = text(f, "path");
            let mut parts = Path::new(&path).components();
            parts.find(|c| Some(c.as_os_str()) == fresh.file_name())?;
            Some(parts.as_path().to_path_buf())
        })
        .collect()
}

/// Unpacks `archive` through the file guard into `fresh`, a folder it makes (it must not exist). What comes back is the files
/// the virus scanner did not check in full (`not_fully_scanned`). A refusal (a bomb, a name climbing out, a file a check
/// refused) leaves nothing and comes back as the error, and as `prog.refused` for a window to explain; `listed` is the
/// archive's total by its listing, for that window. A failure that is no refusal (exit 2: the archive cannot be read, the
/// folder cannot be made; `write`: a full disk, a sandbox that could not start) is only the error, in plain words
/// (`could_not_unpack`). `allow_large` runs it with `--allow-large`, for this run only.
fn guard_extract(
    guard: &Path,
    archive: &Path,
    fresh: &Path,
    prog: &Progress,
    allow_large: bool,
    listed: Option<u64>,
) -> Result<Vec<PathBuf>, String> {
    let mut c = Command::new(guard);
    c.arg("extract").arg("--json");
    if allow_large {
        c.arg("--allow-large");
    }
    c.arg("--").arg(archive).arg(fresh);
    let ran = run_counting(c, "Heimdall's file guard", fresh, prog)?;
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
    if ran.ok && said.is_object() && said["refused"].is_null() {
        return Ok(not_fully_scanned(&said, fresh));
    }
    Err(ran
        .err
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| "Heimdall's file guard failed".into()))
}

/// Unpacks `archive` (all of it, or `inner`) with 7-Zip into `fresh`.
fn sevenzip_extract(archive: &Path, inner: &str, fresh: &Path, prog: &Progress) -> Result<(), String> {
    let mut args = vec![os("x"), os("-y"), os("-aou"), out_dir(fresh), os("--"), archive.into()];
    if !inner.is_empty() {
        args.push(inner.into());
    }
    let ran = run_counting(command(args, None)?, "7-Zip", fresh, prog)?;
    if ran.ok {
        Ok(())
    } else {
        Err(failure(&ran.out, &ran.err))
    }
}

const STAGING: &str = ".minos-extracting-";

/// A folder inside `dest` for the file guard to unpack into (hidden, and not there yet).
fn staging(dest: &Path) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dest.join(format!("{STAGING}{}-{n}", std::process::id()))
}

/// The process id in a staging folder's name, when the name is exactly `.minos-extracting-PID-N` (digits only).
fn staging_pid(name: &str) -> Option<u32> {
    let (pid, n) = name.strip_prefix(STAGING)?.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(pid) && digits(n)).then(|| pid.parse().ok()).flatten()
}

/// Removes the staging folders in `dir` that a Minos which is no longer running left (it was killed mid-extraction): only
/// real folders (never a link) named exactly like `staging` names them, whose process is not this one and is gone.
pub fn clear_stale_staging(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Some(pid) = staging_pid(&e.file_name().to_string_lossy()) else { continue };
        if pid == std::process::id() || Path::new("/proc").join(pid.to_string()).exists() {
            continue;
        }
        if e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
            let _ = crate::fileops::remove_tree(&e.path());
        }
    }
}

/// Moves `from` to `to`'s folder under `to`'s name, or "name (2)" when that is taken (never over anything, see
/// `fileops::move_to_free_name`); where it went.
fn move_free(from: &Path, to: &Path) -> Result<PathBuf, String> {
    let dir = to.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("no name")?;
    crate::fileops::move_to_free_name(from, dir, &name).map_err(|e| format!("{}: {e}", to.display()))
}

/// The free space on the filesystem of `dir` for this user, when it can be read.
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: a valid NUL-terminated path and a zeroed struct statvfs fills in
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0).then(|| (st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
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

/// The files of the archive that are `inner` or in it ("" is all of them), from the archive's own listing; none when that
/// cannot be read.
fn listed_files(archive: &Path, inner: &str) -> Vec<ArcEntry> {
    let inner = inner.trim_end_matches(['/', '\\']);
    let under = format!("{inner}/");
    let wanted = |e: &ArcEntry| !e.is_dir && (inner.is_empty() || e.path == inner || e.path.starts_with(&under));
    list_cached(archive).unwrap_or_default().into_iter().filter(wanted).collect()
}

/// What they unpack to: bytes and files; 0 when the listing cannot be read (the size is then unknown).
fn expected(archive: &Path, inner: &str) -> (u64, u64) {
    listed_files(archive, inner).iter().fold((0, 0), |(b, f), e| (b + e.size, f + 1))
}

/// Extracts everything (`inner` empty) or one entry of the archive into `dest` (made if needed) and tells `prog` how it goes: the totals from the archive's listing first (`scanning` while
/// that is read; left at 0 when it cannot be), then the bytes and files unpacked so far. The work is unpacked into a
/// hidden folder inside `dest` (through Heimdall's file guard for the formats it unpacks, else 7-Zip) and then moved into
/// place, a name that is taken getting "name (2)" (never over anything; a move that fails partway names what was already
/// moved). `prog.cancel` stops it: the tool and what it started are killed, that folder is removed, nothing else is touched,
/// and the error is [`STOPPED`]. The hidden folder goes in any case, and on any failure so does `dest` when this call made
/// it and nothing is in it. Hidden folders a killed Minos left in `dest` are cleared first; an allowed (large) run whose
/// listed total does not fit on `dest`'s filesystem is refused before it starts. The files the virus scanner did not check in
/// full are left in `prog.unscanned`, by where they were put.
fn extract_job(guard: Option<&Path>, archive: &Path, inner: &str, dest: &Path, prog: &Progress, allow_large: bool) -> Result<(), String> {
    if !inner.is_empty() && !safe_inner(inner) {
        return Err(format!("refusing unsafe name inside archive: {inner}"));
    }
    let guard = guard.filter(|_| guarded_format(archive));
    prog.scanning.store(true, Relaxed);
    // the guard unpacks all of the archive, also for one entry of it: that is what the bar counts. A compressed tar's listing
    // is one .tar with a size that may have wrapped: unknown, and the bar only moves
    let whole = if guard.is_some() { "" } else { inner };
    let (bytes, files) = if stream_compressed(archive) { (0, 0) } else { expected(archive, whole) };
    // the guard leaves out what is encrypted, and only empty folders would come out
    let locked = guard.is_some() && listed_files(archive, inner).iter().any(|e| e.encrypted);
    prog.total_bytes.store(bytes, Relaxed);
    prog.total_files.store(files, Relaxed);
    prog.scanning.store(false, Relaxed);
    if locked {
        return Err(NEEDS_PASSWORD.into());
    }
    let made = !dest.exists();
    std::fs::create_dir_all(dest).map_err(|e| crate::fileops::reason(&e))?;
    // what a Minos killed mid-extraction left here
    clear_stale_staging(dest);
    let stage = staging(dest);
    // an allowed run may unpack far more than the ordinary limits: refused at once when the listing says it cannot fit
    let room = if allow_large { fits(bytes, free_space(dest), dest) } else { Ok(()) };
    let unpacked = room.and_then(|()| match guard {
        Some(g) => guard_extract(g, archive, &stage, prog, allow_large, (bytes > 0).then_some(bytes)),
        None => sevenzip_extract(archive, inner, &stage, prog).map(|()| vec![]),
    });
    // what was moved into place: its path in the hidden folder, and where it went
    let mut moved: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let r = unpacked.and_then(|unscanned| match inner.trim_end_matches(['/', '\\']) {
        "" => {
            let mut names: Vec<_> =
                std::fs::read_dir(&stage).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
            names.sort();
            for n in names {
                match move_free(&stage.join(&n), &dest.join(&n)) {
                    Ok(went) => moved.insert(n.into(), went),
                    Err(e) if moved.is_empty() => return Err(e),
                    Err(e) => {
                        let there: Vec<_> = moved.values().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy()).collect();
                        return Err(format!("{e} (already in {}: {})", dest.display(), there.join(", ")));
                    }
                };
            }
            Ok(unscanned)
        }
        rel => {
            let from = stage.join(rel);
            if std::fs::symlink_metadata(&from).is_err() {
                return Err(format!("{inner} is not in the archive"));
            }
            moved.insert(rel.into(), move_free(&from, &dest.join(rel))?);
            Ok(unscanned)
        }
    });
    let _ = std::fs::remove_dir_all(&stage);
    match &r {
        Ok(unscanned) => {
            if let Ok(mut slot) = prog.unscanned.lock() {
                // one that was not moved is gone with the hidden folder: only one entry was asked for
                *slot = unscanned.iter().filter_map(|f| landed(f, &moved)).collect();
            }
            prog.done_bytes.store(prog.total_bytes.load(Relaxed), Relaxed);
            prog.done_files.store(prog.total_files.load(Relaxed), Relaxed);
        }
        Err(_) if made => {
            // a folder this call made: gone again when nothing came of it (remove_dir only removes an empty folder)
            let _ = std::fs::remove_dir(dest);
        }
        Err(_) => {}
    }
    r.map(|_| ())
}

/// Where the unpacked file `f` is now, when it or a folder it is in is among what was `moved`.
fn landed(f: &Path, moved: &BTreeMap<PathBuf, PathBuf>) -> Option<PathBuf> {
    let (from, to) = f.ancestors().find_map(|a| moved.get_key_value(a))?;
    Some(to.iter().chain(f.strip_prefix(from).ok()?).collect())
}

/// `extract_job` through Heimdall's file guard when it is installed (see `fileguard`).
///
/// `allow_large` (after the person saw the refusal and allowed it, for this one archive) runs the guard with `--allow-large`.
/// A refusal is also left in `prog.refused`, the files the virus scanner did not check in full in `prog.unscanned`.
pub fn extract_with_progress(archive: &Path, inner: &str, dest: &Path, prog: &Progress, allow_large: bool) -> Result<(), String> {
    extract_job(fileguard().as_deref(), archive, inner, dest, prog, allow_large)
}

/// Extract one FILE flat (no folders) into `dest`, for opening it. Returns where it landed.
pub fn extract_file_flat(archive: &Path, inner: &str, dest: &Path) -> Result<PathBuf, String> {
    if !safe_inner(inner) {
        return Err(format!("refusing unsafe name inside archive: {inner}"));
    }
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    run(vec![os("e"), os("-y"), os("-aou"), out_dir(dest), os("--"), archive.into(), inner.into()], None)?;
    let name = Path::new(inner).file_name().ok_or("no file name")?;
    Ok(dest.join(name))
}

/// The most a file may unpack to when it is opened from inside an archive (a double-click): more is refused before anything is
/// unpacked. Extract has the file guard's own limits.
pub const OPEN_LIMIT: u64 = 256 << 20;

fn open_too_large(size: u64, inner: &str) -> Result<(), String> {
    if size > OPEN_LIMIT {
        return Err(format!(
            "{inner} unpacks to {}: too large to open from inside the archive (Extract checks it and unpacks it)",
            binary_size(size)
        ));
    }
    Ok(())
}

/// Removes the folders under `base` that Minos processes no longer running unpacked files into (named by their process id).
pub fn clear_stale_open_dirs(base: &Path) {
    let Ok(rd) = std::fs::read_dir(base) else { return };
    for e in rd.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.parse::<u32>().is_ok_and(|pid| pid != std::process::id() && !Path::new("/proc").join(&name).exists()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Unpacks one file of an archive into `dest` to open it: refused when the listing says it is larger than `OPEN_LIMIT`, and
/// removed again when what came out is (a header can lie).
pub fn open_inner(archive: &Path, inner: &str, dest: &Path) -> Result<PathBuf, String> {
    let want = inner.trim_start_matches("./");
    let list = list_cached(archive)?;
    let e = list.iter().find(|e| e.path == want && !e.is_dir).ok_or_else(|| format!("{inner} is not in the archive"))?;
    open_too_large(e.size, inner)?;
    let file = extract_file_flat(archive, inner, dest)?;
    if let Ok(m) = std::fs::metadata(&file) {
        if m.len() > OPEN_LIMIT {
            let _ = std::fs::remove_file(&file);
            return open_too_large(m.len(), inner).map(|_| file);
        }
    }
    Ok(file)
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
mod tests {
    use super::*;
    use std::sync::Arc;

    const ZIP: &str = include_str!("../tests/fixtures/7z_list_zip.txt");
    const SEVENZ: &str = include_str!("../tests/fixtures/7z_list_7z.txt");

    fn names(v: &[Entry]) -> Vec<(String, bool)> {
        v.iter().map(|e| (e.name.clone(), e.is_dir)).collect()
    }

    /// An executable script `name` in `dir` with this body.
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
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
    fn zip_claiming(name: &str, data: &[u8], claimed: u32) -> Vec<u8> {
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
    fn a_file_too_large_to_open_from_inside_an_archive_is_refused_before_unpacking() {
        assert!(open_too_large(OPEN_LIMIT, "a").is_ok());
        assert!(open_too_large(OPEN_LIMIT + 1, "a").unwrap_err().contains("too large"));
        if find_7z().is_none() {
            return;
        }
        let d = std::env::temp_dir().join(format!("minos-open-limit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let big = d.join("big.zip");
        std::fs::write(&big, zip_claiming("huge.bin", b"hello", 1 << 30)).unwrap();
        // a folder of a process that is gone is cleared; this process's is kept
        std::fs::create_dir_all(d.join("opened/4000000000")).unwrap();
        std::fs::create_dir_all(d.join("opened").join(std::process::id().to_string())).unwrap();
        clear_stale_open_dirs(&d.join("opened"));
        assert_eq!(std::fs::read_dir(d.join("opened")).unwrap().count(), 1);
        let e = open_inner(&big, "huge.bin", &d.join("out")).unwrap_err();
        assert!(e.contains("1 GiB") && e.contains("too large"), "{e}");
        assert!(!d.join("out/huge.bin").exists(), "nothing unpacked");
        let small = d.join("small.zip");
        std::fs::write(&small, zip_claiming("note.txt", b"hello", 5)).unwrap();
        let f = open_inner(&small, "note.txt", &d.join("out")).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"hello");
        let _ = std::fs::remove_dir_all(&d);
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
        let taken = could_not_unpack("/d/.minos-extracting-1-0 already exists; give a new folder", Path::new("/d/.minos-extracting-1-0"));
        assert_eq!(taken, "Heimdall's file guard could not make its working folder there");
        // the same want of room in other words, and in the folder's own making
        let fresh = Path::new("/d/.minos-extracting-1-0");
        assert_eq!(could_not_unpack("/d/.minos-extracting-1-0 could not be made: No space left on device (os error 28)", fresh), full);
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
            {"path": "/r/.minos-extracting-1-0/a", "clamav": "clean"},
            {"path": "/r/.minos-extracting-1-0/b/c", "clamav": "unavailable"}
        ]});
        assert_eq!(not_fully_scanned(&said, Path::new("/link/.minos-extracting-1-0")), [Path::new("b/c")]);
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
        let s = Scratch::new("free-space");
        assert!(free_space(&s.0).is_some_and(|f| f > 0));
    }

    #[test]
    fn stale_staging_folders_of_a_gone_minos_are_removed_and_nothing_else() {
        let s = Scratch::new("stale-staging");
        let t = s.0.as_path();
        assert_eq!(staging_pid(".minos-extracting-123-4"), Some(123));
        for bad in
            [".minos-extracting-123", ".minos-extracting-12a-4", ".minos-extracting--4", ".minos-extracting-1-2-3", "minos-extracting-1-2"]
        {
            assert_eq!(staging_pid(bad), None, "{bad}");
        }
        let gone = t.join(".minos-extracting-4000000000-0");
        std::fs::create_dir_all(gone.join("deep")).unwrap();
        std::fs::write(gone.join("deep/f"), "x").unwrap();
        let ours = t.join(format!(".minos-extracting-{}-99", std::process::id()));
        std::fs::create_dir_all(&ours).unwrap();
        // a running process (this one's parent) keeps its folder
        let alive = t.join(format!(".minos-extracting-{}-0", std::os::unix::process::parent_id()));
        std::fs::create_dir_all(&alive).unwrap();
        // a link named like one is never followed or removed, nor is a file
        let target = t.join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep"), "x").unwrap();
        std::os::unix::fs::symlink(&target, t.join(".minos-extracting-4000000001-0")).unwrap();
        std::fs::write(t.join(".minos-extracting-4000000002-0"), "x").unwrap();
        std::fs::create_dir_all(t.join(".minos-extracting-4000000003-x")).unwrap();
        clear_stale_staging(t);
        assert!(!gone.exists());
        assert!(ours.is_dir() && alive.is_dir() && target.join("keep").is_file());
        assert!(std::fs::symlink_metadata(t.join(".minos-extracting-4000000001-0")).is_ok());
        assert!(t.join(".minos-extracting-4000000002-0").is_file() && t.join(".minos-extracting-4000000003-x").is_dir());
    }

    #[test]
    fn the_tool_dies_with_the_thread_that_started_it() {
        let mut child = std::thread::spawn(|| {
            let mut c = Command::new("sleep");
            c.arg("30");
            die_with_parent(&mut c);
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

    #[test]
    fn a_compressed_tar_has_an_unknown_total() {
        for n in ["a.tar.gz", "a.tgz", "a.tar.xz", "a.tar.zst", "a.tar.bz2", "notes.txt.gz", "A.TAR.GZ"] {
            assert!(stream_compressed(Path::new(n)), "{n}");
        }
        for n in ["a.zip", "a.tar", "a.7z", "gz"] {
            assert!(!stream_compressed(Path::new(n)), "{n}");
        }
        // a real listing under a compressed tar's name: the totals stay unknown (7-Zip would say 1 file, a size that may wrap)
        let s = Scratch::new("progress-tgz");
        let Some(zip) = made_up(&s.0) else { return eprintln!("SKIPPED: 7-Zip not installed") };
        let tgz = s.0.join("pack.tar.gz");
        std::fs::copy(&zip, &tgz).unwrap();
        assert_eq!(expected(&tgz, ""), (1_600_000, 8), "7-Zip reads it by what it holds");
        let (prog, dest) = (Arc::new(Progress::default()), s.0.join("out"));
        let (seen, r) = watched(Some(slow_guard(&s.0)), &tgz, "", &dest, &prog);
        r.unwrap();
        assert_eq!((prog.total_bytes.load(Relaxed), prog.total_files.load(Relaxed)), (0, 0));
        assert!(seen.iter().all(|s| s.1 == 0));
    }

    /// A fresh folder under the temp dir, removed when dropped.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(what: &str) -> Self {
            let d = std::env::temp_dir().join(format!("minos-{what}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Scratch(d)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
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
                && !std::fs::read_dir(&dest)
                    .unwrap()
                    .any(|e| { e.unwrap().file_name().to_string_lossy().starts_with(".minos-extracting") })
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
        let (seen, r) = watched(Some(slow_guard(&s.0)), &zip, "pack/f3.bin", &dest, &prog);
        assert_eq!(r, Err("pack/f3.bin is not in the archive".into()), "the stand-in unpacked flat");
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
        assert!(extract_with_progress(Path::new("/x.zip"), "../evil", Path::new("/tmp"), &Progress::default(), false).is_err());
    }

    #[test]
    fn time_parsing() {
        let t = parse_time("2026-10-10 13:21:59.7960023").unwrap();
        assert_eq!(t.duration_since(UNIX_EPOCH).unwrap().as_secs(), 1_791_638_519);
        assert!(parse_time("garbage").is_none());
        assert!(parse_time("").is_none());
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
            let l = list(&arc).unwrap();
            assert!(l.iter().any(|e| e.path == "src/a.txt"), "{name}: {l:?}");
            assert!(l.iter().any(|e| e.path == "src/sub dir/b.txt"));
            // no absolute paths inside the archive
            assert!(l.iter().all(|e| !e.path.starts_with('/') && !e.path.contains(':')));
            let one = extract_file_flat(&arc, "src/sub dir/b.txt", &d.join(format!("flat-{name}"))).unwrap();
            assert_eq!(std::fs::read_to_string(one).unwrap(), "bravo");
            // 7-Zip itself, whether or not the file guard is installed here (its own test is above)
            extract_job(None, &arc, "", &d.join(format!("all-{name}")), &Progress::default(), false).unwrap();
            assert_eq!(std::fs::read_to_string(d.join(format!("all-{name}/src/a.txt"))).unwrap(), "alpha");
        }
        // a file whose name looks like an option must not be treated as one
        std::fs::write(d.join("-x"), "dash").unwrap();
        create(&d.join("dash.zip"), &[d.join("-x")], Format::Zip, &mut |_| {}).unwrap();
        assert!(list(&d.join("dash.zip")).unwrap().iter().any(|e| e.path == "-x"));
        assert!(list(&d.join("missing.zip")).is_err());
    }
}
