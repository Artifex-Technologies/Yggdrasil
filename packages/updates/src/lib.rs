//! What the package repositories can update right now, for Agora's Updates and Settings > General > Software Update (one
//! checker, so both say the same).
//!
//! The repositories are asked afresh without root, as checkupdates does: a private pacman database is refreshed with
//! `fakeroot pacman -Sy --dbpath` and `pacman -Qu` reads it. It is kept between checks, on disk in the user's cache
//! (`$XDG_CACHE_HOME/yggdrasil/updates/db`, else `~/.cache/yggdrasil/updates/db`; not in memory, which a small machine needs
//! for other things). Before each check the system's package lists come in with their times (as copy_list copies them) where
//! the private one is missing or older, the system having synced since; a newer private one, fetched by an earlier check,
//! stays. pacman asks a mirror for a list only when the mirror's is newer than the file (If-Modified-Since), so a check
//! downloads only the lists that changed since the newest one at hand; one soon after another mostly downloads none. A list
//! (and the private pacman.conf) is written whole beside its place and renamed in, so a check killed during a copy leaves the
//! older list, never a part of one dated now, which pacman would keep until the mirror changed. A link found in the folder is
//! replaced, never followed: anything that can write the user's cache could otherwise have a check write or remove files where
//! the link leads. One check runs at a time (Agora's and Settings' may start together): the others wait for the lock beside
//! the database. pacman's own databases in /var/lib/pacman are never written, so a terminal's `pacman -Syu` sees nothing
//! changed and their db.lck is never taken. Without the private database (no cache folder, or the lock not had in time) a
//! check reads pacman's own as they are.

pub mod history;
pub mod pause;

use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
    /// The update servers answered. When they did not, `updates` is what the newest lists at hand knew: an earlier check's, or
    /// pacman's own databases' last refresh.
    pub refreshed: bool,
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

/// pacman.conf for the private copy: no signature checks. Without root the keyring cannot be read, so repositories that require
/// signed databases (CachyOS's) would fail; this only lists names and versions, and the real update still checks everything.
pub fn unsigned_conf(conf: &str) -> String {
    conf.lines()
        .filter(|l| !l.trim_start().starts_with("SigLevel") && !l.trim_start().starts_with("LocalFileSigLevel"))
        .map(|l| if l.trim() == "[options]" { "[options]\nSigLevel = Never".to_string() } else { l.to_string() })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A package list (or its signature) copied with its modification time, into `to` (written over when it is there). pacman's
/// `-Sy` asks a mirror for a list only when the mirror's is newer than the file (If-Modified-Since), so a copy dated now would
/// hear "up to date" from every mirror and keep what the original's last sync had. Shared with the installer (the new system's
/// lists, and --prefetch's private database).
pub fn copy_list(from: impl AsRef<Path>, to: impl AsRef<Path>) -> std::io::Result<()> {
    copy_into(from.as_ref(), File::create(to)?)
}

/// copy_list into the file `to`, opened for writing: the list's bytes, then its time and mode (a read-only list's copy is
/// read-only too), both set through that handle. The time and mode are the ones of the list as opened, so a list replaced
/// during the copy (pacman's own `-Sy` renames a new one in) cannot give its time to the old one's bytes.
fn copy_into(from: &Path, mut to: File) -> std::io::Result<()> {
    let mut list = File::open(from)?;
    let meta = list.metadata()?;
    std::io::copy(&mut list, &mut to)?;
    to.set_modified(meta.modified()?)?;
    to.set_permissions(meta.permissions())
}

/// `path` replaced whole: `write` fills a new file beside it (`NAME.part`), which is then renamed over it. A write cut short
/// (the check killed, a full disk) leaves the old file as it was, never a part of a list dated now, which pacman would keep
/// until the mirror changed. The new file is made with create_new, which never opens through a link left at its name, and the
/// rename puts it in the place of a link at `path` without following it.
fn replace(path: &Path, write: impl FnOnce(File) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    // one a killed check left, or a link: the link goes, never what it leads to
    let _ = std::fs::remove_file(&part);
    let done = File::options().write(true).create_new(true).open(&part).and_then(write).and_then(|()| std::fs::rename(&part, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// `dir` a real folder: made when it is missing, and a link (or a file) found in its place is removed first, so nothing is
/// written to or removed from where a link left there leads. The folders above it are taken as they are (a cache moved to
/// another disk with a link still works). False when it cannot be made.
fn own_dir(dir: &Path) -> bool {
    let real = || std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir());
    if !real() {
        let _ = std::fs::remove_file(dir);
        let _ = std::fs::create_dir(dir);
    }
    real()
}

/// pacman's own database: its package lists (`sync`) and the installed packages (`local`).
const SYSTEM_DB: &str = "/var/lib/pacman";

/// How long a check waits for one already running (Agora's and Settings' at once) before it gives up: a failed refresh.
const LOCK_WAIT: Duration = Duration::from_secs(120);

/// The private database's folder: `yggdrasil/updates` in the user's cache (`$XDG_CACHE_HOME` when it is absolute, else
/// `~/.cache`). None without a home.
fn private_folder() -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|h| h.join(".cache")))?;
    Some(cache.join("yggdrasil/updates"))
}

