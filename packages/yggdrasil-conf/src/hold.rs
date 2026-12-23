//! What keeps the computer on: a program that holds logind's shutdown or sleep (a "block" inhibitor). Above all the operating
//! system's hold while programs are updated (docs/CONTRACTS.md, "A hold while programs are updated"): a computer switched off in
//! the middle of that may not start any more. The log-out, the session's end, Safe Mode, the start menu's Sleep, the idle watch
//! and the battery watch ask here, so all of them know the same holds and say the same.
//!
//! logind alone says whether something holds, asked through `busctl`. How far an update is stands in the file of the operating
//! system's bar item for it; a file that is missing, damaged or odd means only that this is not known.
//!
//! For a test: `busctl` and `systemctl` are looked up in PATH, YGGDRASIL_HOLD_PROGRESS names the progress file,
//! YGGDRASIL_HOLD_LOG the package manager's log and YGGDRASIL_HOLD_LOCK its lock.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use crate::integrations;

/// Who the hold is, as logind lists it, while the operating system installs, updates or removes programs (root's).
pub const UPDATE: &str = "Software update";
/// pacman's log, readable by everyone.
const LOG: &str = "/var/log/pacman.log";
/// There while a pacman may change something: it goes when that pacman ends by itself, and stays when it is killed.
const LOCK: &str = "/var/lib/pacman/db.lck";
/// How long logind is asked before it counts as silent: it must never keep anybody from switching off.
const MOMENT: Duration = Duration::from_secs(2);

/// What is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Shutdown,
    Sleep,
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
            (true, ..) => ["Programs are being updated.", &self.how_far()].join(" ").trim_end().to_string(),
            (_, "", "") => "A program keeps the computer on.".into(),
            (_, who, "") => format!("{who} keeps the computer on."),
            (_, "", why) => format!("A program keeps the computer on: \"{why}\"."),
            (_, who, why) => format!("{who} keeps the computer on: \"{why}\"."),
        }
    }

    /// "61 of 290 are done.", or nothing when it is not known.
    pub fn how_far(&self) -> String {
        match self.far {
            Some((done, all)) if done < all => format!("{done} of {all} are done."),
            Some(_) => "The last steps are left.".into(),
            None => String::new(),
        }
    }
}

/// What logind says holds something. That it said nothing is an answer of its own: who takes it for `Free` ends a wait in the
/// middle of an update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// This does, an update before any other program.
    Held(Hold),
    Free,
    /// No answer within a moment, or no logind: nothing is known.
    Silent,
}

impl Answer {
    /// Why logind did not do what it was asked.
    pub fn why(&self) -> String {
        match self {
            Answer::Held(h) => h.says(),
            Answer::Free => "The system refused it.".into(),
            Answer::Silent => "The system does not answer.".into(),
        }
    }
}

/// What happens to a call that waits (`reboot`, `poweroff` or a log-out) once nothing holds any more.
pub fn when_done(verb: &str) -> &'static str {
    match verb {
        "reboot" => "The computer restarts when it is done.",
        "poweroff" => "The computer shuts down when it is done.",
        _ => "You are logged out when it is done.",
    }
}

/// What holds `what` now.
pub fn ask(what: What) -> Answer {
    ask_for(what, |_| true)
}

/// The same, of the holds that `matters` lets count.
pub fn ask_for(what: What, matters: impl Fn(&Hold) -> bool) -> Answer {
    let until = Instant::now() + MOMENT;
    loop {
        if let Some(list) = inhibitors(until.saturating_duration_since(Instant::now())) {
            return holds(&list, what, progress).into_iter().find(matters).map_or(Answer::Free, Answer::Held);
        }
        // once more after a moment: an update may be replacing busctl or a library of it right now
        let again = Duration::from_millis(300);
        if Instant::now() + again >= until {
            return Answer::Silent;
        }
        std::thread::sleep(again);
    }
}

/// Sends the computer to sleep (`suspend` or `hibernate`). When it was refused: what logind says holds it.
pub fn sleep(verb: &str) -> Result<(), Answer> {
    let done = Command::new("systemctl").arg(verb).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    if done.is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err(ask(What::Sleep))
    }
}

