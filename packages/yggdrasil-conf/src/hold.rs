//! What keeps the computer on: a program that holds logind's shutdown or sleep (a "block" inhibitor). Above all the operating
//! system's hold while programs are updated (docs/CONTRACTS.md, "A hold while programs are updated"): a computer switched off in
//! the middle of that may not start any more. The log-out, the session's end, Safe Mode, the login screen, the start menu's Sleep,
//! the idle watch and the battery watch ask here, so all of them know the same holds and say the same.
//!
//! logind alone says whether something holds, asked through `busctl`. How far an update is stands in the file of the operating
//! system's bar item for it; a file that is missing, damaged or odd means only that this is not known. How the last one ended the
//! operating system says too: a note is there, before the hold goes, while something is left to repair (`note`).
//!
//! For a test: `busctl` and `systemctl` are looked up in PATH, YGGDRASIL_HOLD_PROGRESS names the progress file and
//! YGGDRASIL_HOLD_NOTE the note.

use std::collections::HashSet;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::{integrations, power_supply};

/// Who the hold is, as logind lists it, while the operating system installs, updates or removes programs (root's).
pub const UPDATE: &str = "Software update";
/// There exactly while the last update left something to repair (root's, replaced whole): Labyrinth OS's labyrinth-package-hold.
const NOTE: &str = "/run/labyrinth-update-problem.json";
/// How long logind is asked before it counts as silent: it must never keep anybody from switching off.
const MOMENT: Duration = Duration::from_secs(2);
/// logind on the system's bus: its name, its object, its interface.
const LOGIND: [&str; 3] = ["org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager"];

/// What is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Shutdown,
    Sleep,
    /// The computer's own power button, which another program may have taken over.
    PowerButton,
}

/// One program's hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    /// Who holds and why: that program's own words, made safe to show (`plain`). Either may be empty.
    pub who: String,
    pub why: String,
    pub uid: u32,
    /// Programs are being installed, updated or removed.
    pub update: bool,
    /// How many of the update's packages are done, and of how many, when that is known.
    pub far: Option<(u32, u32)>,
}

impl Hold {
    /// What is going on, as a sentence or two.
    pub fn says(&self) -> String {
        match (self.update, self.who.as_str(), self.why.as_str()) {
            (true, ..) => ["Updates in progress.", &self.how_far()].join(" ").trim_end().to_string(),
            (_, _, "") => ended(&format!("Waiting for {}", self.name("an app"))),
            (_, _, why) => format!("{}: {}", self.name("An app"), ended(why)),
        }
    }

    /// Who holds, or `none` where it gave no name.
    fn name<'a>(&'a self, none: &'a str) -> &'a str {
        if self.who.is_empty() {
            none
        } else {
            &self.who
        }
    }

    /// "61 of 290 complete.", or nothing when it is not known.
    pub fn how_far(&self) -> String {
        match self.far {
            Some((done, all)) if done < all => format!("{done} of {all} complete."),
            Some(_) => "Finishing up.".into(),
            None => String::new(),
        }
    }
}

/// What holds, in a sentence or a few: the first program in its own words, and that there are others.
pub fn says(held: &[Hold]) -> String {
    let first = held.first().map(Hold::says).unwrap_or_default();
    [first, others(held)].join(" ").trim_end().to_string()
}

/// That others hold too, beside the first.
pub fn others(held: &[Hold]) -> String {
    match held {
        [] | [_] => String::new(),
        [_, h] => ended(&format!("Also waiting for {}", h.name("another app"))),
        _ => format!("Also waiting for {} other apps.", held.len() - 1),
    }
}

/// A program's own words as a sentence: with one full stop at the end, and none after words that were cut short or that end with
/// another mark (the Chinese and the Arabic ones too).
pub fn ended(words: &str) -> String {
    match words.trim_end_matches(['.', ' ', ':', ',', ';']) {
        words if words.ends_with(['\u{2026}', '!', '?', '\u{3002}', '\u{ff01}', '\u{ff1f}', '\u{61f}']) => words.to_string(),
        words => format!("{words}."),
    }
}

/// A sentence with a capital letter at its start, but a name such as "iPhone" as it is written.
fn capital(sentence: &str) -> String {
    let mut letters = sentence.chars();
    match letters.next() {
        Some(first) if !sentence.split(' ').next().unwrap_or_default().contains(char::is_uppercase) => {
            first.to_uppercase().chain(letters).collect()
        }
        _ => sentence.to_string(),
    }
}

/// How many programs a box names before it counts the rest, and how many letters each may say then.
const NAMED: usize = 3;
const EACH: usize = 60;

