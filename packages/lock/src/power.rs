//! The login screen's power buttons (YGG-34): Suspend (when the machine can), Restart and Shut down, bottom right on the main
//! display. A click, or Enter on one reached with Tab, asks once ("Shut down now?"); the same button again does it. Escape,
//! another key or ten seconds without an answer take the question back.
//!
//! Only logind does it (org.freedesktop.login1.Manager on the system bus, never a command): the greeter asks it which of the
//! three this machine offers (CanSuspend, CanReboot, CanPowerOff) and then calls Suspend, Reboot or PowerOff with
//! `interactive` false, so polkit never waits for a password nobody can type here. On Arch, polkit lets the active session
//! on the seat (greetd's greeter session is one) do all three; logind refuses when a program holds a "block" inhibitor (an
//! update, a burn) or polkit says no. A refusal is one line on the screen ("Shut down was refused"), nothing else.
//!
//! The test build (feature `test-auth`) never talks to logind at all: `YGGDRASIL_GREETER_TEST_POWER=FILE` is a stand-in that
//! writes each action asked for to FILE as a line (`suspend`, `reboot`, `poweroff`); a FILE that cannot be written is a
//! refusal. `YGGDRASIL_GREETER_TEST_CAN=reboot,poweroff` names what the stand-in offers (all three without it). Without
//! YGGDRASIL_GREETER_TEST_POWER the test build shows no power buttons.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Suspend,
    Reboot,
    PowerOff,
}

/// Left to right on the screen, and the order Tab reaches them in.
pub const ALL: [Act; 3] = [Act::Suspend, Act::Reboot, Act::PowerOff];

/// A second press of the same button sooner than this is a double-click, not an answer.
pub const GUARD: Duration = Duration::from_millis(400);
/// The question is taken back after this long without an answer.
pub const ASK_FOR: Duration = Duration::from_secs(10);

impl Act {
    pub fn label(self) -> &'static str {
        match self {
            Act::Suspend => "Suspend",
            Act::Reboot => "Restart",
            Act::PowerOff => "Shut down",
        }
    }

    pub fn question(self) -> &'static str {
        match self {
            Act::Suspend => "Suspend now?",
            Act::Reboot => "Restart now?",
            Act::PowerOff => "Shut down now?",
        }
    }

    /// The line under the field while the question is up.
    pub fn how_to_answer(self) -> String {
        format!("{} Click it again or press Enter; Escape cancels", self.question())
    }

    /// The line when logind said no.
    pub fn refused(self) -> &'static str {
        match self {
            Act::Suspend => "Suspend was refused",
            Act::Reboot => "Restart was refused",
            Act::PowerOff => "Shut down was refused",
        }
    }

    /// The stand-in's word for it (and systemctl's).
    pub fn word(self) -> &'static str {
        match self {
            Act::Suspend => "suspend",
            Act::Reboot => "reboot",
            Act::PowerOff => "poweroff",
        }
    }

    /// logind's methods: whether it may be done, and doing it.
    // the test build (feature test-auth) answers with stand-ins and never asks logind
    #[cfg_attr(feature = "test-auth", allow(dead_code))]
    fn methods(self) -> (&'static str, &'static str) {
        match self {
            Act::Suspend => ("CanSuspend", "Suspend"),
            Act::Reboot => ("CanReboot", "Reboot"),
            Act::PowerOff => ("CanPowerOff", "PowerOff"),
        }
    }
}

/// logind's answer to CanPowerOff and the others: "yes" and "challenge" (polkit would ask for a password; the call may still
/// be refused) show the button, "no" and "na" (not on this machine, e.g. no suspend in a virtual machine) do not.
// the test build (feature test-auth) answers with stand-ins and never asks logind
#[cfg_attr(feature = "test-auth", allow(dead_code))]
pub fn offered(answer: &str) -> bool {
    matches!(answer, "yes" | "challenge")
}

/// What a press of a power button does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Ask first ("Shut down now?").
    Ask(Act),
    /// The question was answered: do it.
    Go(Act),
    /// Too soon after the first press (a double-click): nothing.
    Nothing,
}

/// The one question the power buttons ask.
#[derive(Clone, Copy, Debug, Default)]
pub struct Confirm {
    asked: Option<(Act, Instant)>,
}

impl Confirm {
    pub fn press(&mut self, a: Act, now: Instant) -> Step {
        match self.asked {
            Some((b, at)) if b == a && now.saturating_duration_since(at) < ASK_FOR => {
                if now.saturating_duration_since(at) < GUARD {
                    Step::Nothing
                } else {
                    self.asked = None;
                    Step::Go(a)
                }
            }
            _ => {
                self.asked = Some((a, now));
                Step::Ask(a)
            }
        }
    }

    /// The button asking now, if any (none once ASK_FOR has passed).
    pub fn asking(&self, now: Instant) -> Option<Act> {
        self.asked.filter(|(_, at)| now.saturating_duration_since(*at) < ASK_FOR).map(|(a, _)| a)
    }

