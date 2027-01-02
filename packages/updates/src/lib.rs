//! What the package repositories can update right now, for Agora's Updates and Settings > General > Software update (one
//! checker, so both say the same).
//!
//! The repositories are asked afresh without root, as checkupdates does: a private pacman database is refreshed with
//! `fakeroot pacman -Sy --dbpath` and `pacman -Qu` reads it. It is kept between checks in the session's runtime folder,
//! `$XDG_RUNTIME_DIR/yggdrasil-updates`, as checkupdates keeps its own in a temporary folder until the next boot: only when
//! `$XDG_RUNTIME_DIR` is an absolute path to a real folder (not a link) that is the user's alone (theirs, with no group or
//! other permission bits: 0700, as logind makes it), and never for root (su or sudo -E can hand root a user's runtime
//! folder); otherwise there is no private database and pacman's own is read. The check asks no more of the folder than that.
//! logind's runtime folder (`/run/user/UID`) is also in memory (tmpfs) and removed at logout, and a sandboxed program (a
//! Flatpak app) cannot reach it unless it was given this very folder: there only the user's own programs outside a sandbox
//! can touch the private database, and those can do anything the user can anyway. A session that points `$XDG_RUNTIME_DIR`
//! somewhere else gets what that folder gives. `yggdrasil-updates` holds the checks' `lock`, the private `pacman.conf`
//! (unsigned_conf, written whole by each check) and `db`: `db/local`, a link to the installed packages, and `db/sync`, the
//! package lists.
//!
//! So that it takes little memory, a private list the system's own is up to date for is a link to the system's list
//! (`/var/lib/pacman/sync/REPO.db`), not a copy. pacman asks a mirror for a list only when the mirror's is newer than the
//! file (If-Modified-Since), and for a link that is the system list's time, so a check downloads only the lists the mirrors
//! changed since the system synced. pacman writes such a list beside the link (`REPO.db.part`) and renames it over the link;
//! the system's list is never written. Only those lists, newer than the system's, take memory, and they are kept, so a check
//! soon after another mostly downloads none. In logind's runtime folder a list a mirror serves stays in memory until the
//! first check after the system's next sync, or logout (pacman downloads a list of 128 MiB at most). Before each check, under
//! the lock, a system list is linked in where the private one is missing, is neither a link to it nor a file (a link elsewhere,
//! a folder), or is a file written before the system's list (the system synced since) or dated over ten minutes after now
//! (FUTURE_SLACK); a file written after it (an earlier check fetched it) stays. Which was written last decides (the change
//! times), not the lists' own times, the mirrors' dates: after the system synced to an older list (a mirror that lags, a
//! rollback to the archive), a newer private list would otherwise stay, and the check would list updates the system's
//! mirror does not have. Only a date to come counts: pacman dates a list it fetches by the mirror's Last-Modified and asks
//! with that date, so a mirror that answered once with a date to come (a bad one, or a man in the middle) would otherwise
//! have every mirror answer "not modified", and every check say it refreshed, until the system synced.
//!
//! One check runs at a time (Agora's and Settings' may start together): the others wait for the lock, a file that is only
//! made when it is missing, never removed then (a link in its place is), so two checks that start together lock the one
//! file. pacman's own databases in /var/lib/pacman are never written, so a terminal's `pacman -Syu` sees nothing changed and
//! their db.lck is never taken. A check that does not have the lock within two minutes reads the private database as the
//! other check has it, refreshes nothing and says so (Asked::Busy). Every other way the private database cannot be used (no
//! runtime folder of the user's alone, root, a `yggdrasil-updates` folder of another user's, a list that cannot be linked
//! in, as in a full runtime folder) has the check read pacman's own databases and say that (Asked::Not); a link or a file in the place of
//! `yggdrasil-updates` is removed and the folder made. Either way the download sizes are asked.
//!
//! What `pacman -Qu` does not tell, `lists` reads in the same lists: the packages that take the place of an old one, updates
//! like any other, and what is installed from outside the repositories, which cannot be told while a repository has no list.

pub mod history;
pub mod joined;
mod lists;
pub mod pause;

pub use lists::{foreign, lists_missing};

use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

/// One package that can be updated.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    /// The installed packages it replaces ("Saga" for the old Notes): they go and it comes. `old` is then the version of it that
    /// is installed, or of the first of them.
    pub replaces: Vec<String>,
}

impl Update {
    /// What the pages say of it beside its name: "1.0-1 -> 1.1-1, replaces notes".
    pub fn change(&self) -> String {
        let versions = format!("{} -> {}", self.old, self.new);
        match &self.replaces[..] {
            [] => versions,
            [one] => format!("{versions}, replaces {one}"),
            [one, other] => format!("{versions}, replaces {one} and {other}"),
            [first @ .., last] => format!("{versions}, replaces {}, and {last}", first.join(", ")),
        }
    }
}

/// Whether a check asked the update servers, and why its list is not theirs when it is not (YGG-497).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Asked {
    /// They answered: the list is theirs.
    #[default]
    Answered,
    /// They were asked and one did not give its list (no network, a mirror down); lists others gave are in.
    NoAnswer,
    /// The refresh failed before or beside that (no repository set up, a full runtime folder): not said to be the servers.
    Failed,
    /// Another check held the lock past LOCK_WAIT, so this one read what that check had at hand.
    Busy,
    /// They were not asked: there is no private database to refresh (see the module's doc), or fakeroot did not start.
    Not,
}

impl Asked {
    /// What a page says of a list that is not the servers' own; None when it is.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Asked::Answered => None,
            Asked::NoAnswer => Some("an update server didn't respond"),
            Asked::Failed => Some("the package lists couldn't be refreshed"),
            Asked::Busy => Some("another update check was still running"),
            Asked::Not => Some("the update servers weren't contacted, so the package lists may be out of date"),
        }
    }
}

/// What one check of the repositories found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Check {
    pub updates: Vec<Update>,
    /// Bytes still to download for them (what pacman's cache already holds counts nothing); 0 when not asked for.
    pub download: u64,
    /// Whether the update servers answered. When they did not, `updates` is what the newest lists at hand knew: the private
    /// database's (the system's lists, or those an earlier check fetched after them), or, without it, pacman's own databases'
    /// last refresh.
    pub asked: Asked,
    /// The installed packages no repository has, by the same lists; None when a repository has no list, so that it cannot be
    /// told.
    pub foreign: Option<Vec<String>>,
    /// The arguments that have pacman (and yay) read those lists; none: they are pacman's own.
    pub on: Vec<OsString>,
}

/// `pacman -Qu` (and `yay -Qua`) lines: "name old -> new"; other lines are skipped, and so are one that ends in "[ignored]"
/// (pacman.conf ignores the package, so no update takes it; the word is only so in the C locale) and one whose name or versions hold anything a package's name and versions never have (plain_update), so what a
/// package list says can never bring shell syntax, a path or an option to the pages and the files that show the updates.
pub fn parse_updates(text: &str, aur: bool) -> Vec<Update> {
    text.lines()
        .filter(|l| !l.ends_with("[ignored]"))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (name, old, arrow, new) = (it.next()?, it.next()?, it.next()?, it.next()?);
            (arrow == "->" && plain_update(name, old, new)).then(|| Update {
                name: name.to_string(),
                old: old.to_string(),
                new: new.to_string(),
                aur,
                size: 0,
                repo: String::new(),
                replaces: vec![],
            })
        })
        .collect()
}

