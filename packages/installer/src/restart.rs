//! Restart now on the Done page. logind refuses it while a program keeps the computer on, such as an update of programs on the live
//! system; then the page says so.

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use eframe::egui;
use yggdrasil_conf::hold::{self, Answer, What};

/// Why the computer did not restart, for the page.
pub type Why = Arc<Mutex<Option<String>>>;

/// Runs `restart` on a thread of its own, since logind may take a moment.
pub fn now(mut restart: Command, why: &Why, ctx: &egui::Context) {
    let (why, ctx) = (why.clone(), ctx.clone());
    std::thread::spawn(move || {
        let run = || restart.stdin(Stdio::null()).status().is_ok_and(|s| s.success());
        let said = not_restarted(|| hold::ask(What::Shutdown), run, || hold::refused(What::Shutdown));
        if let Ok(mut why) = why.lock() {
            *why = said;
        }
        ctx.request_repaint();
    });
}

/// Restarts unless something holds (`ask`); why not, when it did not. Nothing waits here: a second press does it.
fn not_restarted(ask: impl Fn() -> Answer, restart: impl FnOnce() -> bool, refused: impl Fn() -> String) -> Option<String> {
    match ask() {
        Answer::Held(held) => {
            let done = if held.len() > 1 { "all of that is" } else { "it is" };
            Some(format!("Not restarted. {} Press Restart now again when {done} done.", hold::says(&held)))
        }
        _ if restart() => None,
        _ => Some(format!("Not restarted. {}", refused())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use yggdrasil_conf::hold::Hold;

    #[test]
    fn a_hold_is_named_and_nothing_restarts() {
        let update = Hold { who: hold::UPDATE.into(), why: String::new(), uid: 0, update: true, far: Some((3, 9)) };
        let copy = Hold { who: "Minos".into(), why: "Copying".into(), uid: 1000, update: false, far: None };
        let tries = Cell::new(0);
        let press = |answer: Answer, goes: bool| {
            let run = || {
                tries.set(tries.get() + 1);
                goes
            };
            not_restarted(|| answer.clone(), run, || "The system refused it.".into())
        };
        assert_eq!(
            press(Answer::Held(vec![update.clone()]), true).unwrap(),
            "Not restarted. Updates in progress. 3 of 9 are done. Press Restart now again when it is done."
        );
        assert!(press(Answer::Held(vec![update, copy]), true).unwrap().ends_with("when all of that is done."));
        assert_eq!(tries.get(), 0);
        // (a logind that does not answer keeps nobody in the live system)
        assert_eq!([Answer::Free, Answer::Silent].map(|a| press(a, true)), [None, None]);
        assert_eq!(press(Answer::Free, false).unwrap(), "Not restarted. The system refused it.");
        assert_eq!(tries.get(), 3);
    }
}