/// What holds, for a box: its title, and what stands under that. (No verb follows a program's name: "Files is" reads as a mistake, and
/// "Files are" as another thing.)
pub fn titled(held: &[Hold]) -> (String, String) {
    match held {
        [h, ..] if h.update => ("Updates in progress".into(), [h.how_far(), others(held)].join(" ").trim().to_string()),
        [h] => {
            let why = if h.why.is_empty() { String::new() } else { capital(&ended(&h.why)) };
            (format!("Waiting for {}", h.name("an app")), why)
        }
        _ => {
            let one = |h: &Hold| match plain(&h.why, EACH) {
                why if why.is_empty() => ended(h.name("An app")),
                why => Hold { why, ..h.clone() }.says(),
            };
            let mut all: Vec<String> = held.iter().take(NAMED).map(one).collect();
            if held.len() > NAMED {
                all.push(format!("And {} more.", held.len() - NAMED));
            }
            (format!("Waiting for {} apps", held.len()), all.join(" "))
        }
    }
}

/// What the operating system says of an update after which this computer may not start again: its words, made safe to show
/// (`plain`), and the command that repairs it in a terminal (empty when it could not be read).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub text: String,
    pub command: String,
}

impl Note {
    /// All of it on one line.
    pub fn says(&self) -> String {
        format!("{}. {}{}", self.title, self.text, self.repair(" ", " ", ""))
    }

    /// All of it on a text screen, the command on a line of its own: it is copied by hand.
    pub fn lines(&self) -> String {
        format!("{}. {}{}", self.title, self.text, self.repair("\n", "\n\n    ", "\n"))
    }

    /// What to do with the command, and the command, with these before, between and after them. Nothing when there is none.
    fn repair(&self, before: &str, between: &str, after: &str) -> String {
        if self.command.is_empty() {
            return String::new();
        }
        format!("{before}{TO_FIX}{between}{}{after}", self.command)
    }

    /// The words of the operating system's JSON object. None when it is none, or has not all of them.
    fn read(json: &str) -> Option<Note> {
        let words = |key, max| Some(plain(&text(json, key)?, max)).filter(|w| !w.is_empty());
        // (a command that is cut short is another command)
        let command = words("command", usize::MAX).filter(|c| c.len() <= 200)?;
        Some(Note { title: words("title", 80)?, text: words("text", 1000)?, command })
    }
}

/// What stands before the command that repairs it.
pub const TO_FIX: &str = "To fix this, run this command in a terminal:";

/// What an update left to repair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    pub note: Note,
    /// The note says itself, readable from end to end, that this computer starts all the same: nothing to hold back for.
    pub may_restart: bool,
}

impl Left {
    /// What stands under its title in a notice, which may show no more than the first lines: whether this computer may be switched off,
    /// then the command, then the rest.
    pub fn body(&self) -> String {
        let first = if self.may_restart { "You can still restart." } else { "Don't restart or shut down yet." };
        format!("{first} {}{}", self.note.repair("", " ", "\n"), self.note.text)
    }
}

/// The note of an update after which this computer may not start again. That it is there counts, so one that cannot be read does
/// too. Only one that says itself that this computer may restart is none here.
pub fn note() -> Option<Note> {
    left().filter(|l| !l.may_restart).map(|l| l.note)
}

/// The note of an update that left something to repair, whatever comes of it.
pub fn left() -> Option<Left> {
    let (file, owner) = note_place();
    left_at(&file, owner)
}

/// Where the note is when there is one, and whose file it has to be.
pub fn note_place() -> (PathBuf, u32) {
    match std::env::var_os("YGGDRASIL_HOLD_NOTE") {
        // SAFETY: geteuid cannot fail
        Some(file) => (file.into(), unsafe { libc::geteuid() }),
        None => (NOTE.into(), 0),
    }
}

/// The one at this place, when it is `owner`'s: what somebody else put there is none.
fn left_at(file: &Path, owner: u32) -> Option<Left> {
    let there = || std::fs::symlink_metadata(file).is_ok_and(|m| m.uid() == owner);
    if !there() {
        return None;
    }
    // (it names every package of the update: thousands, when all of them were in it)
    let json = text_of(file, 1 << 20);
    if let Some(note) = json.as_deref().and_then(Note::read) {
        return Some(Left { note, may_restart: json.as_deref().is_some_and(may_restart) });
    }
    let unread = Note {
        title: "Your computer might not start".into(),
        text: "The last update didn't finish correctly, and its details couldn't be read.".into(),
        command: String::new(),
    };
    // (it may have gone while it was read)
    there().then_some(Left { note: unread, may_restart: false })
}

