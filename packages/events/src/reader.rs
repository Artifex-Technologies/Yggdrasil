//! Reading the logs: a page of journalctl's JSON (run once for what is shown), pacman's log from its end, the boots and the
//! services; and following a log live (`journalctl --follow`, a child read on a thread of its own, stopped when the view
//! goes). Nothing here asks for a password: without the systemd-journal or wheel group journalctl shows this account's own
//! entries only, and the page says so.
//!
//! `--demo` (debug builds only) reads made-up entries (tests/fixtures) instead, and runs nothing.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jiff::tz::TimeZone;

use crate::entry::{parse_journal_line, Entry};
use crate::logs::{Boot, Log, Query, Scope};
use crate::pacman;
use crate::problems::{Days, Found, Sorter};

/// Made-up data in place of the journal and pacman's log (`--demo`).
pub struct Demo {
    pub journal: Vec<Entry>,
    pub pacman: Vec<String>,
    /// Errors and crashes of the days before `journal`, for Problems.
    pub problems: Vec<Entry>,
}

impl Demo {
    /// The fixtures, built into a debug build (and the tests) only.
    #[cfg(any(debug_assertions, test))]
    pub fn load() -> Demo {
        let journal = include_str!("../tests/fixtures/journal.jsonl").lines().filter_map(parse_journal_line).collect();
        let pacman = include_str!("../tests/fixtures/pacman.log").lines().map(str::to_string).collect();
        let problems = include_str!("../tests/fixtures/problems.jsonl").lines().filter_map(parse_journal_line).collect();
        Demo { journal, pacman, problems }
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
pub const NO_SYSTEM_ACCESS: &str = "Only your own entries are shown. To see the system's log, you need to be in the systemd-journal \
     (or wheel) group. An administrator can add you with: usermod -aG systemd-journal <account>";

/// Whether journalctl's error output says it could not read the system's journal.
pub fn permission_note(stderr: &str) -> Option<&'static str> {
    let s = stderr.to_lowercase();
    (s.contains("insufficient permissions")
        || s.contains("not seeing messages from other users")
        || s.contains("permission denied")
        || s.contains("no journal files were opened"))
    .then_some(NO_SYSTEM_ACCESS)
}

/// Runs journalctl and hands over each entry as it is read, until `each` says false or `stop` is set (then journalctl is ended).
/// What it wrote to its error output, and whether it ended well.
fn stream(program: &str, args: &[String], stop: &AtomicBool, mut each: impl FnMut(Entry) -> bool) -> Result<(String, bool), String> {
    let failed = |e: std::io::Error| format!("Couldn't start journalctl: {e}");
    let mut child =
        Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(failed)?;
    let mut err = child.stderr.take();
    let says = std::thread::spawn(move || {
        let mut said = vec![];
        let _ = err.as_mut().map(|e| e.read_to_end(&mut said));
        String::from_utf8_lossy(&said).into_owned()
    });
    let mut wanted = true;
    if let Some(out) = child.stdout.take() {
        let (mut out, mut line) = (BufReader::with_capacity(256 * 1024, out), vec![]);
        while wanted && out.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            let entry = parse_journal_line(&String::from_utf8_lossy(&line));
            wanted = !stop.load(Ordering::Relaxed) && entry.is_none_or(&mut each);
            line.clear();
        }
    }
    if !wanted {
        let _ = child.kill();
    }
    let ended = child.wait().is_ok_and(|s| s.success());
    Ok((says.join().unwrap_or_default(), ended || !wanted))
}

/// The first line of what journalctl wrote to its error output, when that is why nothing was read (not that there is nothing).
fn failure(stderr: &str) -> Option<String> {
    let first = stderr.lines().map(str::trim).find(|l| !l.is_empty())?;
    (permission_note(stderr).is_none() && !first.contains("No entries")).then(|| format!("journalctl: {first}"))
}

/// What Problems asks journalctl for: every error since `since_us`, the oldest first, with the fields a problem is made from and no
/// others (a third of the reading).
fn problems_args(since_us: i64) -> Vec<String> {
    const FIELDS: &str = "MESSAGE,MESSAGE_ID,PRIORITY,SYSLOG_IDENTIFIER,_COMM,_SYSTEMD_UNIT,_SYSTEMD_USER_UNIT,_TRANSPORT,CONTAINER_NAME,\
                          COREDUMP_EXE,COREDUMP_COMM,COREDUMP_SIGNAL_NAME";
    let since = format!("--since=@{}", since_us.div_euclid(1_000_000));
    ["--output=json", "--all", "--no-pager", "--priority=0..3", &since, &format!("--output-fields={FIELDS}")].map(String::from).to_vec()
}