/// Whether the update that was last `seen` to hold ended before it was done, as far as that can be known: then this computer may
/// be without a kernel now. pacman's log tells one that failed, was interrupted or never finished. It ends the same way whether
/// the last hook was done or pacman was killed in it, but then pacman's lock is still there. False when neither says anything.
///
/// Every wait for an update asks here at its end, and only here: what the operating system finds out about a bad end (a start-up
/// image that could not be made, which pacman does not log) belongs in this answer.
pub fn update_broke_off(seen: SystemTime) -> bool {
    let path = |var: &str, real: &str| std::env::var_os(var).map_or_else(|| PathBuf::from(real), PathBuf::from);
    // (a lock made since then is another pacman's, which has changed nothing yet)
    let killed = std::fs::metadata(path("YGGDRASIL_HOLD_LOCK", LOCK)).and_then(|m| m.modified()).is_ok_and(|made| made <= seen);
    // from the end: one update's lines, with what its scripts printed, are well within this
    let end = || -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(path("YGGDRASIL_HOLD_LOG", LOG))?;
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(1 << 20)))?;
        let mut b = vec![];
        f.take(2 << 20).read_to_end(&mut b)?;
        Ok(b)
    };
    killed || end().is_ok_and(|b| broke_off(&String::from_utf8_lossy(&b)))
}

/// `[TIME] [ALPM] transaction started`, then `completed`, `failed` or `interrupted`, or nothing more from a pacman that was killed.
/// Before and after come the hooks, one `[TIME] [ALPM] running 'NAME.hook'...` as each begins, both times in the order of their
/// names. So a name that does not come after the last one belongs to a further transaction that has not started: some hooks before
/// one change things already (a kernel is taken off /boot there).
fn broke_off(log: &str) -> bool {
    let (mut broke_off, mut hook) = (false, "");
    for said in log.lines().filter_map(|l| Some(l.split_once("] [ALPM] ")?.1)) {
        if let Some(how) = said.strip_prefix("transaction ") {
            (broke_off, hook) = (how.trim() != "completed", "");
        } else if let Some((name, _)) = said.strip_prefix("running '").and_then(|l| l.split_once(".hook'")) {
            broke_off |= name <= hook;
            hook = name;
        }
    }
    broke_off
}