/// What stands in the way of switching off. That logind said nothing is an answer of its own: who takes it for `Free` ends a wait
/// in the middle of an update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// These hold (never none), an update before any other program. While it does, how it ends is not known: also when there is
    /// a note, since the update may be the repair.
    Held(Vec<Hold>),
    /// Nothing holds, and the last update left something to repair before this computer starts again.
    Broken(Note),
    /// Nothing holds and there is no note.
    Free,
    /// logind gave no whole answer within a moment, or there is none.
    Silent,
}

impl Answer {
    /// The same in words.
    pub fn why(&self) -> String {
        match self {
            Answer::Held(held) => says(held),
            Answer::Broken(note) => note.says(),
            Answer::Free => "The system didn't allow it.".into(),
            Answer::Silent => NOT_RESPONDING.into(),
        }
    }
}

/// What is said where logind gives no answer.
pub const NOT_RESPONDING: &str = "The system isn't responding.";

/// What happens to a call that waits (`reboot`, `poweroff`, `hibernate` or a log-out) once nothing in `held` holds any more.
pub fn when_done(verb: &str, held: &[Hold]) -> String {
    format!("{} when {}.", goes(verb), finished(held))
}

/// What a call does, before a time.
pub fn goes(verb: &str) -> &'static str {
    match verb {
        "reboot" => "Your computer will restart",
        "poweroff" => "Your computer will shut down",
        "hibernate" => "Your computer will hibernate",
        _ => "You'll be logged out",
    }
}

/// "it's finished", after "when" or "once": what holds.
pub fn finished(held: &[Hold]) -> &'static str {
    match held {
        [h] if h.update => "the updates are finished",
        [] | [_] => "it's finished",
        _ => "they're finished",
    }
}

/// What stands in the way of `what` now.
pub fn ask(what: What) -> Answer {
    ask_for(what, |_| true)
}

/// The same, of the holds that `matters` lets count.
pub fn ask_for(what: What, matters: impl Fn(&Hold) -> bool) -> Answer {
    match holding(what, matters) {
        // (asked for after logind: it is there before the hold goes)
        Answer::Free => note().map_or(Answer::Free, Answer::Broken),
        answer => answer,
    }
}

/// Why logind refused `what`. (The note is no reason of logind's.)
pub fn refused(what: What) -> String {
    holding(what, |_| true).why()
}

/// What logind says holds `what`.
fn holding(what: What, matters: impl Fn(&Hold) -> bool) -> Answer {
    let until = Instant::now() + MOMENT;
    loop {
        let list = inhibitors(until.saturating_duration_since(Instant::now()));
        if let Some(mut held) = list.and_then(|l| holds(&l, what, progress)) {
            held.retain(&matters);
            return if held.is_empty() { Answer::Free } else { Answer::Held(held) };
        }
        // once more after a moment: an update may be replacing busctl or a library of it right now
        let again = Duration::from_millis(300);
        if Instant::now() + again >= until {
            return Answer::Silent;
        }
        std::thread::sleep(again);
    }
}

/// Sends the computer to sleep (`suspend` or `hibernate`). When it was refused: why.
pub fn sleep(verb: &str) -> Result<(), String> {
    let done = Command::new("systemctl").arg(verb).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if done.is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err(refused(What::Sleep))
    }
}

/// The note, when a computer that goes to sleep by itself only suspends because of it: a hibernated one has to start again, and
/// nobody is there to ask. Not on a battery that is almost empty, which would end the suspended session for certain. `root`: "/".
pub fn only_suspend(root: &Path) -> Option<Note> {
    note().filter(|_| !power_supply::almost_empty(root))
}

/// What the computer's own power button is set to do, `poweroff` or `reboot`, and what holds that, so that logind has refused it
/// without a word. logind answers the button by itself: with nothing in the way there is nothing to do here. None also when logind is
/// silent, when another program has taken the button over, and when the button is set to anything else.
pub fn power_button() -> Option<(&'static str, Vec<Hold>)> {
    let Answer::Held(held) = holding(What::Shutdown, |_| true) else { return None };
    if holding(What::PowerButton, |_| true) != Answer::Free {
        return None;
    }
    let set = busctl(&[&["--system", "get-property"], &LOGIND[..], &["HandlePowerKey"]].concat(), MOMENT)?;
    match words(&set).as_slice() {
        [kind, set] if kind == "s" => ["poweroff", "reboot"].into_iter().find(|verb| set == verb).map(|verb| (verb, held)),
        _ => None,
    }
}

