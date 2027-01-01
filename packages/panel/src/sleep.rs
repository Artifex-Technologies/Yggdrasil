//! Sleep and Hibernate from the power choices. logind refuses both at once while a program holds sleep (an update of programs, a
//! film, a copy); then a notice says why, since nothing else happens on the screen. A hibernated computer has to start again: when
//! the last update left something to repair, yggdrasil-logout's box asks first, as it does before a restart.

use std::process::{Command, Stdio};

use yggdrasil_conf::hold::{self, Answer, What};

/// `suspend` or `hibernate`, and the notice when it was refused.
pub fn go(verb: &'static str) {
    std::thread::spawn(move || {
        let why = match hold::note() {
            Some(note) if asks(verb, || hold::ask(What::Sleep)) => {
                // (its box, and its own notice when logind refuses in the end)
                match Command::new("yggdrasil-logout").arg(verb).stdin(Stdio::null()).status() {
                    Ok(_) => return,
                    Err(_) => note.says(),
                }
            }
            _ => match hold::sleep(verb) {
                Ok(()) => return,
                Err(why) => why,
            },
        };
        let _ = Command::new("notify-send")
            .args([
                "-a",
                "Desktop",
                "-i",
                "dialog-information",
                if verb == "hibernate" { "Couldn't hibernate" } else { "Couldn't go to sleep" },
                &why,
            ])
            .stdin(Stdio::null())
            .status();
    });
}

/// Whether the box asks about the note before this. What holds sleep refuses it at once anyway, an update above all, which may be
/// the repair.
fn asks(verb: &str, now: impl Fn() -> Answer) -> bool {
    verb == "hibernate" && !matches!(now(), Answer::Held(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_hibernation_that_nothing_refuses_asks_about_the_note() {
        let note = hold::Note { title: "a".into(), text: "b".into(), command: "c".into() };
        let update = hold::Hold { who: hold::UPDATE.into(), why: String::new(), uid: 0, update: true, far: None };
        for (now, asked) in [(Answer::Broken(note), true), (Answer::Silent, true), (Answer::Held(vec![update]), false)] {
            assert_eq!(asks("hibernate", || now.clone()), asked, "{now:?}");
            assert!(!asks("suspend", || now.clone()), "a suspended computer does not start again");
        }
    }
}
