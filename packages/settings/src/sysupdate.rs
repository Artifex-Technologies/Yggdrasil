//! Settings > General > Software update: a big update icon with a badge (up to date, updates waiting, approved), "You're up to
//! date" or "5 updates available" with "Last checked: Today, 2:14 PM", Check for updates; then More options: Available updates
//! (each update with its versions, size and repository, grouped), Pause updates (a week without automatic checks:
//! `yggdrasil_updates::pause`, which Agora honours too), Update history (every package transaction from pacman's log) and App
//! Updates (Agora's Updates), and Help with updates.
//!
//! - **Check**: Agora's own checker (packages/updates, shared): a private pacman database in the session's runtime folder is
//!   refreshed without root, as checkupdates does, so pacman's own databases are never written or locked and a terminal's
//!   `pacman -Syu` works as before. It runs when the page opens if the last check is more than 15 minutes old and updates are
//!   not paused, and on "Check for updates"; never in the background, never on a timer. It also asks the operating system which
//!   packages joined it and are not here (`joined`): without any update they are what waits ("1 new package available").
//! - **Kept** between openings in `$XDG_STATE_HOME/yggdrasil/system-updates` (`~/.local/state`; a few lines: "checked
//!   SECONDS", "download BYTES", "offline" when the list is not the servers' own, with "not-refreshed" or "not-asked" after it
//!   when that is not theirs to answer for, "joined N" when some packages did, then one "name old -> new SIZE REPO" per update,
//!   with "replaces:NAME,NAME" after it when it comes in the place of others),
//!   so the page shows the last answer at once. An answer given while another update check was still running (busy) is
//!   shown but not kept: the next opening shows the answer kept before, and checks as it would for that one (missing
//!   or over 15 minutes old, and updates not paused). Only Settings reads or writes the file, and it is not in the cache, which
//!   a sandboxed app can be given (Flatpak's xdg-cache). It is written whole beside its place and renamed in, never through a
//!   link left at its name, and read back only when it is 1 MiB at most, an update line kept only when its name and versions
//!   hold nothing a package's never have (as `pacman -Qu`'s).
//! - **Installing** is Agora's (its Updates page: one administrator password, its progress and cancel); Settings runs no
//!   package command itself.
//! - **Validated before installing**: Sarina (an optional component) is to try updates in a Limbo guest first (her
//!   limbo-validate, with a profile I write). The hook is `validation`: the assistant's integration may name a file
//!   (`update_verdict`) whose first line is "approved" or "held", followed by the "name old -> new" lines it tried. A verdict
//!   counts only for exactly the updates available now. Only "approved" turns Check for updates into Install updates. An
//!   assistant that names no such file does not try updates, and the page says nothing about it.
//! - **Update history** is pacman's log read by `yggdrasil_updates::history` (a module of its own, which an assistant can use
//!   to tell which update came before a problem), read when the page is opened.
//!
//! A made-up system (fixture) answers from its `run` entries "pacman -Qu", "pacman -Sup --print-format %n %r %s" and "cat
//! /var/log/pacman.log", and keeps nothing.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use yggdrasil_conf::integrations::{self, Integration};
use yggdrasil_updates::history::{self, Transaction};
use yggdrasil_updates::{add_sizes, parse_download, parse_updates, plain_update, Asked, Update};

/// A check older than this is done again when the page opens.
pub const STALE_SECS: i64 = 15 * 60;

/// How many transactions Update history shows (the newest).
pub const HISTORY_MAX: usize = 300;

/// Which part of Software update is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sub {
    #[default]
    Main,
    Available,
    History,
    /// Firmware for the computer's devices, through fwupd (firmware.rs).
    Firmware,
}

/// What the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// When the repositories were last asked (seconds since 1970); 0: never.
    pub checked: i64,
    pub updates: Vec<Update>,
    /// Bytes still to download (what pacman's cache holds counts nothing).
    pub download: u64,
    /// Whether the update servers answered that time, and why not: the list is then what the lists at hand knew. An answer
    /// given while another update check (Agora's, or another window's) was still running (Asked::Busy) is never kept (keep).
    pub asked: Asked,
    /// How many packages joined the operating system and are not on this computer: Agora installs them (YGG-353).
    pub joined: usize,
    /// Read when the page opens or checks, not kept.
    pub validation: Validation,
}