/// Whether an update's name and versions hold only what a package's name and versions are made of (package_word), the name
/// not starting with `-` or `.`. parse_updates keeps only such lines, and Settings reads its kept answer back so.
pub fn plain_update(name: &str, old: &str, new: &str) -> bool {
    [name, old, new].into_iter().all(package_word) && !name.starts_with(['-', '.'])
}

/// Only what pacman's package names and versions are made of: ASCII letters and digits, and `@ . _ + - ~ :` (a version's
/// epoch is `N:`).
fn package_word(w: &str) -> bool {
    w.chars().all(|c| c.is_ascii_alphanumeric() || "@._+-~:".contains(c))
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
/// dependency the update pulls in counts too). The sizes are a mirror's word, which can claim any size: the sum stops at the
/// most a u64 holds instead of overflowing.
pub fn add_sizes(updates: &mut [Update], download: &[(String, String, u64)]) -> u64 {
    for u in updates.iter_mut() {
        if let Some((_, r, s)) = download.iter().find(|(n, ..)| *n == u.name) {
            u.size = *s;
            u.repo = r.clone();
        }
    }
    download.iter().fold(0, |sum, (.., s)| sum.saturating_add(*s))
}

/// The user's folder for what the update pages keep (Pause updates' end, Settings' kept answer), from the environment `env`
/// (std::env::var_os in use): `yggdrasil` in `$XDG_STATE_HOME`, else in `$HOME/.local/state`, each only when it is an
/// absolute path (the XDG base directory spec ignores a relative one); None without either.
pub fn state_folder(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let absolute = |var| env(var).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = absolute("XDG_STATE_HOME").or_else(|| Some(absolute("HOME")?.join(".local/state")))?;
    Some(base.join("yggdrasil"))
}

/// pacman.conf for the private database (kept in the runtime folder, the lists the system is up to date for linked to the
/// system's own): no signature checks, and the lists downloaded as the user. Without root the keyring cannot be read, so
/// repositories that require signed databases (CachyOS's) would fail; this only lists names and versions, and the real update
/// still checks everything. `DownloadUser` (Arch's pacman.conf has `DownloadUser = alpm` since pacman 7.0) has pacman switch
/// to that user to download, which the check's `fakeroot pacman -Sy` cannot do: every refresh would fail.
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
/// would keep for the whole boot). The installer's (the new system's lists, and --prefetch's private database); the update
/// check links the system's lists instead (bring_lists).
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

/// `NAME.part` beside the file `path`, where its new contents are made before they are renamed in.
fn part_of(path: &Path) -> PathBuf {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    PathBuf::from(part)
}

/// The file `path` replaced whole: `write` fills a new file beside it (`NAME.part`, one a killed write left removed first),
/// which is flushed to the disk and then renamed over it. A write cut short (the program killed, a full disk, a power cut)
/// leaves the old file as it was and no part of it in its place (a failed one is removed), never a part of a list (or an
/// empty one) dated as a whole one, which pacman would keep until the mirror changed; without the flush a power cut could do
/// that, as ext4 and btrfs write a file renamed to a new name later than the rename. The new file is made with create_new,
/// which never opens through a link left at its name, and the rename puts it in the place of a link at `path` without
/// following it. copy_list writes so, and so are the private pacman.conf and Settings' kept answer written.
pub fn write_whole(path: &Path, write: impl FnOnce(&File) -> std::io::Result<()>) -> std::io::Result<()> {
    let part = part_of(path);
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

/// A folder at `path` removed (remove_dir_all follows no link), so that a rename can put a file or a link there.
fn clear_folder(path: &Path) {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        let _ = std::fs::remove_dir_all(path);
    }
}

/// A link to `target` put at `path`: made beside it (`NAME.part`, one left there removed first) and renamed over it, so
/// `path` is never missing, and a link, a file or a pipe at `path` is replaced, never followed or opened. A folder there is
/// removed first (clear_folder).
fn link_in(target: &Path, path: &Path) -> std::io::Result<()> {
    clear_folder(path);
    let part = part_of(path);
    let _ = std::fs::remove_file(&part);
    std::os::unix::fs::symlink(target, &part)?;
    std::fs::rename(&part, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

/// pacman's own database: its package lists (`sync`) and the installed packages (`local`).
const SYSTEM_DB: &str = "/var/lib/pacman";

/// The private database's folder in the session's runtime folder.
const PRIVATE: &str = "yggdrasil-updates";

/// How long a check waits for one already running (Agora's and Settings' at once) before it reads what that one has at hand,
/// without a refresh (Asked::Busy).
const LOCK_WAIT: Duration = Duration::from_secs(120);

/// How far after now a list an earlier check fetched may be dated and still be kept (bring_lists): enough for a mirror whose
/// clock is a few minutes ahead. One dated later still gives way to the link to the system's list.
const FUTURE_SLACK: Duration = Duration::from_secs(10 * 60);

/// The session's runtime folder, for the private database of the user `uid`: `$XDG_RUNTIME_DIR` when it is that user's
/// alone (users_alone). None otherwise, and then there is no private database: pacman's own databases are read.
fn runtime_home(uid: u32) -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| users_alone(p, uid))
}

/// Whether `path` is a folder of the user `uid`'s alone: an absolute path to a real folder (symlink_metadata, not a link to
/// one) that is the user's, with no group or other permission bits (private_to), as logind makes the runtime folder (0700).
fn users_alone(path: &Path, uid: u32) -> bool {
    let alone = |m: std::fs::Metadata| m.is_dir() && private_to(m.uid(), m.mode(), uid);
    path.is_absolute() && std::fs::symlink_metadata(path).is_ok_and(alone)
}

/// Whether a folder of the user `owner` with the mode `mode` is the user `uid`'s alone: theirs, with no group or other
/// permission bits. Never for root (uid 0): a program run as root with a user's runtime folder (su, sudo -E) must not make
/// or use a folder there.
fn private_to(owner: u32, mode: u32, uid: u32) -> bool {
    uid != 0 && owner == uid && mode & 0o077 == 0
}

/// The user this program runs as: its effective user id, from /proc/self/status. None without /proc (then there is no
/// private database).
fn uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|l| l.strip_prefix("Uid:"))?.split_whitespace().nth(1)?.parse().ok()
}

/// The folder `path`, the check's own, made ready: made (mode 0700) when it is missing, a link or a file in its place
/// removed first. Some when it is then a real folder (not a link) owned by the user `uid`; a folder of another user's (a
/// runtime folder that others can write in) is left as it is, and None.
fn own_folder(path: &Path, uid: u32) -> Option<()> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::DirBuilder::new().mode(0o700).create(path);
    }
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.uid() == uid).then_some(())
}

/// The private database for one check (private_db).
enum Private {
    /// Made ready under the lock, which is held until this is dropped: the check refreshes it, then reads it.
    Ready(File),
    /// Another check held the lock past the wait: this one reads the private database as that one has it.
    Busy,
}

/// The private database in the folder `private` (`$XDG_RUNTIME_DIR/yggdrasil-updates`) for a check: the folder made the
/// user's own (own_folder), the lock taken within `wait` (lock) and the database made ready under it (ready_db) from
/// pacman's own database `system`, with the private pacman.conf `conf`; or Busy when another check held the lock all that
/// time. None when any of it fails: the check reads pacman's own databases.
fn private_db(private: &Path, system: &Path, conf: &str, wait: Duration) -> Option<Private> {
    let uid = uid()?;
    own_folder(private, uid)?;
    let held = lock(&private.join("lock"), wait)?;
    if matches!(held, Private::Ready(_)) {
        ready_db(private, system, conf, uid)?;
    }
    Some(held)
}