/// The problems of the last days; None when `stop` was set meanwhile.
pub fn problems(demo: Option<&Demo>, tz: &TimeZone, stop: &AtomicBool) -> Result<Option<Found>, String> {
    if let Some(d) = demo {
        let all = || d.problems.iter().chain(&d.journal);
        let mut sorter = Sorter::new(Days::until(all().map(|e| e.time_us).max().unwrap_or(0), tz));
        all().for_each(|e| sorter.add(e));
        let mut last = pacman::LastUpdate::default();
        let update = d.pacman.iter().rev().filter_map(|l| pacman::parse_line(l, tz)).find_map(|e| last.line(&e));
        return Ok(Some(sorter.finish(update, all().map(|e| e.time_us).min(), None)));
    }
    problems_from("journalctl", std::path::Path::new(pacman::PATH), jiff::Timestamp::now().as_microsecond(), tz, stop)
}

fn problems_from(
    program: &str,
    packages: &std::path::Path,
    now_us: i64,
    tz: &TimeZone,
    stop: &AtomicBool,
) -> Result<Option<Found>, String> {
    let days = Days::until(now_us, tz);
    let (since, mut oldest) = (days.first_us(), None);
    let update = pacman::last_update(packages, since, tz);
    let first = ["--output=json", "--output-fields=MESSAGE", "--no-pager", "--lines=+1"].map(String::from);
    stream(program, &first, stop, |e| {
        oldest = Some(e.time_us);
        false
    })?;
    let mut sorter = Sorter::new(days);
    let (stderr, ended) = stream(program, &problems_args(since), stop, |e| {
        sorter.add(&e);
        true
    })?;
    if stop.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let found = sorter.finish(update, oldest, permission_note(&stderr).map(str::to_string));
    match failure(&stderr) {
        Some(why) if !ended && found.problems.is_empty() => Err(why),
        _ => Ok(Some(found)),
    }
}

/// The entries of one problem: journalctl finds its program's, and those of the problem are picked as they are read.
fn problem_page(program: &str, q: &Query, stop: &AtomicBool) -> Result<Page, String> {
    let mut page = Page::default();
    let (stderr, ended) = stream(program, &q.args(), stop, |e| {
        if q.too_old(&e, 0) {
            return false;
        }
        if q.log.matches(&e, &q.extra) {
            page.entries.push(e);
        }
        page.more = page.entries.len() >= q.limit;
        !page.more
    })?;
    page.note = permission_note(&stderr).map(str::to_string);
    match failure(&stderr) {
        Some(why) if !ended && page.entries.is_empty() => Err(why),
        _ => Ok(page),
    }
}