impl State {
    /// Whether the page should ask again on opening: never checked, over STALE_SECS ago, or later than now (a clock set back).
    /// Saturating, as the time is read back from a file.
    pub fn stale(&self, now: i64) -> bool {
        self.checked == 0 || now.saturating_sub(self.checked) > STALE_SECS || now < self.checked
    }
}

/// Whether the available updates were tried in a Limbo guest before installing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Validation {
    /// No assistant, or one that names no `update_verdict` file (it does not try updates): nothing is said about it.
    #[default]
    Hidden,
    /// The assistant (its name) has no verdict on these updates.
    NotYet(String),
    Approved(String),
    Held(String),
}

impl Validation {
    pub fn note(&self) -> Option<String> {
        match self {
            Validation::Hidden => None,
            Validation::NotYet(n) => Some(format!("Not tested yet. {n}'s update check comes later.")),
            Validation::Approved(n) => Some(format!("Tested by {n} in a Limbo guest. You can install these updates.")),
            Validation::Held(n) => Some(format!("Held back by {n} after testing in a Limbo guest")),
        }
    }
}

/// An assistant's verdict file for `updates`: Some(true) "approved", Some(false) "held", None when it is about other updates
/// (or says neither).
pub fn verdict(text: &str, updates: &[Update]) -> Option<bool> {
    let mut lines = text.lines();
    let word = lines.next()?.trim();
    let mut tried: Vec<(String, String, String)> =
        parse_updates(&lines.collect::<Vec<_>>().join("\n"), false).into_iter().map(|u| (u.name, u.old, u.new)).collect();
    let mut now: Vec<(String, String, String)> = updates.iter().map(|u| (u.name.clone(), u.old.clone(), u.new.clone())).collect();
    tried.sort();
    now.sort();
    if updates.is_empty() || tried != now {
        return None;
    }
    match word {
        "approved" => Some(true),
        "held" => Some(false),
        _ => None,
    }
}

/// The hook for validated updates: the assistant's integration (kind "assistant") and its `update_verdict` file. An assistant
/// that names no such file does not try updates: nothing is said about it.
pub fn validation(updates: &[Update]) -> Validation {
    validation_from(yggdrasil_conf::integrations::first("assistant").as_ref(), updates)
}

fn validation_from(i: Option<&yggdrasil_conf::integrations::Integration>, updates: &[Update]) -> Validation {
    let Some((i, file)) = i.and_then(|i| Some((i, i.path("update_verdict")?))) else { return Validation::Hidden };
    let name = i.get("name").unwrap_or("The assistant").to_string();
    match std::fs::read_to_string(file).ok().and_then(|t| verdict(&t, updates)) {
        Some(true) => Validation::Approved(name),
        Some(false) => Validation::Held(name),
        None => Validation::NotYet(name),
    }
}

/// What stands before the names of the packages an update replaces, in the kept answer.
const REPLACES: &str = "replaces:";

/// The kept answer, as `kept_text` writes it. Lines it does not know are skipped, and so is an update line whose name or
/// versions hold anything a package's never have (yggdrasil_updates::plain_update, the rule `pacman -Qu`'s lines are read by).
pub fn parse_kept(text: &str) -> State {
    let mut s = State::default();
    for l in text.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w.as_slice() {
            ["checked", t] => s.checked = t.parse().unwrap_or(0),
            ["download", b] => s.download = b.parse().unwrap_or(0),
            ["offline"] => s.asked = Asked::NoAnswer,
            // after "offline", which an older Settings reads
            ["not-refreshed"] => s.asked = Asked::Failed,
            ["not-asked"] => s.asked = Asked::Not,
            ["joined", n] => s.joined = n.parse().unwrap_or(0),
            [name, old, "->", new, rest @ ..] if plain_update(name, old, new) => {
                let replaces = rest.iter().find_map(|w| w.strip_prefix(REPLACES)).unwrap_or_default().split(',');
                s.updates.push(Update {
                    name: name.to_string(),
                    old: old.to_string(),
                    new: new.to_string(),
                    aur: false,
                    size: rest.first().and_then(|v| v.parse().ok()).unwrap_or(0),
                    repo: rest.get(1).filter(|r| !r.starts_with(REPLACES)).map(|r| r.to_string()).unwrap_or_default(),
                    replaces: replaces.filter(|n| !n.is_empty() && plain_update(n, "", "")).map(str::to_string).collect(),
                })
            }
            _ => {}
        }
    }
    s
}

