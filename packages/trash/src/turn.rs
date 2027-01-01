//! Turns on a drive. Who looks at a name and then acts on what it saw does both in one turn, and only one has the turn on a drive.
//!
//! No file system does such a look and the act in one step, and some (NTFS through ntfs-3g, network and cloud folders) cannot even
//! rename without replacing. So every Minos of this user takes a lock before it looks and keeps it until it has acted, and so does
//! Settings, which puts things in the trash too. The locks are files in the folder for what runs, one for each drive: they work
//! whatever a drive can do, and one that hangs holds up only its own. A turn is never kept while something is copied, flushed or
//! asked, only while a copy that is to be deleted is compared with its original. Other programs, other users and other computers know
//! nothing of it.
//!
//! Nobody waits for a turn while they have one, so no two can wait for each other.

use std::cell::Cell;
use std::fs::{DirBuilder, File, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::dir::uid;

/// How long to wait for the others: a cloud folder can take many seconds for one step.
pub const PATIENCE: Duration = Duration::from_secs(60);

const BUSY: &str = "the drive is busy with another task, in this window or another. Try again";

thread_local! {
    /// Whether this thread has a turn.
    static MINE: Cell<bool> = const { Cell::new(false) };
    /// The drive this thread waited for in vain. What it has to do there next, as with the rest of a hundred files, waits no more.
    static IN_VAIN: Cell<Option<u64>> = const { Cell::new(None) };
}

/// A turn on a drive, until it is dropped.
#[derive(Debug)]
pub struct Turn(File);

impl Turn {
    /// The turn on the drive that the folder `dir` is on. `ResourceBusy` when the others do not end theirs.
    pub fn at(dir: &Path) -> io::Result<Turn> {
        // a drive that hangs does so here, before anybody waits for this one
        Turn::on(std::fs::metadata(dir)?.dev(), PATIENCE)
    }

    /// The same for one that waits up to `patience` and can be told to stop: while it waits, `go_on` is asked with how long it has
    /// waited, and false ends it (`Interrupted`).
    pub fn wait(dir: &Path, patience: Duration, go_on: &mut dyn FnMut(Duration) -> bool) -> io::Result<Turn> {
        Turn::when(std::fs::metadata(dir)?.dev(), patience, go_on)
    }

    pub(crate) fn on(drive: u64, patience: Duration) -> io::Result<Turn> {
        Turn::when(drive, patience, &mut |_| true)
    }

    fn when(drive: u64, patience: Duration, go_on: &mut dyn FnMut(Duration) -> bool) -> io::Result<Turn> {
        debug_assert!(!MINE.get(), "a second turn");
        let (locks, start) = (locks()?, Instant::now());
        let mut wait = || match start.elapsed() {
            t if t >= patience || IN_VAIN.get() == Some(drive) => {
                IN_VAIN.set(Some(drive));
                Err(io::Error::new(io::ErrorKind::ResourceBusy, BUSY))
            }
            t if go_on(t) => Ok(()),
            _ => Err(io::Error::new(io::ErrorKind::Interrupted, "canceled")),
        };
        // whoever waits is the next: one with thousands of files to bring lets the others in between
        let next = lock(&locks.join(format!("{drive:x}-next")), &mut wait)?;
        let turn = Turn(lock(&locks.join(format!("{drive:x}-now")), &mut wait)?);
        drop(next);
        IN_VAIN.set(None);
        MINE.set(true);
        Ok(turn)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        MINE.set(false);
        // not only closed: a program that is being started at this moment has the open file too
        let _ = self.0.unlock();
    }
}

/// The file at `path`, open and locked. Each open file excludes the others, those of the same program too. An error of `wait` ends it.
fn lock(path: &Path, wait: &mut dyn FnMut() -> io::Result<()>) -> io::Result<File> {
    let file = File::options().write(true).create(true).truncate(false).open(path).map_err(|e| no_lock(path, &e))?;
    let mut nap = Duration::from_micros(50);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => wait()?,
            Err(TryLockError::Error(e)) => return Err(no_lock(path, &e)),
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(10));
    }
}

fn no_lock(path: &Path, e: &io::Error) -> io::Error {
    io::Error::other(format!("{} can't be locked: {e}", path.display()))
}

/// The folder of the locks, which only this user may use. All of this user's programs have to find the same one: where there is no
/// folder for what runs, it is in the home folder. In /tmp, where another user could have made it first, only without a home folder
/// that can be written to.
fn locks() -> io::Result<PathBuf> {
    let dir = |name| std::env::var_os(name).map(PathBuf::from).filter(|d| d.is_absolute());
    let runtime = dir("XDG_RUNTIME_DIR").into_iter().chain([format!("/run/user/{}", uid()).into()]).find(|d| d.is_dir());
    locks_in(runtime.as_deref(), dir("HOME").as_deref(), Path::new("/tmp"))
}

fn locks_in(runtime: Option<&Path>, home: Option<&Path>, tmp: &Path) -> io::Result<PathBuf> {
    if let Some(d) = runtime {
        return own_folder(d.join("minos-drives"));
    }
    let name = format!("minos-drives-{}", uid());
    let cache = home.filter(|d| d.is_dir()).map(|d| d.join(".cache"));
    if let Some(locks) = cache.filter(|d| std::fs::create_dir_all(d).is_ok()).and_then(|d| own_folder(d.join(&name)).ok()) {
        return Ok(locks);
    }
    own_folder(tmp.join(name))
}

