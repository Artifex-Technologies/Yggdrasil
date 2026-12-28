//! Problems: the errors, critical entries and crashes of the last 30 days, each once, with how often it came, when, and from which
//! program. Two entries are the same problem when the same program wrote the same first line, but for its numbers, addresses and
//! process IDs (`shape`); two crashes, when the same program ended by the same signal.
//!
//! The journal is read once from end to end and only what a problem needs is kept of it, so a flood of one error costs no memory.
//! Nothing of it is written down: a problem marked solved is its fingerprint and the time, in the state folder (`Solved`).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

use crate::entry::{Entry, Level};

pub const DAYS: usize = 30;

/// systemd-coredump's message ID: a program crashed.
pub const CRASH_ID: &str = "fc2e22bc6ee647b6b90729ab34a250b1";

/// At most this many different problems are kept: a program that makes up a new text for each entry does not fill the memory.
const MOST: usize = 5_000;

/// Letters of a first line that are looked at and shown.
const TITLE: usize = 300;

/// Marks kept in the file, the newest ones.
const MARKS: usize = 1_000;

/// Which problem an entry belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Of {
    /// The same for the same problem in every version (`Solved` writes it down).
    pub id: u128,
    /// The program: for a crash the one that crashed.
    pub source: String,
    pub title: String,
    pub crash: bool,
    /// The fields of which one has a value that all its entries have, where there are such: journalctl finds them by it.
    pub by: Vec<(&'static str, String)>,
}

impl Of {
    pub fn entry(e: &Entry) -> Of {
        if e.field("MESSAGE_ID") == Some(CRASH_ID) {
            let exe = e.field("COREDUMP_EXE").map(|p| p.trim_end_matches(" (deleted)").rsplit('/').next().unwrap_or(p));
            let source = exe.filter(|s| !s.is_empty()).or(e.field("COREDUMP_COMM")).unwrap_or("A program").to_string();
            let signal = e.field("COREDUMP_SIGNAL_NAME").unwrap_or("");
            let title = if signal.is_empty() { format!("{source} crashed") } else { format!("{source} crashed ({signal})") };
            let by = vec![("MESSAGE_ID", CRASH_ID.to_string())];
            return Of { id: fingerprint(&["crash", &source, signal]), source, title, crash: true, by };
        }
        let line = e.message.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("(no text)");
        let title: String = line.chars().take(TITLE).collect();
        let (source, by) = (e.source.clone(), finds(&e.source));
        Of { id: fingerprint(&["entry", &shape(&source), &shape(&title)]), source, title, crash: false, by }
    }
}

/// The fields that find a program's entries, whichever its name was taken from (entry.rs).
fn finds(source: &str) -> Vec<(&'static str, String)> {
    // a number in its name (`worker-12`) is another one the next time: every program's entries are looked through
    if shape(source) != source || source == "unknown" {
        return vec![];
    }
    let fields = ["SYSLOG_IDENTIFIER", "_COMM", "_SYSTEMD_UNIT", "_SYSTEMD_USER_UNIT"];
    fields.into_iter().chain((source == "kernel").then_some("_TRANSPORT")).map(|f| (f, source.to_string())).collect()
}

/// Whether an entry is about a problem at all: an error or worse. What a container writes is not looked at: Podman and Docker put down
/// all of its error output as errors, also what is none (a build's progress).
pub fn counts(e: &Entry) -> bool {
    e.level <= Level::Error && e.field("CONTAINER_NAME").is_none()
}

