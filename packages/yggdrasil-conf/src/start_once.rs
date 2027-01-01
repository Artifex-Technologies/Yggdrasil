//! One restore point at the next start and only then, to look at it before the system goes back to it: the operating system's program
//! for that (the `recovery` integration's `start_once`, docs/INTEGRATIONS.md). Settings > Restore points offers it, and
//! `yggdrasil-logout reboot-once` restarts for it. A choice that was made for a restart which then does not come is taken back: whoever
//! calls that off does not find the older version at a start days later.
//!
//! For a test: YGGDRASIL_START_ONCE names the program, or none when it is empty.

use std::path::PathBuf;
use std::process::{Command, Stdio};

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

/// There while a restart is on its way for which a restore point was chosen: whoever finds that it does not come takes the choice back. It
/// has the number of the process that sees to the restart, the newest one when a second restore point was chosen meanwhile. Where that could
/// not be written (the folder is full) it is there without one.
fn mark() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute()).map(|d| d.join("yggdrasil-start-once"))
}

/// The restart begins.
pub fn begin() {
    if let Some(mark) = mark() {
        let _ = std::fs::write(mark, std::process::id().to_string());
    }
}

/// Whether such a restart was on its way until now. Only one that asks is told so.
pub fn ended() -> bool {
    ended_when(|_| true)
}

/// The same for the one that this process began, and not for a newer one.
pub fn mine_ended() -> bool {
    ended_when(|of| of.is_none_or(|of| of == std::process::id()))
}

/// The same for one whose process is gone: it was killed, and nobody has taken the choice back.
pub fn lost() -> bool {
    let name = |of: &str| std::fs::read(format!("/proc/{of}/comm")).ok();
    ended_when(|of| of.is_some_and(|of| name(&of.to_string()) != name("self")))
}

fn ended_when(it: impl Fn(Option<u32>) -> bool) -> bool {
    let of = |mark: &PathBuf| std::fs::read_to_string(mark).ok().map(|of| of.trim().parse().ok());
    mark().is_some_and(|mark| of(&mark).is_some_and(it) && std::fs::remove_file(mark).is_ok())
}

/// The choice taken back. False: it was not, and Settings shows it.
pub fn take_back() -> bool {
    let Some(c) = command(&["cancel"]) else { return false };
    let run = Command::new(&c[0]).args(&c[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    run.is_ok_and(|s| s.success())
}
