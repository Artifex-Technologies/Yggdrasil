//! Reading the logs: a page of journalctl's JSON (run once for what is shown), pacman's log from its end, the boots and the
//! services; and following a log live (`journalctl --follow`, a child read on a thread of its own, stopped when the view
//! goes). Nothing here asks for a password: without the systemd-journal or wheel group journalctl shows this account's own
//! entries only, and the page says so.
//!
//! `--demo` (debug builds only) reads made-up entries (tests/fixtures) instead, and runs nothing.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jiff::tz::TimeZone;

use crate::entry::{parse_journal_line, Entry};
use crate::logs::{Boot, Log, Query, Scope};
use crate::pacman;

/// Made-up data in place of the journal and pacman's log (`--demo`).
pub struct Demo {
    pub journal: Vec<Entry>,
    pub pacman: Vec<String>,
}

impl Demo {
    /// The fixtures, built into a debug build only.
    #[cfg(debug_assertions)]
    pub fn load() -> Demo {
        let journal = include_str!("../tests/fixtures/journal.jsonl").lines().filter_map(parse_journal_line).collect();
        let pacman = include_str!("../tests/fixtures/pacman.log").lines().map(str::to_string).collect();
        Demo { journal, pacman }
    }
}

/// A page read.
#[derive(Debug, Default)]
pub struct Page {
    /// Newest first.
    pub entries: Vec<Entry>,
    /// Older entries are there (Load older).
    pub more: bool,
    /// Setup: where the next page of pacman's log ends.
    pub file_offset: Option<u64>,
    /// A line for the person: the system's entries are not readable by this account, for one.
    pub note: Option<String>,
}

/// What the person is told when the system journal cannot be read.
pub const NO_SYSTEM_ACCESS: &str = "Only your own entries are shown: reading the system's log needs the systemd-journal group \
     (or wheel). An administrator adds it with: usermod -aG systemd-journal <account>";

/// Whether journalctl's error output says it could not read the system's journal.
pub fn permission_note(stderr: &str) -> Option<&'static str> {
    let s = stderr.to_lowercase();
    (s.contains("insufficient permissions")
        || s.contains("not seeing messages from other users")
        || s.contains("permission denied")
        || s.contains("no journal files were opened"))
    .then_some(NO_SYSTEM_ACCESS)
}

/// A page of the log `q` asks for. Setup reads pacman's log from `file_offset` back; the rest runs journalctl.
pub fn load(q: &Query, file_offset: Option<u64>, demo: Option<&Demo>, tz: &TimeZone) -> Result<Page, String> {
    if q.log == Log::Setup {
        let (lines, offset) = match demo {
            Some(d) => {
                let end = file_offset.map(|o| o as usize).unwrap_or(d.pacman.len()).min(d.pacman.len());
                let start = end.saturating_sub(q.limit);
                (d.pacman[start..end].iter().rev().cloned().collect(), start as u64)
            }
            None => pacman::read_tail(std::path::Path::new(pacman::PATH), file_offset, q.limit)
                .map_err(|e| format!("{} could not be read: {e}", pacman::PATH))?,
        };
        let parsed: Vec<Entry> = lines.iter().filter_map(|l| pacman::parse_line(l, tz)).collect();
        // the made-up log counts back from its own newest line, as the made-up journal does
        let now = match demo {
            Some(d) => d.pacman.iter().rev().find_map(|l| pacman::parse_line(l, tz)).map(|e| e.time_us).unwrap_or(0),
            None => jiff::Timestamp::now().as_microsecond(),
        };
        let since = q.since.seconds().map(|s| now - s * 1_000_000);
        let entries: Vec<Entry> = parsed
            .into_iter()
            .filter(|e| q.level_ok(e) && since.is_none_or(|s| e.time_us >= s))
            .filter(|e| q.grep.trim().is_empty() || e.contains(&q.grep.trim().to_lowercase()))
            .collect();
        return Ok(Page { entries, more: offset > 0, file_offset: Some(offset), note: None });
    }
    if let Some(d) = demo {
        return Ok(demo_page(q, d));
    }
    let out = Command::new("journalctl")
        .args(q.args())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("journalctl could not be started: {e}"))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let entries: Vec<Entry> =
        String::from_utf8_lossy(&out.stdout).lines().filter_map(parse_journal_line).filter(|e| q.level_ok(e)).collect();
    let note = if q.log.needs_system() || q.log.scope() == Scope::All { permission_note(&stderr).map(str::to_string) } else { None };
    if !out.status.success() && entries.is_empty() {
        // journalctl exits with 1 when nothing matched a --grep: an empty page, not an error
        let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        if note.is_some() || first.is_empty() || first.contains("No entries") {
            return Ok(Page { note, ..Page::default() });
        }
        return Err(format!("journalctl: {first}"));
    }
    // a full page read: older entries may be there
    let more = out.stdout.iter().filter(|&&b| b == b'\n').count() >= q.limit;
    Ok(Page { entries, more, file_offset: None, note })
}