/// The checks' lock, the file `lock` in `folder`, taken within `wait` (looked at five times a second): a check waits for the
/// one running, as pacman refuses to sync a database another pacman is syncing (its db.lck). None when it is not had in time
/// or the file cannot be opened. The kernel lets go of it when every holder has ended, however it ended. A link found there is
/// removed first: opened, it would make (or lock) the file it leads to.
fn lock(folder: &Path, wait: Duration) -> Option<File> {
    let path = folder.join("lock");
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = std::fs::remove_file(&path);
    }
    let file = File::options().read(true).write(true).create(true).truncate(false).open(path).ok()?;
    let until = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(200)),
            Err(_) => return None,
        }
    }
}

/// The lock handed to a child as its standard input (it reads nothing there): the lock stays held until the child has ended,
/// even when the program that started it ends first. A check's `pacman -Sy` runs so, so a later check waits for it instead of
/// clearing the db.lck it still holds (ready_db).
fn held_by_child(lock: &File) -> Stdio {
    lock.try_clone().map(Stdio::from).unwrap_or_else(|_| Stdio::null())
}

/// The private database `db` in `folder` (a real folder, see check_repos) made ready for a check, under the lock: `db` and
/// `db/sync` real folders (own_dir), `db/local` a link to the installed packages of pacman's own database `system` (read only),
/// `db/pacman.conf` the private `conf` (replace), the system's lists brought into `db/sync` (bring_lists), and a `db/db.lck`
/// removed. pacman leaves that file behind when it is killed, and refuses every later sync while it is there; no other check
/// runs while the lock is held and a check's pacman holds the lock until it ends (held_by_child), so here it can only be such a
/// leftover. None when the database cannot be made.
fn ready_db(folder: &Path, system: &Path, conf: &str) -> Option<PathBuf> {
    let db = folder.join("db");
    if !own_dir(&db) || !own_dir(&db.join("sync")) {
        return None;
    }
    let (local, installed) = (db.join("local"), system.join("local"));
    if std::fs::read_link(&local).ok().as_deref() != Some(installed.as_path()) {
        let _ = std::fs::remove_file(&local);
        std::os::unix::fs::symlink(&installed, &local).ok()?;
    }
    replace(&db.join("pacman.conf"), |mut f| f.write_all(conf.as_bytes())).ok()?;
    let _ = std::fs::remove_file(db.join("db.lck"));
    bring_lists(&system.join("sync"), &db.join("sync"), &repos(conf));
    Some(db)
}

