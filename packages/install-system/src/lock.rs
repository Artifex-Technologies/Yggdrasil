//! One install at a time (YGG-299). The install holds an exclusive lock (flock) on `FILE` in the live system's /run for its
//! whole run, with its process id in the file; the kernel lets go of it when the process ends, however it ends. A second install
//! finds it taken and refuses before anything runs. The installer window's own lock (one window at a time) goes with the window,
//! while the install program it started may still be working on the disk after the window was killed: so the window also looks
//! at this lock (`holder`, as the live user: the file is readable by all, written only by root) and says that an install is
//! still running instead of starting another.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;

/// Where the lock is on the live system (root's folder, in memory).
pub const FILE: &str = "/run/yggdrasil-install-system.lock";

/// The lock, held as long as this value (and so this process) lives.
pub struct Held(File);

impl Drop for Held {
    fn drop(&mut self) {
        // not only closed: a program that is being started at this moment has the open file too
        let _ = self.0.unlock();
    }
}

pub enum Taken {
    Ours(Held),
    /// Another install holds it: its process id, when it wrote one.
    Theirs(Option<u32>),
}

fn read_pid(file: &mut File) -> Option<u32> {
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    text.trim().parse().ok()
}

/// Takes the lock at `path` (made 0644, a link never followed; close-on-exec, so the programs the install runs never hold it),
/// or says who holds it. A look by the window (a shared lock for a moment) is waited out.
pub fn take(path: &str) -> std::io::Result<Taken> {
    let mut file =
        OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o644).custom_flags(libc::O_NOFOLLOW).open(path)?;
    for attempt in 0..20 {
        match file.try_lock() {
            Ok(()) => {
                file.set_len(0)?;
                file.write_all(format!("{}\n", std::process::id()).as_bytes())?;
                file.flush()?;
                return Ok(Taken::Ours(Held(file)));
            }
            Err(TryLockError::WouldBlock) if attempt < 19 => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(TryLockError::WouldBlock) => break,
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
    Ok(Taken::Theirs(read_pid(&mut file)))
}

/// Whether an install holds the lock at `path`: Some(its process id, when it wrote one), None when none runs (or there is no
/// such file). Reads only; for anyone, not only root.
pub fn holder(path: &str) -> Option<Option<u32>> {
    let mut file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path).ok()?;
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            None
        }
        Err(TryLockError::WouldBlock) => Some(read_pid(&mut file)),
        Err(TryLockError::Error(_)) => None,
    }
}

/// The refusal a second install says (`ERROR`), and the window with it.
pub fn already_running(pid: Option<u32>) -> String {
    let who = pid.map(|p| format!(" (process {p})")).unwrap_or_default();
    format!(
        "another install is already running{who}, perhaps from an installer window that was closed: wait until it has finished, \
         then start the installer again (restarting the computer stops it, and leaves the disk half-written); nothing was changed \
         by this one"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("install-system-lock-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("install.lock").to_string_lossy().into_owned()
    }

    /// One process: the second take finds the first's lock and its process id, and so does the window's look; once let go, it
    /// is free and the look finds nothing; a link in its place is never followed.
    #[test]
    fn one_install_at_a_time_and_the_window_sees_it() {
        let p = path("tries");
        assert_eq!(holder(&p), None, "no file: none running");
        let first = take(&p).unwrap();
        assert!(matches!(first, Taken::Ours(_)));
        assert_eq!(holder(&p), Some(Some(std::process::id())));
        assert!(matches!(take(&p).unwrap(), Taken::Theirs(Some(pid)) if pid == std::process::id()));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o644, "readable by the window");
        drop(first);
        assert_eq!(holder(&p), None);
        assert!(matches!(take(&p).unwrap(), Taken::Ours(_)));
        // a link put in its place: not followed
        std::fs::remove_file(&p).unwrap();
        let elsewhere = format!("{p}.elsewhere");
        std::os::unix::fs::symlink(&elsewhere, &p).unwrap();
        assert!(take(&p).is_err());
        assert!(!std::path::Path::new(&elsewhere).exists());
        std::fs::remove_dir_all(std::path::Path::new(&p).parent().unwrap()).unwrap();
    }

    #[test]
    fn the_refusal_in_words() {
        let said = already_running(Some(4242));
        assert!(said.starts_with("another install is already running (process 4242)"), "{said}");
        assert!(said.contains("wait until it has finished") && said.ends_with("nothing was changed by this one"));
        assert!(already_running(None).starts_with("another install is already running, perhaps"));
    }
}