pub fn kept_text(s: &State) -> String {
    let mut t = format!("checked {}\ndownload {}\n", s.checked, s.download);
    match s.asked {
        Asked::NoAnswer => t.push_str("offline\n"),
        Asked::Failed => t.push_str("offline\nnot-refreshed\n"),
        Asked::Not => t.push_str("offline\nnot-asked\n"),
        Asked::Answered | Asked::Busy => {}
    }
    if s.joined > 0 {
        t.push_str(&format!("joined {}\n", s.joined));
    }
    for u in &s.updates {
        t.push_str(format!("{} {} -> {} {} {}", u.name, u.old, u.new, u.size, u.repo).trim_end());
        if !u.replaces.is_empty() {
            t.push_str(&format!(" {REPLACES}{}", u.replaces.join(",")));
        }
        t.push('\n');
    }
    t
}

/// Where the answer is kept, from the environment `env` (std::env::var_os in use): `system-updates` in the user's state
/// folder (yggdrasil_updates::state_folder), which only Settings reads and writes. Not in the cache: a sandboxed app can be
/// given the user's cache (Flatpak's xdg-cache), and could leave an answer there that stops the page from checking.
fn kept_path(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(yggdrasil_updates::state_folder(env)?.join("system-updates"))
}

/// The most of a kept answer read back: a few lines, then one of about 50 to 70 bytes for each update. A mass rebuild of a
/// large install is well over a thousand, and an answer over this is never read back (the page would say "Not checked yet"
/// and check on every opening), so it allows some fifteen thousand.
const KEPT_MAX: u64 = 1024 * 1024;

/// The answer kept at `path`, read back (parse_kept) when it is KEPT_MAX bytes at most; None when there is none, or a
/// longer one (then the page checks again).
fn read_kept(path: &Path) -> Option<State> {
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(KEPT_MAX + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= KEPT_MAX).then(|| parse_kept(&text))
}

/// The last answer kept (quick: one small file). A made-up system has none, so the page checks.
pub fn kept() -> State {
    let mut s = if crate::fixture::get().is_some() {
        State::default()
    } else {
        kept_path(|var| std::env::var_os(var)).and_then(|p| read_kept(&p)).unwrap_or_default()
    };
    s.validation = validation(&s.updates);
    s
}

/// How many packages joined the operating system and are not here, by the command one of its `packages` files names
/// (yggdrasil_updates::joined).
fn joined(files: &[Integration]) -> usize {
    let command = files.iter().filter(|i| i.kind == "packages").find_map(|i| i.command("joined"));
    command.map_or(0, |c| yggdrasil_updates::joined::names(&c).len())
}

/// Asks the repositories (needs the network; a few seconds, on a thread of its own) and keeps the answer.
pub fn check() -> State {
    if crate::fixture::get().is_some() {
        let mut updates = parse_updates(&crate::sys::run("pacman", &["-Qu"]).unwrap_or_default(), false);
        let d = parse_download(&crate::sys::run("pacman", &["-Sup", "--print-format", "%n %r %s"]).unwrap_or_default());
        let download = add_sizes(&mut updates, &d);
        let validation = validation(&updates);
        return State { checked: yggdrasil_updates::pause::now(), updates, download, asked: Asked::Answered, joined: 0, validation };
    }
    let c = yggdrasil_updates::check_repos(true);
    let validation = validation(&c.updates);
    let checked = yggdrasil_updates::pause::now();
    let joined = joined(&integrations::all());
    let s = State { checked, updates: c.updates, download: c.download, asked: c.asked, joined, validation };
    if let Some(p) = kept_path(|var| std::env::var_os(var)) {
        let _ = keep(&p, &s);
    }
    s
}