/// FNV-1a over the parts. Not std's hasher: that may be another one in the next Rust, and marks would be lost.
fn fingerprint(parts: &[&str]) -> u128 {
    let mut h: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for p in parts {
        for b in p.bytes().chain([0]) {
            h = (h ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
        }
    }
    h
}

/// A line with "#" for all that differs from one time to the next: numbers, times and versions, addresses in memory and on the
/// network, UUIDs, and the made-up names of temporary files.
pub fn shape(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if !c.is_alphanumeric() {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        if let Some(n) = address(rest) {
            hash_sign(&mut out);
            rest = &rest[n..];
            continue;
        }
        let end = rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        rest = after;
        if !word.contains(|c: char| c.is_ascii_digit()) {
            out.push_str(word);
        } else if word.starts_with("0x") || word.bytes().all(|b| b.is_ascii_hexdigit()) || is_made_up(word) {
            hash_sign(&mut out);
        } else {
            for (i, part) in word.split(|c: char| c.is_ascii_digit()).enumerate() {
                if i > 0 && !out.ends_with('#') {
                    hash_sign(&mut out);
                }
                out.push_str(part);
            }
        }
    }
    out
}

/// One "#", also for "1.2.3", "10:15:22" and "1,204": parts joined by a dot, a colon or a comma are one number.
fn hash_sign(out: &mut String) {
    let joined = out.ends_with(['.', ':', ',']) && out[..out.len() - 1].ends_with('#');
    if joined {
        out.pop();
    } else {
        out.push('#');
    }
}

/// How long the UUID, MAC or IPv6 address is that `s` begins with: hexadecimal parts of which some have no digit at all.
fn address(s: &str) -> Option<usize> {
    let end = s.find(|c: char| !(c.is_ascii_hexdigit() || c == ':' || c == '-')).unwrap_or(s.len());
    let run = s[..end].trim_end_matches([':', '-']);
    if s[run.len()..].starts_with(|c: char| c.is_alphanumeric()) || !run.contains(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let lengths = |by: char| run.split(by).map(str::len).collect::<Vec<_>>();
    let uuid = || lengths('-') == [8, 4, 4, 4, 12];
    let mac = || [':', '-'].iter().any(|&by| lengths(by) == [2; 6]);
    let ipv6 = || {
        let l = lengths(':');
        l.len() >= 3 && l.iter().all(|&n| n <= 4) && (l.len() == 8 || run.contains("::"))
    };
    (uuid() || mac() || ipv6()).then_some(run.len())
}

/// A name nobody typed (`tmp.a1b2C3d4`, `run-r5f0c…`): letters and digits that take turns again and again.
fn is_made_up(word: &str) -> bool {
    let digits: Vec<bool> = word.chars().map(|c| c.is_ascii_digit()).collect();
    digits.len() >= 8 && digits.windows(2).filter(|w| w[0] != w[1]).count() >= 4
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// Its newest entry's.
    pub of: Of,
    /// The most serious one it came with.
    pub level: Level,
    pub count: u64,
    pub first_us: i64,
    pub last_us: i64,
    /// How often on each day, today last.
    pub days: [u32; DAYS],
}

/// What was found in the journal.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub problems: Vec<Problem>,
    pub entries: u64,
    /// Entries of problems past the `MOST` that are kept.
    pub left_out: u64,
    /// When the last update began, when that can be compared: it was in these days, and the journal goes back past it.
    pub update_us: Option<i64>,
    pub note: Option<String>,
}

/// The days that are looked at: where each begins in the computer's time zone, and where today ends.
pub struct Days([i64; DAYS + 1]);

impl Days {
    pub fn until(now_us: i64, tz: &TimeZone) -> Days {
        let today = Timestamp::from_microsecond(now_us).unwrap_or_default().to_zoned(tz.clone()).date();
        let starts = |back: usize| {
            let day = today.checked_sub((back as i64).days()).and_then(|d| d.tomorrow());
            day.and_then(|d| d.to_zoned(tz.clone())).map_or(now_us, |z| z.timestamp().as_microsecond())
        };
        Days(std::array::from_fn(|i| starts(DAYS - i)))
    }

    pub fn first_us(&self) -> i64 {
        self.0[0]
    }

    fn day(&self, time_us: i64) -> usize {
        self.0.partition_point(|&s| s <= time_us).saturating_sub(1).min(DAYS - 1)
    }
}

/// Puts entries together as they are read.
pub struct Sorter {
    days: Days,
    at: HashMap<u128, usize>,
    found: Found,
}

impl Sorter {
    pub fn new(days: Days) -> Sorter {
        Sorter { days, at: HashMap::new(), found: Found::default() }
    }

    pub fn add(&mut self, e: &Entry) {
        if !counts(e) || e.time_us < self.days.first_us() {
            return;
        }
        let of = Of::entry(e);
        let f = &mut self.found;
        f.entries += 1;
        let i = match self.at.get(&of.id) {
            Some(&i) => i,
            None if f.problems.len() >= MOST => {
                f.left_out += 1;
                return;
            }
            None => {
                self.at.insert(of.id, f.problems.len());
                let (first_us, last_us) = (e.time_us, e.time_us);
                f.problems.push(Problem { of: of.clone(), level: e.level, count: 0, first_us, last_us, days: [0; DAYS] });
                f.problems.len() - 1
            }
        };
        let p = &mut f.problems[i];
        p.count += 1;
        p.level = p.level.min(e.level);
        p.first_us = p.first_us.min(e.time_us);
        if e.time_us >= p.last_us {
            (p.last_us, p.of) = (e.time_us, of);
        }
        let day = &mut p.days[self.days.day(e.time_us)];
        *day = day.saturating_add(1);
    }

    /// `update_us`: when the last update began; `oldest_us`: the journal's oldest entry. A journal that begins after the update
    /// cannot tell what is new since.
    pub fn finish(self, update_us: Option<i64>, oldest_us: Option<i64>, note: Option<String>) -> Found {
        let comparable = |u: &i64| *u >= self.days.first_us() && oldest_us.is_some_and(|o| o < *u);
        Found { update_us: update_us.filter(comparable), note, ..self.found }
    }
}

/// How a problem stands, the ones to look at first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Standing {
    /// It was marked solved and came again.
    CameBack,
    /// It was not there before the last update.
    New,
    Open,
    Solved,
}

