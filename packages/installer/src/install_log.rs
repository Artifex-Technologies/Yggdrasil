//! What the install program said, kept for the person (YGG-264): every line it wrote on standard output and standard error and
//! the window's own lines about it, across tries and bounded in memory; a panic's message out of its standard error; and the
//! failure and Done pages' "Save the log": where it can go (removable drives first, then the home folder) and the saving;
//! a drive nothing has opened yet is opened for it and closed again (YGG-293).

use std::collections::VecDeque;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// At most this much of the log is kept (the oldest lines go first), and at most this much of one line.
const MAX_BYTES: usize = 1 << 20;
pub const MAX_LINE: usize = 4096;

#[derive(Default)]
pub struct Log {
    lines: VecDeque<String>,
    bytes: usize,
    /// Lines that went to keep the log under MAX_BYTES.
    dropped: usize,
}

impl Log {
    pub fn push(&mut self, line: String) {
        self.bytes += line.len() + 1;
        self.lines.push_back(line);
        while self.bytes > MAX_BYTES {
            let Some(old) = self.lines.pop_front() else { break };
            self.bytes -= old.len() + 1;
            self.dropped += 1;
        }
    }

    /// The whole log as text, one line each.
    pub fn text(&self) -> String {
        let mut t = if self.dropped > 0 { format!("({} earlier lines left out)\n", self.dropped) } else { String::new() };
        for l in &self.lines {
            t.push_str(l);
            t.push('\n');
        }
        t
    }
}