/// The checks' lock, the file `path`, taken within `wait` (looked at five times a second): a check waits for the one running,
/// as pacman refuses to sync a database another pacman is syncing (its db.lck). Ready with the lock, Busy when it is not had
/// in time, None when the file cannot be opened or locked. The kernel lets go of it when every holder has ended, however it
/// ended. A link (or anything else there that is not a file) in its place is removed first, so the lock is never made or
/// taken through a link; a missing one is only made. Were a missing one removed too, two checks starting together on a
/// session's first check could both run: one makes the file and locks it, the other removes it, makes a new one and locks
/// that.
fn lock(path: &Path, wait: Duration) -> Option<Private> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        let _ = std::fs::remove_file(path);
    }
    let file = File::options().read(true).write(true).create(true).truncate(false).open(path).ok()?;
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

/// The private database in the folder `private` made ready for a check, under the lock: the private pacman.conf `conf`
/// written whole (write_whole), `db` and `db/sync` the user's own folders (own_folder), `db/local` a link to the installed
/// packages of pacman's own database `system` (read only), a `db/db.lck` removed, and the system's lists brought into
/// `db/sync` (bring_lists). pacman leaves db.lck behind when it is killed, and refuses every later sync while it is there; no
/// other check runs while the lock is held and a check's pacman holds the lock until it ends (held_by_child), so here it can
/// only be such a leftover. None when any of it cannot be made (a full runtime folder): then the private lists could know
/// less than the system's.
fn ready_db(private: &Path, system: &Path, conf: &str, uid: u32) -> Option<()> {
    let conf_path = private.join("pacman.conf");
    clear_folder(&conf_path);
    write_whole(&conf_path, |mut f| f.write_all(conf.as_bytes())).ok()?;
    let db = private.join("db");
    own_folder(&db, uid)?;
    own_folder(&db.join("sync"), uid)?;
    let installed = system.join("local");
    if std::fs::read_link(db.join("local")).ok().as_deref() != Some(installed.as_path()) {
        link_in(&installed, &db.join("local")).ok()?;
    }
    let _ = std::fs::remove_file(db.join("db.lck"));
    bring_lists(&system.join("sync"), &db.join("sync")).ok()
}

/// The system's package lists (each `REPO.db` in pacman's sync folder `from`) brought into the private sync folder `to`.
/// First what a killed check or pacman left there goes: a link or list cut short (`NAME.part`) and pacman's download folders
/// (`download-*`). Anything else stays: the list of a repository no longer configured is harmless, as pacman reads only the
/// configured ones, and one only the private pacman.conf names keeps the list its `-Sy` fetched. Then each system list is
/// linked in (link_in) unless the private one is a link to it already, or a file written after it (an earlier check's
/// `-Sy` fetched a newer list, which pacman downloads again only when a mirror has a newer one still) and dated no later
/// than FUTURE_SLACK after now. Which was written last is told by the change times (ctime, which no program can set:
/// pacman's rename sets the system list's as it syncs, the private pacman's download the private one's), not by the
/// modification times, the mirrors' dates: after the system synced to an older list (a mirror that lags, a rollback to the
/// archive), a newer private list would stay, its `-Sy` would hear "not modified", and the check would list updates the
/// system's mirror does not have. pacman dates a list it fetches by the mirror's Last-Modified and asks the mirrors with
/// that date: a list dated to come (a bad mirror, or a man in the middle, answering once with such a date) would otherwise
/// hear "not modified" from every mirror until the system synced after it, and every check would say it refreshed. The
/// signatures and the `.files` lists are not linked (the private pacman.conf checks no signatures; only `pacman -F` reads
/// the `.files` lists). Nothing is brought when `from` cannot be read. An error is a list that could not be linked in.
fn bring_lists(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Ok(rd) = std::fs::read_dir(to) {
        for e in rd.flatten() {
            let (name, at) = (e.file_name(), e.path());
            if name.as_bytes().ends_with(b".part") {
                let _ = std::fs::remove_file(at);
            } else if name.as_bytes().starts_with(b"download-") {
                let folder = e.file_type().is_ok_and(|k| k.is_dir());
                let _ = if folder { std::fs::remove_dir_all(at) } else { std::fs::remove_file(at) };
            }
        }
    }
    let Ok(rd) = std::fs::read_dir(from) else { return Ok(()) };
    let written = |m: &std::fs::Metadata| (m.ctime(), m.ctime_nsec());
    // the latest date a kept list may have
    let latest = SystemTime::now() + FUTURE_SLACK;
    for name in rd.flatten().map(|e| e.file_name()).filter(|n| n.as_bytes().ends_with(b".db")) {
        let (list, at) = (from.join(&name), to.join(&name));
        let Ok(system) = std::fs::metadata(&list) else { continue };
        if !system.is_file() {
            continue;
        }
        let up_to_date = match std::fs::symlink_metadata(&at) {
            Ok(own) if own.is_symlink() => std::fs::read_link(&at).is_ok_and(|target| target == list),
            Ok(own) => own.is_file() && written(&own) >= written(&system) && own.modified().is_ok_and(|t| t <= latest),
            Err(_) => false,
        };
        if !up_to_date {
            link_in(&list, &at)?;
        }
    }
    Ok(())
}

/// Asks the repositories what can be updated (needs the network; a few seconds), with the download size when `size` is set.
/// While another check runs past LOCK_WAIT it reads the private database as that one has it (Asked::Busy); without the
/// private database it reads pacman's own databases (Asked::Not; see the module's doc).
pub fn check_repos(size: bool) -> Check {
    let conf = unsigned_conf(&std::fs::read_to_string("/etc/pacman.conf").unwrap_or_default());
    let runtime = uid().and_then(runtime_home);
    let setup = Setup {
        runtime: runtime.as_deref(),
        system: Path::new(SYSTEM_DB),
        conf: &conf,
        wait: LOCK_WAIT,
        fakeroot: "fakeroot",
        pacman: "pacman",
        pacman_conf: "pacman-conf",
    };
    check(&setup, size)
}

/// What a check works with: check_repos gives the session's runtime folder, the system's database and the real programs; a
/// test gives its own folders and stand-ins.
#[derive(Clone, Copy)]
struct Setup<'a> {
    /// The session's runtime folder, which holds the private database (runtime_home); without it there is none.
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
    /// What reads pacman.conf (lists.rs).
    pacman_conf: &'a str,
}

/// Whether a failed `pacman -Sy` (its messages untranslated) failed at a server: "error: failed retrieving file 'core.db' from
/// HOST : ...". A bad pacman.conf, no server set up or a folder that cannot be written says other things, and no server is asked.
fn refused_by_server(stderr: &str) -> bool {
    stderr.lines().any(|l| l.contains("failed retrieving file"))
}