/// Takes this process out of the unit it was started in, into one of its own. A restart can wait for an update for a long time, and
/// what is left in the panel's unit ends when the panel does. It still ends with the session. Where there is no user manager, or it
/// does not answer, the process stays where it is. A terminal that it was started from is one of the windows that it closes: that ends
/// neither this process nor what it starts.
pub fn leave_the_unit() {
    // SAFETY: no handler is set, and nothing else in this process minds the signal
    unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
    let me = std::process::id().to_string();
    let manager = ["org.freedesktop.systemd1", "/org/freedesktop/systemd1", "org.freedesktop.systemd1.Manager"];
    let scope = format!("yggdrasil-logout-{me}.scope");
    let start = ["StartTransientUnit", "ssa(sv)a(sa(sv))", &scope, "fail"];
    let with =
        ["3", "PIDs", "au", "1", &me, "PartOf", "as", "1", "graphical-session.target", "CollectMode", "s", "inactive-or-failed", "0"];
    busctl(&[&["--user", "call"], &manager[..], &start, &with].concat(), MOMENT);
}

/// logind's list of inhibitors, when it comes within `wait`.
fn inhibitors(wait: Duration) -> Option<String> {
    busctl(&[&["--system", "call"], &LOGIND[..], &["ListInhibitors"]].concat(), wait)
}

/// What `busctl` prints, when all of it comes within `wait` and it ends well.
fn busctl(args: &[&str], wait: Duration) -> Option<String> {
    let mut child = Command::new("busctl").args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = vec![];
        // far more than logind can say: its answer is one D-Bus message, 128 MiB at most, of which busctl writes a byte as four
        // at most. A list cut short could hide the update
        let _ = out.take(1 << 30).read_to_end(&mut text);
        let _ = tx.send(text);
    });
    let text = rx.recv_timeout(wait);
    if text.is_err() {
        let _ = child.kill();
    }
    let ended_well = child.wait().is_ok_and(|s| s.success());
    text.ok().filter(|_| ended_well).map(|t| String::from_utf8_lossy(&t).into_owned())
}

/// The holds on `what` in logind's list (`a(ssssuu) COUNT`, then for each: what, who, why, mode, uid, pid). Only "block" holds
/// anything: "delay" makes logind wait a few seconds, and "block-weak" does not hold back the person at the computer. None when
/// that is not a whole list: what is missing could be the update.
fn holds(list: &str, what: What, far: impl Fn() -> Option<(u32, u32)>) -> Option<Vec<Hold>> {
    let words = words(list);
    let (kind, entries) = words.split_at_checked(2)?;
    let (entries, rest) = entries.as_chunks::<6>();
    if kind[0] != "a(ssssuu)" || kind[1].parse() != Ok(entries.len()) || !rest.is_empty() {
        return None;
    }
    let name = match what {
        What::Shutdown => "shutdown",
        What::Sleep => "sleep",
        What::PowerButton => "handle-power-key",
    };
    // (words without a letter or a digit say nothing)
    let said = |text: &str, max| Some(plain(text, max)).filter(|t| t.contains(char::is_alphanumeric)).unwrap_or_default();
    let mut held = entries
        .iter()
        .filter(|e| e[3] == "block" && e[0].split(':').any(|w| w == name))
        .map(|e| {
            let uid = e[4].parse().ok()?;
            let update = uid == 0 && e[1] == UPDATE;
            let far = if update { far() } else { None };
            Some(Hold { who: said(&e[1], 60), why: said(&e[2], 160), uid, update, far })
        })
        .collect::<Option<Vec<Hold>>>()?;
    held.sort_by_key(|h| !h.update);
    // a program that holds several times is one
    let mut seen = HashSet::new();
    held.retain(|h| seen.insert((h.update, h.uid, h.who.clone())));
    Some(held)
}

/// The words of a line of busctl's: numbers and names as they are, strings in quotes with C's escapes (every byte that is not
/// plain ASCII as three octal digits).
fn words(line: &str) -> Vec<String> {
    let mut b = line.bytes().peekable();
    let mut words = vec![];
    while let Some(c) = b.next() {
        let mut word = vec![];
        match c {
            c if c.is_ascii_whitespace() => continue,
            b'"' => {
                while let Some(c) = b.next().filter(|c| *c != b'"') {
                    if c != b'\\' {
                        word.push(c);
                        continue;
                    }
                    match b.next().unwrap_or(b'\\') {
                        d @ b'0'..=b'7' => {
                            let mut code = u32::from(d - b'0');
                            for _ in 0..2 {
                                if let Some(d) = b.next_if(|d| (b'0'..=b'7').contains(d)) {
                                    code = code * 8 + u32::from(d - b'0');
                                }
                            }
                            word.push(code as u8);
                        }
                        // the other control characters: a space each, and `plain` shows no others
                        b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' => word.push(b' '),
                        c => word.push(c),
                    }
                }
            }
            c => {
                word.push(c);
                while let Some(c) = b.next_if(|c| !c.is_ascii_whitespace()) {
                    word.push(c);
                }
            }
        }
        words.push(String::from_utf8_lossy(&word).into_owned());
    }
    words
}