    /// Takes the question back; true when there was one.
    pub fn cancel(&mut self) -> bool {
        self.asked.take().is_some()
    }

    /// Takes back a question left unanswered too long; true when it just did.
    pub fn expire(&mut self, now: Instant) -> bool {
        if self.asked.is_some() && self.asking(now).is_none() {
            self.asked = None;
            return true;
        }
        false
    }
}

/// Which of the three this machine offers, asked of logind (blocking: run it off the thread that draws). Nothing when logind
/// cannot be reached (then nothing could be done anyway).
#[cfg(not(feature = "test-auth"))]
pub fn available() -> Vec<Act> {
    let Ok(p) = logind() else { return vec![] };
    ALL.into_iter().filter(|a| p.call::<_, _, String>(a.methods().0, &()).is_ok_and(|ans| offered(&ans))).collect()
}

/// Does it through logind (blocking). Err when logind or polkit refused.
#[cfg(not(feature = "test-auth"))]
pub fn run(a: Act) -> Result<(), String> {
    let p = logind().map_err(|e| e.to_string())?;
    // interactive false: polkit answers at once instead of waiting for an agent the login screen does not have
    p.call::<_, _, ()>(a.methods().1, &(false,)).map_err(|e| e.to_string())
}

#[cfg(not(feature = "test-auth"))]
fn logind() -> zbus::Result<zbus::blocking::Proxy<'static>> {
    let sys = zbus::blocking::Connection::system()?;
    zbus::blocking::Proxy::new(&sys, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager")
}

/// The test build's stand-in: what YGGDRASIL_GREETER_TEST_CAN names (all three without it), and only while
/// YGGDRASIL_GREETER_TEST_POWER names the file the actions go to.
#[cfg(feature = "test-auth")]
pub fn available() -> Vec<Act> {
    if std::env::var_os("YGGDRASIL_GREETER_TEST_POWER").is_none() {
        return vec![];
    }
    match std::env::var("YGGDRASIL_GREETER_TEST_CAN") {
        Ok(list) => ALL.into_iter().filter(|a| list.split(',').any(|w| w.trim() == a.word())).collect(),
        Err(_) => ALL.to_vec(),
    }
}

/// The test build's stand-in: the action's word as a line in YGGDRASIL_GREETER_TEST_POWER's file; never logind.
#[cfg(feature = "test-auth")]
pub fn run(a: Act) -> Result<(), String> {
    use std::io::Write;
    let path = std::env::var_os("YGGDRASIL_GREETER_TEST_POWER").ok_or("no stand-in")?;
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .and_then(|mut f| writeln!(f, "{}", a.word()))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_asks_once_and_the_same_button_again_does_it() {
        let t0 = Instant::now();
        let mut c = Confirm::default();
        assert_eq!(c.press(Act::PowerOff, t0), Step::Ask(Act::PowerOff));
        assert_eq!(c.asking(t0), Some(Act::PowerOff));
        // a double-click is not an answer
        assert_eq!(c.press(Act::PowerOff, t0 + Duration::from_millis(150)), Step::Nothing);
        assert_eq!(c.press(Act::PowerOff, t0 + Duration::from_secs(1)), Step::Go(Act::PowerOff));
        assert_eq!(c.asking(t0 + Duration::from_secs(1)), None, "answered");
        // another button asks its own question instead
        assert_eq!(c.press(Act::Reboot, t0), Step::Ask(Act::Reboot));
        assert_eq!(c.press(Act::Suspend, t0 + Duration::from_secs(1)), Step::Ask(Act::Suspend));
        assert_eq!(c.press(Act::Suspend, t0 + Duration::from_secs(2)), Step::Go(Act::Suspend));
    }

    #[test]
    fn the_question_is_taken_back_by_escape_or_after_ten_seconds() {
        let t0 = Instant::now();
        let mut c = Confirm::default();
        c.press(Act::Reboot, t0);
        assert!(c.cancel());
        assert!(!c.cancel(), "nothing left to take back");
        assert_eq!(c.press(Act::Reboot, t0 + Duration::from_secs(1)), Step::Ask(Act::Reboot), "asks again after Escape");
        let late = t0 + Duration::from_secs(1) + ASK_FOR;
        assert!(!c.expire(t0 + Duration::from_secs(2)));
        assert!(c.expire(late));
        assert_eq!(c.press(Act::Reboot, late), Step::Ask(Act::Reboot), "a late press asks again rather than restarting");
    }

    #[test]
    fn what_logind_offers_and_the_words() {
        assert!(offered("yes") && offered("challenge"));
        assert!(!offered("no") && !offered("na") && !offered(""));
        assert_eq!(Act::PowerOff.question(), "Shut down now?");
        assert_eq!(Act::Reboot.label(), "Restart");
        assert_eq!(Act::Suspend.refused(), "Suspend was refused");
        assert_eq!(ALL.map(Act::word), ["suspend", "reboot", "poweroff"]);
        assert_eq!(Act::PowerOff.how_to_answer(), "Shut down now? Click it again or press Enter; Escape cancels");
    }
}