/// The folder at `path`, made if it is not there, if only this user may use it.
fn own_folder(path: PathBuf) -> io::Result<PathBuf> {
    match DirBuilder::new().mode(0o700).create(&path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(no_lock(&path, &e)),
        _ => {}
    }
    let m = std::fs::symlink_metadata(&path)?;
    if !m.is_dir() || m.uid() != uid() || m.mode() & 0o077 != 0 {
        return Err(no_lock(&path, &io::Error::other("other users can use it")));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// The number of a drive that there is not, another for each test.
    fn drive(n: u64) -> u64 {
        u64::MAX - (u64::from(std::process::id()) << 8) - n
    }

    fn gone(drive: u64) {
        for f in ["next", "now"] {
            std::fs::remove_file(locks().unwrap().join(format!("{drive:x}-{f}"))).unwrap();
        }
    }

    #[test]
    fn only_one_has_the_turn_on_a_drive_and_others_do_not_wait_for_it() {
        let (one, other, long) = (drive(1), drive(2), Duration::from_secs(60));
        let (inside, most) = (AtomicU32::new(0), AtomicU32::new(0));
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..200 {
                        let _turn = Turn::on(one, long).unwrap();
                        most.fetch_max(inside.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        std::thread::yield_now();
                        inside.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
        assert_eq!(most.into_inner(), 1);
        let held = Turn::on(one, long).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| drop(Turn::on(other, Duration::ZERO).unwrap()));
        });
        drop(held);
        gone(one);
        gone(other);
    }

    /// One that hangs in its turn: the others get an error and never the turn.
    #[test]
    fn a_turn_that_does_not_end_is_an_error_for_the_others() {
        let (it, short) = (drive(3), Duration::from_millis(60));
        let held = Turn::on(it, short).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| {
                let start = Instant::now();
                let e = Turn::on(it, short).unwrap_err();
                assert!(start.elapsed() >= short);
                assert_eq!(e.kind(), io::ErrorKind::ResourceBusy);
                assert_eq!(crate::dir::why(&e), BUSY);
                // the next of many things to do there
                let start = Instant::now();
                assert!(Turn::on(it, PATIENCE).is_err() && start.elapsed() < PATIENCE / 2);
            });
        });
        drop(held);
        drop(Turn::on(it, Duration::ZERO).unwrap());
        gone(it);
    }

    #[test]
    fn whoever_waits_can_be_told_to_stop() {
        let held = Turn::at(Path::new("/")).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| {
                let mut asked = 0;
                let e = Turn::wait(Path::new("/"), Duration::from_secs(60), &mut |_| {
                    asked += 1;
                    asked < 3
                });
                assert_eq!((e.unwrap_err().kind(), asked), (io::ErrorKind::Interrupted, 3));
            });
        });
        drop(held);
    }

    /// A run that takes one turn after another, as with thousands of files on a slow drive, keeps nobody out.
    #[test]
    fn whoever_waits_is_the_next() {
        let (it, long) = (drive(4), Duration::from_secs(60));
        let (turns, waited) = (AtomicU32::new(0), AtomicU32::new(0));
        std::thread::scope(|s| {
            s.spawn(|| {
                while waited.load(Ordering::SeqCst) < 5 {
                    let _turn = Turn::on(it, long).unwrap();
                    turns.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            while turns.load(Ordering::SeqCst) == 0 {
                std::thread::yield_now();
            }
            for _ in 0..5 {
                let before = turns.load(Ordering::SeqCst);
                drop(Turn::on(it, long).unwrap());
                waited.fetch_add(1, Ordering::SeqCst);
                let passed = turns.load(Ordering::SeqCst) - before;
                // a handful when the computer is busy, hundreds when nobody is let in
                assert!(passed < 20, "{passed} went before");
            }
        });
        gone(it);
    }

    #[test]
    fn the_locks_are_for_this_user_only() {
        assert_eq!(std::fs::metadata(locks().unwrap()).unwrap().mode() & 0o777, 0o700);
    }

    /// Without a folder for what runs: whoever made the one in /tmp first kept Minos from moving anything.
    #[test]
    fn without_a_runtime_folder_the_locks_are_where_nobody_else_can_make_them() {
        let d = std::env::temp_dir().join(format!("trash-locks-{}", std::process::id()));
        let (run, home, tmp) = (d.join("run"), d.join("home"), d.join("tmp"));
        let name = format!("minos-drives-{}", uid());
        for dir in [&run, &home, &tmp] {
            std::fs::create_dir_all(dir).unwrap();
        }
        // one that others may use, as another user's would be
        std::fs::create_dir(tmp.join(&name)).unwrap();
        std::fs::set_permissions(tmp.join(&name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(locks_in(Some(&run), Some(&home), &tmp).unwrap(), run.join("minos-drives"));
        assert_eq!(locks_in(None, Some(&home), &tmp).unwrap(), home.join(".cache").join(&name));
        assert!(locks_in(None, None, &tmp).is_err(), "never one that others may use");
        std::fs::remove_dir(tmp.join(&name)).unwrap();
        for no_home in [None, Some(d.join("none"))] {
            assert_eq!(locks_in(None, no_home.as_deref(), &tmp).unwrap(), tmp.join(&name));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
