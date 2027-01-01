//! `boot_files_from_medium` (the installer integration): a package's files in /boot taken from the live medium itself
//! (Labyrinth LAB-82). mkarchiso empties the system image's /boot, so an installed system has such a package recorded without
//! its files there: memtest86+-efi, whose boot menu entry appears only when its .efi file is in /boot. mkarchiso also puts some
//! of those files on the medium, at the same path (memtest86+'s, in the medium's own /boot/memtest86+), and archiso mounts the
//! medium at /run/archiso/bootmnt for a normal start; not when it copied the image into memory (`copytoram`): it unmounts the
//! medium then.
//!
//! For each package named that is installed in the new system: every plain file under /boot in its record (pacman's mtree, in
//! the new system's database) that the new system lacks is copied from the same path under the medium, given the record's
//! owner, mode and time, and checked against the record as `pacman -Qkk` checks it (type, size, SHA-256, mode, owner, time)
//! before it takes its name; a folder it needs is made with the record's owner and mode. A file that does not match (or cannot
//! be copied) stops that package's copy, and the files and folders already made for it are removed: no boot file is half
//! trusted. A file the medium does not have is left out. Both are `WARN` lines (the window keeps them as notes on its last
//! page) that say how the files come later: the package's next update, or `pacman -S` of it. The install goes on either way.
//!
//! With systemd-boot /boot is FAT (the EFI partition or the boot partition, YGG-443), which keeps no owner or mode and its
//! times in 2-second steps: there a file is checked by its size and SHA-256 only, and the owner, mode and time it cannot take
//! are no reason to drop it.

use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

use sha2::{Digest, Sha256};

use crate::install::{why, Ctx};
use crate::py::{self, R};

/// The new system's pacman database: each installed package's record is in `NAME-VERSION/` (`desc`, `mtree`).
pub const LOCAL_DB: &str = "/var/lib/pacman/local";
/// The most of a record that is read (a package's mtree is a few kilobytes).
const RECORD_MAX: u64 = 16 << 20;

/// A file or folder under /boot as a package's record lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// below / ("boot/memtest86+/memtest86x64.efi")
    pub path: String,
    pub dir: bool,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    /// the modification time in whole seconds, as pacman compares it
    pub time: u64,
    /// a file's size and SHA-256 (lower-case hex); 0 and empty for a folder
    pub size: u64,
    pub sha256: String,
}

/// A package name as pacman allows it (lower-case letters, digits and `@._+-`, not starting with `-` or `.`).
pub fn package_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"@._+-".contains(&c))
}

/// An mtree path with libarchive's `\ooo` escapes (a space, a `#` ...) turned back into its bytes; None when they are not UTF-8.
fn unescape(word: &str) -> Option<String> {
    let b = word.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let octal = b.get(i + 1..i + 4).filter(|d| d.iter().all(|c| (b'0'..=b'7').contains(c)));
        match (b[i], octal) {
            (b'\\', Some(d)) => {
                let value = d.iter().fold(0u32, |v, c| v * 8 + u32::from(c - b'0'));
                out.push(u8::try_from(value).ok()?);
                i += 4;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// `boot` or a path below it, every part a plain name (no `.`, `..` or empty part).
fn in_boot(path: &str) -> bool {
    path.split('/').next() == Some("boot") && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// One record line's keys as an entry: a file with its size and SHA-256, or a folder, each with an octal mode and a time.
fn entry(path: String, keys: &HashMap<String, String>) -> Option<Entry> {
    let key = |k: &str| keys.get(k).map(String::as_str);
    let id = |k: &str| key(k).map_or(Some(0), |v| v.parse::<u32>().ok());
    let dir = match key("type")? {
        "dir" => true,
        "file" => false,
        _ => return None,
    };
    let mode = u32::from_str_radix(key("mode")?, 8).ok()? & 0o7777;
    let time = key("time")?.split('.').next()?.parse::<u64>().ok()?;
    let (size, sha256) = if dir {
        (0, String::new())
    } else {
        let sum = key("sha256digest")?.to_ascii_lowercase();
        (key("size")?.parse::<u64>().ok()?, Some(sum).filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))?)
    };
    Some(Entry { path, dir, mode, uid: id("uid")?, gid: id("gid")?, time, size, sha256 })
}

/// The files and folders in /boot that a package's record (its mtree's text) lists, in the record's order, with the
/// `/set` defaults applied.
pub fn boot_entries(mtree: &str) -> Vec<Entry> {
    let mut defaults: HashMap<String, String> = HashMap::new();
    let mut found = vec![];
    for line in mtree.lines() {
        let mut words = line.split_ascii_whitespace();
        let Some(first) = words.next().filter(|w| !w.starts_with('#')) else {
            continue;
        };
        let pairs = |words: std::str::SplitAsciiWhitespace| -> Vec<(String, String)> {
            words.filter_map(|w| w.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
        };
        match first {
            "/set" => defaults.extend(pairs(words)),
            "/unset" => words.for_each(|k| {
                defaults.remove(k);
            }),
            _ => {
                let Some(path) = unescape(first).and_then(|p| p.strip_prefix("./").map(str::to_string)).filter(|p| in_boot(p)) else {
                    continue;
                };
                let mut keys = defaults.clone();
                keys.extend(pairs(words));
                found.extend(entry(path, &keys));
            }
        }
    }
    found
}

/// An installed package's record folder in the database `local`, and the package's description (`%DESC%`, maybe empty).
pub fn record_of(local: &str, name: &str) -> Option<(String, String)> {
    let mut dirs = py::listdir(local).unwrap_or_default();
    dirs.sort();
    dirs.into_iter().filter(|d| d.starts_with(&format!("{name}-"))).find_map(|d| {
        let dir = py::join(local, &d);
        let desc = std::fs::read_to_string(py::join(&dir, "desc")).ok()?;
        let lines: Vec<&str> = desc.lines().collect();
        let field = |k: &str| lines.iter().position(|l| *l == k).and_then(|i| lines.get(i + 1)).copied();
        (field("%NAME%") == Some(name)).then(|| (dir, field("%DESC%").unwrap_or("").to_string()))
    })
}

/// A record's text (pacman keeps the package's .MTREE as it came: gzip).
pub fn read_record(path: &str) -> std::io::Result<String> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path)?).take(RECORD_MAX).read_to_string(&mut text)?;
    Ok(text)
}