/// The repositories a pacman.conf names: its sections, but `[options]` (a `#` starts a comment, as for pacman).
fn repos(conf: &str) -> Vec<String> {
    conf.lines()
        .filter_map(|l| l.split('#').next()?.trim().strip_prefix('[')?.strip_suffix(']'))
        .filter(|s| *s != "options")
        .map(str::to_string)
        .collect()
}

/// The system's package lists (each `REPO.db` in pacman's sync folder `from`) brought into the private sync folder `to`. First
/// everything in `to` but a list goes: the list of a repository the system no longer has, a copy a killed check left
/// (`REPO.db.part`), a download folder a killed pacman left, and anything named as a list that is not a file (a link is
/// removed, never followed). The lists of the private pacman.conf's repositories (`repos`) stay too: one the system has never
/// synced would otherwise be fetched whole by every check. Then a list the private folder lacks or has an older copy of (the
/// system synced since) is copied with its time (copy_into) and renamed over it once whole (replace: a copy that fails leaves
/// the older one); a newer private copy, fetched by an earlier check, stays, so pacman downloads it again only when a mirror
/// has a newer one. The signatures and the `.files` lists are not brought (the private pacman.conf checks no signatures; only
/// `pacman -F` reads the `.files` lists). Nothing changes when `from` cannot be read.
fn bring_lists(from: &Path, to: &Path, repos: &[String]) {
    let Ok(rd) = std::fs::read_dir(from) else { return };
    let lists: Vec<OsString> =
        rd.flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().ends_with(".db") && from.join(n).is_file()).collect();
    let keep = |n: &OsString| lists.contains(n) || repos.iter().any(|r| *n == OsString::from(format!("{r}.db")));
    if let Ok(rd) = std::fs::read_dir(to) {
        for e in rd.flatten() {
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_file() && keep(&e.file_name()) {
                continue;
            }
            let _ = if kind.is_dir() { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
        }
    }
    for name in &lists {
        let (system, own) = (from.join(name), to.join(name));
        let Ok(time) = std::fs::metadata(&system).and_then(|m| m.modified()) else { continue };
        if std::fs::symlink_metadata(&own).is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| t >= time)) {
            continue;
        }
        let _ = replace(&own, |f| copy_into(&system, f));
    }
}

