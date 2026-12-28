//! The Setup log: pacman's log (/var/log/pacman.log, readable by everyone), read from its end a page at a time.
//!
//!     [2026-11-30T10:15:22-0700] [PACMAN] Running 'pacman -Syu'
//!     [2026-11-30T10:15:40-0700] [ALPM] upgraded example (1.0-1 -> 1.1-1)
//!     [2026-11-30T10:15:41-0700] [ALPM-SCRIPTLET] a line an install script printed
//!     [2026-11-30T10:15:41-0700] [ALPM] warning: /etc/example.conf installed as /etc/example.conf.pacnew
//!
//! Older logs have `[2019-01-01 10:00]` times (local time, no offset).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use jiff::tz::TimeZone;

use crate::entry::{clean, Entry, Level};

pub const PATH: &str = "/var/log/pacman.log";

/// One line of the log as an entry; None for a line that is not one (a blank line, a line without a time).
pub fn parse_line(line: &str, tz: &TimeZone) -> Option<Entry> {
    let line = line.trim_end();
    let rest = line.strip_prefix('[')?;
    let (time, rest) = rest.split_once("] ")?;
    let time_us = parse_time(time, tz)?;
    let (tag, msg) = match rest.strip_prefix('[').and_then(|r| r.split_once("] ")) {
        Some((tag, msg)) => (tag, msg),
        None => ("", rest),
    };
    let lower = msg.trim_start().to_lowercase();
    let level = if lower.starts_with("error:") || lower.starts_with("==> error") {
        Level::Error
    } else if lower.starts_with("warning:") || lower.starts_with("==> warning") {
        Level::Warning
    } else if tag == "ALPM-SCRIPTLET" {
        Level::Verbose
    } else {
        Level::Information
    };
    let source = match tag {
        "PACMAN" => "pacman",
        "ALPM" => "libalpm",
        "ALPM-SCRIPTLET" => "install script",
        "" => "pacman",
        other => other,
    }
    .to_string();
    let message = clean(msg);
    let fields = vec![("FILE".to_string(), PATH.to_string()), ("TAG".to_string(), clean(tag)), ("LINE".to_string(), clean(line))];
    Some(Entry { time_us, level, source, message, cursor: String::new(), fields })
}

fn parse_time(t: &str, tz: &TimeZone) -> Option<i64> {
    if let Ok(z) = jiff::fmt::strtime::parse("%Y-%m-%dT%H:%M:%S%z", t).and_then(|b| b.to_timestamp()) {
        return Some(z.as_microsecond());
    }
    // the old format: local time to the minute
    let dt = jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M", t).ok()?;
    Some(dt.to_zoned(tz.clone()).ok()?.timestamp().as_microsecond())
}

/// Finds when the last update began, in lines from the newest on: a transaction that was completed and changed the version of
/// something.
#[derive(Default)]
pub struct LastUpdate {
    completed: bool,
    changed: bool,
}

impl LastUpdate {
    /// Its time, once its first line is reached.
    pub fn line(&mut self, e: &Entry) -> Option<i64> {
        if e.source != "libalpm" {
            return None;
        }
        match e.message.as_str() {
            "transaction completed" => *self = LastUpdate { completed: true, changed: false },
            "transaction started" if self.completed && self.changed => return Some(e.time_us),
            "transaction started" => *self = LastUpdate::default(),
            m => self.changed |= m.starts_with("upgraded ") || m.starts_with("downgraded "),
        }
        None
    }
}

/// When the last update began, if it was after `since_us`.
pub fn last_update(path: &Path, since_us: i64, tz: &TimeZone) -> Option<i64> {
    let (mut before, mut last) = (None, LastUpdate::default());
    loop {
        let (lines, start) = read_tail(path, before, 2_000).ok()?;
        for e in lines.iter().filter_map(|l| parse_line(l, tz)) {
            if e.time_us < since_us {
                return None;
            }
            if let Some(t) = last.line(&e) {
                return Some(t);
            }
        }
        if start == 0 {
            return None;
        }
        before = Some(start);
    }
}

/// The bytes read at a time from the end; doubled until a page of lines is in.
const CHUNK: u64 = 128 * 1024;

