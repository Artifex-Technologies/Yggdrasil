//! What the package repositories can update right now, for Agora's Updates and Settings > General > Software Update (one
//! checker, so both say the same).
//!
//! The repositories are asked afresh without root, as checkupdates does: a private pacman database is refreshed with
//! `fakeroot pacman -Sy --dbpath` and `pacman -Qu` reads it. It is kept between checks, on disk in the user's cache
//! (`$XDG_CACHE_HOME/yggdrasil/updates/db`, else `~/.cache/yggdrasil/updates/db`; not in memory, which a small machine needs
//! for other things). Before each check a system package list comes in with its time (as copy_list copies it) where the
//! private one is missing or was written before it, the system having synced since; one written after it (an earlier check
//! fetched it) stays. Which was written last decides, not the lists' own times, the mirrors' dates: after the system synced
//! to an older list (a mirror that lags, a rollback to the archive), a private copy of a newer one would otherwise stay and
//! the check would list updates the system's mirror does not have. pacman asks a mirror for a list only when the mirror's is
//! newer than the file (If-Modified-Since), so a check downloads only the lists the mirrors changed since the ones at hand;
//! one soon after another mostly downloads none. A list is written whole beside its place, flushed to the disk and renamed
//! in, so a check killed during a copy, or a power cut, leaves the older list, never a part of one dated as a whole one,
//! which pacman would keep until the mirror changed.
//!
//! Other programs of the user can write the cache (a sandboxed app given it too), so each folder of the private database is
//! opened once and held (Dir), and every read, write and removal of the check's own in it goes through the open folder: a
//! folder renamed or swapped for a link meanwhile cannot lead them anywhere else. A link or a file in the place of `updates`,
//! `db` or `db/sync` is removed and a real folder made; `yggdrasil`, which Yggdrasil's other apps share, is only made when it
//! is missing, and when it is not a real folder there is no private database. pacman itself is given the database by its
//! path. What the cache holds is only package lists and the link to the installed packages, so a program that can write it
//! can still make a check show wrong updates (hide some, or invent some), and, by swapping a folder while pacman runs, have
//! pacman write a mirror's package lists, under pacman's own file names (and its download folder), in another folder. It
//! cannot make a check run anything: the private pacman.conf, which names the command that downloads (XferCommand), is never
//! in the cache but in a folder of the check's own in the session's runtime folder (ConfDir), which a sandboxed program
//! cannot reach; without `$XDG_RUNTIME_DIR` there is no private database.
//!
//! One check runs at a time (Agora's and Settings' may start together): the others wait for the lock beside the database.
//! pacman's own databases in /var/lib/pacman are never written, so a terminal's `pacman -Syu` sees nothing changed and their
//! db.lck is never taken. A check that does not have the lock within two minutes reads the private database as the other
//! check has it, by its path (its folders were held moments before, as the lock beside them was looked at), refreshes
//! nothing and says so (Check::busy). Every other way the private database cannot be used (no runtime or cache folder,
//! `yggdrasil` not a real folder, a folder that cannot be held, no /proc, a write that fails, as on a full disk or quota) has
//! the check read pacman's own databases, never a private copy as it was left: one reached through a link (a `yggdrasil`
//! folder moved and linked back) is never refreshed, and would show what it knew then. Either way the download sizes are
//! asked.

pub mod history;
pub mod pause;

use std::ffi::{OsStr, OsString};
use std::fs::{File, TryLockError};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// One package that can be updated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub name: String,
    pub old: String,
    pub new: String,
    /// From the AUR (Agora's yay check), not the repositories.
    pub aur: bool,
    /// Bytes to download (0: already in pacman's cache, or not asked for) and the repository it comes from ("" when not asked
    /// for); filled by `check_repos(true)`.
    pub size: u64,
    pub repo: String,
}

/// What one check of the repositories found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Check {
    pub updates: Vec<Update>,
    /// Bytes still to download for them (what pacman's cache already holds counts nothing); 0 when not asked for.
    pub download: u64,
    /// The update servers answered. When they did not, `updates` is what the newest lists at hand knew: the private
    /// database's (the system's lists, or those an earlier check fetched after them), or, without it, pacman's own databases'
    /// last refresh.
    pub refreshed: bool,
    /// Another check held the lock past LOCK_WAIT, so this one read what that check had at hand; `refreshed` is false.
    pub busy: bool,
}

/// `pacman -Qu` (and `yay -Qua`) lines: "name old -> new", anything after them ignored ("[ignored]"); other lines are skipped.
pub fn parse_updates(text: &str, aur: bool) -> Vec<Update> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (name, old, arrow, new) = (it.next()?, it.next()?, it.next()?, it.next()?);
            (arrow == "->").then(|| Update {
                name: name.to_string(),
                old: old.to_string(),
                new: new.to_string(),
                aur,
                size: 0,
                repo: String::new(),
            })
        })
        .collect()
}

/// One package of `pacman -Sup --print-format '%n %r %s'`: its name, repository and bytes to download (0 for a package already
/// in pacman's cache). Lines that are not three words ending in a number (a warning) are skipped.
pub fn parse_download(text: &str) -> Vec<(String, String, u64)> {
    text.lines()
        .filter_map(|l| match l.split_whitespace().collect::<Vec<_>>().as_slice() {
            [n, r, s] => Some((n.to_string(), r.to_string(), s.parse().ok()?)),
            _ => None,
        })
        .collect()
}

/// Fills each update's size and repository from `parse_download`'s list, and returns the bytes to download in all (a new
/// dependency the update pulls in counts too).
pub fn add_sizes(updates: &mut [Update], download: &[(String, String, u64)]) -> u64 {
    for u in updates.iter_mut() {
        if let Some((_, r, s)) = download.iter().find(|(n, ..)| *n == u.name) {
            u.size = *s;
            u.repo = r.clone();
        }
    }
    download.iter().map(|(.., s)| s).sum()
}