/// check_repos with what `setup` gives. The private database (`yggdrasil-updates` in the runtime folder) is refreshed
/// (`-Sy`) only when it was made ready under the lock; while another check holds the lock it is read as that one has it,
/// without the lock, as `-Qu` and `-Sup` take no db.lck. pacman is given the private pacman.conf and database by their paths.
fn check(setup: &Setup, size: bool) -> Check {
    let private = setup.runtime.map(|r| r.join(PRIVATE));
    let private = private.and_then(|p| Some((private_db(&p, setup.system, setup.conf, setup.wait)?, p)));
    // the private pacman.conf and database; else none: pacman's own
    let on_db: Vec<OsString> = match &private {
        Some((_, p)) => vec!["--config".into(), p.join("pacman.conf").into(), "--dbpath".into(), p.join("db").into()],
        None => Vec::new(),
    };
    let asked = match &private {
        Some((Private::Ready(lock), _)) => match Command::new(setup.fakeroot)
            .arg("--")
            .arg(setup.pacman)
            .args(["-Sy", "--logfile", "/dev/null"])
            .args(&on_db)
            // pacman's own words, for refused_by_server
            .env("LC_ALL", "C")
            .stdin(held_by_child(lock))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
        {
            Ok(o) if o.status.success() => Asked::Answered,
            Ok(o) if refused_by_server(&String::from_utf8_lossy(&o.stderr)) => Asked::NoAnswer,
            Ok(_) => Asked::Failed,
            Err(_) => Asked::Not,
        },
        Some((Private::Busy, _)) => Asked::Busy,
        None => Asked::Not,
    };
    let ask = |what: &[&str]| {
        let out = Command::new(setup.pacman).args(what).args(&on_db).env("LC_ALL", "C").stderr(Stdio::null()).output();
        out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    };
    let on = private.as_ref().map(|(_, folder)| folder.as_path());
    let (newer, lists) = std::thread::scope(|s| {
        let lists = s.spawn(|| lists::Lists::read(setup.pacman_conf, on));
        (ask(&["-Qu"]), lists.join().ok().flatten())
    });
    let mut updates = parse_updates(&newer, false);
    if let Some(lists) = &lists {
        lists.add_replacing(&mut updates);
    }
    let download = if size && !updates.is_empty() {
        add_sizes(&mut updates, &parse_download(&ask(&["-Sup", "--print-format", "%n %r %s"])))
    } else {
        0
    };
    updates.sort_by(|a, b| a.name.cmp(&b.name));
    Check { updates, download, asked, foreign: lists.and_then(|l| l.foreign()), on: on_db }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// The check runs its refresh under fakeroot, which nothing else brings: without it no update is ever offered (YGG-541).
    #[test]
    fn the_packages_that_check_bring_fakeroot() {
        for package in ["yggdrasil-settings", "yggdrasil-agora"] {
            let recipe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pkgbuilds").join(package).join("PKGBUILD");
            let recipe = std::fs::read_to_string(&recipe).unwrap();
            let depends =
                recipe.split("\ndepends=(").nth(1).and_then(|r| r.split("\noptdepends=(").next()).expect("depends, then optdepends");
            assert!(depends.contains("'fakeroot'"), "{package}: {depends}");
        }
    }

    #[test]
    fn update_lines_are_read() {
        let u = parse_updates("krita 5.3.4-1 -> 5.3.5-1\nvivaldi 7.0-1 -> 7.1-1 [ignored]\nnoise\nx 1 2 3\n", false);
        assert_eq!(u.len(), 1, "what pacman.conf ignores is not waiting: {u:?}");
        assert_eq!((u[0].name.as_str(), u[0].old.as_str(), u[0].new.as_str(), u[0].aur), ("krita", "5.3.4-1", "5.3.5-1", false));
        assert!(parse_updates("a 1 -> 2", true)[0].aur);
    }

    /// A line whose name or versions hold anything a package's never have is dropped (YGG-496): the package lists come from the
    /// mirrors (and the private ones could be planted), and what they say ends up on the pages and in Settings' saved answer,
    /// so it can never bring shell syntax, a path or an option. Names and versions as pacman makes them stay (an epoch, `+`,
    /// `@`, `~`, `_`), and a dropped line takes no other with it.
    #[test]
    fn update_text_is_only_names_and_versions() {
        let good = "lib32-gcc-libs 15.1.1+r7-1 -> 15.2.0+r1-1\nmesa 1:25.2.6-1 -> 1:25.3.0~rc1-1\n\
                    node@22 22.1_0-1 -> 22.2_0-1\n";
        assert_eq!(parse_updates(good, false).len(), 3);
        for bad in [
            "evil$(reboot) 1 -> 2",
            "evil 1 -> 2;reboot",
            "evil 1`id` -> 2",
            "evil 1 -> 2|sh",
            "evil 1 -> 2>x",
            "evil&reboot 1 -> 2",
            "evil 'x' -> 2",
            "evil 1 -> \"2\"",
            "../../.bashrc 1 -> 2",
            "-rf 1 -> 2",
            ".hidden 1 -> 2",
            "\u{e9}vil 1 -> 2",
        ] {
            assert!(parse_updates(bad, true).is_empty(), "{bad}");
        }
        let u = parse_updates("krita 5-1 -> 6-1\nevil$(reboot) 1 -> 2\nbash 5.3-1 -> 5.3-2\n", false);
        assert_eq!(u.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["krita", "bash"]);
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
        let huge = parse_download(&format!("linux core {}\nmesa extra {}\n", u64::MAX - 1, u64::MAX - 2));
        assert_eq!(add_sizes(&mut u, &huge), u64::MAX, "a mirror's huge sizes add up to the most there can be, no overflow");
    }

    /// What the update pages keep is in `$XDG_STATE_HOME/yggdrasil`, else `~/.local/state/yggdrasil` (YGG-496), each only
    /// when it is an absolute path: a relative one would be taken from wherever the program was started.
    #[test]
    fn the_state_folder_is_xdg_state_home_or_local_state() {
        let env = |state: Option<&'static str>, home: Option<&'static str>| {
            move |var: &str| match var {
                "XDG_STATE_HOME" => state.map(OsString::from),
                "HOME" => home.map(OsString::from),
                _ => Some(OsString::from("/elsewhere")),
            }
        };
        let at = |p: &str| Some(PathBuf::from(p));
        assert_eq!(state_folder(env(Some("/state"), Some("/home/u"))), at("/state/yggdrasil"));
        assert_eq!(state_folder(env(None, Some("/home/u"))), at("/home/u/.local/state/yggdrasil"));
        assert_eq!(state_folder(env(Some("state"), Some("/home/u"))), at("/home/u/.local/state/yggdrasil"), "relative");
        assert_eq!(state_folder(env(None, Some("home/u"))), None, "relative");
        assert_eq!(state_folder(env(None, None)), None);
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
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(dir).unwrap();
        let mut n: Vec<String> = entries.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        n.sort();
        n
    }

    fn text(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn date(path: &Path) -> std::time::SystemTime {
        std::fs::metadata(path).unwrap().modified().unwrap()
    }

    /// Where the link `name` in `dir` leads; None when it is not a link.
    fn linked(dir: &Path, name: &str) -> Option<PathBuf> {
        std::fs::read_link(dir.join(name)).ok()
    }

    fn link(to: &Path, at: &Path) {
        std::os::unix::fs::symlink(to, at).unwrap();
    }

    /// The wait for a lock that should be free: a child process another test is starting holds every open file of this one for
    /// a moment (until it runs its program), the lock a check has just let go of too.
    const FREE: Duration = Duration::from_secs(10);

    /// Waits past a tick of the file system's clock, so a file written next has a later change time than one written before.
    fn later() {
        std::thread::sleep(Duration::from_millis(20));
    }

    /// When the file at `path` was last written (its change time).
    fn written(path: &Path) -> (i64, i64) {
        let m = std::fs::symlink_metadata(path).unwrap();
        (m.ctime(), m.ctime_nsec())
    }

    /// A made-up pacman database of the system at `system`: its installed packages (`local`) and its package lists (`sync`),
    /// each a name, its text and its date.
    fn made_system(system: &Path, lists: &[(&str, &str, u64)]) {
        std::fs::create_dir_all(system.join("local")).unwrap();
        std::fs::create_dir_all(system.join("sync")).unwrap();
        for (name, text, secs) in lists {
            list(&system.join("sync").join(name), text, *secs);
        }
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
        link(&d.join("mine"), &d.join("copy.db.part"));
        copy_list(d.join("core.db"), d.join("copy.db")).unwrap();
        assert_eq!(text(&d.join("copy.db")), "the system's core");
        let copy = std::fs::metadata(d.join("copy.db")).unwrap();
        assert_eq!((copy.modified().unwrap(), copy.permissions().mode() & 0o777), (at(1_000), 0o444));
        assert_eq!(text(&d.join("mine")), "mine", "the leftover link's file");
        list(&d.join("synced.db"), "synced since", 2_000);
        copy_list(d.join("synced.db"), d.join("copy.db")).unwrap();
        assert_eq!(text(&d.join("copy.db")), "synced since", "over a read-only copy");
        assert!(copy_list(d.join("missing.db"), d.join("new.db")).is_err());
        assert!(std::fs::symlink_metadata(d.join("new.db")).is_err(), "no copy of a list that cannot be opened");
        list(&d.join("older.db"), "an older copy", 500);
        let older = || {
            assert_eq!(text(&d.join("older.db")), "an older copy");
            assert_eq!(date(&d.join("older.db")), at(500));
        };
        assert!(copy_list(d.join("missing.db"), d.join("older.db")).is_err());
        older();
        std::fs::create_dir(d.join("unreadable.db")).unwrap();
        assert!(copy_list(d.join("unreadable.db"), d.join("older.db")).is_err(), "opened, but cannot be read");
        older();
        assert_eq!(names(&d), ["copy.db", "core.db", "mine", "older.db", "synced.db", "unreadable.db"], "no .part behind");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The first check links each system list in as `db/sync/REPO.db`, so the private database takes no memory for it
    /// (YGG-496): pacman asks the mirrors with the system list's time and reads it through the link. The private folder is
    /// made the user's alone (0700), `db/local` links to the system's installed packages and the private pacman.conf is
    /// written; the signatures and the `.files` lists are not brought, and the system's lists stay as they were.
    #[test]
    fn the_first_check_links_the_systems_lists() {
        let d = folder("first");
        let (system, run) = (d.join("system"), d.join("run"));
        made_system(&system, &[("core.db", "the system's core", 1_000), ("extra.db", "the system's extra", 2_000)]);
        list(&system.join("sync/extra.db.sig"), "a signature", 2_000);
        list(&system.join("sync/extra.files"), "the files list", 2_000);
        std::fs::create_dir_all(&run).unwrap();
        let private = run.join(PRIVATE);
        let ready = private_db(&private, &system, "[options]\nSigLevel = Never", FREE);
        assert!(matches!(ready, Some(Private::Ready(_))));
        let folder = std::fs::symlink_metadata(&private).unwrap();
        assert!(folder.is_dir() && folder.permissions().mode() & 0o777 == 0o700, "the user's alone");
        assert_eq!(names(&private), ["db", "lock", "pacman.conf"]);
        assert_eq!(text(&private.join("pacman.conf")), "[options]\nSigLevel = Never");
        assert_eq!(linked(&private.join("db"), "local"), Some(system.join("local")));
        let sync = private.join("db/sync");
        assert_eq!(names(&sync), ["core.db", "extra.db"]);
        for name in ["core.db", "extra.db"] {
            assert_eq!(linked(&sync, name), Some(system.join("sync").join(name)), "{name}");
        }
        assert_eq!(names(&system.join("sync")), ["core.db", "extra.db", "extra.db.sig", "extra.files"]);
        assert_eq!(text(&system.join("sync/core.db")), "the system's core");
        assert_eq!(date(&system.join("sync/core.db")), at(1_000));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A private list written after the system's stays (YGG-496): the private `-Sy` fetched a newer list in the link's place,
    /// and pacman downloads it again only when a mirror has a newer one still. Once the system syncs after it, the link comes
    /// back, also to a list dated before the private one (the system synced to an older list, from a lagging mirror or the
    /// archive: kept, the private list would show updates the system's mirror does not have). A private list dated after the
    /// system's but written before it gives way to the link too, and a link to the system's list is left as it is.
    #[test]
    fn a_fetched_list_stays_until_the_system_syncs_after_it() {
        let d = folder("fetched");
        let (system, sync) = (d.join("system"), d.join("own"));
        std::fs::create_dir_all(&sync).unwrap();
        list(&sync.join("extra.db"), "extra, dated after the system's but written before it", 5_000);
        later();
        std::fs::create_dir_all(&system).unwrap();
        list(&system.join("core.db"), "the system's core", 1_000);
        list(&system.join("extra.db"), "the system's extra", 2_000);
        assert!(written(&sync.join("extra.db")) < written(&system.join("extra.db")), "the file system's clock moved on");
        bring_lists(&system, &sync).unwrap();
        assert_eq!(linked(&sync, "core.db"), Some(system.join("core.db")));
        assert_eq!(linked(&sync, "extra.db"), Some(system.join("extra.db")), "written before the system's");
        later();
        // the private -Sy: a newer list written beside the link and renamed over it, as pacman does
        list(&sync.join("core.db.part"), "the mirror's core", 3_000);
        std::fs::rename(sync.join("core.db.part"), sync.join("core.db")).unwrap();
        assert!(written(&system.join("core.db")) < written(&sync.join("core.db")), "the file system's clock moved on");
        let extra = std::fs::symlink_metadata(sync.join("extra.db")).unwrap().ino();
        bring_lists(&system, &sync).unwrap();
        assert_eq!((text(&sync.join("core.db")), date(&sync.join("core.db"))), ("the mirror's core".into(), at(3_000)), "kept");
        assert_eq!(std::fs::symlink_metadata(sync.join("extra.db")).unwrap().ino(), extra, "the link left as it is");
        later();
        list(&system.join("core.db"), "the system's core, synced since to an older list", 500);
        assert!(written(&sync.join("core.db")) < written(&system.join("core.db")), "the file system's clock moved on");
        bring_lists(&system, &sync).unwrap();
        assert_eq!(linked(&sync, "core.db"), Some(system.join("core.db")), "the system synced after it");
        assert_eq!(text(&system.join("core.db")), "the system's core, synced since to an older list");
        assert_eq!(names(&sync), ["core.db", "extra.db"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A fetched list dated over ten minutes after now (FUTURE_SLACK) gives way to the link, though it was written after the
    /// system's (YGG-496): pacman asks the mirrors with its date, so a mirror that answered once with a date to come would have
    /// every later `-Sy` hear "not modified" until the system synced. One dated now stays, and so does one five minutes ahead
    /// (a mirror's clock).
    #[test]
    fn a_fetched_list_dated_to_come_gives_way_to_the_link() {
        let d = folder("future");
        let (system, sync) = (d.join("system"), d.join("own"));
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&sync).unwrap();
        let lists = ["core.db", "extra.db", "multilib.db"];
        for name in lists {
            list(&system.join(name), &format!("the system's {name}"), 1_000);
        }
        later();
        let now = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        list(&sync.join("core.db"), "a mirror's core, dated to come", now + 11 * 60);
        list(&sync.join("extra.db"), "a mirror's extra, dated now", now);
        list(&sync.join("multilib.db"), "a mirror's multilib, a few minutes ahead", now + 5 * 60);
        for name in lists {
            assert!(written(&system.join(name)) < written(&sync.join(name)), "the file system's clock moved on");
        }
        bring_lists(&system, &sync).unwrap();
        assert_eq!(linked(&sync, "core.db"), Some(system.join("core.db")), "dated to come");
        assert_eq!(text(&sync.join("core.db")), "the system's core.db");
        assert_eq!((linked(&sync, "extra.db"), text(&sync.join("extra.db"))), (None, "a mirror's extra, dated now".into()));
        assert_eq!(linked(&sync, "multilib.db"), None, "a few minutes ahead: kept");
        assert_eq!(text(&sync.join("multilib.db")), "a mirror's multilib, a few minutes ahead");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Anything else in a list's place gives way to the link to the system's list, and is never followed or opened (YGG-496):
    /// a link to another file (which stays as it was), a folder, a pipe (opening it would hang the check). What a killed check
    /// or pacman left goes: a list cut short or a link (`NAME.part`; a link there is removed, never followed), a download
    /// folder or file. A repository only the private pacman.conf names keeps its fetched list, a file of another name stays,
    /// and a system folder that cannot be read brings nothing.
    #[test]
    fn anything_else_in_a_lists_place_gives_way_to_the_link() {
        let d = folder("else");
        let (system, sync, rc) = (d.join("system"), d.join("own"), d.join("bashrc"));
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(sync.join("extra.db/inside")).unwrap();
        std::fs::create_dir_all(sync.join("download-XyZ12a/inside")).unwrap();
        let lists = ["core.db", "extra.db", "multilib.db", "testing.db"];
        for name in lists {
            list(&system.join(name), &format!("the system's {name}"), 1_000);
        }
        std::fs::write(&rc, "mine").unwrap();
        link(&rc, &sync.join("core.db"));
        assert!(Command::new("mkfifo").arg(sync.join("multilib.db")).status().unwrap().success());
        link(&rc, &sync.join("testing.db.part"));
        list(&sync.join("core.db.part"), "core, cut sh", 9_000);
        std::fs::write(sync.join("download-file"), "").unwrap();
        list(&sync.join("own.db"), "a repository only the private conf names", 900);
        list(&sync.join("own.db.part"), "its newer list, cut sh", 9_500);
        std::fs::write(sync.join("notes"), "another name").unwrap();
        bring_lists(&system, &sync).unwrap();
        for name in lists {
            assert_eq!(linked(&sync, name), Some(system.join(name)), "{name}");
            assert_eq!(text(&sync.join(name)), format!("the system's {name}"));
        }
        assert_eq!(text(&rc), "mine", "the link's file");
        assert_eq!(names(&sync), ["core.db", "extra.db", "multilib.db", "notes", "own.db", "testing.db"]);
        assert_eq!(text(&sync.join("own.db")), "a repository only the private conf names");
        bring_lists(&d.join("missing"), &sync).unwrap();
        assert_eq!(names(&sync), ["core.db", "extra.db", "multilib.db", "notes", "own.db", "testing.db"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The private folder and its `db` and `db/sync` are the check's own (YGG-496): a link or a file in their place is removed
    /// and a real folder made, and what a link led to stays as it was; a folder another user owns (in a runtime folder others
    /// can write in) is never used, nor removed. The lock, the private pacman.conf and `db/local` are never made or written
    /// through a link left at their names either.
    #[test]
    fn the_private_folder_is_the_users_own() {
        let d = folder("own");
        let (system, run, elsewhere, rc) = (d.join("system"), d.join("run"), d.join("documents"), d.join("bashrc"));
        made_system(&system, &[("core.db", "the system's core", 1_000)]);
        std::fs::create_dir_all(elsewhere.join("photos")).unwrap();
        std::fs::write(elsewhere.join("photos/beach.jpg"), "a photo").unwrap();
        std::fs::write(&rc, "mine").unwrap();
        std::fs::create_dir_all(&run).unwrap();
        let private = run.join(PRIVATE);
        let untouched = || {
            assert_eq!(names(&elsewhere), ["photos"]);
            assert_eq!(text(&elsewhere.join("photos/beach.jpg")), "a photo");
            assert_eq!(text(&rc), "mine");
            assert!(!d.join("made-by-a-link").exists());
        };
        let ready = || {
            let p = private_db(&private, &system, "the private conf", FREE);
            matches!(p, Some(Private::Ready(_)))
        };
        let real = |p: &Path| std::fs::symlink_metadata(p).unwrap().file_type();

        link(&elsewhere, &private);
        assert!(ready());
        assert!(real(&private).is_dir());
        untouched();

        std::fs::remove_dir_all(&private).unwrap();
        std::fs::write(&private, "a file").unwrap();
        assert!(ready());
        assert!(real(&private).is_dir());

        std::fs::remove_dir_all(private.join("db")).unwrap();
        link(&elsewhere, &private.join("db"));
        std::fs::remove_file(private.join("lock")).unwrap();
        link(&d.join("made-by-a-link"), &private.join("lock"));
        std::fs::remove_file(private.join("pacman.conf")).unwrap();
        link(&rc, &private.join("pacman.conf"));
        assert!(ready());
        untouched();
        assert!(real(&private.join("db")).is_dir() && real(&private.join("lock")).is_file());
        assert!(real(&private.join("pacman.conf")).is_file());
        assert_eq!(text(&private.join("pacman.conf")), "the private conf");

        std::fs::remove_dir_all(private.join("db/sync")).unwrap();
        link(&elsewhere, &private.join("db/sync"));
        std::fs::remove_file(private.join("db/local")).unwrap();
        link(&elsewhere, &private.join("db/local"));
        assert!(ready());
        untouched();
        assert!(real(&private.join("db/sync")).is_dir());
        assert_eq!(names(&private.join("db/sync")), ["core.db"]);
        assert_eq!(linked(&private.join("db"), "local"), Some(system.join("local")));

        assert!(own_folder(&private, uid().unwrap() + 1).is_none(), "another user's");
        assert!(real(&private).is_dir(), "left as it is");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The private database is kept only in a runtime folder of the user's alone (YGG-496): an absolute path to a real folder
    /// that is the user's, with no group or other permission bits. A relative path (here one that leads to such a folder), a
    /// link to one, a file, a missing folder, another user's folder (a stand-in user), one its group or others may enter, and
    /// any folder at all for root (su or sudo -E hand root a user's runtime folder) leave the check with pacman's own.
    #[test]
    fn the_private_database_is_kept_only_in_a_runtime_folder_of_the_users_alone() {
        let d = folder("runtime");
        let (run, me) = (d.join("run"), uid().unwrap());
        std::fs::create_dir(&run).unwrap();
        mode(&run, 0o700);
        // the tests may run as root (CI's container), for whom no folder will do
        assert_eq!(users_alone(&run, me), me != 0, "the user's alone");
        let up: PathBuf = std::env::current_dir().unwrap().components().skip(1).map(|_| "..").collect();
        let relative = up.join(run.strip_prefix("/").unwrap());
        assert!(relative.is_relative() && relative.is_dir());
        assert!(!users_alone(&relative, me), "a relative path");
        link(&run, &d.join("link"));
        assert!(!users_alone(&d.join("link"), me), "a link to it");
        std::fs::write(d.join("file"), "").unwrap();
        mode(&d.join("file"), 0o600);
        assert!(!users_alone(&d.join("file"), me), "a file");
        assert!(!users_alone(&d.join("missing"), me), "missing");
        assert!(!users_alone(&run, me + 1), "another user's");
        for others in [0o750, 0o710, 0o705, 0o701, 0o770, 0o777] {
            mode(&run, others);
            assert!(!users_alone(&run, me), "{others:o}");
        }
        assert!(private_to(1_000, 0o700, 1_000), "the user's alone");
        assert!(!private_to(0, 0o700, 0), "never for root, not even root's own");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A db.lck a killed pacman left is removed under the lock (YGG-496): pacman refuses every sync while it is there, so one
    /// check killed at the wrong moment would stop every later one.
    #[test]
    fn a_killed_pacmans_db_lck_is_cleared() {
        let d = folder("dblck");
        let (system, private) = (d.join("system"), d.join("run").join(PRIVATE));
        made_system(&system, &[]);
        std::fs::create_dir_all(private.join("db")).unwrap();
        std::fs::write(private.join("db/db.lck"), "").unwrap();
        mode(&private.join("db/db.lck"), 0o000);
        assert!(matches!(private_db(&private, &system, "", FREE), Some(Private::Ready(_))));
        assert_eq!(names(&private.join("db")), ["local", "sync"], "the leftover db.lck is gone");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The checks' lock in the folder `d`, when it is had within `wait` (lock: Ready); None when another holds it (Busy).
    fn take(d: &Path, wait: Duration) -> Option<File> {
        match lock(&d.join("lock"), wait).expect("the lock file opens") {
            Private::Ready(lock) => Some(lock),
            Private::Busy => None,
        }
    }

    /// One check at a time (YGG-496): Agora's and Settings' together would sync the one private database at once, and pacman
    /// refuses a sync while another holds its db.lck. A second check waits and has the lock as soon as the first lets go; one
    /// that cannot have it in time gives up instead of hanging; several at once never overlap.
    #[test]
    fn one_check_at_a_time() {
        let d = folder("lock");
        let first = take(&d, Duration::ZERO).unwrap();
        let t = Instant::now();
        assert!(take(&d, Duration::from_millis(500)).is_none(), "not while the first holds it");
        let waited = t.elapsed();
        assert!(waited >= Duration::from_millis(500) && waited < Duration::from_secs(5), "waited, then gave up: {waited:?}");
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

    /// Checks that start together on a session's first check, when there is no lock file yet, never both have the lock
    /// (YGG-496): before, each removed whatever was not a file at the lock's name, a missing one too, so one could remove the
    /// file another had just made and locked, make a new one and lock that, and both ran at once on the one database. Here
    /// four checks start at once in a fresh folder, round after round, and each that has the lock counts itself in until all
    /// four have tried.
    #[test]
    fn checks_starting_together_never_both_have_the_lock() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::sync::{Arc, Barrier};
        const CHECKS: usize = 4;
        const ROUNDS: usize = 1_000;
        let d = folder("together");
        for round in 0..ROUNDS {
            std::fs::create_dir(d.join(round.to_string())).unwrap();
        }
        let (start, tried) = (Arc::new(Barrier::new(CHECKS)), Arc::new(Barrier::new(CHECKS)));
        // how many have the lock now, the most that ever had it at once, and how many had it in all
        let (now, most, had) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let checks: Vec<_> = (0..CHECKS)
            .map(|_| {
                let (d, start, tried) = (d.clone(), start.clone(), tried.clone());
                let (now, most, had) = (now.clone(), most.clone(), had.clone());
                std::thread::spawn(move || {
                    for round in 0..ROUNDS {
                        let path = d.join(round.to_string()).join("lock");
                        start.wait();
                        // held until all have tried
                        let taken = lock(&path, Duration::ZERO);
                        let held = matches!(taken, Some(Private::Ready(_)));
                        if held {
                            most.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
                            had.fetch_add(1, SeqCst);
                        }
                        tried.wait();
                        if held {
                            now.fetch_sub(1, SeqCst);
                        }
                        drop(taken);
                    }
                })
            })
            .collect();
        for c in checks {
            c.join().unwrap();
        }
        assert_eq!(most.load(SeqCst), 1, "never two checks at once");
        assert_eq!(had.load(SeqCst), ROUNDS, "one check each round");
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
        assert!(take(&d, FREE).is_some(), "free once it ended");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A stand-in pacman: it writes down how it was run in `ran` beside it (a line each) and, in `confs`, the text of the conf
    /// given with --config (its lines joined with "|"); it answers `-Qu` and `-Sup` with one update, and fails `-Sy` with
    /// the text of the file `fail` while there is one beside it.
    const PACMAN: &str = r#"#!/bin/sh
d=$(dirname "$0")
conf= prev=
for a in "$@"; do
    [ "$prev" = --config ] && conf=$a
    prev=$a
done
echo "$*" >> "$d/ran"
[ -z "$conf" ] || { tr '\n' '|' < "$conf"; echo; } >> "$d/confs"
case "$1" in
-Sy) [ ! -e "$d/fail" ] || { cat "$d/fail" >&2; exit 1; } ;;
-Qu) echo 'krita 5.3.4-1 -> 5.3.5-1' ;;
-Sup) echo 'krita extra 1234'; echo 'saga-git os 319' ;;
esac
"#;

    /// A stand-in pacman-conf: the real one for a conf given to it, and the file `system-conf` beside it for the system's.
    const PACMAN_CONF: &str = "#!/bin/sh\n[ -z \"$1\" ] || exec pacman-conf \"$@\"\ncat \"$(dirname \"$0\")/system-conf\"\n";

    /// A stand-in fakeroot: it writes "fakeroot" in `ran` beside it and runs what follows its `--`.
    const FAKEROOT: &str = "#!/bin/sh\necho fakeroot >> \"$(dirname \"$0\")/ran\"\nshift\nexec \"$@\"\n";

    /// The stand-ins FAKEROOT, PACMAN and PACMAN_CONF made in the folder `bin`, by their paths. Each is written by another program, so no
    /// thread here holds it open for writing (ETXTBSY when it is run).
    fn stand_ins(bin: &Path) -> (String, String, String) {
        std::fs::create_dir_all(bin).unwrap();
        let make = |name: &str, script: &str| {
            let (text, path) = (bin.join(format!("{name}.txt")), bin.join(name));
            std::fs::write(&text, script).unwrap();
            assert!(Command::new("install").args(["-m", "755"]).arg(&text).arg(&path).status().unwrap().success());
            path.to_str().unwrap().to_string()
        };
        (make("fakeroot", FAKEROOT), make("pacman", PACMAN), make("pacman-conf", PACMAN_CONF))
    }

    /// The lines the stand-ins wrote in the file `name` in `bin` since it was last taken.
    fn taken(bin: &Path, name: &str) -> Vec<String> {
        let text = std::fs::read_to_string(bin.join(name)).unwrap_or_default();
        let _ = std::fs::remove_file(bin.join(name));
        text.lines().map(str::to_string).collect()
    }

    /// Each check writes the private pacman.conf whole in the private folder and gives that path, with the private database,
    /// to every pacman it runs: the refresh under fakeroot, -Qu and -Sup (YGG-496). A pacman.conf found there (here one that
    /// names a command to download with, XferCommand) is replaced before pacman runs, so pacman is never given any other.
    /// A refresh that fails says so.
    #[test]
    fn each_check_writes_the_private_conf_and_gives_it_to_every_pacman() {
        let d = folder("conf");
        let (system, run, bin) = (d.join("system"), d.join("run"), d.join("bin"));
        made_system(&system, &[("core.db", "the system's core", 1_000)]);
        let private = run.join(PRIVATE);
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(private.join("pacman.conf"), "[options]\nXferCommand = /planted %u %o\n[core]").unwrap();
        let (fakeroot, pacman, pacman_conf) = stand_ins(&bin);
        let conf = unsigned_conf("[options]\nSigLevel = Required\nDownloadUser = alpm\n[core]\nInclude = /etc/pacman.d/x");
        let (runtime, wait) = (Some(run.as_path()), FREE);
        let (fakeroot, pacman, pacman_conf) = (fakeroot.as_str(), pacman.as_str(), pacman_conf.as_str());
        let setup = Setup { runtime, system: &system, conf: &conf, wait, fakeroot, pacman, pacman_conf };
        let on = format!("--config {} --dbpath {}", private.join("pacman.conf").display(), private.join("db").display());
        let ran = [
            "fakeroot".to_string(),
            format!("-Sy --logfile /dev/null {on}"),
            format!("-Qu {on}"),
            format!("-Sup --print-format %n %r %s {on}"),
        ];
        // pacman 7.1.0's own words: only the first is a server's doing (YGG-497)
        let dead = "error: failed retrieving file 'core.db' from mirror.example : Could not resolve host: mirror.example\n\
                    error: failed to synchronize all databases (failed to retrieve some files)\n";
        let none = "error: no usable package repositories configured.\n";
        let full = "error: could not open file /run/x/core.db.part: No space left on device\n";
        let ways = [(None, Asked::Answered), (Some(dead), Asked::NoAnswer), (Some(none), Asked::Failed), (Some(full), Asked::Failed)];
        for (fails, asked) in ways {
            if let Some(words) = fails {
                std::fs::write(bin.join("fail"), words).unwrap();
            }
            let c = check(&setup, true);
            assert_eq!((c.asked, c.download), (asked, 1_553), "{fails:?}");
            assert_eq!(taken(&bin, "ran"), ran);
            assert_eq!(taken(&bin, "confs"), vec![conf.replace('\n', "|"); 3], "the private conf, given to every pacman");
            assert_eq!(linked(&private.join("db/sync"), "core.db"), Some(system.join("sync/core.db")));
        }
        // no fakeroot to start: nobody was asked, so the servers are not blamed (YGG-497)
        let c = check(&Setup { fakeroot: "/nowhere/fakeroot", ..setup }, true);
        assert_eq!((c.asked, c.updates.len()), (Asked::Not, 1));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Only a check that does not have the lock in time reads the private database as it is (YGG-496): another check holds
    /// the lock and refreshes that database, so this one shows what that one has at hand, with the same private pacman.conf,
    /// and says so (Asked::Busy). Every other way the private database cannot be used has it read pacman's own: no runtime folder
    /// (then nothing is made), a runtime folder that is missing, a list that cannot be linked in (here a folder in the place
    /// of its `.part`, as a full runtime folder would fail it: the private lists would know less than the system's). Both ask
    /// the download sizes: before, the fallback asked none, and Settings showed every update as already downloaded. Neither
    /// asked the servers, and each says why (YGG-497).
    #[test]
    fn only_a_check_that_waited_out_another_reads_the_private_database_as_it_is() {
        let d = folder("fallback");
        let (system, run, bin) = (d.join("system"), d.join("run"), d.join("bin"));
        made_system(&system, &[("core.db", "the system's core", 1_000)]);
        let private = run.join(PRIVATE);
        let (fakeroot, pacman, pacman_conf) = stand_ins(&bin);
        let (runtime, wait) = (Some(run.as_path()), FREE);
        let (fakeroot, pacman, pacman_conf) = (fakeroot.as_str(), pacman.as_str(), pacman_conf.as_str());
        let setup = Setup { runtime, system: &system, conf: "[core]", wait, fakeroot, pacman, pacman_conf };
        // why the check did not ask the servers, and how pacman was run
        let read = |setup: Setup| {
            let c = check(&setup, true);
            assert_eq!(c.download, 1_553);
            assert_eq!(c.updates.len(), 1);
            assert_eq!((c.updates[0].name.as_str(), c.updates[0].size, c.updates[0].repo.as_str()), ("krita", 1_234, "extra"));
            (c.asked, taken(&bin, "ran"))
        };
        let own = (Asked::Not, vec!["-Qu".to_string(), "-Sup --print-format %n %r %s".to_string()]);

        assert_eq!(read(Setup { runtime: None, ..setup }), own, "no runtime folder: pacman's own");
        assert_eq!(read(setup), own, "a runtime folder that is missing: pacman's own");
        assert_eq!(names(&d), ["bin", "system"], "nothing made");

        std::fs::create_dir_all(&run).unwrap();
        let other = private_db(&private, &system, "[core]", FREE).unwrap();
        assert!(matches!(other, Private::Ready(_)));
        let on = format!("--config {} --dbpath {}", private.join("pacman.conf").display(), private.join("db").display());
        let busy = (Asked::Busy, vec![format!("-Qu {on}"), format!("-Sup --print-format %n %r %s {on}")]);
        assert_eq!(read(Setup { wait: Duration::ZERO, ..setup }), busy, "another check holds the lock: its private database");
        assert_eq!(taken(&bin, "confs"), ["[core]", "[core]"], "with the private conf");
        drop(other);

        std::fs::remove_file(private.join("db/sync/core.db")).unwrap();
        std::fs::create_dir_all(private.join("db/sync/core.db.part/in-the-way")).unwrap();
        assert_eq!(read(setup), own, "a list that cannot be linked in: pacman's own");
        assert!(private.join("db/sync/core.db.part/in-the-way").is_dir());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// YGG-542: a check also names what a repository's package replaces, with its size and repository as any update, and tells
    /// what is foreign, both by the lists it has just refreshed: the private ones, and pacman's own without them. With a
    /// repository that has no list nothing is said to be foreign.
    #[test]
    fn a_check_names_what_is_replaced_and_what_is_foreign() {
        use lists::tests::{have, list};
        let d = folder("lists");
        let (system, run, bin) = (d.join("system"), d.join("run"), d.join("bin"));
        have(&system, &[("krita", "5.3.4-1", &[]), ("notes", "1.0-1", &[]), ("by-hand", "1-1", &[])]);
        list(&system, "os", &[("saga-git", "1.1-1", &["REPLACES notes"])]);
        list(&system, "extra", &[("krita", "5.3.5-1", &[])]);
        std::fs::create_dir_all(&run).unwrap();
        let (fakeroot, pacman, pacman_conf) = stand_ins(&bin);
        let (fakeroot, pacman, pacman_conf) = (fakeroot.as_str(), pacman.as_str(), pacman_conf.as_str());
        let repos = "[os]\nUsage = All\n[extra]\nUsage = All\n";
        std::fs::write(bin.join("system-conf"), format!("[options]\nDBPath = {}/\n{repos}", system.display())).unwrap();
        let conf = format!("[options]\n{repos}");
        let setup = Setup { runtime: Some(&run), system: &system, conf: &conf, wait: FREE, fakeroot, pacman, pacman_conf };
        for runtime in [setup.runtime, None] {
            let c = check(&Setup { runtime, ..setup }, true);
            let said: Vec<_> = c.updates.iter().map(|u| (u.name.as_str(), u.change(), u.repo.as_str(), u.size)).collect();
            let saga = ("saga-git", "1.0-1 -> 1.1-1, replaces notes".to_string(), "os", 319);
            assert_eq!(said, [("krita", "5.3.4-1 -> 5.3.5-1".into(), "extra", 1_234), saga]);
            assert_eq!(c.foreign.as_deref(), Some(&["by-hand".to_string(), "notes".into()][..]));
            assert_eq!(c.on.len(), if runtime.is_some() { 4 } else { 0 });
        }
        std::fs::remove_file(system.join("sync/extra.db")).unwrap();
        std::fs::remove_dir_all(&run).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        let c = check(&setup, false);
        assert_eq!((c.updates.len(), c.foreign), (2, None), "extra has no list");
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
