//! One installer window at a time (YGG-268): a second one would start a second install program on the same disks. The first
//! window holds an exclusive lock on `yggdrasil-installer.lock` in the session's runtime folder (`XDG_RUNTIME_DIR`, the
//! person's own, in memory) with its process id in it; the kernel lets go of the lock when that process ends, however it ends,
//! so a crashed installer never leaves a stale lock behind. A second window finds the lock taken and offers to bring the first
//! to the front, or to close.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::Path;

pub const FILE: &str = "yggdrasil-installer.lock";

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
    /// Another installer holds it: its process id, when it wrote one.
    Theirs(Option<u32>),
}

/// Takes the lock in `dir`, or says who holds it. (The file is opened close-on-exec, so the install program the window starts
/// never holds it.)
pub fn take(dir: &Path) -> std::io::Result<Taken> {
    let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(FILE))?;
    match file.try_lock() {
        Ok(()) => {
            file.set_len(0)?;
            file.write_all(format!("{}\n", std::process::id()).as_bytes())?;
            Ok(Taken::Ours(Held(file)))
        }
        Err(TryLockError::WouldBlock) => {
            let mut text = String::new();
            file.read_to_string(&mut text)?;
            Ok(Taken::Theirs(text.trim().parse().ok()))
        }
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Brings the window of process `pid` to the front through Yggdrasil's compositor; false when there is no such window (or
/// another compositor).
pub fn raise(pid: u32) -> bool {
    let Some(desk) = yggdrasil_wm::Desk::detect() else { return false };
    desk.try_windows().unwrap_or_default().into_iter().find(|w| w.pid == Some(pid)).is_some_and(|w| desk.focus_window(&w.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yggdrasil-installer-lock-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The lock taken within a moment. A test beside these that starts a process (the holder below, the close tests' stand-in)
    /// gives that process a copy of every open file, this lock's too, from its fork until its exec; a lock let go can look
    /// held for that moment.
    fn ours_soon(dir: &Path) -> bool {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if matches!(take(dir).unwrap(), Taken::Ours(_)) {
                return true;
            }
            if std::time::Instant::now() > until {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Two tries in one process: the second finds the first's lock and its process id; once the first lets go, it is free.
    #[test]
    fn a_second_installer_finds_the_first_one_s_lock() {
        let dir = folder("tries");
        let first = take(&dir).unwrap();
        assert!(matches!(first, Taken::Ours(_)));
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), format!("{}\n", std::process::id()));
        assert!(matches!(take(&dir).unwrap(), Taken::Theirs(Some(pid)) if pid == std::process::id()));
        drop(first);
        assert!(ours_soon(&dir), "free again");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Two processes: another installer (this test program again, running only the holder below) takes the lock; this one
    /// finds it taken, with the other's process id. The other is then killed, as a crash would end it: the lock is free at
    /// once, nothing left to clean up.
    #[test]
    fn the_lock_goes_with_the_process_that_held_it() {
        use std::io::BufRead;
        let dir = folder("processes");
        let mut holder = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "instance::tests::a_lock_holder_for_the_test_beside_it", "--nocapture", "--test-threads=1"])
            .env("YGGDRASIL_INSTALLER_LOCK_HOLDER", &dir)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = std::io::BufReader::new(holder.stdout.take().unwrap());
        let mut line = String::new();
        // (the test harness may put its own words before it on the line: the marker gets a line of its own)
        while line.trim() != "lock held" {
            line.clear();
            assert!(said.read_line(&mut line).unwrap() > 0, "the holder ended without taking the lock");
        }
        match take(&dir).unwrap() {
            Taken::Theirs(pid) => assert_eq!(pid, Some(holder.id())),
            Taken::Ours(_) => panic!("taken twice"),
        }
        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(ours_soon(&dir), "free once the holder is gone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The other process of the test above: takes the lock, says so, and holds it until killed (or its standard input ends).
    /// Run alone it does nothing.
    #[test]
    fn a_lock_holder_for_the_test_beside_it() {
        let Some(dir) = std::env::var_os("YGGDRASIL_INSTALLER_LOCK_HOLDER") else { return };
        let Taken::Ours(_held) = take(Path::new(&dir)).unwrap() else { panic!("the lock was taken already") };
        println!("\nlock held");
        std::io::stdout().flush().unwrap();
        let _ = std::io::stdin().read_to_end(&mut vec![]);
    }
}