/// pacman.conf for the private copy: no signature checks, and the lists downloaded as the user. Without root the keyring cannot
/// be read, so repositories that require signed databases (CachyOS's) would fail; this only lists names and versions, and the
/// real update still checks everything. `DownloadUser` (Arch's pacman.conf has `DownloadUser = alpm` since pacman 7.0) has
/// pacman switch to that user to download, which the check's `fakeroot pacman -Sy` cannot do: every refresh would fail.
pub fn unsigned_conf(conf: &str) -> String {
    conf.lines()
        .filter(|l| {
            let key = l.split('=').next().unwrap_or_default().trim();
            !["SigLevel", "LocalFileSigLevel", "DownloadUser"].contains(&key)
        })
        .map(|l| if l.trim() == "[options]" { "[options]\nSigLevel = Never".to_string() } else { l.to_string() })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A package list (or its signature) copied with its modification time into `to`, which is replaced whole (write_whole).
/// pacman's `-Sy` asks a mirror for a list only when the mirror's is newer than the file (If-Modified-Since), so a copy dated
/// now would hear "up to date" from every mirror and keep what the original's last sync had. A list that cannot be read, or a
/// copy that fails partway (a full disk), leaves `to` as it was, never an empty or partial file dated now (which --prefetch
/// would keep for the whole boot). Shared with the installer (the new system's lists, and --prefetch's private database).
pub fn copy_list(from: impl AsRef<Path>, to: impl AsRef<Path>) -> std::io::Result<()> {
    let list = File::open(from)?;
    write_whole(to.as_ref(), |f| copy_into(&list, f))
}

/// The open list `list` copied into the file `to`, opened for writing: its bytes, then its time and mode (a read-only list's
/// copy is read-only too), both set through `to`'s handle. Bytes, time and mode all come from the one open list, so a list
/// replaced during the copy (pacman's own `-Sy` renames a new one in) cannot give its time to the old one's bytes.
fn copy_into(mut list: &File, mut to: &File) -> std::io::Result<()> {
    let meta = list.metadata()?;
    std::io::copy(&mut list, &mut to)?;
    to.set_modified(meta.modified()?)?;
    to.set_permissions(meta.permissions())
}

/// The file `path` replaced whole: `write` fills a new file beside it (`NAME.part`, one a killed write left removed first),
/// which is flushed to the disk and then renamed over it. A write cut short (the program killed, a full disk, a power cut)
/// leaves the old file as it was and no part of it in its place (a failed one is removed), never a part of a list (or an
/// empty one) dated as a whole one, which pacman would keep until the mirror changed; without the flush a power cut could do
/// that, as ext4 and btrfs write a file renamed to a new name later than the rename. The new file is made with create_new,
/// which never opens through a link left at its name, and the rename puts it in the place of a link at `path` without
/// following it.
fn write_whole(path: &Path, write: impl FnOnce(&File) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    // one a killed write left, or a link: the link goes, never what it leads to
    let _ = std::fs::remove_file(&part);
    let done = File::options()
        .write(true)
        .create_new(true)
        .open(&part)
        .and_then(|f| write(&f).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&part, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// The entry `name` of the held folder `dir` replaced whole (write_whole). A folder there is removed first (remove_dir_all
/// follows no link either), as a rename cannot replace one.
fn replace(dir: &Dir, name: impl AsRef<OsStr>, write: impl FnOnce(&File) -> std::io::Result<()>) -> std::io::Result<()> {
    let path = dir.at(name.as_ref());
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
        let _ = std::fs::remove_dir_all(&path);
    }
    write_whole(&path, write)
}

/// A folder held open. Its entries are reached through `/proc/self/fd/N/NAME`, which the kernel resolves through the open
/// folder itself, wherever the folder has been moved since and whatever has been put at its old path: what is done inside it
/// stays inside it. Without /proc nothing in it can be reached, and there is no private database.
struct Dir(File);

impl Dir {
    /// The folder at `path`, opened; None when it is not a folder. A link at `path` is followed only when `follow` is set.
    fn open(path: &Path, follow: bool) -> Option<Dir> {
        let flags = if follow { libc::O_DIRECTORY } else { libc::O_DIRECTORY | libc::O_NOFOLLOW };
        File::options().read(true).custom_flags(flags).open(path).ok().map(Dir)
    }

    /// The held folder's own path, good for as long as it is held.
    fn path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }

    /// The entry `name` (one name, not a path) of the held folder.
    fn at(&self, name: impl AsRef<Path>) -> PathBuf {
        self.path().join(name)
    }

    /// The folder `name` in this one, held (made when it is missing). A link or a file in its place makes None, or, when the
    /// folder is the check's own (`own`), is removed first and a real folder made. The folder is never opened through a link,
    /// so one swapped in between makes None too.
    fn folder(&self, name: &str, own: bool) -> Option<Dir> {
        let path = self.at(name);
        if own && !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            let _ = std::fs::remove_file(&path);
        }
        let _ = std::fs::create_dir(&path);
        Dir::open(&path, false)
    }
}

/// pacman's own database: its package lists (`sync`) and the installed packages (`local`).
const SYSTEM_DB: &str = "/var/lib/pacman";

/// The private database in the user's cache, the folders private_db holds.
const PRIVATE_DB: &str = "yggdrasil/updates/db";

/// How long a check waits for one already running (Agora's and Settings' at once) before it reads what that one has at hand,
/// without a refresh (Check::busy).
const LOCK_WAIT: Duration = Duration::from_secs(120);

/// The user's cache folder: `$XDG_CACHE_HOME` when it is absolute, else `~/.cache`. None without a home.
fn cache_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|h| h.join(".cache")))
}

/// The session's runtime folder: `$XDG_RUNTIME_DIR` when it is absolute. None without it, and then there is no private
/// database (ConfDir).
fn runtime_home() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute())
}

/// How many names ConfDir::new tries before it gives up.
const CONF_TRIES: usize = 5;

/// The checks this process has started, counted for their ConfDir names.
static CHECKS: AtomicU64 = AtomicU64::new(0);

/// A folder of one check's own in the session's runtime folder, holding the private pacman.conf, removed when it is dropped
/// (however the check ends). pacman.conf names commands pacman runs (XferCommand downloads every file, the package lists too),
/// so it is never kept in the user's cache, which other programs of the user can write, sandboxed ones too (a Flatpak app
/// given the cache): the runtime folder is the session's own, which a sandboxed program cannot reach. The folder is
/// `yggdrasil-updates-PID-N`, the process and a count of its checks (CHECKS), so two checks never share one; it is made new
/// (create_dir, mode 0700), and a name that is taken (a leftover of an earlier process with the same number) is never used:
/// the next is tried, and after CONF_TRIES there is none (nor a private database). The conf in it is made with create_new.
struct ConfDir(PathBuf);

impl ConfDir {
    /// The folder made in the runtime folder `runtime`, with the private pacman.conf `conf` in it; None when it cannot be made.
    fn new(runtime: &Path, conf: &str) -> Option<ConfDir> {
        for _ in 0..CONF_TRIES {
            let n = CHECKS.fetch_add(1, Ordering::Relaxed);
            let path = runtime.join(format!("yggdrasil-updates-{}-{n}", std::process::id()));
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    // removed again (dropped) when the conf cannot be written
                    let dir = ConfDir(path);
                    let mut file = File::options().write(true).create_new(true).open(dir.conf()).ok()?;
                    file.write_all(conf.as_bytes()).ok()?;
                    return Some(dir);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return None,
            }
        }
        None
    }

    /// The private pacman.conf, by its path (for pacman).
    fn conf(&self) -> PathBuf {
        self.0.join("pacman.conf")
    }
}

impl Drop for ConfDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The private database for one check (private_db).
enum Private {
    /// Made ready under the lock, which is held until this is dropped: the check refreshes it, then reads it.
    Ready(File),
    /// Another check held the lock past the wait: this one reads the private database as that one has it.
    Busy,
}

/// The private database (PRIVATE_DB) in the cache folder `cache` for a check: the folders on the way held one after the
/// other, the lock taken within `wait` (lock) and the database made ready under it (ready_db), or Busy when another check
/// held the lock all that time. `cache` is made when it is missing and followed when it is a link (a cache moved to another
/// disk); `yggdrasil`, shared with Yggdrasil's other apps, is made when it is missing but never replaced; `updates` is the
/// check's own (Dir::folder). None when any of it fails: the check reads pacman's own databases.
fn private_db(cache: &Path, system: &Path, wait: Duration) -> Option<Private> {
    std::fs::create_dir_all(cache).ok()?;
    let updates = Dir::open(cache, true)?.folder("yggdrasil", false)?.folder("updates", true)?;
    let private = lock(&updates, wait)?;
    if matches!(private, Private::Ready(_)) {
        ready_db(&updates, system)?;
    }
    Some(private)
}