/// The made-up journal filtered as journalctl would.
fn demo_page(q: &Query, d: &Demo) -> Page {
    let grep = q.grep.trim().to_lowercase();
    let newest = d.journal.iter().map(|e| e.time_us).max().unwrap_or(0);
    let since = q.since.seconds().map(|s| newest - s * 1_000_000);
    let mut all: Vec<&Entry> = d
        .journal
        .iter()
        .filter(|e| q.log.matches(e, &q.extra) && q.level_ok(e) && e.contains(&grep) && since.is_none_or(|s| e.time_us >= s))
        .collect();
    all.sort_by_key(|e| std::cmp::Reverse(e.time_us));
    let skip = q.older_than.as_ref().and_then(|c| all.iter().position(|e| &e.cursor == c).map(|i| i + 1)).unwrap_or(0);
    let entries: Vec<Entry> = all.iter().skip(skip).take(q.limit).map(|e| (*e).clone()).collect();
    let more = all.len() > skip + q.limit;
    Page { entries, more, file_offset: None, note: None }
}

/// A boot the journal keeps: its ID and when it started and ended (microseconds).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootInfo {
    pub index: i64,
    pub id: String,
    pub first_us: i64,
    pub last_us: i64,
}

/// `journalctl --list-boots -o json`, newest first.
pub fn parse_boots(json: &str) -> Vec<BootInfo> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let mut boots: Vec<BootInfo> = v
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|b| {
                    let id = b.get("boot_id")?.as_str()?;
                    if id.len() != 32 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
                        return None;
                    }
                    Some(BootInfo {
                        index: b.get("index")?.as_i64()?,
                        id: id.to_string(),
                        first_us: b.get("first_entry").and_then(|t| t.as_i64()).unwrap_or(0),
                        last_us: b.get("last_entry").and_then(|t| t.as_i64()).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    boots.sort_by_key(|b| std::cmp::Reverse(b.index));
    boots
}

/// The last ten boots.
pub fn boots(demo: bool) -> Vec<BootInfo> {
    if demo {
        return vec![];
    }
    Command::new("journalctl")
        .args(["--list-boots", "--output=json", "--lines=10", "--no-pager"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| parse_boots(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

/// `systemctl list-units --type=service --all --plain --no-legend`: the service names.
pub fn parse_units(text: &str) -> Vec<String> {
    let mut v: Vec<String> = text
        .lines()
        .filter_map(|l| l.split_whitespace().find(|w| *w != "●" && *w != "*"))
        .filter(|u| u.ends_with(".service") && !u.contains('/'))
        .map(str::to_string)
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The system's services and this account's (unit, is the user's).
pub fn services(demo: Option<&Demo>) -> Vec<(String, bool)> {
    if let Some(d) = demo {
        let mut v: Vec<(String, bool)> = d
            .journal
            .iter()
            .filter_map(|e| {
                e.field("_SYSTEMD_UNIT").map(|u| (u.to_string(), false)).or(e.field("_SYSTEMD_USER_UNIT").map(|u| (u.to_string(), true)))
            })
            .filter(|(u, _)| u.ends_with(".service"))
            .collect();
        v.sort();
        v.dedup();
        return v;
    }
    let list = |user: bool| -> Vec<String> {
        let mut c = Command::new("systemctl");
        if user {
            c.arg("--user");
        }
        c.args(["list-units", "--type=service", "--all", "--plain", "--no-legend", "--no-pager"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map(|o| parse_units(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default()
    };
    list(false).into_iter().map(|u| (u, false)).chain(list(true).into_iter().map(|u| (u, true))).collect()
}

/// What a live view shares with its reading thread.
pub struct Live {
    /// Entries read and not yet taken by the window, oldest first.
    pub incoming: Mutex<Vec<Entry>>,
    /// When the oldest entry waiting came in (milliseconds after `born`); 0 when none waits.
    waiting_since: AtomicU64,
    /// Set by the thread when it stopped (the window did not draw what came in: it is hidden, or journalctl ended).
    pub stopped: AtomicBool,
    born: Instant,
}

/// The window is taken as hidden when what came in has waited this long without a frame drawn.
const HIDDEN_AFTER_MS: u64 = 10_000;

/// At most this many entries wait for the window; older ones are dropped (a flood while the window is busy).
const MAX_WAITING: usize = 5_000;

/// A followed log: the journalctl child and its reader. Dropping it ends journalctl.
pub struct Follow {
    child: Child,
    pub live: Arc<Live>,
}

impl Follow {
    /// Starts `journalctl` with `args` (Query::follow_args), each new entry handed to the window (woken through `ctx`).
    pub fn start(args: Vec<String>, levels: [bool; 5], ctx: eframe::egui::Context) -> std::io::Result<Follow> {
        Follow::start_program("journalctl", args, levels, ctx, HIDDEN_AFTER_MS)
    }

    /// `start` with another program (a stand-in, in the tests) and another time after which the window counts as hidden.
    fn start_program(
        program: &str,
        args: Vec<String>,
        levels: [bool; 5],
        ctx: eframe::egui::Context,
        hidden_after_ms: u64,
    ) -> std::io::Result<Follow> {
        let mut child = Command::new(program).args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let stdout = child.stdout.take().ok_or_else(|| std::io::Error::other("no output"))?;
        let live = Arc::new(Live {
            incoming: Mutex::new(vec![]),
            waiting_since: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
            born: Instant::now(),
        });
        let shared = live.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Some(e) = parse_journal_line(&line) else { continue };
                if !levels[e.level.index()] {
                    continue;
                }
                let now = shared.born.elapsed().as_millis() as u64 + 1;
                let since = shared.waiting_since.load(Ordering::Acquire);
                if since != 0 && now.saturating_sub(since) > hidden_after_ms {
                    // nothing drawn for a while: the window is hidden. Stop; the window starts again from its newest entry
                    // when it is drawn
                    break;
                }
                {
                    let mut q = shared.incoming.lock().unwrap_or_else(|e| e.into_inner());
                    if q.len() >= MAX_WAITING {
                        q.remove(0);
                    }
                    q.push(e);
                }
                if since == 0 {
                    shared.waiting_since.store(now, Ordering::Release);
                }
                ctx.request_repaint();
            }
            shared.stopped.store(true, Ordering::Release);
            ctx.request_repaint();
        });
        Ok(Follow { child, live })
    }

    /// The entries that came in, oldest first (taken: the next call gives only newer ones).
    pub fn take(&self) -> Vec<Entry> {
        let mut q = self.live.incoming.lock().unwrap_or_else(|e| e.into_inner());
        self.live.waiting_since.store(0, Ordering::Release);
        std::mem::take(&mut *q)
    }

    pub fn stopped(&self) -> bool {
        self.live.stopped.load(Ordering::Acquire)
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Which boot a choice names, for the drop-down.
pub fn boot_label(b: &Boot, boots: &[BootInfo], tz: &TimeZone) -> String {
    match b {
        Boot::Current => "This boot".into(),
        Boot::All => "All boots".into(),
        Boot::Id(id) => match boots.iter().find(|x| &x.id == id) {
            Some(x) if x.index == -1 => format!("Previous boot ({})", crate::entry::time_text(x.first_us, tz)),
            Some(x) => format!("Boot of {}", crate::entry::time_text(x.first_us, tz)),
            None => "A boot".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logs::{Since, PAGE};

    #[test]
    fn boots_from_journalctl() {
        let json = r#"[{"index":-1,"boot_id":"0123456789abcdef0123456789abcdef","first_entry":1796000000000000,"last_entry":1796003600000000},
            {"index":0,"boot_id":"fedcba9876543210fedcba9876543210","first_entry":1796004000000000,"last_entry":1796007200000000},
            {"index":-2,"boot_id":"not-an-id","first_entry":1,"last_entry":2}]"#;
        let b = parse_boots(json);
        assert_eq!(b.iter().map(|b| b.index).collect::<Vec<_>>(), [0, -1], "newest first, a malformed ID dropped");
        assert_eq!(parse_boots("garbage"), []);
        let tz = TimeZone::UTC;
        assert_eq!(boot_label(&Boot::Id(b[1].id.clone()), &b, &tz), "Previous boot (2026-11-30 00:53:20)");
    }

    #[test]
    fn services_from_systemctl() {
        let text = "  example.service loaded active running Example\n● broken.service loaded failed failed Broken\n\
                    example.socket loaded active listening Example socket\nexample.service loaded active running Example\n";
        assert_eq!(parse_units(text), ["broken.service", "example.service"]);
    }

    /// A stand-in for `journalctl --follow`: prints made-up entries with pauses between them, then waits.
    fn stand_in(dir: &std::path::Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        let text = dir.join(format!("{name}.text"));
        std::fs::write(&text, format!("#!/bin/sh\n{body}\nexec sleep 30\n")).unwrap();
        // installed as a file of its own, so no handle open for writing is inherited by a program started meanwhile
        assert!(Command::new("install").args(["-m", "755"]).arg(&text).arg(&path).status().unwrap().success());
        path.to_string_lossy().into_owned()
    }

    fn line(i: u32, priority: u8) -> String {
        format!(r#"echo '{{"__CURSOR":"c{i}","__REALTIME_TIMESTAMP":"{i}","PRIORITY":"{priority}","MESSAGE":"made-up {i}"}}'"#)
    }

    fn wait_for(f: &Follow, want: usize) -> Vec<Entry> {
        let mut got = vec![];
        for _ in 0..100 {
            got.extend(f.take());
            if got.len() >= want {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        got
    }

    #[test]
    fn live_tail_hands_over_new_entries_and_stops_when_they_are_not_drawn() {
        let dir = std::env::temp_dir().join(format!("ygg-events-follow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = eframe::egui::Context::default();
        // entries come in and are taken (drawn): it keeps reading, and the levels not ticked are left out
        let body = [line(1, 6), line(2, 7), line(3, 3)].join("\n");
        let prog = stand_in(&dir, "follow-a", &body);
        let f = Follow::start_program(&prog, vec![], [true, true, true, true, false], ctx.clone(), 60_000).unwrap();
        let got = wait_for(&f, 2);
        assert_eq!(got.iter().map(|e| e.message.as_str()).collect::<Vec<_>>(), ["made-up 1", "made-up 3"]);
        assert!(!f.stopped());
        drop(f);
        // an entry waits, untaken, past the time: the next one stops the reader (the window is hidden)
        let body = [line(1, 6), "sleep 0.5".into(), line(2, 6), line(3, 6)].join("\n");
        let prog = stand_in(&dir, "follow-b", &body);
        let f = Follow::start_program(&prog, vec![], [true; 5], ctx, 200).unwrap();
        for _ in 0..100 {
            if f.stopped() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(f.stopped(), "stopped while nothing was drawn");
        assert_eq!(f.take().iter().map(|e| e.message.as_str()).collect::<Vec<_>>(), ["made-up 1"], "what came after is read again later");
        drop(f);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permission_lines_are_recognised() {
        assert!(permission_note("No journal files were opened due to insufficient permissions.").is_some());
        assert!(permission_note("Hint: You are currently not seeing messages from other users and the system.").is_some());
        assert!(permission_note("").is_none());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_made_up_journal_pages_and_filters_as_journalctl_would() {
        let d = Demo::load();
        assert!(d.journal.len() >= 30, "the fixture reads");
        let tz = TimeZone::UTC;
        let mut q = Query {
            log: Log::System,
            extra: vec![],
            boot: Boot::Current,
            since: Since::Any,
            levels: [true; 5],
            grep: String::new(),
            older_than: None,
            limit: 10,
        };
        let p = load(&q, None, Some(&d), &tz).unwrap();
        assert_eq!(p.entries.len(), 10);
        assert!(p.more);
        assert!(p.entries.windows(2).all(|w| w[0].time_us >= w[1].time_us), "newest first");
        q.older_than = Some(p.entries[9].cursor.clone());
        let p2 = load(&q, None, Some(&d), &tz).unwrap();
        assert!(p2.entries.iter().all(|e| e.time_us <= p.entries[9].time_us) && p2.entries[0].cursor != p.entries[9].cursor);
        q.older_than = None;
        q.limit = PAGE;
        q.log = Log::Security;
        let sec = load(&q, None, Some(&d), &tz).unwrap();
        assert!(!sec.entries.is_empty() && sec.entries.iter().all(|e| Log::Security.matches(e, &[])));
        q.log = Log::Setup;
        let setup = load(&q, None, Some(&d), &tz).unwrap();
        assert!(setup.entries.iter().any(|e| e.message.starts_with("upgraded")));
        // every line made up: no real host or account in the fixtures
        for e in &d.journal {
            if let Some(h) = e.field("_HOSTNAME") {
                assert_eq!(h, "computer");
            }
        }
    }
}