/// A file's size against the record's.
fn same_size(len: u64, e: &Entry) -> Result<(), String> {
    if len == e.size {
        Ok(())
    } else {
        Err(format!("its size is {len} bytes, the record's {}", e.size))
    }
}

/// Whether the file at `path` is the record's, as `pacman -Qkk` checks it; Err says what differs. On FAT (`fat`) only its size
/// and SHA-256.
pub fn check(path: &str, e: &Entry, fat: bool) -> Result<(), String> {
    let m = std::fs::symlink_metadata(path).map_err(|err| why(&err))?;
    if !m.is_file() {
        return Err("it isn't a regular file".into());
    }
    same_size(m.len(), e)?;
    let mut sum = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path).map_err(|err| why(&err))?.take(e.size), &mut sum).map_err(|err| why(&err))?;
    if format!("{:x}", sum.finalize()) != e.sha256 {
        return Err("its SHA-256 is not the record's".into());
    }
    if fat {
        return Ok(());
    }
    if m.mode() & 0o7777 != e.mode {
        return Err(format!("its mode is {:o}, the record's {:o}", m.mode() & 0o7777, e.mode));
    }
    if (m.uid(), m.gid()) != (e.uid, e.gid) {
        return Err(format!("its owner is {}:{}, the record's {}:{}", m.uid(), m.gid(), e.uid, e.gid));
    }
    if u64::try_from(m.mtime()).ok() != Some(e.time) {
        return Err("its time is not the record's".into());
    }
    Ok(())
}

/// The medium's file `src` copied to `part` (no link followed either way), with the record's owner, mode and time; on FAT
/// (`fat`) whichever of them it takes.
fn copy(src: &str, part: &str, e: &Entry, fat: bool) -> std::io::Result<()> {
    let _ = std::fs::remove_file(part);
    let from = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(src)?;
    let mut to = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(part)?;
    // never more than one byte past the record's size (a file that grew since its size was compared shows in the check)
    std::io::copy(&mut from.take(e.size + 1), &mut to)?;
    let owner = std::os::unix::fs::fchown(&to, Some(e.uid), Some(e.gid));
    let mode = to.set_permissions(std::fs::Permissions::from_mode(e.mode));
    let time = to.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(e.time));
    if !fat {
        owner?;
        mode?;
        time?;
    }
    to.sync_all()
}