/// The checks' lock, the file `lock` in the held folder `updates`, taken within `wait` (looked at five times a second): a check
/// waits for the one running, as pacman refuses to sync a database another pacman is syncing (its db.lck). Ready with the
/// lock, Busy when it is not had in time, None when the file cannot be opened or locked. The kernel lets go of it when every
/// holder has ended, however it ended. The file is never opened through a link (that would make or lock the file it leads
/// to): a link found there is removed and the open tried once more.
fn lock(updates: &Dir, wait: Duration) -> Option<Private> {
    let path = updates.at("lock");
    let open = || File::options().read(true).write(true).create(true).truncate(false).custom_flags(libc::O_NOFOLLOW).open(&path);
    let file = match open() {
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            let _ = std::fs::remove_file(&path);
            open()
        }
        opened => opened,
    }
    .ok()?;
    let until = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(Private::Ready(file)),
            Err(TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(200)),
            Err(TryLockError::WouldBlock) => return Some(Private::Busy),
            Err(TryLockError::Error(_)) => return None,
        }
    }
}

/// The lock handed to a child as its standard input (it reads nothing there): the lock stays held until the child has ended,
/// even when the program that started it ends first. A check's `pacman -Sy` runs so, so a later check waits for it instead of
/// clearing the db.lck it still holds (ready_db).
fn held_by_child(lock: &File) -> Stdio {
    lock.try_clone().map(Stdio::from).unwrap_or_else(|_| Stdio::null())
}

/// The private database `db` in the held folder `updates` made ready for a check, under the lock, all of it through held
/// folders: `db` and `db/sync` held (Dir::folder), `db/local` a link to the installed packages of pacman's own database
/// `system` (read only), the system's lists brought into `db/sync` (bring_lists), and a `db/db.lck` removed. pacman leaves
/// that file behind when it is killed, and refuses every later sync while it is there; no other check runs while the lock is
/// held and a check's pacman holds the lock until it ends (held_by_child), so here it can only be such a leftover. None when
/// the database cannot be made or a list cannot be written in (a full disk): then it would know less than the system's lists.
/// The private pacman.conf is not here but in the runtime folder (ConfDir); a `db/pacman.conf` an earlier check left is never
/// read.
fn ready_db(updates: &Dir, system: &Path) -> Option<()> {
    let db = updates.folder("db", true)?;
    let sync = db.folder("sync", true)?;
    let installed = system.join("local");
    if std::fs::read_link(db.at("local")).ok().as_deref() != Some(installed.as_path()) {
        let _ = std::fs::remove_file(db.at("local"));
        std::os::unix::fs::symlink(&installed, db.at("local")).ok()?;
    }
    let _ = std::fs::remove_file(db.at("db.lck"));
    bring_lists(&system.join("sync"), &sync).ok()
}

/// The system's package lists (each `REPO.db` in pacman's sync folder `from`) brought into the held private sync folder `to`.
/// First what a killed check or pacman left there goes: a copy cut short (`NAME.part`) and pacman's download folders
/// (`download-*`). Anything else stays; the list of a repository no longer configured is harmless, as pacman reads only the
/// configured ones. Then a system list comes in where the private one is missing (or is something other than a file: a link
/// or a folder is replaced, a link never followed) or was written before it, the system having synced since: it is copied
/// with its time (bring_list) and renamed in once whole (replace: a copy that fails leaves the older one). A private list
/// written after the system's stays (an earlier check fetched it), so pacman downloads it again only when a mirror has a
/// newer one. Which was written last is told by the change times (ctime, which no program can set: pacman's rename sets the
/// system list's as it syncs, a copy or the private pacman's download the private one's), not by the modification times,
/// the mirrors' dates: after the system synced to an older list (a mirror that lags, a rollback to the archive), a private
/// copy of a newer one would stay, its `-Sy` would hear "not modified", and the check would list updates the system's mirror
/// does not have. The system list's change time, time and mode are those of the list as opened, so a list renamed in during
/// the copy cannot give its times to another's bytes, and such a list is copied again (bring_list). The signatures and the
/// `.files` lists are not brought (the private pacman.conf checks no signatures; only `pacman -F` reads the `.files` lists). No
/// list comes in when `from` cannot be read. An error is a list that could not be written in (bring_list).
fn bring_lists(from: &Path, to: &Dir) -> std::io::Result<()> {
    if let Ok(rd) = std::fs::read_dir(to.path()) {
        for e in rd.flatten() {
            let (name, at) = (e.file_name(), to.at(e.file_name()));
            if name.as_bytes().ends_with(b".part") {
                let _ = std::fs::remove_file(at);
            } else if name.as_bytes().starts_with(b"download-") {
                let _ = if e.file_type().is_ok_and(|k| k.is_dir()) { std::fs::remove_dir_all(at) } else { std::fs::remove_file(at) };
            }
        }
    }
    let Ok(rd) = std::fs::read_dir(from) else { return Ok(()) };
    for name in rd.flatten().map(|e| e.file_name()).filter(|n| n.as_bytes().ends_with(b".db")) {
        let Ok(list) = File::open(from.join(&name)) else { continue };
        let Ok(system) = list.metadata() else { continue };
        let written = |m: &std::fs::Metadata| (m.ctime(), m.ctime_nsec());
        if !system.is_file() || std::fs::symlink_metadata(to.at(&name)).is_ok_and(|own| own.is_file() && written(&own) >= written(&system))
        {
            continue;
        }
        bring_list(from, &name, list, to, copy_into)?;
    }
    Ok(())
}

/// How many times bring_list copies a system list that keeps being replaced.
const COPIES: usize = 3;

/// The system list `name` in pacman's sync folder `from`, opened (`list`), copied with `copy` (copy_into; a test's own) into
/// the held folder `to` (replace), and copied again when the system's pacman renamed a new list in (or wrote this one) during
/// the copy: the private copy would hold the old list's bytes, written after the new one, and every later check would keep it
/// (bring_lists). Once the copy is in, the list as opened is compared with the one at `from` now: the same file (device and
/// inode), not changed since (change time). After COPIES copies of a list that keeps changing (or one that cannot be opened
/// again), the private copy is removed, so the next check brings the list in. An error is a copy that failed.
fn bring_list(
    from: &Path,
    name: &OsStr,
    mut list: File,
    to: &Dir,
    copy: impl Fn(&File, &File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let path = from.join(name);
    let seen = |m: &std::fs::Metadata| (m.dev(), m.ino(), m.ctime(), m.ctime_nsec());
    for _ in 0..COPIES {
        let opened = seen(&list.metadata()?);
        replace(to, name, |f| copy(&list, f))?;
        if std::fs::metadata(&path).is_ok_and(|now| seen(&now) == opened) {
            return Ok(());
        }
        let Ok(again) = File::open(&path) else { break };
        list = again;
    }
    let _ = std::fs::remove_file(to.at(name));
    Ok(())
}

/// Asks the repositories what can be updated (needs the network; a few seconds), with the download size when `size` is set.
/// While another check runs past LOCK_WAIT it reads the private database as that one has it (`busy`); without the private
/// database it reads pacman's own databases (see the module's doc). Either way `refreshed` is false.
pub fn check_repos(size: bool) -> Check {
    let conf = unsigned_conf(&std::fs::read_to_string("/etc/pacman.conf").unwrap_or_default());
    let (cache, runtime) = (cache_home(), runtime_home());
    let setup = Setup {
        cache: cache.as_deref(),
        runtime: runtime.as_deref(),
        system: Path::new(SYSTEM_DB),
        conf: &conf,
        wait: LOCK_WAIT,
        fakeroot: "fakeroot",
        pacman: "pacman",
    };
    check(&setup, size)
}

/// What a check works with: check_repos gives the user's folders, the system's database and the real programs; a test gives
/// its own folders and stand-ins.
#[derive(Clone, Copy)]
struct Setup<'a> {
    /// The user's cache folder, which holds the private database (cache_home).
    cache: Option<&'a Path>,
    /// The session's runtime folder, where each check writes its private pacman.conf (runtime_home, ConfDir).
    runtime: Option<&'a Path>,
    /// pacman's own database (SYSTEM_DB).
    system: &'a Path,
    /// The private pacman.conf (unsigned_conf).
    conf: &'a str,
    /// The longest wait for another check (LOCK_WAIT).
    wait: Duration,
    /// The programs run: `pacman`, under `fakeroot` for the refresh.
    fakeroot: &'a str,
    pacman: &'a str,
}