fn output(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd).args(args).stderr(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// Asks the repositories what can be updated (needs the network; a few seconds), with the download size when `size` is set.
/// Without the private database (no cache folder to write, or another check held the lock longer than LOCK_WAIT) it reads
/// pacman's own databases as they are, and `refreshed` is false.
pub fn check_repos(size: bool) -> Check {
    let folder = private_folder().filter(|f| f.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()) && own_dir(f));
    let private = folder.as_deref().and_then(|f| {
        let conf = unsigned_conf(&std::fs::read_to_string("/etc/pacman.conf").unwrap_or_default());
        Some((lock(f, LOCK_WAIT)?, ready_db(f, Path::new(SYSTEM_DB), &conf)?))
    });
    let mut check = Check::default();
    if let Some((lock, db)) = private {
        let (cf, db) = (db.join("pacman.conf").to_string_lossy().into_owned(), db.to_string_lossy().into_owned());
        check.refreshed = Command::new("fakeroot")
            .args(["--", "pacman", "-Sy", "--config", &cf, "--dbpath", &db, "--logfile", "/dev/null"])
            .stdin(held_by_child(&lock))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        check.updates = parse_updates(&output("pacman", &["-Qu", "--config", &cf, "--dbpath", &db]), false);
        if size && !check.updates.is_empty() {
            let d = parse_download(&output("pacman", &["-Sup", "--print-format", "%n %r %s", "--config", &cf, "--dbpath", &db]));
            check.download = add_sizes(&mut check.updates, &d);
        }
    } else {
        check.updates = parse_updates(&output("pacman", &["-Qu"]), false);
    }
    check.updates.sort_by(|a, b| a.name.cmp(&b.name));
    check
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

    /// The private lists are kept between checks (YGG-496): one an earlier check fetched stays while the system's is older, so
    /// pacman asks the mirrors with its time and downloads it again only when they have a newer one (a fresh copy for every
    /// check downloaded every list newer than the system's at every check). A list the system synced since comes in with its
    /// time and mode (a copy dated now would hear "up to date" from every mirror), and so does one the private folder lacks;
    /// one of the same time stays as it is. A copy that fails (a list that cannot be read) leaves the older private one as it
    /// was, and a copy a killed check left (`core.db.part`, dated after the list) goes: a copy is renamed in only once whole,
    /// or a part of a list with a fresh time would be kept until the mirror changed. A removed repository's list, a folder
    /// named as a list and a download folder a killed pacman left go; a repository the private pacman.conf names keeps its list
    /// though the system never synced it (or every check would fetch it whole); signatures and the `.files` lists are not
    /// brought. The read-only lists catch a copy that writes over a read-only copy, and the unreadable one a copy that removes
    /// the older list first, only when the test runs without root (CI's container runs it as root, so there it proves less).
    #[test]
    fn the_private_lists_are_kept_and_brought_up_to_the_systems() {
        let d = folder("lists");
        let (system, own) = (d.join("system"), d.join("own"));
        std::fs::create_dir_all(system.join("download-left")).unwrap();
        std::fs::create_dir_all(own.join("download-XyZ12a")).unwrap();
        list(&system.join("core.db"), "the system's core", 1_000);
        list(&system.join("extra.db"), "the system's extra", 2_000);
        mode(&system.join("extra.db"), 0o444);
        list(&system.join("multilib.db"), "the system's multilib", 3_000);
        list(&system.join("locked.db"), "the system's locked", 4_000);
        mode(&system.join("locked.db"), 0o000);
        let root = File::open(system.join("locked.db")).is_ok();
        list(&system.join("extra.db.sig"), "a signature", 2_000);
        list(&system.join("extra.files"), "the files list", 2_000);
        list(&own.join("core.db"), "core, fetched by an earlier check", 1_500);
        list(&own.join("core.db.part"), "core, cut sh", 9_000);
        list(&own.join("extra.db"), "an older extra", 500);
        mode(&own.join("extra.db"), 0o444);
        list(&own.join("locked.db"), "an older locked", 400);
        list(&own.join("gone.db"), "a removed repository's", 900);
        std::fs::create_dir_all(own.join("multilib.db/inside")).unwrap();
        list(&own.join("added.db"), "a repository only pacman.conf names", 800);
        bring_lists(&system, &own, &["core".to_string(), "added".to_string()]);
        let locked = if root { ("the system's locked", 4_000) } else { ("an older locked", 400) };
        let kept = [
            ("added.db", "a repository only pacman.conf names", 800),
            ("core.db", "core, fetched by an earlier check", 1_500),
            ("extra.db", "the system's extra", 2_000),
            ("locked.db", locked.0, locked.1),
            ("multilib.db", "the system's multilib", 3_000),
        ];
        for (name, text, secs) in kept {
            assert_eq!(std::fs::read_to_string(own.join(name)).unwrap(), text, "{name}");
            assert_eq!(std::fs::metadata(own.join(name)).unwrap().modified().unwrap(), at(secs), "{name}'s time");
        }
        let extra = std::fs::metadata(own.join("extra.db")).unwrap().permissions();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&extra) & 0o777, 0o444, "the list's mode");
        assert_eq!(names(&own), ["added.db", "core.db", "extra.db", "locked.db", "multilib.db"]);
        list(&own.join("multilib.db"), "multilib, fetched by an earlier check", 3_000);
        bring_lists(&system, &own, &[]);
        assert_eq!(std::fs::read_to_string(own.join("multilib.db")).unwrap(), "multilib, fetched by an earlier check", "the same time");
        assert_eq!(names(&own), ["core.db", "extra.db", "locked.db", "multilib.db"], "neither the system's nor pacman.conf's");
        bring_lists(&d.join("missing"), &own, &[]);
        assert_eq!(names(&own), ["core.db", "extra.db", "locked.db", "multilib.db"], "a system folder that cannot be read changes nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The repositories of a pacman.conf, whose lists the private sync folder keeps.
    #[test]
    fn the_confs_repositories_are_read() {
        let conf = "[options]\nSigLevel = Never\n[core]\nInclude = x\n#[multilib]\n  [extra] # the big one\n[cachyos-v3]\n";
        assert_eq!(repos(conf), ["core", "extra", "cachyos-v3"]);
        assert!(repos("").is_empty());
    }

    /// The private database made ready under the lock (YGG-496): a db.lck a killed pacman left is removed (pacman refuses every
    /// sync while it is there, so one check killed at the wrong moment would stop every later one), `local` links to the
    /// system's installed packages (made again when it leads elsewhere), the private pacman.conf is written, and the system's
    /// lists are in.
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
        let _held = lock(&own, Duration::ZERO).unwrap();
        let db = ready_db(&own, &system, "[options]\nSigLevel = Never\n[core]").unwrap();
        assert_eq!(db, own.join("db"));
        assert!(std::fs::symlink_metadata(db.join("db.lck")).is_err(), "the leftover db.lck is gone");
        assert_eq!(std::fs::read_link(db.join("local")).unwrap(), system.join("local"));
        assert_eq!(std::fs::read_to_string(db.join("pacman.conf")).unwrap(), "[options]\nSigLevel = Never\n[core]");
        assert_eq!(std::fs::metadata(db.join("sync/core.db")).unwrap().modified().unwrap(), at(1_000));
        std::fs::remove_file(db.join("local")).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), db.join("local")).unwrap();
        assert_eq!(ready_db(&own, &system, "").as_ref(), Some(&db));
        assert_eq!(std::fs::read_link(db.join("local")).unwrap(), system.join("local"));
        assert_eq!(names(&db), ["local", "pacman.conf", "sync"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The private folder is kept in the user's cache, which other programs of the user can write: a link left in it must not
    /// make a check write or remove files where it leads (YGG-496). `db/sync` (or `db`) leading to another folder would have
    /// that folder's files removed and the lists written there, a `pacman.conf` link the file it leads to written over, a
    /// dangling `lock` link its target made, a list or a `.part` link the file it leads to written. Each link is replaced (the
    /// folder itself too, own_dir), and what it leads to stays as it was.
    #[test]
    fn links_in_the_private_folder_are_never_followed() {
        let d = folder("links");
        let (system, own, elsewhere, rc) = (d.join("system"), d.join("own"), d.join("documents"), d.join("bashrc"));
        std::fs::create_dir_all(system.join("sync")).unwrap();
        std::fs::create_dir_all(system.join("local")).unwrap();
        list(&system.join("sync/core.db"), "the system's core", 1_000);
        list(&system.join("sync/extra.db"), "the system's extra", 1_000);
        std::fs::create_dir_all(elsewhere.join("photos")).unwrap();
        std::fs::write(elsewhere.join("photos/beach.jpg"), "a photo").unwrap();
        std::fs::write(elsewhere.join("notes.txt"), "notes").unwrap();
        std::fs::write(&rc, "mine").unwrap();
        let link = |to: &Path, at: &Path| std::os::unix::fs::symlink(to, at).unwrap();
        let untouched = || {
            assert_eq!(names(&elsewhere), ["notes.txt", "photos"]);
            assert_eq!(std::fs::read_to_string(elsewhere.join("photos/beach.jpg")).unwrap(), "a photo");
            assert_eq!(std::fs::read_to_string(&rc).unwrap(), "mine");
        };
        let real = |p: &Path| std::fs::symlink_metadata(p).unwrap().file_type();

        link(&elsewhere, &own);
        assert!(own_dir(&own));
        assert!(real(&own).is_dir());
        untouched();

        std::fs::create_dir(own.join("db")).unwrap();
        link(&elsewhere, &own.join("db/sync"));
        link(&rc, &own.join("db/pacman.conf"));
        link(&d.join("made-by-a-link"), &own.join("lock"));
        let held = lock(&own, Duration::ZERO).unwrap();
        assert!(real(&own.join("lock")).is_file() && !d.join("made-by-a-link").exists(), "the lock's link");
        let db = ready_db(&own, &system, "[core]").unwrap();
        untouched();
        assert!(real(&db.join("sync")).is_dir() && real(&db.join("pacman.conf")).is_file());
        assert_eq!(std::fs::read_to_string(db.join("pacman.conf")).unwrap(), "[core]");
        assert_eq!(names(&db.join("sync")), ["core.db", "extra.db"]);

        list(&system.join("sync/core.db"), "the system's core, synced since", 2_000);
        std::fs::remove_file(db.join("sync/core.db")).unwrap();
        link(&rc, &db.join("sync/core.db"));
        link(&rc, &db.join("sync/core.db.part"));
        link(&rc, &db.join("sync/extra.db.part"));
        link(&rc, &db.join("pacman.conf.part"));
        link(&elsewhere, &db.join("sync/gone.db"));
        assert!(ready_db(&own, &system, "[core]").is_some());
        untouched();
        assert!(real(&db.join("sync/core.db")).is_file());
        assert_eq!(std::fs::read_to_string(db.join("sync/core.db")).unwrap(), "the system's core, synced since");
        assert_eq!(names(&db.join("sync")), ["core.db", "extra.db"]);
        assert!(real(&db.join("pacman.conf")).is_file() && !db.join("pacman.conf.part").exists());

        std::fs::remove_dir_all(own.join("db")).unwrap();
        link(&elsewhere, &own.join("db"));
        assert!(ready_db(&own, &system, "[core]").is_some());
        untouched();
        assert!(real(&own.join("db")).is_dir());
        drop(held);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// One check at a time (YGG-496): Agora's and Settings' together would sync the one private database at once, and pacman
    /// refuses a sync while another holds its db.lck. A second check waits and has the lock as soon as the first lets go; one that
    /// cannot have it in time gives up instead of hanging; several at once never overlap.
    #[test]
    fn one_check_at_a_time() {
        let d = folder("lock");
        let first = lock(&d, Duration::ZERO).unwrap();
        let t = Instant::now();
        assert!(lock(&d, Duration::from_millis(500)).is_none(), "not while the first holds it");
        let waited = t.elapsed();
        assert!(waited >= Duration::from_millis(500) && waited < Duration::from_secs(5), "waited its time, then gave up: {waited:?}");
        let waiting = std::thread::spawn({
            let d = d.clone();
            move || lock(&d, Duration::from_secs(30)).is_some()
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
                        let _held = lock(&d, Duration::from_secs(30)).unwrap();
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
        let held = lock(&d, Duration::ZERO).unwrap();
        let mut pacman = Command::new("sleep").arg("2").stdin(held_by_child(&held)).spawn().unwrap();
        drop(held);
        assert!(lock(&d, Duration::ZERO).is_none(), "held while it runs");
        pacman.wait().unwrap();
        assert!(lock(&d, Duration::ZERO).is_some(), "free once it ended");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_private_conf_checks_no_signatures() {
        let c = unsigned_conf(
            "[options]\nSigLevel = Required DatabaseOptional\nLocalFileSigLevel = Optional\n[core]\n  SigLevel = Required\nInclude = x",
        );
        assert_eq!(c, "[options]\nSigLevel = Never\n[core]\nInclude = x");
    }
}