/// A page of the log `q` asks for. Setup reads pacman's log from `file_offset` back; the rest runs journalctl. `stop`: it is not
/// wanted any more.
pub fn load(q: &Query, file_offset: Option<u64>, demo: Option<&Demo>, tz: &TimeZone, stop: &AtomicBool) -> Result<Page, String> {
    if q.log == Log::Setup {
        let (lines, offset) = match demo {
            Some(d) => {
                let end = file_offset.map(|o| o as usize).unwrap_or(d.pacman.len()).min(d.pacman.len());
                let start = end.saturating_sub(q.limit);
                (d.pacman[start..end].iter().rev().cloned().collect(), start as u64)
            }
            None => pacman::read_tail(std::path::Path::new(pacman::PATH), file_offset, q.limit)
                .map_err(|e| format!("Couldn't read {}: {e}", pacman::PATH))?,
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
    if !q.log.has_choices() {
        return problem_page("journalctl", q, stop);
    }
    let out =
        Command::new("journalctl").args(q.args()).stdin(Stdio::null()).output().map_err(|e| format!("Couldn't start journalctl: {e}"))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut entries: Vec<Entry> =
        String::from_utf8_lossy(&out.stdout).lines().filter_map(parse_journal_line).filter(|e| q.level_ok(e)).collect();
    // a full page read: older entries may be there, unless this one goes back to where the time asked for begins
    let mut more = out.stdout.iter().filter(|&&b| b == b'\n').count() >= q.limit;
    let now = jiff::Timestamp::now().as_microsecond();
    if let Some(end) = entries.iter().position(|e| q.too_old(e, now)).filter(|_| q.older_than.is_some()) {
        entries.truncate(end);
        more = false;
    }
    let note = if q.log.needs_system() || q.log.scope() == Scope::All { permission_note(&stderr).map(str::to_string) } else { None };
    if !out.status.success() && entries.is_empty() {
        // journalctl exits with 1 when nothing matched a --grep: an empty page, not an error
        let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        if note.is_some() || first.is_empty() || first.contains("No entries") {
            return Ok(Page { note, ..Page::default() });
        }
        return Err(format!("journalctl: {first}"));
    }
    Ok(Page { entries, more, file_offset: None, note })
}

/// The made-up journal filtered as journalctl would.
fn demo_page(q: &Query, d: &Demo) -> Page {
    let grep = q.grep.trim().to_lowercase();
    let newest = d.journal.iter().map(|e| e.time_us).max().unwrap_or(0);
    let since = q.since.seconds().map(|s| newest - s * 1_000_000);
    let days_before: &[Entry] = if q.log.has_choices() { &[] } else { &d.problems };
    let mut all: Vec<&Entry> = d
        .journal
        .iter()
        .chain(days_before)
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
            Some(x) if x.index == -1 => format!("Previous boot ({})", crate::entry::time_said(x.first_us, tz)),
            Some(x) => format!("Boot of {}", crate::entry::time_said(x.first_us, tz)),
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
        let day = if yggdrasil_conf::dates::month_first() { "Nov 30, 2026" } else { "30 Nov 2026" };
        let time = if yggdrasil_ui::theme::clock() == "%H:%M" { "00:53" } else { "12:53 AM" };
        assert_eq!(boot_label(&Boot::Id(b[1].id.clone()), &b, &tz), format!("Previous boot ({day}, {time})"));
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
        let p = load(&q, None, Some(&d), &tz, &AtomicBool::new(false)).unwrap();
        assert_eq!(p.entries.len(), 10);
        assert!(p.more);
        assert!(p.entries.windows(2).all(|w| w[0].time_us >= w[1].time_us), "newest first");
        q.older_than = Some(p.entries[9].cursor.clone());
        let p2 = load(&q, None, Some(&d), &tz, &AtomicBool::new(false)).unwrap();
        assert!(p2.entries.iter().all(|e| e.time_us <= p.entries[9].time_us) && p2.entries[0].cursor != p.entries[9].cursor);
        q.older_than = None;
        q.limit = PAGE;
        q.log = Log::Security;
        let sec = load(&q, None, Some(&d), &tz, &AtomicBool::new(false)).unwrap();
        assert!(!sec.entries.is_empty() && sec.entries.iter().all(|e| Log::Security.matches(e, &[])));
        q.log = Log::Setup;
        let setup = load(&q, None, Some(&d), &tz, &AtomicBool::new(false)).unwrap();
        assert!(setup.entries.iter().any(|e| e.message.starts_with("upgraded")));
        // every line made up: no real host or account in the fixtures
        for e in &d.journal {
            if let Some(h) = e.field("_HOSTNAME") {
                assert_eq!(h, "computer");
            }
        }
    }

    /// A stand-in for journalctl that writes `file` (its first line alone when it is asked for that) and `error`.
    fn journal_of(dir: &std::path::Path, file: &std::path::Path, error: &str) -> String {
        let (f, args) = (file.display(), dir.join("args").display().to_string());
        let body = format!(
            "echo \"$@\" >> '{args}'\necho '{error}' >&2\ncase \"$*\" in *--lines=+1*) head -n1 '{f}';; *) cat '{f}';; esac\nexit 0"
        );
        stand_in(dir, "journalctl", &body)
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("events-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 2026-11-30 00:53:20 UTC.
    const NOW: i64 = 1_796_000_000_000_000;

    /// Entry `i` of a journal of `n` errors over 40 days, the last one now.
    fn error_of(i: i64, n: i64) -> String {
        let (at, words) = (NOW - (n - 1 - i) * 40 * 86_400_000_000 / n, ["disk", "network", "screen", "sound", "printer"]);
        let word = words[(i % 5) as usize];
        format!(
            r#"{{"__CURSOR":"c{i}","__REALTIME_TIMESTAMP":"{at}","_BOOT_ID":"00000000000000000000000000000001","PRIORITY":"3","SYSLOG_IDENTIFIER":"exampled","_COMM":"exampled","_SYSTEMD_UNIT":"exampled.service","_TRANSPORT":"journal","MESSAGE":"the {word} did not answer request {i} at 0x{i:012x} within {} ms: No such file or directory"}}"#,
            i % 977
        ) + "\n"
    }

    #[test]
    fn problems_are_read_from_the_journal_and_the_package_log() {
        let dir = folder("problems");
        let file = dir.join("journal");
        std::fs::write(&file, (0..400).map(|i| error_of(i, 400)).collect::<String>()).unwrap();
        let packages = dir.join("pacman.log");
        let update = "[2026-11-28T10:00:00+0000] [ALPM] ";
        std::fs::write(&packages, format!("{update}transaction started\n{update}upgraded a (1 -> 2)\n{update}transaction completed\n"))
            .unwrap();
        let hint = "Hint: You are currently not seeing messages from other users and the system.";
        let program = journal_of(&dir, &file, hint);
        let go = AtomicBool::new(false);
        let f = problems_from(&program, &packages, NOW, &TimeZone::UTC, &go).unwrap().unwrap();
        assert_eq!(f.problems.len(), 5);
        assert!((290..=300).contains(&f.entries), "of the last 30 days alone: {}", f.entries);
        assert_eq!(f.problems.iter().map(|p| p.count).sum::<u64>(), f.entries);
        assert_eq!(f.update_us, Some(1_795_860_000_000_000));
        assert_eq!(f.note.as_deref(), Some(NO_SYSTEM_ACCESS));
        let asked = std::fs::read_to_string(dir.join("args")).unwrap();
        // 2026-11-01 00:00 UTC
        assert!(asked.lines().nth(1).unwrap().contains("--priority=0..3 --since=@1793491200 --output-fields=MESSAGE,"), "{asked}");
        // each field that a problem is told by, in one word
        let of = "MESSAGE_ID,PRIORITY,SYSLOG_IDENTIFIER,_COMM,_SYSTEMD_UNIT,_SYSTEMD_USER_UNIT,_TRANSPORT,CONTAINER_NAME,";
        assert!(asked.contains(&format!("=MESSAGE,{of}COREDUMP_EXE,COREDUMP_COMM,COREDUMP_SIGNAL_NAME\n")), "{asked}");

        // its entries: a page of them, then the rest
        let p = &f.problems[0];
        let mut q = Query {
            log: Log::Problem { of: Box::new(p.of.clone()), first_us: p.first_us },
            extra: vec![],
            boot: Boot::All,
            since: Since::Any,
            levels: [true, true, false, false, false],
            grep: String::new(),
            older_than: None,
            limit: 40,
        };
        let newest_first: Vec<String> = (0..400).rev().map(|i| error_of(i, 400)).collect();
        std::fs::write(&file, newest_first.concat()).unwrap();
        let page = problem_page(&program, &q, &go).unwrap();
        assert!(page.more && page.entries.len() == 40 && page.entries.iter().all(|e| crate::problems::Of::entry(e).id == p.of.id));
        q.limit = PAGE;
        let page = problem_page(&program, &q, &go).unwrap();
        assert_eq!((page.entries.len() as u64, page.more), (p.count, false), "and none from before");
        let asked = std::fs::read_to_string(dir.join("args")).unwrap();
        let asked = asked.lines().last().unwrap();
        assert!(
            asked.contains("--reverse --lines all ") && asked.contains("--priority 0..3") && asked.contains(" + _COMM=exampled + "),
            "{asked}"
        );

        // not wanted any more, and a journal that cannot be read
        assert!(problems_from(&program, &packages, NOW, &TimeZone::UTC, &AtomicBool::new(true)).unwrap().is_none());
        let broken = stand_in(&dir, "broken", "echo 'Failed to open the journal' >&2; exit 1");
        assert_eq!(problems_from(&broken, &packages, NOW, &TimeZone::UTC, &go).unwrap_err(), "journalctl: Failed to open the journal");
        assert!(problems_from("/no/such/journalctl", &packages, NOW, &TimeZone::UTC, &go).unwrap_err().starts_with("Couldn't start"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// How long a big journal takes: `cargo test --release a_big_journal -- --ignored --nocapture`.
    #[test]
    #[ignore = "measures; run it by name in a release build"]
    fn a_big_journal() {
        let dir = folder("big");
        let file = dir.join("journal");
        std::fs::write(&file, (0..300_000).map(|i| error_of(i, 300_000)).collect::<String>()).unwrap();
        let program = journal_of(&dir, &file, "");
        let began = Instant::now();
        let f = problems_from(&program, &dir.join("none"), NOW, &TimeZone::UTC, &AtomicBool::new(false)).unwrap().unwrap();
        println!(
            "{} entries, {} problems in {:?}, {} MB",
            f.entries,
            f.problems.len(),
            began.elapsed(),
            file.metadata().unwrap().len() / 1_000_000
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(f.problems.len(), 5);
    }
}