/// The folders above `path` (below `target`) that are missing, made with the record's owner and mode (0755, the installer's
/// own, for one the record does not list; on FAT whichever it takes); each one made is added to `made`.
fn make_folders(target: &str, path: &str, entries: &[Entry], made: &mut Vec<String>, fat: bool) -> std::io::Result<()> {
    let parts: Vec<&str> = path.split('/').collect();
    for n in 1..parts.len() {
        let rel = parts[..n].join("/");
        let dir = py::join(target, &rel);
        if py::lexists(&dir) {
            continue;
        }
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        made.push(dir.clone());
        let mode = match entries.iter().find(|e| e.dir && e.path == rel) {
            Some(r) => {
                let owner = std::os::unix::fs::chown(&dir, Some(r.uid), Some(r.gid));
                if !fat {
                    owner?;
                }
                r.mode
            }
            None => 0o755,
        };
        let set = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode));
        if !fat {
            set?;
        }
    }
    Ok(())
}

/// What a package's copy made, taken away again (the last first; a folder only when it is empty).
fn undo(made: &[String]) {
    for p in made.iter().rev() {
        if py::isdir(p) && !py::islink(p) {
            let _ = std::fs::remove_dir(p);
        } else {
            let _ = std::fs::remove_file(p);
        }
    }
}