impl Standing {
    /// The word on its mark; an open one has none.
    pub fn name(self) -> &'static str {
        match self {
            Standing::CameBack => "Came back",
            Standing::New => "New",
            Standing::Open => "",
            Standing::Solved => "Solved",
        }
    }
}

impl Found {
    pub fn get(&self, id: u128) -> Option<&Problem> {
        self.problems.iter().find(|p| p.of.id == id)
    }

    pub fn standing(&self, p: &Problem, solved: &Solved) -> Standing {
        match solved.0.get(&p.of.id) {
            Some(&t) if p.last_us > t => Standing::CameBack,
            Some(_) => Standing::Solved,
            None if self.update_us.is_some_and(|u| p.first_us >= u) => Standing::New,
            None => Standing::Open,
        }
    }

    /// The problems `needle` (lower case) finds, in the order of the page: what came back, what is new, the others and the solved
    /// ones, each the latest first.
    pub fn listed(&self, solved: &Solved, with_solved: bool, needle: &str) -> Vec<(Standing, &Problem)> {
        let finds =
            |p: &Problem| needle.is_empty() || p.of.title.to_lowercase().contains(needle) || p.of.source.to_lowercase().contains(needle);
        let mut v: Vec<_> = self.problems.iter().filter(|p| finds(p)).map(|p| (self.standing(p, solved), p)).collect();
        v.retain(|(s, _)| with_solved || *s != Standing::Solved);
        v.sort_by_key(|(s, p)| (*s, std::cmp::Reverse(p.last_us)));
        v
    }
}

/// The problems marked solved and when: a fingerprint and a time each, none of the journal's text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solved(BTreeMap<u128, i64>);

impl Solved {
    pub fn path() -> PathBuf {
        yggdrasil_conf::dirs::state().join("events-solved")
    }

    pub fn load(path: &Path) -> Solved {
        Solved::parse(&yggdrasil_conf::conffile::text(path))
    }

    fn parse(text: &str) -> Solved {
        let line = |l: &str| {
            let (id, t) = l.split_once(' ')?;
            Some((u128::from_str_radix(id, 16).ok()?, t.trim().parse().ok()?))
        };
        Solved(text.lines().filter_map(line).collect())
    }

    fn text(&self) -> String {
        let mut v: Vec<_> = self.0.iter().collect();
        v.sort_by_key(|(_, t)| std::cmp::Reverse(**t));
        v.iter().take(MARKS).map(|(id, t)| format!("{id:032x} {t}\n")).collect()
    }