/// Another program's words on one line of at most `max` characters, without control characters and without those that are not
/// seen or turn the writing direction round (they could make a line read as something else).
pub fn plain(text: &str, max: usize) -> String {
    let hidden = |c: char| matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).filter(|c| !hidden(*c)).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    text.chars().take(max - 1).chain(['\u{2026}']).collect()
}

/// How far the update is, from the operating system's bar item for it: the one whose file counts `packages` (docs/INTEGRATIONS.md).
fn progress() -> Option<(u32, u32)> {
    let files = match std::env::var_os("YGGDRASIL_HOLD_PROGRESS") {
        Some(f) => vec![PathBuf::from(f)],
        None => integrations::of_kind("bar-item").iter().filter_map(|i| i.path("file")).collect(),
    };
    files.iter().find_map(|f| far(&text_of(f, 64 * 1024)?))
}

/// A plain file's text, nothing of one that is longer than `max` bytes.
pub(crate) fn text_of(file: &Path, max: u64) -> Option<String> {
    let len = std::fs::metadata(file).ok().filter(|m| m.is_file())?.len();
    (len <= max).then(|| std::fs::read_to_string(file).ok())?
}

/// `done` of `packages` in the file's object.
fn far(json: &str) -> Option<(u32, u32)> {
    let (done, all) = (whole(json, "done")?, whole(json, "packages")?);
    (done <= all && all > 0).then_some((done, all))
}

/// Whether a note's own `may_restart` is exactly `true`.
fn may_restart(json: &str) -> bool {
    value(json, "may_restart").and_then(|v| v.strip_prefix("true")).is_some_and(ends)
}

/// The whole number under one of a JSON object's own keys.
fn whole(json: &str, key: &str) -> Option<u32> {
    let rest = value(json, key)?;
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    rest[..digits].parse().ok().filter(|_| ends(&rest[digits..]))
}

/// The text under one of its own keys.
fn text(json: &str, key: &str) -> Option<String> {
    let mut rest = value(json, key)?.strip_prefix('"')?.chars();
    // in JSON's own units: an escape can be half of a character
    let mut text: Vec<u16> = vec![];
    loop {
        let c = match rest.next()? {
            '"' => return String::from_utf16(&text).ok().filter(|_| ends(rest.as_str())),
            '\\' => match rest.next()? {
                'u' => {
                    text.push(u16::from_str_radix(rest.as_str().get(..4)?, 16).ok()?);
                    rest = rest.as_str()[4..].chars();
                    continue;
                }
                'b' | 'f' | 'n' | 'r' | 't' => ' ',
                c => c,
            },
            c => c,
        };
        text.extend_from_slice(c.encode_utf16(&mut [0; 2]));
    }
}

/// Whether a value is over where this begins.
pub(crate) fn ends(json: &str) -> bool {
    json.trim_start().starts_with([',', '}'])
}