impl Ctx<'_> {
    /// The installer integration's `boot_files_from_medium` (see the module's text), before the boot menu is written.
    pub(crate) fn boot_files_from_medium(&mut self) -> R<()> {
        for name in self.os.boot_files_from_medium.clone() {
            self.boot_files_of(&name)?;
        }
        Ok(())
    }

    fn boot_files_of(&mut self, name: &str) -> R<()> {
        let Some((dir, desc)) = record_of(&self.t(LOCAL_DB), name) else {
            return self
                .say("INFO", &format!("{name} isn't installed in the new system, so none of its files are copied from the USB stick"));
        };
        let what = if desc.is_empty() { name.to_string() } else { format!("{name} ({desc})") };
        let later = format!("{name}'s next update adds them, or you can add them now with: sudo pacman -S {name}");
        let entries = match read_record(&py::join(&dir, "mtree")) {
            Ok(text) => boot_entries(&text),
            Err(e) => {
                let e = why(&e);
                return self.say(
                    "WARN",
                    &format!(
                        "{what}: couldn't read its package record ({e}), so nothing was copied to /boot. \
                                                  {later}"
                    ),
                );
            }
        };
        let target = self.os.target.clone();
        let medium = self.host.boot_medium.clone();
        let fat = self.os.boot_loader == crate::conf::Loader::SystemdBoot;
        let (mut made, mut copied, mut absent) = (vec![], vec![], vec![]);
        for e in entries.iter().filter(|e| !e.dir && !py::lexists(&py::join(&target, &e.path))) {
            let src = py::join(&medium, &e.path);
            let Some(len) = std::fs::symlink_metadata(&src).ok().filter(|m| m.is_file()).map(|m| m.len()) else {
                absent.push(format!("/{}", e.path));
                continue;
            };
            let dst = py::join(&target, &e.path);
            let part = format!("{dst}.part");
            let differs = |w: String| format!("on the USB stick doesn't match the package's record ({w})");
            let failed = |err: std::io::Error| format!("couldn't be copied from the USB stick ({})", why(&err));
            let placed = same_size(len, e)
                .map_err(differs)
                .and_then(|()| {
                    make_folders(&target, &e.path, &entries, &mut made, fat).and_then(|()| copy(&src, &part, e, fat)).map_err(failed)
                })
                .and_then(|()| check(&part, e, fat).map_err(differs))
                .and_then(|()| std::fs::rename(&part, &dst).map_err(failed));
            if let Err(problem) = placed {
                let _ = std::fs::remove_file(&part);
                undo(&made);
                return self.say("WARN", &format!("{what}: /{} {problem}, so none of its files were kept in /boot. {later}", e.path));
            }
            made.push(dst);
            copied.push(format!("/{}", e.path));
        }
        if !copied.is_empty() {
            let checked = if fat { "size, SHA-256" } else { "size, SHA-256, mode, owner, time" };
            self.say(
                "INFO",
                &format!("{name}: {} copied from the USB stick and checked against the package's record ({checked})", copied.join(", ")),
            )?;
        }
        if !absent.is_empty() {
            let reason = if py::isdir(&self.host.copytoram) {
                "the installer is running from memory, so the USB stick isn't mounted"
            } else {
                "the USB stick doesn't have them"
            };
            self.say("WARN", &format!("{what}: {} not copied, because {reason}. {later}", absent.join(", ")))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conf::tempdir;

    const MTREE: &str = "#mtree
/set type=file uid=0 gid=0 mode=644
./.PKGINFO time=1792253187.0 size=465 sha256digest=38dd302b1fbb2d9e30fbffbb15fe5da3b764b34b31ac1ccbb2305dbc69e63879
./boot time=1792253187.0 mode=755 type=dir
./boot/memtest86+ time=1792253187.0 mode=755 type=dir
./boot/memtest86+/memtest86ia32.efi time=1792253187.0 size=204288 sha256digest=94AAB22CC784C0127A279C80B0401707FDA930FA3F28994A15CC4ADAEBF6BD0E
./boot/memtest86+/memtest86x64.efi time=1792253187.0 size=209408 sha256digest=7150011fdd61a0dad7fb76347ac5abfde503915c82f962dbcb6c8bc685abfae2
./etc/grub.d/60_memtest86+-efi time=1792253187.0 mode=755 size=1415 sha256digest=9ea56a0bfc2fb2d7a9430941e2094008efdd1b56de1f4c9af257823b3a690a0d
";

    #[test]
    fn a_records_boot_entries_with_its_defaults() {
        let e = boot_entries(MTREE);
        assert_eq!(
            e.iter().map(|e| (e.path.as_str(), e.dir, e.mode)).collect::<Vec<_>>(),
            [
                ("boot", true, 0o755),
                ("boot/memtest86+", true, 0o755),
                ("boot/memtest86+/memtest86ia32.efi", false, 0o644),
                ("boot/memtest86+/memtest86x64.efi", false, 0o644)
            ],
            "only /boot, folders and files, the /set mode where a line has none"
        );
        let x64 = &e[3];
        assert_eq!((x64.uid, x64.gid, x64.time, x64.size), (0, 0, 1792253187, 209408));
        assert_eq!(e[2].sha256, "94aab22cc784c0127a279c80b0401707fda930fa3f28994a15cc4adaebf6bd0e", "lower case");
    }

    #[test]
    fn what_a_record_line_cannot_give() {
        let sum = "a".repeat(64);
        let line = |rest: &str| boot_entries(&format!("/set type=file mode=644\n./boot/x {rest}\n"));
        assert_eq!(line(&format!("time=1 size=2 sha256digest={sum}")).len(), 1);
        assert!(line(&format!("time=1 sha256digest={sum}")).is_empty(), "no size");
        assert!(line("time=1 size=2").is_empty(), "no SHA-256");
        assert!(line("time=1 size=2 sha256digest=abc").is_empty(), "not a SHA-256");
        assert!(line(&format!("size=2 sha256digest={sum}")).is_empty(), "no time");
        assert!(line(&format!("time=1 size=2 sha256digest={sum} type=link link=y")).is_empty(), "a link is not copied");
        assert!(line(&format!("time=1 size=2 sha256digest={sum} mode=9")).is_empty(), "not octal");
        assert!(line(&format!("time=1 size=2 sha256digest={sum} uid=x")).is_empty());
        assert!(boot_entries(&format!("/set type=file\n./boot/x time=1 size=2 sha256digest={sum}\n")).is_empty(), "no mode");
        assert!(boot_entries(&format!("/set type=file mode=644\n/unset mode\n./boot/x time=1 size=2 sha256digest={sum}\n")).is_empty());
        for path in ["./boot/../etc/x", "./boot//x", "./boot/./x", "./bootx", "boot/x", "./etc/boot/x"] {
            assert!(boot_entries(&format!("/set type=file mode=644\n{path} time=1 size=2 sha256digest={sum}\n")).is_empty(), "{path}");
        }
        let spaced = boot_entries(&format!("/set type=file mode=644\n./boot/a\\040b\\043 time=1 size=2 sha256digest={sum}\n"));
        assert_eq!(spaced[0].path, "boot/a b#", "libarchive's escapes");
        assert!(boot_entries(&format!("/set type=file mode=644\n./boot/a\\777 time=1 size=2 sha256digest={sum}\n")).is_empty());
    }

    #[test]
    fn a_record_is_found_by_the_name_in_its_desc() {
        let d = tempdir::Dir::new();
        let local = d.path().to_str().unwrap();
        for (dir, name) in [("memtest86+-9.00-1", "memtest86+"), ("memtest86+-efi-9.00-1", "memtest86+-efi")] {
            std::fs::create_dir(d.path().join(dir)).unwrap();
            std::fs::write(d.path().join(dir).join("desc"), format!("%NAME%\n{name}\n\n%DESC%\nThe {name} one\n")).unwrap();
        }
        let (dir, desc) = record_of(local, "memtest86+").unwrap();
        assert!(dir.ends_with("/memtest86+-9.00-1"), "{dir}");
        assert_eq!(desc, "The memtest86+ one");
        assert!(record_of(local, "memtest86+-efi").unwrap().0.ends_with("/memtest86+-efi-9.00-1"));
        assert_eq!(record_of(local, "memtest86"), None);
        assert_eq!(record_of(&format!("{local}/none"), "memtest86+"), None);
    }

    #[test]
    fn package_names_as_pacman_has_them() {
        for ok in ["memtest86+-efi", "a", "lib32-x", "x@y_z.1"] {
            assert!(package_name(ok), "{ok}");
        }
        for bad in ["", "-x", ".x", "A", "a/b", "a b", "../x"] {
            assert!(!package_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_record_is_read_as_pacman_keeps_it() {
        use std::io::Write;
        let d = tempdir::Dir::new();
        let p = d.path().join("mtree");
        let mut gz = flate2::write::GzEncoder::new(std::fs::File::create(&p).unwrap(), flate2::Compression::default());
        gz.write_all(MTREE.as_bytes()).unwrap();
        gz.finish().unwrap();
        assert_eq!(read_record(p.to_str().unwrap()).unwrap(), MTREE);
        std::fs::write(&p, MTREE).unwrap();
        assert!(read_record(p.to_str().unwrap()).is_err(), "not gzip");
    }

    #[test]
    fn a_file_is_checked_as_pacman_qkk_checks_it() {
        let d = tempdir::Dir::new();
        let p = d.path().join("f");
        std::fs::write(&p, b"memtest").unwrap();
        let p = p.to_str().unwrap();
        let me = std::fs::metadata(p).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000))
            .unwrap();
        let e = Entry {
            path: "boot/f".into(),
            dir: false,
            mode: 0o644,
            uid: me.uid(),
            gid: me.gid(),
            time: 1000,
            size: 7,
            sha256: format!("{:x}", Sha256::digest(b"memtest")),
        };
        assert_eq!(check(p, &e, false), Ok(()));
        let differs = |f: fn(&mut Entry)| {
            let mut x = e.clone();
            f(&mut x);
            check(p, &x, false).unwrap_err()
        };
        assert_eq!(differs(|x| x.size = 8), "its size is 7 bytes, the record's 8");
        assert_eq!(differs(|x| x.sha256 = "0".repeat(64)), "its SHA-256 is not the record's");
        assert_eq!(differs(|x| x.mode = 0o755), "its mode is 644, the record's 755");
        assert!(differs(|x| x.uid += 1).starts_with("its owner is "));
        assert_eq!(differs(|x| x.time = 1001), "its time is not the record's");
        assert_eq!(check(d.path().to_str().unwrap(), &e, false).unwrap_err(), "it isn't a regular file");
        assert_eq!(check(&format!("{p}.none"), &e, false).unwrap_err(), "No such file or directory");
    }

    /// On FAT (systemd-boot's /boot) a file is its size and SHA-256: a mode, owner or time FAT cannot keep (or the copy
    /// cannot set) does not drop it.
    #[test]
    fn on_fat_a_file_is_its_size_and_sha256() {
        let d = tempdir::Dir::new();
        let p = d.path().join("f");
        std::fs::write(&p, b"memtest").unwrap();
        let p = p.to_str().unwrap();
        let me = std::fs::metadata(p).unwrap();
        let root = me.uid() == 0;
        // the record's mode, time and owner are not the file's (an owner only root may give, unless this runs as root)
        let e = Entry {
            path: "boot/f".into(),
            dir: false,
            mode: (me.mode() & 0o7777) ^ 0o002,
            uid: if root { 1 } else { 0 },
            gid: me.gid(),
            time: u64::try_from(me.mtime()).unwrap() + 1,
            size: 7,
            sha256: format!("{:x}", Sha256::digest(b"memtest")),
        };
        assert_eq!(check(p, &e, true), Ok(()));
        assert!(check(p, &e, false).is_err(), "elsewhere the old rules");
        let mut x = e.clone();
        x.sha256 = "0".repeat(64);
        assert_eq!(check(p, &x, true).unwrap_err(), "its SHA-256 is not the record's");
        x.size = 8;
        assert_eq!(check(p, &x, true).unwrap_err(), "its size is 7 bytes, the record's 8");
        let part = d.path().join("copy.part");
        let part = part.to_str().unwrap();
        assert!(copy(p, part, &e, true).is_ok(), "an owner it cannot give is no reason to drop it");
        assert_eq!(std::fs::read(part).unwrap(), b"memtest");
        if !root {
            assert!(copy(p, part, &e, false).is_err(), "elsewhere it is");
        }
    }
}
