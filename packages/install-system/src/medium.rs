//! `--check-medium`: the live medium's system image read and checked against the checksum next to it while the person
//! answers the installer's pages (Labyrinth LAB-66 step 10). The window starts it as root (pkexec) when it opens, only when
//! the OS's installer integration says `check_medium = yes`, and closes its standard input to stop it (when the window closes).
//!
//! - It reads only when the computer's free memory (MemAvailable) holds the image and 2 GiB more: then the copy later reads the
//!   image from memory (the page cache) instead of the stick, and a stick that is read while the pages are answered is not read
//!   twice.
//! - It reads at the lowest priority (nice 19, the idle I/O class; the idle class only works under the BFQ scheduler, which an
//!   OS sets for its USB and optical drives on the live medium).
//! - Its verdict goes to `VERDICT` in a root-only folder in the live system's /run: `running`, `good`, `bad`, `skipped WHY` or
//!   `stopped`. While it reads it holds `LOCK`; the install's first step waits for that lock, then stops before any disk is
//!   touched when the verdict is `bad` (`Ctx::medium_checked`). Anything else (no check, skipped, stopped) installs as before.
//! - The checksum is mkarchiso's `airootfs.sha512` beside `airootfs.sfs` (sha512sum's line): a check against a file on the same
//!   medium finds damage, not a forgery.
//!
//! Lines: `MEDIUM good|bad|skipped WHY`, `STOPPED`, `ERROR`.

use std::io::Read;
use std::os::unix::io::AsRawFd;

use sha2::{Digest, Sha512};

use crate::conf::GIB;
use crate::install::{ram_copy, stop, Ctx};
use crate::py::{self, R};

/// The verdict and the lock, in the folder `Host::medium_check` (the live system's /run/yggdrasil-install).
pub const VERDICT: &str = "medium";
pub const LOCK: &str = "medium.lock";
/// Free memory kept beside the image.
const SPARE: u64 = 2 * GIB as u64;
const CHUNK: usize = 4 << 20;

/// The checksum file beside an image: `DIR/NAME.sha512` for `DIR/NAME.sfs`.
pub fn checksum_file(image: &str) -> String {
    let (dir, name) = py::split(image);
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
    py::join(&dir, &format!("{stem}.sha512"))
}

/// MemAvailable from /proc/meminfo's text, in bytes.
pub fn mem_available(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find(|l| l.starts_with("MemAvailable:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb.saturating_mul(1024))
}

/// The digest in sha512sum's line (`HEX  NAME`), in lower case.
fn expected(text: &str) -> Option<String> {
    let hex = text.split_whitespace().next()?.to_ascii_lowercase();
    (hex.len() == 128 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// flock(2) on an open file: whether it was taken (`wait`: until it can be).
fn flock(f: &std::fs::File, how: libc::c_int, wait: bool) -> bool {
    let how = if wait { how } else { how | libc::LOCK_NB };
    unsafe { libc::flock(f.as_raw_fd(), how) == 0 }
}

impl Ctx<'_> {
    fn verdict(&mut self, text: &str) -> R<()> {
        let path = py::join(&self.host.medium_check, VERDICT);
        let part = format!("{path}.part");
        py::write_text(&part, &format!("{text}\n"))?;
        std::fs::rename(&part, &path).map_err(|e| py::oserror(&e, &path))
    }

    /// The image the install would copy: the OS's, or archiso's copy of it in memory.
    fn image(&self) -> Option<String> {
        if py::isfile(&self.os.sfs) {
            return Some(self.os.sfs.clone());
        }
        ram_copy(&self.os.sfs, &self.host.copytoram).filter(|r| py::isfile(r))
    }

    /// The whole `--check-medium` run (see the module's text); the exit code.
    pub fn check_medium(&mut self, stop: &dyn Fn() -> bool) -> R<i32> {
        if self.sys.euid() != 0 {
            self.say("ERROR", "the check needs administrator permission")?;
            return Ok(1);
        }
        let dir = self.host.medium_check.clone();
        crate::install::private_dir(&dir).map_err(|e| py::oserror(&e, &dir))?;
        let lock_path = py::join(&dir, LOCK);
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .map_err(|e| py::oserror(&e, &lock_path))?;
        if !flock(&lock, libc::LOCK_EX, false) {
            self.say("INFO", "the USB stick is already being checked")?;
            return Ok(0);
        }
        let skipped = |me: &mut Self, why: &str| -> R<i32> {
            me.verdict(&format!("skipped {why}"))?;
            me.say("MEDIUM", &format!("skipped {why}"))?;
            Ok(0)
        };
        let Some(image) = self.image() else {
            return skipped(self, "(no system image)");
        };
        let Some(want) = std::fs::read_to_string(checksum_file(&image)).ok().as_deref().and_then(expected) else {
            return skipped(self, "(no checksum beside the image)");
        };
        let size = std::fs::metadata(&image).map(|m| m.len()).unwrap_or(u64::MAX);
        let free = mem_available(&std::fs::read_to_string(&self.host.meminfo).unwrap_or_default()).unwrap_or(0);
        if free < size.saturating_add(SPARE) {
            return skipped(self, "(not enough free memory to keep the image)");
        }
        self.verdict("running")?;
        self.sys.lower_priority();
        let mut file = std::fs::File::open(&image).map_err(|e| py::oserror(&e, &image))?;
        let mut hasher = Sha512::new();
        let mut buf = vec![0u8; CHUNK];
        loop {
            if stop() {
                self.verdict("stopped")?;
                self.say("STOPPED", "")?;
                return Ok(0);
            }
            let n = file.read(&mut buf).map_err(|e| py::oserror(&e, &image))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let good = hex(&hasher.finalize()) == want;
        let word = if good { "good" } else { "bad" };
        self.verdict(word)?;
        self.say("MEDIUM", word)?;
        drop(lock);
        Ok(0)
    }

    /// The install's first step: a check of the medium under way is waited for; a damaged medium stops the install before any
    /// disk is touched.
    pub(crate) fn medium_checked(&mut self) -> R<()> {
        let dir = self.host.medium_check.clone();
        if let Ok(lock) = std::fs::File::open(py::join(&dir, LOCK)) {
            if !flock(&lock, libc::LOCK_SH, false) {
                self.say("INFO", "waiting for the check of the USB stick to finish")?;
                self.timed("waiting for the check of the medium", |_| {
                    flock(&lock, libc::LOCK_SH, true);
                    Ok(())
                })?;
            }
        }
        let verdict = std::fs::read_to_string(py::join(&dir, VERDICT)).unwrap_or_default();
        match verdict.split_whitespace().next() {
            Some("bad") => stop(format!(
                "the system image on this USB stick is damaged (it doesn't match its checksum). Write the {} ISO to the stick again and \
                 start over",
                self.os.name
            )),
            Some("good") => self.say("INFO", "the USB stick was checked, and its system image is intact"),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_and_memory() {
        assert_eq!(checksum_file("/run/archiso/bootmnt/x/x86_64/airootfs.sfs"), "/run/archiso/bootmnt/x/x86_64/airootfs.sha512");
        assert_eq!(mem_available("MemTotal: 16 kB\nMemAvailable:   12000 kB\n"), Some(12_288_000));
        assert_eq!(mem_available("MemTotal: 16 kB\n"), None);
        let h = "A".repeat(128);
        assert_eq!(expected(&format!("{h}  airootfs.sfs\n")), Some("a".repeat(128)));
        assert_eq!(expected("abc  airootfs.sfs"), None);
        assert_eq!(expected(""), None);
    }
}
