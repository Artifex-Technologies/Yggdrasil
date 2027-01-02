//! One restore point at the next start and only then, to look at it before the system goes back to it: the operating system's program
//! for that (the `recovery` integration's `start_once`, docs/INTEGRATIONS.md). Settings > Restore points offers it, and
//! `yggdrasil-logout reboot-once` restarts for it. A choice that was made for a restart which then does not come is taken back: whoever
//! calls that off does not find the older version at a start days later.
//!
//! For a test: YGGDRASIL_START_ONCE names the program, or none when it is empty.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::hold;

/// The program with its own arguments, when the operating system has one.
fn program() -> Option<Vec<String>> {
    if let Ok(p) = std::env::var("YGGDRASIL_START_ONCE") {
        return Some(vec![p]).filter(|p| !p[0].is_empty());
    }
    let recovery = crate::integrations::first("recovery").filter(|i| i.programs_installed(&["start_once"]))?;
    recovery.command("start_once")
}

/// The command that asks it `words`: `list`, `set` with a restore point's number, or `cancel`. polkit lets the person at the computer have
/// the first and the last without a question; `set` asks for an administrator.
pub fn command(words: &[&str]) -> Option<Vec<String>> {
    let ask = ["pkexec", "--disable-internal-agent"].map(String::from);
    Some(ask.into_iter().chain(program()?).chain(words.iter().map(|w| w.to_string())).collect())
}

/// There while a restart is on its way for which a restore point was chosen: whoever finds that it does not come takes the choice back
/// (`called_off`). It has the number of the process that sees to the restart, the newest one when a second restore point was chosen
/// meanwhile. Where that could not be written (the folder is full) it is there without one.
fn mark() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute()).map(|d| d.join("yggdrasil-start-once"))
}

/// The restart begins, or goes on in this process.
pub fn begin() {
    if let Some(mark) = mark() {
        let _ = std::fs::write(mark, std::process::id().to_string());
    }
}

/// Whether such a restart is on its way.
pub fn on_its_way() -> bool {
    mark().is_some_and(|mark| mark.exists())
}

/// Nobody is to take the choice back any more: that was done by hand.
pub fn forget() {
    if let Some(mark) = mark() {
        let _ = std::fs::remove_file(mark);
    }
}

/// The restart that was on its way does not come: the choice is taken back. The mark goes only after that, and only when it is the same one
/// still, so whoever is ended in between leaves it to the next one that looks. (Taking back what is taken back already does nothing.)
/// `mine`: only for the restart that this process began, not for a newer one. What to write in the journal; None: there was nothing to do.
pub fn called_off(mine: bool) -> Option<&'static str> {
    let mark = mark()?;
    let read = || std::fs::read_to_string(&mark).ok();
    let was = read()?;
    if mine && was.trim().parse().is_ok_and(|of: u32| of != std::process::id()) {
        return None;
    }
    if ask("cancel", 10).is_none() {
        return Some("the restore point for the next start stays chosen"); // (Settings shows it)
    }
    if read().is_some_and(|now| now == was) {
        forget();
    }
    Some("the restore point for the next start was taken back")
}

/// What the program says to `word`, when it ends well within so many seconds. (It runs as root, so it cannot be ended from here: one that
/// hangs is left behind, and keeps nobody from restarting or from signing in.)
fn ask(word: &str, secs: u64) -> Option<String> {
    let c = command(&[word])?;
    let (tx, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(Command::new(&c[0]).args(&c[1..]).stdin(Stdio::null()).stderr(Stdio::null()).output()));
    let done = answer.recv_timeout(Duration::from_secs(secs)).ok()?.ok()?;
    done.status.success().then(|| String::from_utf8_lossy(&done.stdout).into_owned())
}

/// How long the one that was chosen may be missing before it counts as gone: while the operating system writes its boot menu anew, its
/// entry can be away for a moment (docs/INTEGRATIONS.md).
const MISSING: Duration = Duration::from_secs(5);

/// Whether the program says that no restore point is chosen any more, and says it again a little later: the one that was has left the boot
/// menu. Without an answer that can be read, or one within a few seconds, it is not known, and this is false.
pub fn left_the_menu() -> bool {
    let none = || ask("list", 5).is_some_and(|list| none_is_chosen(&list));
    none() && {
        std::thread::sleep(MISSING);
        none()
    }
}

fn none_is_chosen(list: &str) -> bool {
    hold::value(list, "chosen").and_then(|v| v.strip_prefix("null")).is_some_and(hold::ends)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_answer_says_that_none_is_chosen() {
        assert!(none_is_chosen("{\"points\":[9,7],\"why\":null,\"chosen\":null,\"password\":false}\n"));
        assert!(none_is_chosen("{ \"points\": [], \"chosen\": null }"));
        for unknown in [
            "",
            "null",
            "{\"points\":[9],\"why\":null,\"password\":false}",
            "{\"points\":[9],\"why\":\"chosen\",\"chosen\":7,\"password\":false}",
            "{\"points\":[9],\"chosen\":nullx}",
            "{\"points\":[9],\"chosen\":null",
        ] {
            assert!(!none_is_chosen(unknown), "{unknown}");
        }
    }
}