/// logind's list of inhibitors as `busctl` prints it, when it comes within `wait`.
fn inhibitors(wait: Duration) -> Option<String> {
    let mut child = Command::new("busctl")
        .args(["--system", "call", "org.freedesktop.login1", "/org/freedesktop/login1"])
        .args(["org.freedesktop.login1.Manager", "ListInhibitors"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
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
/// anything: "delay" makes logind wait a few seconds, and "block-weak" does not hold back the person at the computer.
fn holds(list: &str, what: What, far: impl Fn() -> Option<(u32, u32)>) -> Vec<Hold> {
    let words = words(list);
    let name = match what {
        What::Shutdown => "shutdown",
        What::Sleep => "sleep",
    };
    let mut held: Vec<Hold> = words
        .get(2..)
        .unwrap_or_default()
        .as_chunks::<6>()
        .0
        .iter()
        .filter(|e| e[3] == "block" && e[0].split(':').any(|w| w == name))
        .filter_map(|e| {
            let uid = e[4].parse().ok()?;
            let update = uid == 0 && e[1] == UPDATE;
            let far = if update { far() } else { None };
            Some(Hold { who: plain(&e[1], 60), why: plain(&e[2], 160), uid, update, far })
        })
        .collect();
    held.sort_by_key(|h| !h.update);
    held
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
    let hidden = |c: char| matches!(c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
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
    files.iter().find_map(|f| far(&start_of(f)?))
}

/// A plain file's text, nothing of one that is longer than a bar item's may be.
fn start_of(file: &Path) -> Option<String> {
    let len = std::fs::metadata(file).ok().filter(|m| m.is_file())?.len();
    (len <= 64 * 1024).then(|| std::fs::read_to_string(file).ok())?
}

/// `done` of `packages` in the file's object.
fn far(json: &str) -> Option<(u32, u32)> {
    let (done, all) = (whole(json, "done")?, whole(json, "packages")?);
    (done <= all && all > 0).then_some((done, all))
}

/// The whole number under one of a JSON object's own keys (not one of an object inside it).
fn whole(json: &str, key: &str) -> Option<u32> {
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
            b':' if depth == 1 && last == key => {
                let rest = json[at + 1..].trim_start();
                let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
                let ends = rest[digits..].trim_start().starts_with([',', '}']);
                return rest[..digits].parse().ok().filter(|_| ends);
            }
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
        holds(&list(entries), What::Shutdown, || Some((61, 290)))
    }

    #[test]
    fn an_update_is_known_by_its_name_and_by_root_and_comes_first() {
        let copy = r#""shutdown" "Minos" "Copying 3 files" "block" 1000 99"#;
        let held = shutdown(&[copy, UPDATING]);
        assert_eq!(held.len(), 2);
        assert!(held[0].update && !held[1].update);
        assert_eq!(held[0].says(), "Programs are being updated. 61 of 290 are done.");
        assert_eq!(held[1].says(), "Minos keeps the computer on: \"Copying 3 files\".");
        assert_eq!(held[1].far, None, "how far the update is says nothing about a copy");
        // another account's program may call itself the same: it is not the update
        let same = shutdown(&[r#""shutdown" "Software update" "x" "block" 1000 99"#]);
        assert!(!same[0].update && same[0].uid == 1000);
        // for sleep too, and nothing held is nothing
        assert!(holds(&list(&[UPDATING, copy]), What::Sleep, || None).iter().map(|h| h.says()).eq(["Programs are being updated."]));
        assert!(shutdown(&[]).is_empty() && holds("", What::Shutdown, || None).is_empty());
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
        // no name and no reason, and a list that is cut off in the middle
        assert_eq!(shutdown(&[r#""shutdown" "" " " "block" 1000 5"#])[0].says(), "A program keeps the computer on.");
        assert!(holds("a(ssssuu) 1 \"shutdown\" \"x\" \"y", What::Shutdown, || None).is_empty());
        assert!(holds("a(ssssuu) 1 \"shutdown\" \"x\\", What::Shutdown, || None).is_empty());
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
        assert_eq!(says(Some((3, 3))), "Programs are being updated. The last steps are left.");
        assert_eq!(says(None), "Programs are being updated.");
    }

    /// The lines as pacman 7.1 wrote them for a made-up package, killed at each of these places.
    #[test]
    fn an_update_that_stopped_halfway_is_told_from_its_log() {
        let log = |lines: &[&str]| lines.iter().map(|l| format!("[2026-12-22T18:00:01+0000] {l}\n")).collect::<String>();
        let done = log(&[
            "[PACMAN] Running 'pacman -Syu'",
            "[ALPM] running '60-mkinitcpio-remove.hook'...",
            "[ALPM] transaction started",
            "[ALPM] upgraded mesa (1-1 -> 2-1)",
            "[ALPM] transaction completed",
            "[ALPM] running '90-mkinitcpio-install.hook'...",
            "[ALPM-SCRIPTLET] ==> Building image",
            // libalpm sorts them without their ending, so this is the right order
            "[ALPM] running 'fontconfig.hook'...",
            "[ALPM] running 'fontconfig-32.hook'...",
            "[ALPM] running 'zz-snap-pac-post.hook'...",
        ]);
        assert!(!broke_off(&done));
        // a call that changes nothing says nothing, also one from a hook
        assert!(!broke_off(&(done.clone() + &log(&["[PACMAN] Running 'pacman -Sc'", "[ALPM] running 'zz-z.hook'..."]))));
        let killed = done.clone() + &log(&["[ALPM] transaction started", "[ALPM] removed x (1-1)"]);
        assert!(broke_off(&killed));
        for how in ["failed", "interrupted"] {
            assert!(broke_off(&(killed.clone() + &log(&[&format!("[ALPM] transaction {how}")]))), "{how}");
        }
        assert!(!broke_off(&(killed + &done)), "the next one put it right");
        // stopped in the hooks before a transaction (Ctrl+C there), where the kernel may have gone already
        let before = done.clone() + &log(&["[PACMAN] Running 'pacman -Syu'", "[ALPM] running '60-mkinitcpio-remove.hook'..."]);
        assert!(broke_off(&before));
        assert!(!broke_off("") && !broke_off(&log(&["[PACMAN] synchronizing package lists"])));
        // what a script printed is not pacman's own word
        assert!(!broke_off(&(done + &log(&["[ALPM-SCRIPTLET] transaction failed"]))));
    }
}