    /// Marks a problem solved at `when`, or takes the mark away.
    pub fn mark(&mut self, id: u128, when: Option<i64>) {
        match when {
            Some(t) => _ = self.0.insert(id, t),
            None => _ = self.0.remove(&id),
        }
    }

    /// `mark`, in the file as well (as it is now: another window may have written it).
    pub fn mark_in(&mut self, path: &Path, id: u128, when: Option<i64>) -> std::io::Result<()> {
        yggdrasil_conf::conffile::change(path, |old| {
            let mut now = Solved::parse(&String::from_utf8_lossy(old));
            now.mark(id, when);
            now.text().into_bytes()
        })?;
        self.mark(id, when);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::parse_journal_line;

    const DAY: i64 = 86_400 * 1_000_000;
    /// 2026-11-30 00:53:20 UTC.
    const NOW: i64 = 1_796_000_000_000_000;

    fn entry(time_us: i64, priority: u8, program: &str, message: &str) -> Entry {
        let fields = [("__REALTIME_TIMESTAMP", time_us.to_string()), ("PRIORITY", priority.to_string())];
        let v = fields.into_iter().chain([("SYSLOG_IDENTIFIER", program.into()), ("MESSAGE", message.into())]);
        let v: serde_json::Map<_, _> = v.map(|(k, v)| (k.to_string(), v.into())).collect();
        parse_journal_line(&serde_json::Value::Object(v).to_string()).unwrap()
    }

    fn crash(time_us: i64, exe: &str, signal: &str, pid: u32) -> Entry {
        let line = format!(
            r#"{{"__REALTIME_TIMESTAMP":"{time_us}","PRIORITY":"2","SYSLOG_IDENTIFIER":"systemd-coredump","MESSAGE_ID":"{CRASH_ID}","COREDUMP_EXE":"{exe}","COREDUMP_SIGNAL_NAME":"{signal}","MESSAGE":"Process {pid} dumped core."}}"#
        );
        parse_journal_line(&line).unwrap()
    }

    fn sorted(entries: &[Entry]) -> Sorter {
        let mut s = Sorter::new(Days::until(NOW, &TimeZone::UTC));
        entries.iter().for_each(|e| s.add(e));
        s
    }

    #[test]
    fn what_differs_each_time_does_not_split_a_problem() {
        for same in [
            &["probe of 0000:01:00.0 failed with error -22", "probe of 0000:0a:00.0 failed with error -110"][..],
            &["read at 0x7ffc12ab failed", "read at 0xdeadbeef failed"],
            &["read at 00007f3a9c1b2d40 failed", "read at 00007fffffffe1c8 failed"],
            &["[1796030010.2345] no link", "[1796.1] no link"],
            &["2026-11-30T10:15:22 took 1.2 s", "2026-12-01T09:05:02 took 12 s"],
            &["10.0.0.7:443 refused", "192.0.2.250:50122 refused"],
            &["fe80::1 refused", "2001:db8:0:1:a:b:c:d refused", "2001:db8::ab:cd refused"],
            &["aa:bb:cc:dd:ee:f1 left", "0a:1b:2c:3d:4e:5f left"],
            &["disk 0a0b0c0d-abcd-4abc-8def-abcdefabcdef is gone", "disk 11111111-2222-4333-8444-555555555555 is gone"],
            &["cannot open /tmp/tmp.a1B2c3D4", "cannot open /tmp/tmp.x9Yz8w7V"],
            &["read 1,204 of 2,000,000 bytes", "read 7 of 12 bytes"],
            &["worker[812] of :1.234 died", "worker[9] of :1.7 died"],
        ] {
            let shapes: Vec<String> = same.iter().map(|l| shape(l)).collect();
            assert!(shapes.windows(2).all(|w| w[0] == w[1]), "{shapes:#?}");
        }
        for other in [
            ["cannot open /etc/a.conf", "cannot open /etc/b.conf"],
            ["added the face", "added the cafe"],
            ["core::fmt failed", "core::str failed"],
            ["timeout 5 s", "timeout 5 min"],
            ["Größe 5 falsch", "Größe 5 zu klein"],
        ] {
            assert_ne!(shape(other[0]), shape(other[1]));
        }
        assert_eq!(shape(""), "");
    }

    #[test]
    fn a_fingerprint_stays_the_same_in_every_version() {
        // (marks in the file are lost when this changes)
        assert_eq!(format!("{:032x}", fingerprint(&["entry", "exampled", "no answer in # s"])), "1b0ceb38d8d60ba2e2c12165cd364191");
        assert_ne!(fingerprint(&["ab", "c"]), fingerprint(&["a", "bc"]));
    }

    #[test]
    fn an_error_that_repeats_is_there_once() {
        let of = |n: i64| entry(NOW - n * DAY, 3, "exampled", &format!("no answer from 192.0.2.{n} in {n} s\nmore on it: {n}"));
        let mut all: Vec<Entry> = (0..30).map(of).collect();
        all.push(entry(NOW - 5, 2, "exampled", "no answer from 192.0.2.9 in 1 s"));
        all.push(entry(NOW - 5, 3, "other", "no answer from 192.0.2.9 in 1 s"));
        // no errors, and one from before these days
        all.push(entry(NOW - 5, 4, "exampled", "no answer from 192.0.2.9 in 1 s"));
        all.push(entry(NOW - 31 * DAY, 3, "exampled", "no answer from 192.0.2.9 in 1 s"));
        let f = sorted(&all).finish(None, None, None);
        assert_eq!((f.problems.len(), f.entries), (2, 32));
        let p = &f.problems[0];
        assert_eq!((p.count, p.level), (31, Level::Critical), "as serious as its worst entry");
        assert_eq!((p.first_us, p.last_us), (NOW - 29 * DAY, NOW));
        assert_eq!(p.of.title, "no answer from 192.0.2.0 in 0 s", "the newest one's first line");
        assert_eq!((p.days[0], p.days[DAYS - 2], p.days[DAYS - 1]), (1, 1, 2), "each on its day: {:?}", p.days);
        assert_eq!(p.days.iter().sum::<u32>(), 31);
    }

    #[test]
    fn a_crash_belongs_to_the_program_that_crashed() {
        let all = [
            crash(NOW - 3, "/usr/bin/example-editor", "SIGSEGV", 1),
            crash(NOW - 2, "/usr/bin/example-editor (deleted)", "SIGSEGV", 2),
            crash(NOW - 1, "/usr/bin/example-editor", "SIGABRT", 3),
            crash(NOW, "/usr/bin/example-player", "SIGSEGV", 4),
        ];
        let f = sorted(&all).finish(None, None, None);
        let got: Vec<_> = f.problems.iter().map(|p| (p.of.source.as_str(), p.of.title.as_str(), p.count)).collect();
        assert_eq!(
            got,
            [
                ("example-editor", "example-editor crashed (SIGSEGV)", 2),
                ("example-editor", "example-editor crashed (SIGABRT)", 1),
                ("example-player", "example-player crashed (SIGSEGV)", 1)
            ]
        );
    }

    #[test]
    fn a_program_is_known_again_by_another_number() {
        let all = ["worker-1", "worker-22", "exampled", "kernel", "unknown"].map(|p| entry(NOW, 3, p, "no disk"));
        let f = sorted(&all).finish(None, None, None);
        let got: Vec<_> = f.problems.iter().map(|p| (p.of.source.as_str(), p.count, p.of.by.len())).collect();
        assert_eq!(got, [("worker-22", 2, 0), ("exampled", 1, 4), ("kernel", 1, 5), ("unknown", 1, 0)]);
    }

    #[test]
    fn what_a_container_writes_is_no_error() {
        let line = format!(
            r#"{{"__REALTIME_TIMESTAMP":"{NOW}","PRIORITY":"3","SYSLOG_IDENTIFIER":"eager_tesla","CONTAINER_NAME":"eager_tesla","MESSAGE":"Compiling example v1.0"}}"#
        );
        let f = sorted(&[parse_journal_line(&line).unwrap()]).finish(None, None, None);
        assert_eq!((f.problems.len(), f.entries), (0, 0));
    }

    #[test]
    fn new_since_the_update_is_only_said_when_it_can_be_known() {
        let all = [entry(NOW - 9 * DAY, 3, "a", "old"), entry(NOW - DAY, 3, "a", "old"), entry(NOW - DAY, 3, "a", "fresh")];
        let update = Some(NOW - 2 * DAY);
        let of = |update, oldest| {
            let f = sorted(&all).finish(update, oldest, None);
            let v = f.listed(&Solved::default(), true, "").iter().map(|(s, p)| (*s, p.of.title.clone())).collect::<Vec<_>>();
            (f.update_us, v)
        };
        let (when, v) = of(update, Some(NOW - 90 * DAY));
        assert_eq!((when, &v), (update, &vec![(Standing::New, "fresh".to_string()), (Standing::Open, "old".to_string())]));
        for (update, oldest) in [(update, Some(NOW - DAY)), (update, None), (None, Some(0)), (Some(NOW - 40 * DAY), Some(0))] {
            let (when, v) = of(update, oldest);
            assert!(when.is_none() && v.iter().all(|(s, _)| *s == Standing::Open), "{update:?}, {oldest:?}: {v:?}");
        }
    }

    #[test]
    fn a_flood_of_different_texts_does_not_fill_the_memory() {
        let mut s = sorted(&[]);
        let letters = |mut n: usize| {
            let mut w = String::new();
            for _ in 0..4 {
                w.push((b'g' + (n % 20) as u8) as char);
                n /= 20;
            }
            w
        };
        (0..MOST + 70).for_each(|n| s.add(&entry(NOW, 3, "a", &letters(n))));
        s.add(&entry(NOW, 3, "a", &letters(0)));
        let f = s.finish(None, None, None);
        assert_eq!((f.problems.len(), f.left_out, f.entries), (MOST, 70, MOST as u64 + 71));
        assert_eq!(f.problems[0].count, 2, "what is known already is still counted");
        let long = Of::entry(&entry(NOW, 3, "a", &"ä".repeat(100_000)));
        assert_eq!(long.title.chars().count(), TITLE);
        assert_eq!(Of::entry(&entry(NOW, 3, "a", " \n")).title, "(no text)");
    }

    #[test]
    fn the_days_follow_the_clocks_of_the_place() {
        // the clocks went back in Denver on 2026-11-01: that day has 25 hours
        let tz = TimeZone::get("America/Denver").unwrap();
        let d = Days::until(NOW, &tz);
        assert_eq!(crate::entry::time_text(d.first_us(), &tz), "2026-10-31 00:00:00");
        assert_eq!(d.day(NOW), DAYS - 1);
        let hours: Vec<i64> = d.0.windows(2).map(|w| (w[1] - w[0]) / 3_600_000_000).collect();
        assert_eq!((hours[0], hours[1], hours[2]), (24, 25, 24));
        assert_eq!((d.day(d.0[1] - 1), d.day(d.0[1])), (0, 1));
        assert_eq!(d.day(i64::MAX), DAYS - 1, "a clock that was wrong");
    }

    #[test]
    fn marks_are_kept_without_any_text() {
        let dir = std::env::temp_dir().join(format!("events-solved-{}", std::process::id()));
        let file = dir.join("events-solved");
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Solved::load(&file);
        assert_eq!(s, Solved::default());
        s.mark_in(&file, 7, Some(NOW)).unwrap();
        // another window marks another one
        Solved::load(&file).mark_in(&file, 9, Some(NOW + 1)).unwrap();
        s.mark_in(&file, 8, Some(NOW + 2)).unwrap();
        s.mark_in(&file, 7, None).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, format!("{:032x} {}\n{:032x} {}\n", 8, NOW + 2, 9, NOW + 1));
        assert_eq!(Solved::load(&file).0.len(), 2);
        assert_eq!(Solved::parse("garbage\nzz 1\n7\n00a 5 \n").0, BTreeMap::from([(10, 5)]));
        let many = Solved((0..MARKS as u128 + 5).map(|i| (i, i as i64)).collect());
        let kept = Solved::parse(&many.text());
        assert!(kept.0.len() == MARKS && !kept.0.contains_key(&4) && kept.0.contains_key(&5), "the oldest go");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