/// Up to `max` whole lines that end before byte `before` (the file's end when None), newest first, and where the first of
/// them starts (the next page ends there; 0 when the file's start was reached).
pub fn read_tail(path: &Path, before: Option<u64>, max: usize) -> std::io::Result<(Vec<String>, u64)> {
    let mut f = std::fs::File::open(path)?;
    let end = before.unwrap_or(f.metadata()?.len()).min(f.metadata()?.len());
    let mut want = CHUNK;
    loop {
        let start = end.saturating_sub(want);
        f.seek(SeekFrom::Start(start))?;
        let mut buf = vec![0u8; (end - start) as usize];
        f.read_exact(&mut buf)?;
        // a line cut by the chunk's start is not whole: it waits for the next page (unless the file starts here)
        let skip = if start == 0 { 0 } else { buf.iter().position(|&b| b == b'\n').map(|i| i + 1).unwrap_or(buf.len()) };
        let mut lines: Vec<&[u8]> = buf[skip..].split(|&b| b == b'\n').collect();
        if lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        if lines.len() >= max || start == 0 {
            let take = lines.len().min(max);
            let first = lines.len() - take;
            // where the first line taken starts, in the file (counted in bytes: a line that is not UTF-8 is still one line)
            let offset = start + skip as u64 + lines[..first].iter().map(|l| l.len() as u64 + 1).sum::<u64>();
            let page: Vec<String> =
                lines[first..].iter().rev().map(|l| String::from_utf8_lossy(l).trim_end_matches('\r').to_string()).collect();
            return Ok((page, if first == 0 && start == 0 { 0 } else { offset }));
        }
        want *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_become_entries_with_levels() {
        let tz = TimeZone::UTC;
        let e = parse_line("[2026-11-30T10:15:40-0700] [ALPM] upgraded example (1.0-1 -> 1.1-1)", &tz).unwrap();
        assert_eq!(e.level, Level::Information);
        assert_eq!(e.source, "libalpm");
        assert_eq!(e.message, "upgraded example (1.0-1 -> 1.1-1)");
        assert_eq!(crate::entry::time_text(e.time_us, &tz), "2026-11-30 17:15:40");
        let w = parse_line("[2026-11-30T10:15:41-0700] [ALPM] warning: /etc/example.conf installed as /etc/example.conf.pacnew", &tz);
        assert_eq!(w.unwrap().level, Level::Warning);
        let e = parse_line("[2026-11-30T10:15:41-0700] [ALPM] error: could not open file /var/lib/example: Permission denied", &tz);
        assert_eq!(e.unwrap().level, Level::Error);
        let s = parse_line("[2026-11-30T10:15:41-0700] [ALPM-SCRIPTLET] ==> Rebuilding the example index", &tz).unwrap();
        assert_eq!((s.level, s.source.as_str()), (Level::Verbose, "install script"));
        let p = parse_line("[2026-11-30T10:15:22-0700] [PACMAN] Running 'pacman -Syu'", &tz).unwrap();
        assert_eq!(p.source, "pacman");
        assert_eq!(p.field("TAG"), Some("PACMAN"));
        let old = parse_line("[2019-01-01 10:00] upgraded example (1.0-1 -> 1.1-1)", &tz).unwrap();
        assert_eq!(crate::entry::time_text(old.time_us, &tz), "2019-01-01 10:00:00");
        assert!(parse_line("", &tz).is_none() && parse_line("no time here", &tz).is_none());
    }

    #[test]
    fn the_log_is_read_from_its_end_a_page_at_a_time() {
        let dir = std::env::temp_dir().join(format!("ygg-events-pacman-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pacman.log");
        let lines: Vec<String> = (0..1000).map(|i| format!("[2026-11-30T10:00:00-0700] [ALPM] line {i}")).collect();
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let (page, at) = read_tail(&path, None, 300).unwrap();
        assert_eq!(page.len(), 300);
        assert_eq!(page[0], lines[999], "newest first");
        assert_eq!(page[299], lines[700]);
        let (page2, at2) = read_tail(&path, Some(at), 300).unwrap();
        assert_eq!(page2[0], lines[699], "the next page goes on where the first stopped");
        let (page3, at3) = read_tail(&path, Some(at2), 1000).unwrap();
        assert_eq!(page3.len(), 400);
        assert_eq!(page3[399], lines[0]);
        assert_eq!(at3, 0, "the start of the file");
        // a big file: more than one chunk for a page
        let long: Vec<String> = (0..3000).map(|i| format!("[2026-11-30T10:00:00-0700] [ALPM] {i} {}", "x".repeat(100))).collect();
        std::fs::write(&path, long.join("\n") + "\n").unwrap();
        let (page, _) = read_tail(&path, None, 2000).unwrap();
        assert_eq!(page.len(), 2000);
        assert_eq!(page[1999], long[1000]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_last_update_is_the_last_that_changed_a_version() {
        let line = |at: u32, text: &str| format!("[2026-11-{at:02}T10:00:00+0000] [ALPM] {text}\n");
        let transaction = |at: u32, what: &[&str], end: &str| -> String {
            [&["transaction started"][..], what, &[end]].concat().iter().map(|t| line(at, t)).collect()
        };
        let update = transaction(10, &["upgraded example (1-1 -> 2-1)", "installed example-libs (1-1)"], "transaction completed");
        let first = transaction(3, &["upgraded example (0-1 -> 1-1)"], "transaction completed");
        let later = [
            transaction(11, &["installed example-tool (1-1)"], "transaction completed"),
            transaction(12, &["upgraded example (2-1 -> 3-1)"], "transaction failed"),
            transaction(13, &["removed example-tool (1-1)"], "transaction completed"),
            line(14, "running 'example.hook'...").repeat(5_000),
        ]
        .concat();
        let file = std::env::temp_dir().join(format!("events-last-update-{}", std::process::id()));
        std::fs::write(&file, first + &update + &later).unwrap();
        let at = |day: u32| parse_line(line(day, "").trim_end(), &TimeZone::UTC).unwrap().time_us;
        assert_eq!(last_update(&file, at(1), &TimeZone::UTC), Some(at(10)));
        assert_eq!(last_update(&file, at(11), &TimeZone::UTC), None, "that was before the days looked at");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(last_update(&file, 0, &TimeZone::UTC), None, "no log");
    }
}