/// What stands from the value of one of a JSON object's own keys on (not one of an object inside it).
pub(crate) fn value<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let json = json.trim();
    let b = json.strip_suffix('}')?.as_bytes();
    let (mut depth, mut at, mut last) = (0, 0, "");
    while at < b.len() {
        match b[at] {
            b'"' => {
                let start = at + 1;
                at = start;
                while *b.get(at)? != b'"' {
                    at += if b[at] == b'\\' { 2 } else { 1 };
                }
                last = json.get(start..at)?;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b':' if depth == 1 && last == key => return Some(json[at + 1..].trim_start()),
            _ => {}
        }
        at += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hold of Labyrinth OS's labyrinth-package-hold, as busctl prints it.
    const UPDATING: &str = "\"shutdown:sleep:handle-lid-switch\" \"Software update\" \"Programs are being installed, updated or removed. \
        Switching off now can leave this computer unable to start.\" \"block\" 0 4711";

    fn list(entries: &[&str]) -> String {
        format!("a(ssssuu) {} {}\n", entries.len(), entries.join(" "))
    }

    fn shutdown(entries: &[&str]) -> Vec<Hold> {
        holds(&list(entries), What::Shutdown, || Some((61, 290))).unwrap()
    }

    #[test]
    fn an_update_is_known_by_its_name_and_by_root_and_comes_first() {
        let copy = r#""shutdown" "Minos" "Copying 3 files" "block" 1000 99"#;
        let held = shutdown(&[copy, UPDATING]);
        assert_eq!(held.len(), 2);
        assert!(held[0].update && !held[1].update);
        assert_eq!(held[0].says(), "Updates in progress. 61 of 290 complete.");
        assert_eq!(held[1].says(), "Minos: Copying 3 files.");
        assert_eq!(held[1].far, None, "how far the update is says nothing about a copy");
        // another account's program may call itself the same: it is not the update
        let same = shutdown(&[r#""shutdown" "Software update" "x" "block" 1000 99"#]);
        assert!(!same[0].update && same[0].uid == 1000);
        // for sleep too, and nothing held is nothing
        let sleep = holds(&list(&[UPDATING, copy]), What::Sleep, || None).unwrap();
        assert!(sleep.iter().map(|h| h.says()).eq(["Updates in progress."]));
        assert!(shutdown(&[]).is_empty());
    }

    #[test]
    fn only_what_blocks_the_shutdown_holds_it() {
        let held = shutdown(&[
            r#""sleep" "UPower" "Pause device polling" "delay" 0 77"#,
            r#""shutdown" "Logger" "Writing the end" "delay" 0 78"#,
            r#""shutdown:sleep" "Backup" "Weak" "block-weak" 1000 79"#,
            r#""idle:sleep" "Player" "A film" "block" 1000 80"#,
            r#""handle-lid-switch" "Yggdrasil" "The lid" "block" 1000 81"#,
        ]);
        assert!(held.is_empty(), "{held:?}");
    }

    /// What busctl 262 printed for a made-up list on a private bus (`Ein "\Kopierer" ü`, a direction override, line breaks, a
    /// colour code, a bell, quotes and what looks like the list's own next words).
    #[test]
    fn hostile_words_stay_one_harmless_line() {
        let hostile = r#""shutdown:sleep" "Ein \"\\Kopierer\" \303\274 \342\200\256 x" "line1\nline2\t\033[31m \a \303\251\346\274\242 \" 5 \"block\" 0 1" "block" 1000 4242"#;
        let held = shutdown(&[hostile, UPDATING]);
        assert_eq!(held.len(), 2, "the entry after it is read as well");
        assert_eq!(held[1].who, "Ein \"\\Kopierer\" ü x");
        assert_eq!(held[1].why, "line1 line2 [31m é漢 \" 5 \"block\" 0 1");
        let long = format!("\"shutdown\" \"{}\" \"{}\" \"block\" 1000 5", "w".repeat(5000), "why ".repeat(5000));
        let held = shutdown(&[&long]);
        assert_eq!((held[0].who.chars().count(), held[0].why.chars().count()), (60, 160));
        assert!(held[0].who.ends_with('\u{2026}'));
        assert_eq!(plain(" \u{202e}a\u{2066}\u{200f}b\r\n\0c ", 10), "ab c");
        assert_eq!(plain("run0 re\u{ad}pair", 20), "run0 repair", "a hyphen that is there only where a line breaks");
        // no name and no reason
        assert_eq!(shutdown(&[r#""shutdown" "" " " "block" 1000 5"#])[0].says(), "Waiting for an app.");
    }

    #[test]
    fn only_a_whole_list_says_that_nothing_holds() {
        let copy = r#""shutdown" "Minos" "Copying" "block" 1000 99"#;
        for odd in [
            "",
            "\n",
            "0",
            "a(ssssuu)",
            "a(ssssuu) x",
            "a(ssssuu) -1",
            "as 0",
            "Failed to connect to bus: No such file or directory",
            r#"a(ssssuu) 1 "shutdown" "x" "y"#,
            r#"a(ssssuu) 1 "shutdown" "x\"#,
            &format!("a(ssssuu) 2 {copy}"),
            &format!("a(ssssuu) 2 {copy} \"shutdown:sleep\" \"Software upd"),
            &format!("a(ssssuu) 0 {copy}"),
            &format!("a(ssssuu) 1 {copy} 7"),
            r#"a(ssssuu) 1 "shutdown" "x" "y" "block" root 5"#,
        ] {
            assert_eq!(holds(odd, What::Shutdown, || None), None, "{odd}");
        }
        assert_eq!(holds("a(ssssuu) 0\n", What::Shutdown, || None), Some(vec![]));
    }

    #[test]
    fn everybody_who_holds_is_counted_once() {
        let (copy, backup) = (r#""shutdown" "Minos" "Copying" "block" 1000 99"#, r#""shutdown" "Backup" "Saving" "block" 0 12"#);
        assert_eq!(says(&shutdown(&[copy, copy])), "Minos: Copying.");
        assert_eq!(says(&shutdown(&[copy, backup])), "Minos: Copying. Also waiting for Backup.");
        let nameless = r#""shutdown" "" "x" "block" 1000 99"#;
        assert_eq!(others(&shutdown(&[UPDATING, nameless])), "Also waiting for another app.");
        // the same name from another account is another program
        let same = r#""shutdown" "Minos" "Copying" "block" 1001 98"#;
        let held = shutdown(&[copy, backup, same, UPDATING]);
        assert_eq!(says(&held), "Updates in progress. 61 of 290 complete. Also waiting for 3 other apps.");
        assert_eq!(when_done("reboot", &held), "Your computer will restart when they're finished.");
        assert_eq!(when_done("logout", &shutdown(&[UPDATING])), "You'll be logged out when the updates are finished.");
        assert_eq!(when_done("poweroff", &shutdown(&[copy])), "Your computer will shut down when it's finished.");
        // one full stop, whatever the program wrote
        for (why, shown) in [
            ("Saving.", "Saving."),
            ("Saving...", "Saving."),
            ("Saving\u{2026}", "Saving\u{2026}"),
            ("Save?", "Save?"),
            ("Copying:", "Copying."),
        ] {
            assert_eq!(ended(why), shown);
        }
        let inc = |why: &str| shutdown(&[&format!(r#""shutdown" "Foo Inc." "{why}" "block" 1000 99"#)]);
        assert_eq!(says(&inc("...")), "Waiting for Foo Inc.");
        assert_eq!(super::titled(&inc("saving your work")).1, "Saving your work.");
        assert_eq!(super::titled(&inc("iPhone backup")).1, "iPhone backup.");
        // several with long words: each is cut, so that what comes after them is still seen
        let long = |who: &str| format!(r#""shutdown" "{who}" "{}" "block" 1000 99"#, "why ".repeat(50));
        let text = super::titled(&shutdown(&[&long("A"), &long("B"), &long("C"), copy])).1;
        assert!(text.chars().count() < 210 && text.ends_with("why\u{2026} And 1 more."), "{text}");
        // the title and what stands under it
        let titled = |list: &[&str]| titled(&shutdown(list));
        let pair = |title: &str, text: &str| (title.to_string(), text.to_string());
        assert_eq!(titled(&[UPDATING, copy]), pair("Updates in progress", "61 of 290 complete. Also waiting for Minos."));
        assert_eq!(titled(&[copy]), pair("Waiting for Minos", "Copying."));
        assert_eq!(titled(&[nameless]), pair("Waiting for an app", "X."));
        assert_eq!(titled(&[r#""shutdown" "Minos" "" "block" 1000 99"#]), pair("Waiting for Minos", ""));
        assert_eq!(titled(&[copy, backup]), pair("Waiting for 2 apps", "Minos: Copying. Backup: Saving."));
        let (third, fourth) = (r#""shutdown" "Disks" "" "block" 1000 97"#, same);
        let many = pair("Waiting for 4 apps", "Minos: Copying. Backup: Saving. Disks. And 1 more.");
        assert_eq!(titled(&[copy, backup, third, fourth]), many);
    }

    #[test]
    fn a_note_is_read_as_json_writes_it() {
        let whole = r#"{"packages":["a","title"],"title":"May \"not\" start \u00fc\ud83d\ude00","text":" two\nlines\u202e \\ é ","command":"run0 x \/y" }"#;
        let note = Note::read(whole).unwrap();
        assert_eq!(
            (note.title.as_str(), note.text.as_str(), note.command.as_str()),
            ("May \"not\" start ü😀", "two lines \\ é", "run0 x /y")
        );
        assert_eq!(note.says(), "May \"not\" start ü😀. two lines \\ é To fix this, run this command in a terminal: run0 x /y");
        assert!(note.lines().ends_with(" é\nTo fix this, run this command in a terminal:\n\n    run0 x /y\n"), "{}", note.lines());
        let body = |note: &Note, may_restart| Left { note: note.clone(), may_restart }.body();
        let repair = "To fix this, run this command in a terminal: run0 x /y\ntwo lines \\ é";
        assert_eq!(body(&note, false), format!("Don't restart or shut down yet. {repair}"));
        assert_eq!(body(&note, true), format!("You can still restart. {repair}"));
        let unread = Note { command: String::new(), ..note };
        assert_eq!(unread.says(), "May \"not\" start ü😀. two lines \\ é");
        assert_eq!(body(&unread, false), "Don't restart or shut down yet. two lines \\ é");
        for odd in [
            "",
            "{}",
            "[]",
            "null",
            r#"{"title":"a","text":"b"}"#,
            r#"{"title":"a","text":"b","command":7}"#,
            r#"{"title":"a","text":["b"],"command":"c"}"#,
            r#"{"title":"","text":"b","command":"c"}"#,
            r#"{"title":"a","text":" ","command":"c"}"#,
            r#"{"title":"a","text":"b","command":"c"#,
            r#"{"title":"a","text":"b","command":"c" "d"}"#,
            r#"{"title":"\ud83d","text":"b","command":"c"}"#,
            r#"{"title":"\u00f","text":"b","command":"c"}"#,
            r#"{"title":"\u00é0","text":"b","command":"c"}"#,
            r#"{"note":{"title":"a","text":"b","command":"c"}}"#,
            &format!(r#"{{"title":"a","text":"b","command":"{}"}}"#, "c".repeat(201)),
        ] {
            assert_eq!(Note::read(odd), None, "{odd}");
        }
    }

    /// The note at `file` that holds something back.
    fn note_at(file: &Path, owner: u32) -> Option<Note> {
        left_at(file, owner).filter(|l| !l.may_restart).map(|l| l.note)
    }

    /// Only root can say it where root says it.
    #[test]
    fn what_somebody_else_put_in_the_notes_place_is_none() {
        let file = std::env::temp_dir().join(format!("yggdrasil-note-{}", std::process::id()));
        std::fs::write(&file, r#"{"title":"a","text":"b","command":"c"}"#).unwrap();
        let me = std::fs::metadata(&file).unwrap().uid();
        assert_eq!(note_at(&file, me).unwrap().title, "a");
        assert_eq!(note_at(&file, me + 1), None);
        // only a whole `true` of its own, in a note that can be read, says that the restart may go on
        for (more, there) in [
            (r#""may_restart":true,"title":"a","text":"b","command":"c""#, false),
            (r#""title":"a","text":"b","command":"c" , "may_restart" : true "#, false),
            (r#""title":"a","text":"b","command":"c","may_restart":false"#, true),
            (r#""title":"a","text":"b","command":"c","may_restart":"true""#, true),
            (r#""title":"a","text":"b","command":"c","may_restart":true1"#, true),
            (r#""title":"a","text":"b","command":"c","may_restart":1"#, true),
            (r#""title":"a","text":"b","command":"c","of":{"may_restart":true}"#, true),
            (r#""title":"a","text":"\"may_restart\":true","command":"c""#, true),
            (r#""title":"a","command":"c","may_restart":true"#, true),
        ] {
            std::fs::write(&file, format!("{{{more}}}")).unwrap();
            assert_eq!(note_at(&file, me).is_some(), there, "{more}");
            assert!(left_at(&file, me).is_some(), "something is left to repair all the same: {more}");
        }
        std::fs::remove_file(&file).unwrap();
        // whose link it is counts, not what it leads to
        std::os::unix::fs::symlink("/dev/zero", &file).unwrap();
        assert_eq!((note_at(&file, me).unwrap().command.as_str(), note_at(&file, me + 1)), ("", None));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(note_at(&file, me), None);
    }

    #[test]
    fn how_far_it_is_comes_only_from_whole_numbers_that_fit() {
        let labyrinth = r#"{"done":61,"lines":[{"done":7,"note":"Leave the computer on.","percent":21,"value":"61 of 290"}],"packages":290,"ring":21,"text":"Updating 61/290","title":"Software update"}"#;
        assert_eq!(far(labyrinth), Some((61, 290)));
        assert_eq!(far(" { \"packages\" : 3 ,\n \"done\" : 3 }\n"), Some((3, 3)));
        for odd in [
            "",
            "{",
            "[]",
            "null",
            r#"{"packages":290}"#,
            r#"{"packages":290,"done":-1}"#,
            r#"{"packages":290,"done":6.5}"#,
            r#"{"packages":290,"done":1e2}"#,
            r#"{"packages":290,"done":"61"}"#,
            r#"{"packages":290,"done":null}"#,
            r#"{"packages":0,"done":0}"#,
            r#"{"packages":3,"done":4}"#,
            r#"{"packages":99999999999,"done":4}"#,
            r#"{"packages":290,"done":61"#,
            r#"{"packages":290,"done":61,"text":"cut o"#,
            r#"{"lines":[{"packages":290,"done":61}]}"#,
            r#"{"text":"\"packages\":290,\"done\":61"}"#,
            "}}}}\"packages\":1,\"done\":1}",
            "{\"packages\":290,\"done\":61\\",
            "\u{feff}é\"\\",
        ] {
            assert_eq!(far(odd), None, "{odd}");
        }
        let says = |far| Hold { who: UPDATE.into(), why: String::new(), uid: 0, update: true, far }.says();
        assert_eq!(says(Some((3, 3))), "Updates in progress. Finishing up.");
        assert_eq!(says(None), "Updates in progress.");
    }
}