/// The answer `s` kept at `path` (kept_path): written whole beside it and renamed in (yggdrasil_updates::write_whole), never
/// through a link left at its name, which would have a file of the user's (~/.bashrc) written over. A busy answer is not
/// kept, and the one kept before stays: it is what another check had at hand in the middle of its own, and kept, the page
/// would show it for STALE_SECS. The next opening shows the one kept before, and checks as it would for that one (missing or
/// over STALE_SECS old, and updates not paused).
fn keep(path: &Path, s: &State) -> std::io::Result<()> {
    if s.asked == Asked::Busy {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    yggdrasil_updates::write_whole(path, |mut f| f.write_all(kept_text(s).as_bytes()))
}

/// Update history: the newest transactions in pacman's log (on a thread of its own: the log can be a few megabytes).
pub fn history() -> Vec<Transaction> {
    let text = if crate::fixture::get().is_some() {
        crate::sys::run("cat", &[history::LOG]).unwrap_or_default()
    } else {
        std::fs::read_to_string(history::LOG).unwrap_or_default()
    };
    history::recent(&text, HISTORY_MAX)
}

/// The big line: up to date (only when the update servers said so, YGG-497), how many updates, else how many packages joined
/// the operating system, or checking.
pub fn headline(s: &State, checking: bool) -> String {
    match (s.updates.len(), s.joined) {
        _ if checking => "Checking for updates…".to_string(),
        (0, _) if s.checked == 0 => "Not checked yet".to_string(),
        (0, 1) => "1 new package available".to_string(),
        (0, n) if n > 0 => format!("{n} new packages available"),
        (0, _) if s.asked != Asked::Answered => "No known updates".to_string(),
        (0, _) => "You're up to date".to_string(),
        (1, _) => "1 update available".to_string(),
        (n, _) => format!("{n} updates available"),
    }
}

/// What the Available updates row and page say when the list is empty: none, only when the update servers said so.
pub fn none_line(s: &State) -> &'static str {
    match s.asked {
        _ if s.checked == 0 => "Not checked yet",
        _ if s.joined > 0 => "Only new packages. Install them in Agora.",
        Asked::Answered => "None right now",
        _ => "None known",
    }
}

/// The line under it: "Last checked: today at 2:14 PM", and why the list is not the update servers' own when it is not
/// (Asked::note).
pub fn last_checked(s: &State, now: i64, clock_24h: bool) -> String {
    if s.checked == 0 {
        return "Last checked: never".into();
    }
    let when = checked_at(s.checked, now, clock_24h);
    match s.asked.note() {
        Some(why) => format!("Last checked: {when} ({why})"),
        None => format!("Last checked: {when}"),
    }
}

/// "today at 10:42 AM" (or "today at 10:42"), "yesterday at 10:42 AM", else "Nov 12" ("12 Nov" where the day is written first).
pub fn checked_at(t: i64, now: i64, clock_24h: bool) -> String {
    let tz = jiff::tz::TimeZone::system();
    let (Ok(at), Ok(today)) = (jiff::Timestamp::from_second(t), jiff::Timestamp::from_second(now)) else { return String::new() };
    let (at, today) = (at.to_zoned(tz.clone()), today.to_zoned(tz));
    let clock = if clock_24h { at.strftime("%H:%M").to_string() } else { at.strftime("%-I:%M %p").to_string() };
    match (today.date() - at.date()).get_days() {
        0 => format!("today at {clock}"),
        1 => format!("yesterday at {clock}"),
        _ => at.strftime(yggdrasil_conf::dates::day()).to_string(),
    }
}

/// A time as pacman's log writes it ("2026-11-15T18:40:12-0700", this computer's clock then) for a person: "Nov 15, 2026, 18:40", by
/// the region and the desktop's clock. What is no such time stays as it is.
pub fn logged_at(time: &str, clock_24h: bool) -> String {
    let Some(at) = time.get(..19).and_then(|t| t.parse::<jiff::civil::DateTime>().ok()) else { return time.to_string() };
    let clock = if clock_24h { "%H:%M" } else { "%-I:%M %p" };
    at.strftime(&format!("{}, {clock}", yggdrasil_conf::dates::day_year())).to_string()
}

/// A day, for "Paused until Mon Nov 24".
pub fn day(t: i64) -> String {
    jiff::Timestamp::from_second(t)
        .map(|ts| ts.to_zoned(jiff::tz::TimeZone::system()).strftime(yggdrasil_conf::dates::bar()).to_string())
        .unwrap_or_default()
}