/// `text` with "(password)" in place of each of `passwords`, as it is and as JSON writes it (the plan is JSON). One of fewer than
/// 8 characters only where it stands alone: as a part of other words it would say what it is by what is missing from them.
pub fn without(text: &str, passwords: &[String]) -> String {
    let mut forms: Vec<String> = vec![];
    for p in passwords.iter().filter(|p| !p.is_empty()) {
        let json = serde_json::Value::from(p.as_str()).to_string();
        forms.extend([p.clone(), json[1..json.len() - 1].to_string()]);
    }
    // the longest first: one can be a part of another
    forms.sort_by_key(|f| std::cmp::Reverse(f.len()));
    forms.dedup();
    let mut out = String::with_capacity(text.len());
    let (mut rest, mut before) = (text, None);
    while let Some(c) = rest.chars().next() {
        let here = forms.iter().find(|f| {
            let Some(after) = rest.strip_prefix(f.as_str()) else { return false };
            let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            let joined = word(f.chars().next()) && word(before) || word(f.chars().last()) && word(after.chars().next());
            f.chars().count() >= 8 || !joined
        });
        match here {
            Some(f) => {
                out.push_str("(password)");
                before = f.chars().last();
                rest = &rest[f.len()..];
            }
            None => {
                out.push(c);
                before = Some(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// Each line `from` gives until it ends: at most MAX_LINE bytes of it (the rest of a longer line is skipped), what is not UTF-8
/// read as well as it can be.
pub fn each_line(from: impl Read, mut f: impl FnMut(String)) {
    let mut r = std::io::BufReader::new(from);
    let mut line = Vec::new();
    fn keep(line: &mut Vec<u8>, more: &[u8]) {
        line.extend_from_slice(&more[..more.len().min(MAX_LINE.saturating_sub(line.len()))]);
    }
    loop {
        let (ended, used) = match r.fill_buf() {
            Ok([]) => break,
            Ok(buf) => match buf.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    keep(&mut line, &buf[..i]);
                    (true, i + 1)
                }
                None => {
                    keep(&mut line, buf);
                    (false, buf.len())
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        r.consume(used);
        if ended {
            f(String::from_utf8_lossy(&line).into_owned());
            line.clear();
        }
    }
    if !line.is_empty() {
        f(String::from_utf8_lossy(&line).into_owned());
    }
}

/// A Rust panic's message and where it happened, out of a program's standard error: `thread 'main' panicked at FILE:L:C:` and
/// the message's lines after it (Rust 1.73 and later), or `thread 'main' panicked at 'MESSAGE', FILE:L:C` (before). The first
/// panic: a later one mostly follows from it. At most 400 characters.
pub fn panic_message(stderr: &[String]) -> Option<String> {
    let i = stderr.iter().position(|l| l.contains(" panicked at "))?;
    let at = stderr[i].split_once(" panicked at ").map(|(_, at)| at.trim_end())?;
    let (message, place) = match at.strip_prefix('\'') {
        Some(old) => match old.rsplit_once("', ") {
            Some((m, place)) => (m.to_string(), place),
            None => (old.trim_end_matches('\'').to_string(), ""),
        },
        None => {
            let lines: Vec<&str> = stderr[i + 1..]
                .iter()
                .map(|l| l.trim())
                .take_while(|l| !l.starts_with("note: ") && !l.starts_with("stack backtrace:") && !l.contains(" panicked at "))
                .filter(|l| !l.is_empty())
                .collect();
            (lines.join(" "), at.strip_suffix(':').unwrap_or(at))
        }
    };
    let said = if place.is_empty() { message } else { format!("{message} ({place})") };
    Some(if said.chars().count() > 400 { said.chars().take(399).chain(['…']).collect() } else { said })
}

/// A place the log can be saved in.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// What the button says: the drive's name (its folder's, which the system names after its label), or "Home folder".
    pub name: String,
    /// Its folder; None for a drive that is not open (mounted) yet.
    pub dir: Option<PathBuf>,
    pub removable: bool,
    /// A drive's device ("/dev/sdc1"), and its size where lsblk was asked.
    pub device: String,
    pub size: u64,
}

/// mountinfo writes a space, tab, newline and backslash in a path as \040, \011, \012 and \134.
fn unescape(path: &str) -> String {
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let octal = b.get(i + 1..i + 4).filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)));
        match octal.and_then(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 8).ok()) {
            Some(c) => {
                out.push(c);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where the log can be saved: the removable drives mounted for writing, as /proc/self/mountinfo's text lists them
/// (`removable` says whether a block device, by its MAJOR:MINOR, is one), then the home folder.
pub fn places(mountinfo: &str, removable: &dyn Fn(&str) -> bool, home: Option<PathBuf>) -> Vec<Place> {
    let mut out: Vec<Place> = vec![];
    for l in mountinfo.lines() {
        let f: Vec<&str> = l.split(' ').collect();
        let Some(dash) = f.iter().position(|x| *x == "-") else { continue };
        let (Some(dev), Some(dir), Some(options), Some(source)) = (f.get(2), f.get(4), f.get(5), f.get(dash + 2)) else { continue };
        if !source.starts_with("/dev/") || !options.split(',').any(|o| o == "rw") || !removable(dev) {
            continue;
        }
        let dir = PathBuf::from(unescape(dir));
        if out.iter().any(|p| p.dir.as_ref() == Some(&dir)) {
            continue;
        }
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string());
        out.push(Place { name, dir: Some(dir), removable: true, device: unescape(source), size: 0 });
    }
    out.extend(home.map(|dir| Place { name: "Home folder".into(), dir: Some(dir), removable: false, device: String::new(), size: 0 }));
    out
}

/// Whether the block device MAJOR:MINOR is on a removable drive: on USB, or a disk (or a partition of one) the kernel calls
/// removable (an SD card's reader).
pub fn removable_block(dev: &str) -> bool {
    let Ok(p) = std::fs::canonicalize(format!("/sys/dev/block/{dev}")) else { return false };
    let flag = |d: &Path| std::fs::read_to_string(d.join("removable")).is_ok_and(|r| r.trim() == "1");
    p.to_string_lossy().contains("/usb") || flag(&p) || p.parent().is_some_and(flag)
}

/// The places on this computer now.
pub fn places_here() -> Vec<Place> {
    places(
        &std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default(),
        &removable_block,
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

/// The removable drives in lsblk's JSON that are plugged in and not open: what every system can write (FAT, exFAT, NTFS), and not
/// an EFI partition. Nothing is offered of the disks that are installed onto (`but`), of the medium the system started from (it has
/// an ISO's file system, also where it runs from memory), and of a disk with a partition open somewhere else than where drives are
/// opened for the person.
pub fn drives(lsblk: &str, removable: &dyn Fn(&str) -> bool, but: &[String]) -> Vec<Place> {
    use serde_json::Value;
    fn all<'a>(x: &'a Value, out: &mut Vec<&'a Value>) {
        out.push(x);
        x["children"].as_array().into_iter().flatten().for_each(|c| all(c, out));
    }
    let text = |x: &'_ Value| x.as_str().unwrap_or_default().to_string();
    let open_at =
        |x: &Value| -> Vec<String> { x["mountpoints"].as_array().into_iter().flatten().map(text).filter(|m| !m.is_empty()).collect() };
    let v: Value = serde_json::from_str(lsblk).unwrap_or_default();
    let mut out = vec![];
    for disk in v["blockdevices"].as_array().into_iter().flatten() {
        let mut on_it = vec![];
        all(disk, &mut on_it);
        let elsewhere = |m: &String| !m.starts_with("/run/media/") && !m.starts_with("/media/");
        if but.iter().any(|path| disk["path"] == path.as_str())
            || on_it.iter().any(|x| x["fstype"] == "iso9660" || open_at(x).iter().any(elsewhere))
        {
            continue;
        }
        for x in on_it {
            let fs = matches!(x["fstype"].as_str(), Some("vfat" | "exfat" | "ntfs"));
            let efi = x["parttype"].as_str().is_some_and(install_system::disks::is_esp);
            let ro = x["ro"].as_bool().unwrap_or(false);
            if !fs || efi || ro || !open_at(x).is_empty() || x["children"].is_array() || !removable(&text(&x["maj:min"])) {
                continue;
            }
            let label = text(&x["label"]);
            let name = if label.trim().is_empty() { "Drive".into() } else { label.trim().to_string() };
            out.push(Place { name, dir: None, removable: true, device: text(&x["path"]), size: x["size"].as_u64().unwrap_or(0) });
        }
    }
    out
}

/// The drives of this computer that are not open now (lsblk needs no root).
pub fn drives_here(but: &[String]) -> Vec<Place> {
    let out = Command::new("lsblk")
        .args(["-J", "-b", "-o", "PATH,MAJ:MIN,FSTYPE,LABEL,PARTTYPE,SIZE,RO,MOUNTPOINTS"])
        .stdin(Stdio::null())
        .output();
    out.map(|o| drives(&String::from_utf8_lossy(&o.stdout), &removable_block, but)).unwrap_or_default()
}

/// udisks2 as the live user: `verb` is mount or unmount. What it said, or why not.
pub fn udisks(verb: &str, device: &str) -> Result<String, String> {
    let out = Command::new("udisksctl")
        .args([verb, "--no-user-interaction", "-b", device])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("udisksctl: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    Err(said.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("udisksctl didn't give a reason").to_string())
}

/// A log that was saved: the file, and whether its drive was opened for it and is closed again.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub path: PathBuf,
    pub closed: bool,
}

/// The log onto a drive that was not open: opened, saved, closed again. When somebody opened it meanwhile (`open_at` finds it) it
/// stays open.
pub fn save_on_drive(
    device: &str,
    text: &str,
    udisks: &dyn Fn(&str, &str) -> Result<String, String>,
    open_at: &dyn Fn(&str) -> Option<PathBuf>,
) -> Result<Saved, String> {
    let (dir, ours) = match udisks("mount", device) {
        Ok(said) => (folder(&said).ok_or_else(|| format!("couldn't find the drive's folder: {}", said.trim()))?, true),
        Err(why) => (open_at(device).ok_or(why)?, false),
    };
    let saved = save(&dir, text).map_err(|e| e.to_string());
    let closed = ours && udisks("unmount", device).is_ok();
    saved.map(|path| Saved { path, closed })
}

/// The folder in "Mounted /dev/sda1 at /run/media/me/STICK", which an older udisksctl ends with a full stop.
fn folder(said: &str) -> Option<PathBuf> {
    let (_, at) = said.trim_end_matches('\n').strip_prefix("Mounted ")?.split_once(" at ")?;
    Some(at.strip_suffix('.').filter(|_| !Path::new(at).is_dir()).unwrap_or(at).into())
}

/// The log into `dir` as installer.log (installer-2.log and so on when there is one: none is overwritten and no link is
/// followed), written through to the drive so it can be taken out at once. Its path.
pub fn save(dir: &Path, text: &str) -> std::io::Result<PathBuf> {
    for n in 1..100 {
        let path = dir.join(if n == 1 { "installer.log".to_string() } else { format!("installer-{n}.log") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(text.as_bytes())?;
                f.sync_all()?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "installer.log through installer-99.log already exist"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    /// A panic's message and place, as Rust writes it now and as it did before 1.73; the first of two; none without a panic.
    #[test]
    fn a_panic_is_read_from_standard_error() {
        let now = "INFO something\nthread 'main' panicked at src/install.rs:120:9:\nindex out of bounds: the len is 0 but the index is 0\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n";
        assert_eq!(
            panic_message(&lines(now)).as_deref(),
            Some("index out of bounds: the len is 0 but the index is 0 (src/install.rs:120:9)")
        );
        let with_id = "thread 'main' (4242) panicked at src/plan.rs:3:1:\nfirst line\nsecond line\n\nthread 'main' (4242) panicked at src/x.rs:1:1:\nlater\n";
        assert_eq!(panic_message(&lines(with_id)).as_deref(), Some("first line second line (src/plan.rs:3:1)"));
        let before = "thread '<unnamed>' panicked at 'called `Option::unwrap()` on a `None` value', src/sys.rs:44:10\n";
        assert_eq!(panic_message(&lines(before)).as_deref(), Some("called `Option::unwrap()` on a `None` value (src/sys.rs:44:10)"));
        assert_eq!(panic_message(&lines("Error executing command as another user: Not authorized\n")), None);
        let long = format!("thread 'main' panicked at a.rs:1:1:\n{}\n", "x".repeat(1000));
        assert_eq!(panic_message(&lines(&long)).unwrap().chars().count(), 400);
    }

    /// Lines over MAX_LINE are cut, bytes that are not UTF-8 read anyway, a last line without a line break kept; the log keeps
    /// its newest MAX_BYTES and says how many lines went.
    #[test]
    fn the_log_is_bounded() {
        let mut got = vec![];
        let input = [b"short\n".to_vec(), vec![b'a'; MAX_LINE * 3], b"\nnot \xff utf-8\nlast".to_vec()].concat();
        each_line(&input[..], |l| got.push(l));
        assert_eq!(got.len(), 4);
        assert_eq!(got[0], "short");
        assert_eq!(got[1].len(), MAX_LINE);
        assert_eq!(got[2], "not \u{fffd} utf-8");
        assert_eq!(got[3], "last");
        let mut log = Log::default();
        for n in 0..(MAX_BYTES / 100 + 50) {
            log.push(format!("{n:099}"));
        }
        let text = log.text();
        assert!(text.len() <= MAX_BYTES + 100, "{}", text.len());
        assert!(text.starts_with("(50 earlier lines left out)\n"), "{}", &text[..60]);
        assert!(text.ends_with(&format!("{:099}\n", MAX_BYTES / 100 + 49)));
    }

    /// A password is taken out of the log wherever it stands, as JSON writes it too; a short one only where it is not a part of
    /// a word.
    #[test]
    fn a_password_is_not_in_the_text() {
        let known = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        let text = "plan {\"password\":\"horse \\\"battery\\\" staple\"}\nxhorse \"battery\" staplex\n";
        assert_eq!(without(text, &known(&["horse \"battery\" staple"])), "plan {\"password\":\"(password)\"}\nx(password)x\n");
        assert_eq!(
            without("disk: password=is, this disk is it\n", &known(&["is"])),
            "disk: password=(password), this disk (password) it\n"
        );
        assert_eq!(without("sample-pass-phrase sample-pass\n", &known(&["sample-pass", "sample-pass-phrase"])), "(password) (password)\n");
        assert_eq!(without("ключ-от-замка é\n", &known(&["ключ-от-замка", ""])), "(password) é\n");
        assert_eq!(without("nothing\n", &[]), "nothing\n");
    }

    /// Removable drives mounted for writing come first, by their folder's name; the medium the system started from (read-only),
    /// a disk inside the computer and what is not a block device are not offered; the home folder comes last.
    #[test]
    fn places_to_save_the_log() {
        let mountinfo = "\
22 1 0:21 / / rw,relatime - overlay airootfs rw,lowerdir=/run/archiso/airootfs
30 22 7:0 / /run/archiso/bootmnt ro,relatime - iso9660 /dev/sdb1 ro
31 22 259:2 / /mnt/data rw,relatime - ext4 /dev/nvme0n1p2 rw
40 22 8:33 / /run/media/live/MY\\040STICK rw,nosuid,nodev,relatime - vfat /dev/sdc1 rw,fmask=0022
41 22 8:49 / /run/media/live/OLD ro,nosuid,nodev,relatime - vfat /dev/sdd1 ro
42 22 179:1 / /run/media/live/CARD rw,nosuid - exfat /dev/mmcblk0p1 rw
";
        let removable = |dev: &str| ["7:0", "8:33", "8:49", "179:1"].contains(&dev);
        let found = places(mountinfo, &removable, Some("/home/live".into()));
        let names: Vec<(&str, &Path, bool)> = found.iter().map(|p| (p.name.as_str(), p.dir.as_deref().unwrap(), p.removable)).collect();
        assert_eq!(
            names,
            [
                ("MY STICK", Path::new("/run/media/live/MY STICK"), true),
                ("CARD", Path::new("/run/media/live/CARD"), true),
                ("Home folder", Path::new("/home/live"), false),
            ]
        );
        assert_eq!(found.iter().map(|p| p.device.as_str()).collect::<Vec<_>>(), ["/dev/sdc1", "/dev/mmcblk0p1", ""]);
        assert_eq!(places("", &removable, None), []);
    }

    /// Of all that lsblk lists only a stick and a card nobody has opened are offered: not the disk inside the computer, the medium
    /// (open, or running from memory), an open drive, an EFI partition, a Linux file system, a read-only card, or the disk that is
    /// installed onto.
    #[test]
    fn drives_that_are_not_open_are_offered() {
        let part = |path: &str, fs: &str, label: &str, more: &str| {
            format!(
                r#"{{"path":"/dev/{path}","maj:min":"{path}","fstype":"{fs}","label":{label},"size":32000000000,"ro":false,"mountpoints":[null]{more}}}"#
            )
        };
        let disk = |path: &str, parts: &[String]| {
            format!(r#"{{"path":"/dev/{path}","maj:min":"{path}","fstype":null,"mountpoints":[null],"children":[{}]}}"#, parts.join(","))
        };
        let iso = r#","mountpoints":["/run/archiso/bootmnt"]"#;
        let esp = r#","parttype":"C12A7328-F81F-11D2-BA4B-00A0C93EC93B""#;
        let list = [
            disk("nvme0n1", &[part("nvme0n1p1", "ntfs", r#""Games""#, "")]),
            disk("sda", &[part("sda1", "exfat", r#""Ventoy""#, iso), part("sda2", "vfat", r#""VTOYEFI""#, "")]),
            disk("sdb", &[part("sdb1", "iso9660", "null", ""), part("sdb2", "vfat", r#""ARCHISO_EFI""#, "")]),
            disk("sdc", &[part("sdc1", "vfat", r#""MY STICK""#, ""), part("sdc2", "ext4", "null", ""), part("sdc3", "vfat", "null", esp)]),
            disk(
                "sdd",
                &[part("sdd1", "vfat", r#""OPEN""#, r#","mountpoints":["/run/media/live/OPEN"]"#), part("sdd2", "ntfs", "null", "")],
            ),
            part("sde", "exfat", r#""CARD""#, r#","ro":true"#),
            disk("sdf", &[part("sdf1", "vfat", r#""BOOT""#, "")]),
            part("sdg", "vfat", r#""WHOLE""#, ""),
        ];
        let list = format!(r#"{{"blockdevices":[{}]}}"#, list.join(","));
        let found = drives(&list, &|dev| dev.starts_with("sd"), &["/dev/sdf".to_string()]);
        let names: Vec<(&str, &str)> = found.iter().map(|p| (p.name.as_str(), p.device.as_str())).collect();
        assert_eq!(names, [("MY STICK", "/dev/sdc1"), ("Drive", "/dev/sdd2"), ("WHOLE", "/dev/sdg")]);
        assert!(found.iter().all(|p| p.dir.is_none() && p.removable && p.size == 32_000_000_000));
        assert_eq!(drives("", &|_| true, &[]), []);
        assert_eq!(drives("not JSON", &|_| true, &[]), []);
    }

    /// A drive that was not open is opened, written to and closed again; one somebody opened meanwhile stays open; one that cannot
    /// be opened says why; one that cannot be written to is closed all the same.
    #[test]
    fn a_drive_is_opened_for_the_log_and_closed_again() {
        let dir = std::env::temp_dir().join(format!("yggdrasil-installer-drive-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let asked = std::cell::RefCell::new(vec![]);
        let to = |at: Result<PathBuf, &str>| {
            let at = at.map_err(str::to_string);
            let asked = &asked;
            move |verb: &str, device: &str| {
                asked.borrow_mut().push(format!("{verb} {device}"));
                at.clone().map(|at| format!("Mounted {device} at {}\n", at.display()))
            }
        };
        let nowhere = |_: &str| None;
        let path = dir.join("installer.log");
        assert_eq!(save_on_drive("/dev/sdc1", "text\n", &to(Ok(dir.clone())), &nowhere), Ok(Saved { path: path.clone(), closed: true }));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "text\n");
        assert_eq!(asked.take(), ["mount /dev/sdc1", "unmount /dev/sdc1"]);
        let there = |_: &str| Some(dir.clone());
        let second = save_on_drive("/dev/sdc1", "text\n", &to(Err("already mounted")), &there);
        assert_eq!(second, Ok(Saved { path: dir.join("installer-2.log"), closed: false }));
        assert_eq!(asked.take(), ["mount /dev/sdc1"]);
        assert_eq!(save_on_drive("/dev/sdc1", "", &to(Err("no medium")), &nowhere), Err("no medium".into()));
        asked.take();
        assert!(save_on_drive("/dev/sdc1", "", &to(Ok(dir.join("gone"))), &nowhere).is_err());
        assert_eq!(asked.take(), ["mount /dev/sdc1", "unmount /dev/sdc1"]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(folder("Mounted /dev/sda1 at /run/media/me/A.B.\n"), Some("/run/media/me/A.B".into()), "an older udisksctl");
        assert_eq!(folder("something else"), None);
    }
}
