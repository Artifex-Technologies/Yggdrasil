//! What the install program said, kept for the person (YGG-264): every line it wrote on standard output and standard error and
//! the window's own lines about it, across tries and bounded in memory; a panic's message out of its standard error; and the
//! failure and Done pages' "Save the log": where it can go (mounted removable drives first, then the home folder) and the
//! saving.

use std::collections::VecDeque;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};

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
    pub dir: PathBuf,
    pub removable: bool,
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
        if out.iter().any(|p| p.dir == dir) {
            continue;
        }
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string());
        out.push(Place { name, dir, removable: true });
    }
    out.extend(home.map(|dir| Place { name: "Home folder".into(), dir, removable: false }));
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
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "installer.log to installer-99.log are all there"))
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
        let names: Vec<(&str, &Path, bool)> = found.iter().map(|p| (p.name.as_str(), p.dir.as_path(), p.removable)).collect();
        assert_eq!(
            names,
            [
                ("MY STICK", Path::new("/run/media/live/MY STICK"), true),
                ("CARD", Path::new("/run/media/live/CARD"), true),
                ("Home folder", Path::new("/home/live"), false),
            ]
        );
        assert_eq!(places("", &removable, None), []);
    }
}