/// The groups Available updates shows, in order: the kernel, drivers and firmware, the base system, then the rest.
pub fn group(u: &Update) -> &'static str {
    let n = u.name.as_str();
    let kernel = n == "linux" || n.starts_with("linux-") && !n.starts_with("linux-firmware") && !n.starts_with("linux-api");
    let driver = n.starts_with("linux-firmware")
        || n.starts_with("nvidia")
        || n.starts_with("lib32-nvidia")
        || n.contains("mesa")
        || n.starts_with("vulkan-")
        || n.starts_with("lib32-vulkan-")
        || n.starts_with("xf86-video-")
        || n.ends_with("-dkms")
        || n.ends_with("-ucode");
    if kernel {
        "Kernel"
    } else if driver {
        "Drivers and firmware"
    } else if u.repo.split('-').any(|w| w == "core") {
        "System"
    } else {
        "Apps and libraries"
    }
}

pub const GROUPS: [&str; 4] = ["Kernel", "Drivers and firmware", "System", "Apps and libraries"];

#[cfg(test)]
mod tests {
    use super::*;

    fn up(name: &str, old: &str, new: &str) -> Update {
        Update { name: name.into(), old: old.into(), new: new.into(), ..Update::default() }
    }

    /// A folder of the test's own, empty.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("settings-sysupdate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The environment `vars` (name and value), as std::env::var_os reads it.
    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |var| vars.iter().find(|(name, _)| *name == var).map(|(_, value)| OsString::from(value))
    }

    #[test]
    fn the_kept_answer_reads_back() {
        let mut k = up("linux", "6.17.1-1", "6.17.2-1");
        k.size = 152_000_000;
        k.repo = "core".into();
        let s = State {
            checked: 1_763_400_000,
            updates: vec![k, up("mesa", "1:25.2-1", "1:25.3-1")],
            download: 182_000_000,
            asked: Asked::NoAnswer,
            joined: 2,
            validation: Validation::Hidden,
        };
        for asked in [Asked::Answered, Asked::NoAnswer, Asked::Failed, Asked::Not] {
            let s = State { asked, ..s.clone() };
            assert_eq!(parse_kept(&kept_text(&s)), s);
            assert_eq!(kept_text(&s).contains("\noffline\n"), asked != Asked::Answered, "an older Settings is not told up to date");
        }
        assert_eq!(parse_kept(""), State::default());
        let odd = parse_kept("checked soon\ndownload -5\nnoise\nzlib 1.3-1 -> 1.3.1-1\n");
        assert_eq!((odd.checked, odd.download, odd.updates.len()), (0, 0, 1));
    }

    /// YGG-542: a package that comes in the place of others is an update like any: counted, and read back with what it replaces,
    /// also when its repository is not known. An older Settings reads the line without it.
    #[test]
    fn a_package_that_replaces_others_is_an_update() {
        let replacing = |repo: &str| {
            let replaces = vec!["notes".to_string(), "notes-cli".to_string()];
            Update { size: 319, repo: repo.into(), replaces, ..up("saga-git", "1.0-1", "1.1-1") }
        };
        for repo in ["os", ""] {
            let s = State { checked: 5, updates: vec![replacing(repo), up("zlib", "1.3-1", "1.3.1-1")], ..State::default() };
            assert_eq!(parse_kept(&kept_text(&s)), s);
        }
        let s = State { checked: 5, updates: vec![replacing("os")], ..State::default() };
        assert!(kept_text(&s).contains("\nsaga-git 1.0-1 -> 1.1-1 319 os replaces:notes,notes-cli\n"));
        assert_eq!(headline(&s, false), "1 update available");
        assert_eq!(s.updates[0].change(), "1.0-1 -> 1.1-1, replaces notes and notes-cli");
        let odd = parse_kept("saga-git 1 -> 2 0 os replaces:$(reboot),notes,,-rf\n");
        assert_eq!(odd.updates[0].replaces, ["notes"]);
    }

    /// An update line read back holds only names and versions (YGG-496), by the rule `pacman -Qu`'s lines are read by: one
    /// with shell syntax, a path or an option is dropped, and takes no other line with it.
    #[test]
    fn a_kept_answer_holds_only_names_and_versions() {
        let s = parse_kept(
            "checked 5\nevil$(reboot) 1 -> 2 0 core\nmesa 1 -> 2;sh 0 extra\n../../.bashrc 1 -> 2\n-rf 1 -> 2\n\
             zlib 1.3-1 -> 1.3.1-1 10 core\nevil 1`id` -> 2\n",
        );
        assert_eq!(s.updates.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), ["zlib"]);
        assert_eq!((s.checked, s.updates[0].size, s.updates[0].repo.as_str()), (5, 10, "core"));
    }

    /// An answer is read back only when it is 1 MiB at most (YGG-496): a longer one is not used, and the page checks again.
    /// The answer to a mass rebuild of a large install (here two thousand updates, some 140 kB) is read back.
    #[test]
    fn a_kept_answer_is_read_back_up_to_1_mib() {
        let d = scratch("long");
        let path = d.join("system-updates");
        let mut text = "checked 1763400000\n".to_string();
        text.push_str(&"#".repeat(KEPT_MAX as usize - text.len() - 1));
        text.push('\n');
        std::fs::write(&path, &text).unwrap();
        assert_eq!(read_kept(&path).map(|s| s.checked), Some(1_763_400_000), "1 MiB");
        text.push('\n');
        std::fs::write(&path, &text).unwrap();
        assert_eq!(read_kept(&path), None, "a byte more");
        assert_eq!(read_kept(&d.join("missing")), None);
        let rebuilt = |i: u32| {
            let mut u = up(&format!("lib32-rebuilt-{i}"), "1:25.2.6-1", "1:25.3.0-1");
            (u.size, u.repo) = (152_000_000, "cachyos-extra-v3".into());
            u
        };
        let rebuild = State { checked: 1_763_400_000, updates: (0..2_000).map(rebuilt).collect(), ..State::default() };
        keep(&path, &rebuild).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 100_000, "some 140 kB");
        // compared whole, but not printed whole when it fails
        assert!(read_kept(&path).is_some_and(|back| back == rebuild), "a mass rebuild");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A busy answer (another check held the lock past its wait, so this one showed what that one had at hand) is shown but
    /// not kept (YGG-496): kept, the page would show that answer from the middle of another check for 15 minutes. The answer
    /// kept before stays as it was, so the next opening shows it, and checks as it would for it (missing or over 15 minutes
    /// old, and updates not paused).
    #[test]
    fn a_busy_answer_is_not_kept() {
        let d = scratch("busy");
        let path = d.join("yggdrasil/system-updates");
        let updates = vec![up("mesa", "1:25.2-1", "1:25.3-1")];
        let busy = State { checked: 1_763_400_000, updates, asked: Asked::Busy, ..State::default() };
        keep(&path, &busy).unwrap();
        assert!(std::fs::symlink_metadata(&path).is_err(), "nothing kept");
        let before = State { checked: 1_763_300_000, updates: vec![up("linux", "6.17.7-1", "6.17.8-1")], ..State::default() };
        keep(&path, &before).unwrap();
        keep(&path, &busy).unwrap();
        assert_eq!(read_kept(&path), Some(before), "the answer before stays");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The answer is kept in the user's state folder (YGG-496), which only Settings reads and writes: not in the cache, which
    /// a sandboxed app can be given (Flatpak's xdg-cache) and leave an answer in that stops the page from checking.
    /// `$XDG_STATE_HOME` only when it is an absolute path, else `~/.local/state`.
    #[test]
    fn the_answer_is_kept_in_the_state_folder() {
        let all = [("XDG_STATE_HOME", "/state"), ("XDG_CACHE_HOME", "/cache"), ("HOME", "/home/u")];
        assert_eq!(kept_path(env(&all)), Some(PathBuf::from("/state/yggdrasil/system-updates")));
        let relative = [("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "/cache"), ("HOME", "/home/u")];
        assert_eq!(kept_path(env(&relative)), Some(PathBuf::from("/home/u/.local/state/yggdrasil/system-updates")));
        assert_eq!(kept_path(env(&[("XDG_CACHE_HOME", "/cache")])), None);
    }

    /// The answer is kept whole, never written through a link left at its name (YGG-496): a link there to a file of the
    /// user's would have that file written over. The link (and one at the `.part` beside it) is replaced, and its file stays
    /// as it was.
    #[test]
    fn the_kept_answer_is_never_written_through_a_link() {
        let d = scratch("keep");
        let state = d.join("state");
        let path = kept_path(env(&[("XDG_STATE_HOME", state.to_str().unwrap())])).unwrap();
        let rc = d.join("bashrc");
        std::fs::create_dir_all(state.join("yggdrasil")).unwrap();
        std::fs::write(&rc, "mine").unwrap();
        std::os::unix::fs::symlink(&rc, &path).unwrap();
        std::os::unix::fs::symlink(&rc, state.join("yggdrasil/system-updates.part")).unwrap();
        let s = State { checked: 1_763_400_000, updates: vec![up("mesa", "1:25.2-1", "1:25.3-1")], ..State::default() };
        keep(&path, &s).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().is_file(), "the link replaced");
        assert_eq!(read_kept(&path), Some(s));
        assert_eq!(std::fs::read_to_string(&rc).unwrap(), "mine", "the link's file");
        let left: Vec<_> = std::fs::read_dir(state.join("yggdrasil")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["system-updates"], "no .part behind");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn checked_again_on_opening_only_when_old() {
        let s = |checked| State { checked, ..Default::default() };
        assert!(s(0).stale(1_000_000), "never checked");
        assert!(!s(1_000_000).stale(1_000_000 + 60));
        assert!(s(1_000_000).stale(1_000_000 + STALE_SECS + 1));
        assert!(s(1_000_000).stale(999_000), "a clock set back");
        assert!(s(i64::MIN).stale(1_000_000), "a time no check gives, read back: no overflow");
        assert!(s(i64::MAX).stale(1_000_000));
    }

    #[test]
    fn the_header_says_how_many_and_when() {
        let mut s = State::default();
        assert_eq!(headline(&s, false), "Not checked yet");
        assert_eq!(headline(&s, true), "Checking for updates…");
        assert_eq!(last_checked(&s, 100, true), "Last checked: never");
        s.checked = 1_763_400_000;
        assert_eq!(headline(&s, false), "You're up to date");
        assert!(last_checked(&s, s.checked + 60, true).starts_with("Last checked: today at "));
        for asked in [Asked::NoAnswer, Asked::Failed, Asked::Busy, Asked::Not] {
            assert_eq!(headline(&State { asked, ..s.clone() }, false), "No known updates", "{asked:?}: nobody said up to date");
        }
        assert_eq!(none_line(&State::default()), "Not checked yet");
        assert_eq!(none_line(&s), "None right now");
        assert_eq!(none_line(&State { asked: Asked::Not, ..s.clone() }), "None known");
        s.updates = vec![up("a", "1", "2"), up("b", "1", "2")];
        assert_eq!(headline(&s, false), "2 updates available");
        // packages that joined the operating system come with the updates, and are what waits when there are none (YGG-353)
        assert_eq!(headline(&State { joined: 1, ..s.clone() }, false), "2 updates available");
        let new = State { updates: vec![], joined: 1, ..s.clone() };
        assert_eq!(headline(&new, false), "1 new package available");
        assert_eq!(headline(&State { joined: 3, asked: Asked::NoAnswer, ..new.clone() }, false), "3 new packages available");
        assert_eq!(headline(&new, true), "Checking for updates…");
        assert_eq!(none_line(&new), "Only new packages. Install them in Agora.");
        assert_eq!(headline(&State { checked: 0, ..new }, false), "Not checked yet");
        s.asked = Asked::NoAnswer;
        assert!(last_checked(&s, s.checked + 60, true).ends_with("(an update server didn't respond)"));
        // nobody asked them (YGG-497): not their fault
        s.asked = Asked::Not;
        let line = last_checked(&s, s.checked + 60, true);
        assert!(line.ends_with("(the update servers weren't contacted, so the package lists may be out of date)"), "{line}");
        s.asked = Asked::Busy;
        assert!(last_checked(&s, s.checked + 60, true).ends_with("(another update check was still running)"));
        assert!(
            checked_at(s.checked, s.checked + 86_400, true).starts_with("yesterday at ")
                || checked_at(s.checked, s.checked + 86_400, true).starts_with("today at ")
        );
        assert_eq!(checked_at(s.checked, s.checked + 3 * 86_400, true).split(' ').count(), 2, "a date: \"Nov 17\"");
        assert!(checked_at(s.checked, s.checked, false).ends_with('M'), "12-hour clock");
        assert_eq!(day(s.checked).split(' ').count(), 3, "\"Mon, Nov 17\"");
    }

    #[test]
    fn the_history_writes_its_times_as_the_region_does() {
        let day = if yggdrasil_conf::dates::month_first() { "Nov 15, 2026" } else { "15 Nov 2026" };
        assert_eq!(logged_at("2026-11-15T18:40:12-0700", true), format!("{day}, 18:40"));
        assert_eq!(logged_at("2026-11-15T18:40:12-0700", false), format!("{day}, 6:40 PM"));
        for odd in ["", "2026-11-15", "sometime yesterday, or the day before"] {
            assert_eq!(logged_at(odd, true), odd);
        }
    }

    /// YGG-353: whichever of the operating system's `packages` files names the command, it is asked (Labyrinth's first one, by
    /// name, is its catalog's and does not).
    #[test]
    fn what_joined_the_system_is_counted_by_any_packages_file() {
        let d = scratch("joined");
        assert_eq!(joined(&integrations::all_in(std::slice::from_ref(&d))), 0, "no operating system says anything");
        let file = |name: &str, text: &str| std::fs::write(d.join(name), text).unwrap();
        file("a-assistant.conf", "kind = assistant\njoined = /bin/echo not-this\n");
        file("os-packages.conf", "kind = packages\nname = OS\n");
        file("os-tools.conf", &format!("kind = packages\njoined = /bin/cat {}/joined\n", d.display()));
        file("joined", "saga-git\ngparted\n");
        assert_eq!(joined(&integrations::all_in(std::slice::from_ref(&d))), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn updates_are_grouped() {
        let g = |n: &str, repo: &str| {
            let mut u = up(n, "1", "2");
            u.repo = repo.into();
            group(&u)
        };
        assert_eq!(g("linux", "core"), "Kernel");
        assert_eq!(g("linux-zen-headers", "extra"), "Kernel");
        assert_eq!(g("linux-firmware-intel", "core"), "Drivers and firmware");
        assert_eq!(g("nvidia-open-dkms", "extra"), "Drivers and firmware");
        assert_eq!(g("lib32-mesa", "multilib"), "Drivers and firmware");
        assert_eq!(g("intel-ucode", "extra"), "Drivers and firmware");
        assert_eq!(g("glibc", "core"), "System");
        assert_eq!(g("glibc", "cachyos-core-v3"), "System");
        assert_eq!(g("linux-api-headers", "core"), "System");
        assert_eq!(g("krita", "extra"), "Apps and libraries");
        assert!(GROUPS.contains(&g("x", "")));
    }

    #[test]
    fn a_verdict_counts_only_for_the_updates_available_now() {
        let now = vec![up("linux", "6.17.7-1", "6.17.8-1"), up("mesa", "1", "2")];
        let tried = "approved\nmesa 1 -> 2\nlinux 6.17.7-1 -> 6.17.8-1\n";
        assert_eq!(verdict(tried, &now), Some(true), "in any order");
        assert_eq!(verdict(&tried.replace("approved", "held"), &now), Some(false));
        assert_eq!(verdict(&tried.replace("approved", "maybe"), &now), None);
        assert_eq!(verdict("approved\nmesa 1 -> 2\n", &now), None, "about fewer updates");
        assert_eq!(verdict("approved\nmesa 1 -> 3\nlinux 6.17.7-1 -> 6.17.8-1\n", &now), None, "about another version");
        assert_eq!(verdict("approved\n", &[]), None, "nothing to install");
        assert_eq!(verdict("", &now), None);
        assert_eq!(Validation::Hidden.note(), None);
        assert_eq!(Validation::NotYet("Sarina".into()).note().as_deref(), Some("Not tested yet. Sarina's update check comes later."));
    }

    #[test]
    fn an_assistant_that_tries_no_updates_says_nothing_about_them() {
        let now = parse_updates("mesa 1 -> 2\n", false);
        let i = |text: &str| yggdrasil_conf::integrations::Integration::parse(std::path::Path::new("/x/assistant.conf"), text);
        assert_eq!(validation_from(None, &now), Validation::Hidden, "no assistant");
        let plain = i("kind = assistant\nname = Sarina\nask = /usr/bin/a\n");
        assert_eq!(validation_from(plain.as_ref(), &now), Validation::Hidden, "no update_verdict: nothing said");
        let tries = i("kind = assistant\nname = Sarina\nask = /usr/bin/a\nupdate_verdict = /nonexistent/ygg-verdict\n");
        assert_eq!(validation_from(tries.as_ref(), &now), Validation::NotYet("Sarina".into()), "it tries them: no verdict yet");
    }
}