/// check_repos with what `setup` gives. The private pacman.conf is written first, in a folder of the check's own in the runtime
/// folder (ConfDir), removed when the check ends; without it there is no private database. The private database is
/// refreshed (`-Sy`) only when it was made ready under the lock; while another check holds the lock it is read as that one
/// has it, without the lock, as `-Qu` and `-Sup` take no db.lck.
fn check(setup: &Setup, size: bool) -> Check {
    let conf = setup.runtime.and_then(|r| ConfDir::new(r, setup.conf));
    let private = conf.as_ref().and(setup.cache).and_then(|c| Some((c, private_db(c, setup.system, setup.wait)?)));
    // the check's own conf and the private database, by their paths; else none: pacman's own
    let on_db: Vec<OsString> = match (&conf, &private) {
        (Some(conf), Some((cache, _))) => {
            vec!["--config".into(), conf.conf().into(), "--dbpath".into(), cache.join(PRIVATE_DB).into()]
        }
        _ => Vec::new(),
    };
    let refreshed = match &private {
        Some((_, Private::Ready(lock))) => Command::new(setup.fakeroot)
            .arg("--")
            .arg(setup.pacman)
            .args(["-Sy", "--logfile", "/dev/null"])
            .args(&on_db)
            .stdin(held_by_child(lock))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()),
        _ => false,
    };
    let busy = matches!(private, Some((_, Private::Busy)));
    let ask = |what: &[&str]| {
        let out = Command::new(setup.pacman).args(what).args(&on_db).stderr(Stdio::null()).output();
        out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    };
    let mut updates = parse_updates(&ask(&["-Qu"]), false);
    let download = if size && !updates.is_empty() {
        add_sizes(&mut updates, &parse_download(&ask(&["-Sup", "--print-format", "%n %r %s"])))
    } else {
        0
    };
    updates.sort_by(|a, b| a.name.cmp(&b.name));
    Check { updates, download, refreshed, busy }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_lines_are_read() {
        let u = parse_updates("krita 5.3.4-1 -> 5.3.5-1\nvivaldi 7.0-1 -> 7.1-1 [ignored]\nnoise\nx 1 2 3\n", false);
        assert_eq!(u.len(), 2);
        assert_eq!((u[0].name.as_str(), u[0].old.as_str(), u[0].new.as_str(), u[0].aur), ("krita", "5.3.4-1", "5.3.5-1", false));
        assert_eq!(u[1].new, "7.1-1");
        assert!(parse_updates("a 1 -> 2", true)[0].aur);
    }

    #[test]
    fn the_download_size_adds_up() {
        let d = parse_download("linux core 152000000\nbash core 0\nwarning: something odd\nnew-dep extra 120000\nx y z\n");
        assert_eq!(d.len(), 3);
        let mut u = parse_updates("linux 6.17.7-1 -> 6.17.8-1\nbash 5.3-1 -> 5.3-2\nkrita 5-1 -> 6-1\n", false);
        assert_eq!(add_sizes(&mut u, &d), 152_120_000, "the new dependency counts");
        assert_eq!((u[0].size, u[0].repo.as_str()), (152_000_000, "core"));
        assert_eq!((u[2].size, u[2].repo.as_str()), (0, ""), "not in the list");
        assert!(parse_download("").is_empty());
    }

    /// A folder of the test's own, empty.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yggdrasil-updates-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn at(secs: u64) -> std::time::SystemTime {
        std::time::UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// A package list with `text` in it, dated `secs`.
    fn list(path: &Path, text: &str, secs: u64) {
        std::fs::write(path, text).unwrap();
        File::options().write(true).open(path).unwrap().set_modified(at(secs)).unwrap();
    }

    fn mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        n.sort();
        n
    }

    /// copy_list (the installer's copy) gives the copy the list's bytes, time and mode, and replaces the copy whole: a list
    /// that cannot be opened leaves no copy (an empty one dated now would hear "up to date" from every mirror, and --prefetch
    /// would keep it for the whole boot) and an older copy as it was; so does a copy that fails partway (YGG-496: a full disk
    /// on the live medium's /run; here a "list" that opens but cannot be read, a folder), and it leaves no `.part` behind. A
    /// `.part` a killed copy left goes first; a link there is removed, never followed. A read-only copy is replaced too.
    #[test]
    fn copy_list_copies_a_list_with_its_time_or_leaves_the_copy_as_it_was() {
        let d = folder("copy");
        list(&d.join("core.db"), "the system's core", 1_000);
        mode(&d.join("core.db"), 0o444);
        std::fs::write(d.join("mine"), "mine").unwrap();
        std::os::unix::fs::symlink(d.join("mine"), d.join("copy.db.part")).unwrap();
        copy_list(d.join("core.db"), d.join("copy.db")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("copy.db")).unwrap(), "the system's core");
        let copy = std::fs::metadata(d.join("copy.db")).unwrap();
        assert_eq!((copy.modified().unwrap(), std::os::unix::fs::PermissionsExt::mode(&copy.permissions()) & 0o777), (at(1_000), 0o444));
        assert_eq!(std::fs::read_to_string(d.join("mine")).unwrap(), "mine", "the leftover link's file");
        list(&d.join("synced.db"), "synced since", 2_000);
        copy_list(d.join("synced.db"), d.join("copy.db")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("copy.db")).unwrap(), "synced since", "over a read-only copy");
        assert!(copy_list(d.join("missing.db"), d.join("new.db")).is_err());
        assert!(std::fs::symlink_metadata(d.join("new.db")).is_err(), "no copy of a list that cannot be opened");
        list(&d.join("older.db"), "an older copy", 500);
        let older = || {
            assert_eq!(std::fs::read_to_string(d.join("older.db")).unwrap(), "an older copy");
            assert_eq!(std::fs::metadata(d.join("older.db")).unwrap().modified().unwrap(), at(500));
        };
        assert!(copy_list(d.join("missing.db"), d.join("older.db")).is_err());
        older();
        std::fs::create_dir(d.join("unreadable.db")).unwrap();
        assert!(copy_list(d.join("unreadable.db"), d.join("older.db")).is_err(), "opened, but cannot be read");
        older();
        assert_eq!(names(&d), ["copy.db", "core.db", "mine", "older.db", "synced.db", "unreadable.db"], "no .part behind");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A held folder, for the tests.
    fn held(path: &Path) -> Dir {
        Dir::open(path, false).unwrap()
    }

    /// Waits past a tick of the file system's clock, so a file written next has a later change time than one written before.
    fn later() {
        std::thread::sleep(Duration::from_millis(20));
    }

    /// When the file at `path` was last written (its change time).
    fn written(path: &Path) -> (i64, i64) {
        let m = std::fs::symlink_metadata(path).unwrap();
        (m.ctime(), m.ctime_nsec())
    }

    /// The private lists are kept between checks (YGG-496), and the one written last wins. A system list comes in with its
    /// time and mode (a copy dated now would hear "up to date" from every mirror) where the private one is missing, is a
    /// folder, or was written before it (the system synced since); one written after it (an earlier check fetched it) stays,
    /// so pacman asks the mirrors with its time and downloads it again only when they have a newer one. The lists' own times
    /// (the mirrors' dates) do not decide: a private list dated after the system's but written before it is replaced (the
    /// system synced to an older list, from a lagging mirror or the archive; kept, it would list updates the system's mirror
    /// does not have), and one written after the system's stays though it is dated before it. A list that cannot be opened
    /// leaves the private one as it was. What a killed check or pacman left goes (a copy cut short, `core.db.part`, dated after
    /// the list: renamed in, it would be kept until the mirror changed; a download folder, a download file), and nothing
    /// else: a removed repository's list and a file of another name stay. Signatures and the `.files` lists are not brought.
    /// The read-only lists catch a copy that writes over a read-only copy, and the unreadable one a copy that removes the
    /// older list first, only when the test runs without root (CI's container runs it as root, so there it proves less).
    #[test]
    fn the_private_lists_are_kept_and_the_one_written_last_wins() {
        let d = folder("lists");
        let (system, own) = (d.join("system"), d.join("own"));
        std::fs::create_dir_all(system.join("download-left")).unwrap();
        std::fs::create_dir_all(own.join("download-XyZ12a/inside")).unwrap();
        std::fs::write(own.join("download-file"), "").unwrap();
        list(&own.join("core.db"), "core, dated after the system's but written before it", 5_000);
        list(&own.join("extra.db"), "an older extra", 500);
        mode(&own.join("extra.db"), 0o444);
        list(&own.join("locked.db"), "an older locked", 400);
        std::fs::create_dir_all(own.join("multilib.db/inside")).unwrap();
        later();
        list(&system.join("core.db"), "the system's core", 1_000);
        list(&system.join("extra.db"), "the system's extra", 2_000);
        mode(&system.join("extra.db"), 0o444);
        list(&system.join("multilib.db"), "the system's multilib", 3_000);
        list(&system.join("locked.db"), "the system's locked", 4_000);
        mode(&system.join("locked.db"), 0o000);
        let root = File::open(system.join("locked.db")).is_ok();
        list(&system.join("testing.db"), "the system's testing", 6_000);
        list(&system.join("added.db"), "the system's added", 7_000);
        list(&system.join("extra.db.sig"), "a signature", 2_000);
        list(&system.join("extra.files"), "the files list", 2_000);
        later();
        list(&own.join("testing.db"), "testing, dated before the system's but written after it", 5_500);
        list(&own.join("core.db.part"), "core, cut sh", 9_000);
        list(&own.join("gone.db"), "a removed repository's", 900);
        std::fs::write(own.join("notes"), "another name").unwrap();
        assert!(written(&own.join("core.db")) < written(&system.join("core.db")), "the file system's clock moved on");
        assert!(written(&system.join("testing.db")) < written(&own.join("testing.db")), "the file system's clock moved on");
        bring_lists(&system, &held(&own)).unwrap();
        let locked = if root { ("the system's locked", 4_000) } else { ("an older locked", 400) };
        let kept = [
            ("added.db", "the system's added", 7_000),
            ("core.db", "the system's core", 1_000),
            ("extra.db", "the system's extra", 2_000),
            ("gone.db", "a removed repository's", 900),
            ("locked.db", locked.0, locked.1),
            ("multilib.db", "the system's multilib", 3_000),
            ("testing.db", "testing, dated before the system's but written after it", 5_500),
        ];
        let all = ["added.db", "core.db", "extra.db", "gone.db", "locked.db", "multilib.db", "notes", "testing.db"];
        let holds = |kept: &[(&str, &str, u64)]| {
            for (name, text, secs) in kept {
                assert_eq!(std::fs::read_to_string(own.join(name)).unwrap(), *text, "{name}");
                assert_eq!(std::fs::metadata(own.join(name)).unwrap().modified().unwrap(), at(*secs), "{name}'s time");
            }
            assert_eq!(names(&own), all);
        };
        holds(&kept);
        let extra = std::fs::metadata(own.join("extra.db")).unwrap().permissions();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&extra) & 0o777, 0o444, "the list's mode");
        bring_lists(&system, &held(&own)).unwrap();
        holds(&kept);
        later();
        list(&system.join("testing.db"), "the system's testing, synced since to an older one", 4_500);
        bring_lists(&system, &held(&own)).unwrap();
        holds(&[("testing.db", "the system's testing, synced since to an older one", 4_500)]);
        bring_lists(&d.join("missing"), &held(&own)).unwrap();
        assert_eq!(names(&own), all, "a system folder that cannot be read");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A system list renamed in while its copy is made (the system's pacman syncing at that moment) is copied again (YGG-496):
    /// the copy of the old list, written after the new one, would be kept by every later check. A list that keeps changing is
    /// not kept, so the next check brings it in. The stand-in for copy_into renames a new list in during its first `swaps`
    /// copies.
    #[test]
    fn a_list_replaced_during_its_copy_is_copied_again() {
        let d = folder("swap");
        let (system, own) = (d.join("system"), d.join("own"));
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        let bring = |swaps: u64| {
            list(&system.join("core.db"), "the system's core", 1_000);
            let copies = std::cell::Cell::new(0);
            let copy = |from: &File, to: &File| {
                copy_into(from, to)?;
                copies.set(copies.get() + 1);
                if copies.get() <= swaps {
                    list(&system.join("new"), &format!("synced {}", copies.get()), 1_000 + copies.get());
                    std::fs::rename(system.join("new"), system.join("core.db"))?;
                }
                Ok(())
            };
            let opened = File::open(system.join("core.db")).unwrap();
            bring_list(&system, OsStr::new("core.db"), opened, &held(&own), copy).unwrap();
            copies.get()
        };
        assert_eq!(bring(0), 1, "copied once");
        assert_eq!(std::fs::read_to_string(own.join("core.db")).unwrap(), "the system's core");
        assert_eq!(bring(1), 2, "copied again");
        assert_eq!(std::fs::read_to_string(own.join("core.db")).unwrap(), "synced 1");
        assert_eq!(std::fs::metadata(own.join("core.db")).unwrap().modified().unwrap(), at(1_001));
        assert_eq!(bring(COPIES as u64), COPIES as u64, "copied COPIES times");
        assert_eq!(names(&own), Vec::<String>::new(), "a list that kept changing is not kept, and no .part is left");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The private database made ready under the lock (YGG-496): a db.lck a killed pacman left is removed (pacman refuses every
    /// sync while it is there, so one check killed at the wrong moment would stop every later one), `local` links to the
    /// system's installed packages (made again when it leads elsewhere), and the system's lists are in. A pacman.conf an
    /// earlier check left there is neither written nor read (the private one is in the runtime folder).
    #[test]
    fn a_killed_pacmans_db_lck_is_cleared() {
        let d = folder("ready");
        let (system, own) = (d.join("system"), d.join("own"));
        std::fs::create_dir_all(system.join("sync")).unwrap();
        std::fs::create_dir_all(system.join("local")).unwrap();
        list(&system.join("sync/core.db"), "the system's core", 1_000);
        std::fs::create_dir_all(own.join("db")).unwrap();
        std::fs::write(own.join("db/db.lck"), "").unwrap();
        mode(&own.join("db/db.lck"), 0o000);
        std::fs::write(own.join("db/pacman.conf"), "an earlier check's").unwrap();
        let updates = held(&own);
        let _held = lock(&updates, Duration::ZERO).unwrap();
        assert!(ready_db(&updates, &system).is_some());
        let db = own.join("db");
        assert!(std::fs::symlink_metadata(db.join("db.lck")).is_err(), "the leftover db.lck is gone");
        assert_eq!(std::fs::read_link(db.join("local")).unwrap(), system.join("local"));
        assert_eq!(std::fs::read_to_string(db.join("pacman.conf")).unwrap(), "an earlier check's");
        assert_eq!(std::fs::metadata(db.join("sync/core.db")).unwrap().modified().unwrap(), at(1_000));
        std::fs::remove_file(db.join("local")).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), db.join("local")).unwrap();
        assert!(ready_db(&updates, &system).is_some());
        assert_eq!(std::fs::read_link(db.join("local")).unwrap(), system.join("local"));
        assert_eq!(names(&db), ["local", "pacman.conf", "sync"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The private folder is kept in the user's cache, which other programs of the user can write: a link left in it must not
    /// make a check write or remove files where it leads (YGG-496). `yggdrasil` is shared with other apps: a link there is left
    /// as it is, and there is no private database. `updates`, `db` or `db/sync` leading to another folder would have the lists
    /// written there and that folder's `.part` files and `download-` folders removed, a dangling `lock` link its target made,
    /// a list, `.part` or `download-` link the file it leads to written or removed. Each of those links is replaced or
    /// removed, a link of another name is left alone (`pacman.conf` too: the private one is in the runtime folder, and none in
    /// the cache is written or read), and what any of them leads to stays as it was.
    #[test]
    fn links_in_the_private_folder_are_never_followed() {
        let d = folder("links");
        let (system, cache, elsewhere, rc) = (d.join("system"), d.join("cache"), d.join("documents"), d.join("bashrc"));
        let (yggdrasil, updates, db) = (cache.join("yggdrasil"), cache.join("yggdrasil/updates"), cache.join(PRIVATE_DB));
        std::fs::create_dir_all(system.join("sync")).unwrap();
        std::fs::create_dir_all(system.join("local")).unwrap();
        list(&system.join("sync/core.db"), "the system's core", 1_000);
        list(&system.join("sync/extra.db"), "the system's extra", 1_000);
        std::fs::create_dir_all(elsewhere.join("photos")).unwrap();
        std::fs::create_dir_all(elsewhere.join("download-2")).unwrap();
        std::fs::write(elsewhere.join("photos/beach.jpg"), "a photo").unwrap();
        std::fs::write(elsewhere.join("download-2/film.mkv"), "a film").unwrap();
        std::fs::write(elsewhere.join("core.db"), "my core").unwrap();
        std::fs::write(elsewhere.join("draft.part"), "a draft").unwrap();
        std::fs::write(&rc, "mine").unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        let link = |to: &Path, at: &Path| std::os::unix::fs::symlink(to, at).unwrap();
        let untouched = || {
            assert_eq!(names(&elsewhere), ["core.db", "download-2", "draft.part", "photos"]);
            for (name, text) in
                [("photos/beach.jpg", "a photo"), ("download-2/film.mkv", "a film"), ("core.db", "my core"), ("draft.part", "a draft")]
            {
                assert_eq!(std::fs::read_to_string(elsewhere.join(name)).unwrap(), text, "{name}");
            }
            assert_eq!(std::fs::read_to_string(&rc).unwrap(), "mine");
        };
        let real = |p: &Path| std::fs::symlink_metadata(p).unwrap().file_type();
        let ready = || private_db(&cache, &system, Duration::ZERO);

        link(&elsewhere, &yggdrasil);
        assert!(ready().is_none(), "no private database");
        assert!(real(&yggdrasil).is_symlink(), "another app's link is left as it is");
        untouched();
        std::fs::remove_file(&yggdrasil).unwrap();

        std::fs::create_dir(&yggdrasil).unwrap();
        link(&elsewhere, &updates);
        drop(ready().unwrap());
        untouched();
        assert!(real(&updates).is_dir());
        assert_eq!(names(&db.join("sync")), ["core.db", "extra.db"]);

        std::fs::remove_dir_all(db.join("sync")).unwrap();
        link(&elsewhere, &db.join("sync"));
        link(&rc, &db.join("pacman.conf"));
        std::fs::remove_file(updates.join("lock")).unwrap();
        link(&d.join("made-by-a-link"), &updates.join("lock"));
        drop(ready().unwrap());
        untouched();
        assert!(real(&updates.join("lock")).is_file() && !d.join("made-by-a-link").exists(), "the lock's link");
        assert!(real(&db.join("sync")).is_dir());
        assert!(real(&db.join("pacman.conf")).is_symlink(), "left alone, never written through");
        assert_eq!(names(&db.join("sync")), ["core.db", "extra.db"]);

        list(&system.join("sync/core.db"), "the system's core, synced since", 2_000);
        std::fs::remove_file(db.join("sync/core.db")).unwrap();
        link(&rc, &db.join("sync/core.db"));
        link(&rc, &db.join("sync/core.db.part"));
        link(&rc, &db.join("sync/extra.db.part"));
        link(&elsewhere, &db.join("sync/download-AbC123"));
        link(&elsewhere, &db.join("sync/gone.db"));
        drop(ready().unwrap());
        untouched();
        assert!(real(&db.join("sync/core.db")).is_file());
        assert_eq!(std::fs::read_to_string(db.join("sync/core.db")).unwrap(), "the system's core, synced since");
        assert_eq!(names(&db.join("sync")), ["core.db", "extra.db", "gone.db"]);
        assert!(real(&db.join("sync/gone.db")).is_symlink(), "left alone");

        std::fs::remove_dir_all(&db).unwrap();
        link(&elsewhere, &db);
        drop(ready().unwrap());
        untouched();
        assert!(real(&db).is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A held folder stays the one held (YGG-496): the private sync folder renamed away after it was opened and a link to
    /// another folder put at its name, as a program racing a check could, must not have the sweep or the copies remove or write
    /// anything where the link leads, not even files named as a list, a copy cut short or a download folder; the lists go
    /// into the folder held, wherever it is now.
    #[test]
    fn a_held_folder_swapped_for_a_link_is_never_followed() {
        let d = folder("race");
        let (system, sync, moved, victim) = (d.join("system"), d.join("sync"), d.join("moved"), d.join("documents"));
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&sync).unwrap();
        std::fs::create_dir_all(victim.join("download-x")).unwrap();
        list(&system.join("core.db"), "the system's core", 1_000);
        std::fs::write(victim.join("core.db"), "mine").unwrap();
        std::fs::write(victim.join("essay.part"), "half an essay").unwrap();
        std::fs::write(victim.join("download-x/photo.jpg"), "a photo").unwrap();
        let pinned = held(&sync);
        std::fs::rename(&sync, &moved).unwrap();
        std::os::unix::fs::symlink(&victim, &sync).unwrap();
        bring_lists(&system, &pinned).unwrap();
        assert_eq!(names(&victim), ["core.db", "download-x", "essay.part"]);
        assert_eq!(std::fs::read_to_string(victim.join("core.db")).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(victim.join("essay.part")).unwrap(), "half an essay");
        assert_eq!(std::fs::read_to_string(victim.join("download-x/photo.jpg")).unwrap(), "a photo");
        assert_eq!(names(&moved), ["core.db"]);
        assert_eq!(std::fs::read_to_string(moved.join("core.db")).unwrap(), "the system's core");
        assert_eq!(std::fs::metadata(moved.join("core.db")).unwrap().modified().unwrap(), at(1_000));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The checks' lock in the folder `d`, when it is had within `wait` (lock: Ready); None when another holds it (Busy).
    fn take(d: &Path, wait: Duration) -> Option<File> {
        match lock(&held(d), wait).expect("the lock file opens") {
            Private::Ready(lock) => Some(lock),
            Private::Busy => None,
        }
    }

    /// One check at a time (YGG-496): Agora's and Settings' together would sync the one private database at once, and pacman
    /// refuses a sync while another holds its db.lck. A second check waits and has the lock as soon as the first lets go; one that
    /// cannot have it in time gives up instead of hanging; several at once never overlap.
    #[test]
    fn one_check_at_a_time() {
        let d = folder("lock");
        let first = take(&d, Duration::ZERO).unwrap();
        let t = Instant::now();
        assert!(take(&d, Duration::from_millis(500)).is_none(), "not while the first holds it");
        let waited = t.elapsed();
        assert!(waited >= Duration::from_millis(500) && waited < Duration::from_secs(5), "waited its time, then gave up: {waited:?}");
        let waiting = std::thread::spawn({
            let d = d.clone();
            move || take(&d, Duration::from_secs(30)).is_some()
        });
        std::thread::sleep(Duration::from_millis(300));
        drop(first);
        assert!(waiting.join().unwrap(), "had once the first let go");
        let inside = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let checks: Vec<_> = (0..3)
            .map(|_| {
                let (d, inside) = (d.clone(), inside.clone());
                std::thread::spawn(move || {
                    for _ in 0..3 {
                        let _held = take(&d, Duration::from_secs(30)).unwrap();
                        assert!(!inside.swap(true, std::sync::atomic::Ordering::SeqCst), "two checks at once");
                        std::thread::sleep(Duration::from_millis(20));
                        inside.store(false, std::sync::atomic::Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for c in checks {
            c.join().unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A check's pacman holds the lock until it ends, also when the program that started it ended first (Agora closed during a
    /// check): a later check waits for it instead of taking its db.lck for a leftover. `sleep` stands in for pacman.
    #[test]
    fn a_checks_pacman_holds_the_lock_until_it_ends() {
        let d = folder("child");
        let mine = take(&d, Duration::ZERO).unwrap();
        let mut pacman = Command::new("sleep").arg("2").stdin(held_by_child(&mine)).spawn().unwrap();
        drop(mine);
        assert!(take(&d, Duration::ZERO).is_none(), "held while it runs");
        pacman.wait().unwrap();
        assert!(take(&d, Duration::ZERO).is_some(), "free once it ended");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A stand-in pacman: it writes down how it was run in `ran` beside it (a line each, the path given with --config shown as
    /// CONF) and, in `confs`, that path and the text of the conf it leads to (lines joined with "|"); it answers `-Qu` and
    /// `-Sup` with one update, and fails `-Sy` while a file `fail` is beside it.
    const PACMAN: &str = r#"#!/bin/sh
d=$(dirname "$0")
conf= prev= args=
for a in "$@"; do
    [ "$prev" = --config ] && conf=$a && a=CONF
    args="$args $a" prev=$a
done
echo "${args# }" >> "$d/ran"
[ -z "$conf" ] || printf '%s %s\n' "$conf" "$(tr '\n' '|' < "$conf")" >> "$d/confs"
case "$1" in
-Sy) [ ! -e "$d/fail" ] ;;
-Qu) echo 'krita 5.3.4-1 -> 5.3.5-1' ;;
-Sup) echo 'krita extra 1234' ;;
esac
"#;

    /// A stand-in fakeroot: it writes "fakeroot" in `ran` beside it and runs what follows its `--`.
    const FAKEROOT: &str = "#!/bin/sh\necho fakeroot >> \"$(dirname \"$0\")/ran\"\nshift\nexec \"$@\"\n";

    /// The stand-ins FAKEROOT and PACMAN made in the folder `bin`, by their paths. Each is written by another program, so no
    /// thread here holds it open for writing (ETXTBSY when it is run).
    fn stand_ins(bin: &Path) -> (String, String) {
        std::fs::create_dir_all(bin).unwrap();
        let make = |name: &str, script: &str| {
            let (text, path) = (bin.join(format!("{name}.txt")), bin.join(name));
            std::fs::write(&text, script).unwrap();
            assert!(Command::new("install").args(["-m", "755"]).arg(&text).arg(&path).status().unwrap().success());
            path.to_str().unwrap().to_string()
        };
        (make("fakeroot", FAKEROOT), make("pacman", PACMAN))
    }

    /// The lines the stand-ins wrote in the file `name` in `bin` since it was last taken.
    fn taken(bin: &Path, name: &str) -> Vec<String> {
        let text = std::fs::read_to_string(bin.join(name)).unwrap_or_default();
        let _ = std::fs::remove_file(bin.join(name));
        text.lines().map(str::to_string).collect()
    }

    /// The private pacman.conf is the check's own, in the runtime folder, never in the cache (YGG-496): it names the command
    /// that downloads (XferCommand), and other programs of the user, sandboxed ones too, can write the cache. Each check writes
    /// it in a new folder of its own in the runtime folder, gives that path to every pacman it runs (the refresh under
    /// fakeroot, -Qu and -Sup), and removes the folder when it ends, also when the refresh fails; a pacman.conf planted in the
    /// cache's database is never handed to pacman, and two checks never share a folder.
    #[test]
    fn the_private_conf_is_the_checks_own_in_the_runtime_folder() {
        let d = folder("conf");
        let (system, cache, run, bin) = (d.join("system"), d.join("cache"), d.join("run"), d.join("bin"));
        let db = cache.join(PRIVATE_DB);
        for f in [system.join("sync"), system.join("local"), db.clone(), run.clone()] {
            std::fs::create_dir_all(f).unwrap();
        }
        let planted = "[options]\nXferCommand = /planted %u %o\n[core]";
        std::fs::write(db.join("pacman.conf"), planted).unwrap();
        let (fakeroot, pacman) = stand_ins(&bin);
        let conf = unsigned_conf("[options]\nSigLevel = Required\nDownloadUser = alpm\n[core]\nInclude = /etc/pacman.d/x");
        let setup = Setup {
            cache: Some(&cache),
            runtime: Some(&run),
            system: &system,
            conf: &conf,
            wait: Duration::ZERO,
            fakeroot: &fakeroot,
            pacman: &pacman,
        };
        let on = format!("--config CONF --dbpath {}", db.display());
        let ran = [
            "fakeroot".to_string(),
            format!("-Sy --logfile /dev/null {on}"),
            format!("-Qu {on}"),
            format!("-Sup --print-format %n %r %s {on}"),
        ];
        let mut folders = Vec::new();
        for refreshes in [true, false] {
            if !refreshes {
                std::fs::write(bin.join("fail"), "").unwrap();
            }
            let c = check(&setup, true);
            assert_eq!((c.refreshed, c.busy, c.download), (refreshes, false, 1_234));
            assert_eq!(taken(&bin, "ran"), ran);
            let confs = taken(&bin, "confs");
            assert!(confs.len() == 3 && confs.iter().all(|c| *c == confs[0]), "one conf, given to every pacman: {confs:?}");
            let (path, text) = confs[0].split_once(' ').unwrap();
            assert_eq!(text, conf.replace('\n', "|"), "the private conf");
            let path = Path::new(path);
            assert!(path.starts_with(&run) && !path.starts_with(&cache), "in the runtime folder: {path:?}");
            let folder = path.parent().unwrap();
            let name = folder.file_name().unwrap().to_str().unwrap();
            assert!(name.starts_with(&format!("yggdrasil-updates-{}-", std::process::id())), "{name}");
            assert_eq!(names(&run), Vec::<String>::new(), "the folder is gone once the check ended");
            folders.push(folder.to_path_buf());
        }
        assert_ne!(folders[0], folders[1], "a folder of each check's own");
        assert_eq!(std::fs::read_to_string(db.join("pacman.conf")).unwrap(), planted, "the planted conf, left as it was");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Two checks at once never share a conf folder (YGG-496), and a folder found at a name (a leftover of an earlier process
    /// with the same number) is never used, nor what is in it touched: the next name is tried. The folder is the user's alone
    /// (0700), with the conf in it, and goes when it is dropped.
    #[test]
    fn two_checks_never_share_a_conf_folder() {
        let run = folder("run");
        let next = CHECKS.load(Ordering::Relaxed);
        for n in next..next + 2 {
            let left = run.join(format!("yggdrasil-updates-{}-{n}", std::process::id()));
            std::fs::create_dir(&left).unwrap();
            std::fs::write(left.join("pacman.conf"), "a leftover").unwrap();
        }
        let (one, two) = (ConfDir::new(&run, "one").unwrap(), ConfDir::new(&run, "two").unwrap());
        assert_ne!(one.0, two.0);
        assert_eq!(std::fs::read_to_string(one.conf()).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(two.conf()).unwrap(), "two");
        let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&one.0).unwrap().permissions()) & 0o777;
        assert_eq!(mode, 0o700, "the user's alone");
        drop((one, two));
        assert_eq!(names(&run).len(), 2, "only the leftovers stay");
        for name in names(&run) {
            assert_eq!(std::fs::read_to_string(run.join(name).join("pacman.conf")).unwrap(), "a leftover");
        }
        let _ = std::fs::remove_dir_all(&run);
    }

    /// Only a check that does not have the lock in time reads the private database as it is (YGG-496): another check holds
    /// the lock and refreshes that database, so this one shows what that one has at hand and says so (`busy`). Every other way
    /// the private database cannot be used has it read pacman's own, never a private copy as it was left: no runtime folder
    /// (and then the cache is not touched), `yggdrasil` not a folder, a list that cannot be written in (here a folder in the
    /// place of its `.part`, as a full disk would fail the copy: the private lists would know less than the system's), or
    /// `yggdrasil` moved and linked back (the private database there is never refreshed, and an earlier check's was read
    /// before). Both ask the download sizes: before, the fallback asked none, and Settings showed every update as already
    /// downloaded. Neither is refreshed, and what stands in the way is left as it is.
    #[test]
    fn only_a_check_that_waited_out_another_reads_the_private_database_as_it_is() {
        let d = folder("fallback");
        let (system, cache, run, bin) = (d.join("system"), d.join("cache"), d.join("run"), d.join("bin"));
        std::fs::create_dir_all(system.join("sync")).unwrap();
        std::fs::create_dir_all(system.join("local")).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        let (fakeroot, pacman) = stand_ins(&bin);
        let setup = Setup {
            cache: Some(&cache),
            runtime: Some(&run),
            system: &system,
            conf: "[core]",
            wait: Duration::ZERO,
            fakeroot: &fakeroot,
            pacman: &pacman,
        };
        // whether the check said it was busy, and how pacman was run
        let read = |setup: Setup| {
            let c = check(&setup, true);
            assert!(!c.refreshed);
            assert_eq!(c.download, 1_234);
            assert_eq!(c.updates.len(), 1);
            assert_eq!((c.updates[0].name.as_str(), c.updates[0].size, c.updates[0].repo.as_str()), ("krita", 1_234, "extra"));
            assert_eq!(names(&run), Vec::<String>::new(), "no conf folder left");
            (c.busy, taken(&bin, "ran"))
        };
        let own = (false, vec!["-Qu".to_string(), "-Sup --print-format %n %r %s".to_string()]);

        assert_eq!(read(Setup { cache: None, ..setup }), own, "no cache folder: pacman's own");
        assert_eq!(read(Setup { runtime: None, ..setup }), own, "no runtime folder: pacman's own");
        let missing = d.join("missing");
        assert_eq!(read(Setup { runtime: Some(&missing), ..setup }), own, "a runtime folder that is missing: pacman's own");
        assert!(std::fs::symlink_metadata(&cache).is_err(), "without a runtime folder the cache is not touched");

        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("yggdrasil"), "another app's").unwrap();
        assert_eq!(read(setup), own, "yggdrasil not a folder: pacman's own");
        assert_eq!(std::fs::read_to_string(cache.join("yggdrasil")).unwrap(), "another app's");
        std::fs::remove_file(cache.join("yggdrasil")).unwrap();

        let other = private_db(&cache, &system, Duration::ZERO).unwrap();
        assert!(matches!(other, Private::Ready(_)));
        let on = format!("--config CONF --dbpath {}", cache.join(PRIVATE_DB).display());
        let private = (true, vec![format!("-Qu {on}"), format!("-Sup --print-format %n %r %s {on}")]);
        assert_eq!(read(setup), private, "another check holds the lock: its private database");
        let confs = taken(&bin, "confs");
        let own_conf = |c: &String| c.starts_with(run.to_str().unwrap());
        assert!(confs.len() == 2 && confs.iter().all(own_conf), "with the check's own conf: {confs:?}");
        drop(other);

        let db = cache.join(PRIVATE_DB);
        list(&system.join("sync/core.db"), "the system's core", 1_000);
        std::fs::create_dir_all(db.join("sync/core.db.part/in-the-way")).unwrap();
        assert_eq!(read(setup), own, "a list that cannot be written in: pacman's own");
        assert!(db.join("sync/core.db.part/in-the-way").is_dir());
        std::fs::remove_dir_all(db.join("sync/core.db.part")).unwrap();

        std::fs::rename(cache.join("yggdrasil"), d.join("moved")).unwrap();
        std::os::unix::fs::symlink(d.join("moved"), cache.join("yggdrasil")).unwrap();
        assert_eq!(read(setup), own, "yggdrasil moved and linked back: pacman's own, not the copy there");
        assert!(std::fs::symlink_metadata(cache.join("yggdrasil")).unwrap().file_type().is_symlink());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The private pacman.conf checks no signatures and downloads as the user (YGG-496): with Arch's `DownloadUser = alpm`
    /// (pacman 7.0 on) the check's `fakeroot pacman -Sy` fails ("switching to sandbox user 'alpm' failed"). An indented or
    /// spaceless line goes too; a commented one is left, as pacman reads none.
    #[test]
    fn the_private_conf_checks_no_signatures() {
        let c = unsigned_conf(
            "[options]\nSigLevel = Required DatabaseOptional\nLocalFileSigLevel = Optional\nDownloadUser = alpm\n\
             #DownloadUser = alpm\n[core]\n  SigLevel = Required\n\tDownloadUser=alpm\nInclude = x",
        );
        assert_eq!(c, "[options]\nSigLevel = Never\n#DownloadUser = alpm\n[core]\nInclude = x");
    }
}
