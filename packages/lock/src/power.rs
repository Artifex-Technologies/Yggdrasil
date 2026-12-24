//! The login screen's power buttons (YGG-34): Suspend (when the machine can), Restart and Shut down, bottom right on the main
//! display. A click, or Enter on one reached with Tab, asks once ("Shut down now?"); the same button again does it. Escape,
//! another key or ten seconds without an answer take the question back.
//!
//! Before Restart and Shut down ask, they look for what stands in the way (YGG-558, `look`): a program that holds the computer
//! on, an update above all, or the note that the last update left something to repair before this computer starts again. What
//! holds is told in a box and nothing is asked, since logind would refuse it; the note comes in a box with the question. The
//! look runs off the thread that draws, and one that takes too long keeps nobody from switching off. `Confirm` is all of this
//! without a clock, a thread or a logind.
//!
//! Only logind does it (org.freedesktop.login1.Manager on the system bus, never a command): the greeter asks it which of the
//! three this machine offers (CanSuspend, CanReboot, CanPowerOff) and then calls Suspend, Reboot or PowerOff with
//! `interactive` false, so polkit never waits for a password nobody can type here. On Arch, polkit lets the active session
//! on the seat (greetd's greeter session is one) do all three; logind refuses when a program holds a "block" inhibitor (an
//! update, a burn) or polkit says no. A refusal is one line on the screen ("Shut down was refused"), with a box that says why
//! when that can be found out (`why`), and nothing else.
//!
//! The test build (feature `test-auth`) never talks to logind at all: `YGGDRASIL_GREETER_TEST_POWER=FILE` is a stand-in that
//! writes each action asked for to FILE as a line (`suspend`, `reboot`, `poweroff`); a FILE that cannot be written is a
//! refusal. `YGGDRASIL_GREETER_TEST_CAN=reboot,poweroff` names what the stand-in offers (all three without it). Without
//! YGGDRASIL_GREETER_TEST_POWER the test build shows no power buttons. What stands in the way comes from a `busctl` of the test's
//! own in its PATH and from the files YGGDRASIL_HOLD_NOTE and YGGDRASIL_HOLD_PROGRESS name (yggdrasil_conf::hold).

use std::time::{Duration, Instant};

use yggdrasil_conf::hold::{self, Answer, Hold, Note, What};

use crate::notice::Notice;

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
/// The same two for a question with a note over it, which is to be read first: as on the desktop, and long enough to copy a command.
/// (A press that comes too soon begins the first one anew: somebody who goes on clicking is not reading.)
const READ: Duration = Duration::from_millis(700);
const NOTE_FOR: Duration = Duration::from_secs(120);
/// How long a box stays that asks nothing.
const TELL_FOR: Duration = Duration::from_secs(30);
/// How long a look may last. (yggdrasil_conf::hold gives logind two seconds; a busctl that not even a kill ends, on a disk that is
/// gone, must not keep anybody from switching off either.)
const LOOK_FOR: Duration = Duration::from_secs(4);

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

    /// The line under the field while the question is up, or the last words of the box that is there with it.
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

    /// The box for what holds: what goes on, and that this can be done after it.
    fn held(self, held: &[Hold]) -> Notice {
        let (title, text) = hold::titled(held);
        let can = if self == Act::PowerOff { "shut down" } else { "restart" };
        let done = if held.len() > 1 { "all of that is" } else { "it is" };
        let text = format!("{text} The computer can {can} once {done} done.").trim_start().to_string();
        Notice { title: title.into(), text, command: String::new(), answer: String::new(), broken: false }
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

/// What a press of a power button leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// `look` for what stands in the way, off the thread that draws, and hand over the `answer`.
    Look,
    /// The question is there.
    Ask,
    /// The question was answered: do it.
    Go,
    /// Nothing more to do: too soon after the press before (a double-click), or a look is under way already.
    Nothing,
}

/// What a press has opened.
#[derive(Debug)]
enum Stage {
    /// A look is under way. Nothing is to be seen of it.
    Looking,
    /// The question, and over it what the last update left to repair, if it did.
    Asking(Option<Notice>),
    /// A box that asks nothing: what holds, or why it was refused.
    Telling(Notice),
}

impl Stage {
    /// How long it is there without an answer.
    fn stays(&self) -> Duration {
        match self {
            Stage::Looking => LOOK_FOR,
            Stage::Asking(None) => ASK_FOR,
            Stage::Asking(Some(_)) => NOTE_FOR,
            Stage::Telling(_) => TELL_FOR,
        }
    }

    /// How long a press of the same button does not count.
    fn guard(&self) -> Duration {
        match self {
            Stage::Asking(Some(_)) => READ,
            _ => GUARD,
        }
    }
}

/// The one thing the power buttons have open. It has no clock and asks nobody: it is told the time and the answers.
#[derive(Debug, Default)]
pub struct Confirm {
    /// Which button's, and since when: a look since its press, all else since its picture (None: not on the screen yet, and
    /// nobody can have answered what they have not seen).
    open: Option<(Act, Stage, Option<Instant>)>,
    /// A look is under way, also when nobody waits for it any more.
    looks: bool,
}

impl Confirm {
    pub fn press(&mut self, a: Act, now: Instant) -> Step {
        if let Some((_, stage, since)) = self.open.as_mut().filter(|o| o.0 == a) {
            let there = since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s));
            match stage {
                Stage::Looking => return Step::Nothing,
                _ if there < stage.guard() => {
                    if let (Stage::Asking(Some(_)), Some(since)) = (stage, since) {
                        *since = now.max(*since);
                    }
                    return Step::Nothing;
                }
                Stage::Asking(_) if there < stage.stays() => {
                    self.open = None;
                    return Step::Go;
                }
                // too late for an answer, or nothing was asked: all of it anew
                _ => {}
            }
        }
        let (stage, step) = match a {
            // a suspended computer goes on where it was: nothing stands in the way of that
            Act::Suspend => (Stage::Asking(None), Step::Ask),
            // (the look is the same for both others, so one that is under way does for this press too)
            _ if self.looks => (Stage::Looking, Step::Nothing),
            _ => (Stage::Looking, Step::Look),
        };
        self.looks |= step == Step::Look;
        self.open = Some((a, stage, (step != Step::Ask).then_some(now)));
        step
    }

    /// The look has ended: what it found opens what follows. False when nobody waits for it any more.
    pub fn answer(&mut self, found: Answer) -> bool {
        self.looks = false;
        let Some((a, Stage::Looking, _)) = self.open else { return false };
        let stage = match found {
            // (logind would refuse)
            Answer::Held(held) => Stage::Telling(a.held(&held)),
            Answer::Broken(Note { title, text, command }) => {
                Stage::Asking(Some(Notice { title, text, command, answer: a.how_to_answer(), broken: true }))
            }
            // a logind that is silent keeps nobody from switching off
            Answer::Free | Answer::Silent => Stage::Asking(None),
        };
        self.open = Some((a, stage, None));
        true
    }

    /// logind said no after all, and `why`. False when something else has been opened since: that is what somebody is at.
    pub fn refused(&mut self, a: Act, why: String) -> bool {
        if self.open.is_some() {
            return false;
        }
        let notice = Notice { title: a.refused().into(), text: why, command: String::new(), answer: String::new(), broken: false };
        self.open = Some((a, Stage::Telling(notice), None));
        true
    }

    /// What is open is on the screen now: that is when its time begins.
    pub fn shown(&mut self, now: Instant) {
        if let Some((_, _, since)) = &mut self.open {
            since.get_or_insert(now);
        }
    }

    /// The button that asks its question now.
    pub fn asking(&self) -> Option<Act> {
        self.open.as_ref().filter(|o| matches!(o.1, Stage::Asking(_))).map(|o| o.0)
    }

    /// The box that is there now.
    pub fn notice(&self) -> Option<&Notice> {
        match &self.open {
            Some((_, Stage::Asking(Some(n)) | Stage::Telling(n), _)) => Some(n),
            _ => None,
        }
    }

    /// The same for a screen reader: the whole box, whose last words are the question, or the question alone.
    pub fn says(&self) -> String {
        let question = || self.asking().map_or(String::new(), |a| a.question().into());
        self.notice().map_or_else(question, Notice::says)
    }

    /// The box was touched, or a key pressed that types nothing: one that asks nothing goes. Somebody may touch what they read,
    /// so a question stays. True when something went.
    pub fn touched(&mut self) -> bool {
        matches!(self.open, Some((_, Stage::Telling(_), _))) && self.cancel()
    }

    /// Takes back what is open; true when something was.
    pub fn cancel(&mut self) -> bool {
        self.open.take().is_some()
    }

    /// What has been there long enough goes. A look that does not end is as good as a silent logind: true when the question comes
    /// because of that.
    pub fn tick(&mut self, now: Instant) -> bool {
        let Some((a, stage, Some(since))) = &self.open else { return false };
        if now.saturating_duration_since(*since) < stage.stays() {
            return false;
        }
        let looked = matches!(stage, Stage::Looking);
        self.open = looked.then_some((*a, Stage::Asking(None), None));
        looked
    }
}

/// What stands in the way of switching off (blocking, up to two seconds: run it off the thread that draws). logind is asked
/// through `busctl`; the note of the operating system is read as yggdrasil_conf::hold reads it, and its command only shown.
pub fn look() -> Answer {
    match hold::ask(What::Shutdown) {
        // the note does not need logind, and an update cut short may have taken busctl along
        Answer::Silent => hold::note().map_or(Answer::Silent, Answer::Broken),
        found => found,
    }
}

/// Why logind refused, when more is known than that it did (blocking as `look`).
pub fn why(a: Act) -> Option<String> {
    let what = if a == Act::Suspend { What::Sleep } else { What::Shutdown };
    Some(hold::refused(what)).filter(|w| *w != Answer::Free.why())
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

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn update(done: u32) -> Hold {
        Hold { who: hold::UPDATE.into(), why: "Programs are being installed.".into(), uid: 0, update: true, far: Some((done, 290)) }
    }

    fn copy() -> Hold {
        Hold { who: "Minos".into(), why: "Copying 3 files".into(), uid: 1000, update: false, far: None }
    }

    fn broken() -> Answer {
        Answer::Broken(Note {
            title: "This computer may not start again".into(),
            text: "No kernel is installed.".into(),
            command: "run0 labyrinth-package-hold repair".into(),
        })
    }

    /// The look for a button that was pressed ends, and what it opens is drawn at `t`.
    fn answered(c: &mut Confirm, answer: Answer, t: Instant) -> bool {
        let waited = c.answer(answer);
        c.shown(t);
        waited
    }

    /// Restart, pressed and answered at `t`.
    fn restart(answer: Answer, t: Instant) -> Confirm {
        let mut c = Confirm::default();
        assert_eq!(c.press(Act::Reboot, t), Step::Look);
        assert!(answered(&mut c, answer, t));
        c
    }

    fn title(c: &Confirm) -> Option<&str> {
        c.notice().map(|n| n.title.as_str())
    }

    #[test]
    fn a_press_looks_first_and_the_question_counts_from_its_answer_on() {
        for (a, answer) in [(Act::Reboot, Answer::Free), (Act::PowerOff, Answer::Silent)] {
            let t0 = Instant::now();
            let mut c = Confirm::default();
            assert_eq!(c.press(a, t0), Step::Look);
            assert_eq!((c.asking(), c.notice(), c.says()), (None, None, String::new()), "nothing is asked yet");
            for later in [100, 500, 1900] {
                assert_eq!(c.press(a, t0 + ms(later)), Step::Nothing, "a further press while it looks");
            }
            let t = t0 + ms(2000);
            assert!(answered(&mut c, answer, t));
            assert_eq!((c.asking(), c.notice(), c.says().as_str()), (Some(a), None, a.question()));
            // a double-click is not an answer
            assert_eq!(c.press(a, t + ms(399)), Step::Nothing);
            assert_eq!(c.press(a, t + ms(400)), Step::Go);
            assert_eq!(c.asking(), None, "answered");
            assert_eq!(c.press(a, t + ms(500)), Step::Look, "and asked anew");
        }
    }

    /// A computer that draws slowly: what is not on the screen yet cannot be answered, and its time begins when it is there.
    #[test]
    fn the_time_counts_from_the_picture_on() {
        let t = Instant::now();
        for (answer, guard, stays) in [(Answer::Free, 400, 10_000), (broken(), 700, 120_000)] {
            let mut c = Confirm::default();
            c.press(Act::Reboot, t);
            assert!(c.answer(answer));
            assert_eq!(c.press(Act::Reboot, t + ms(3000)), Step::Nothing, "the second half of a double-click, after a slow picture");
            assert!(!c.tick(t + ms(200_000)) && c.asking().is_some(), "it does not go before it was there");
            let t = t + ms(200_000);
            c.shown(t);
            // (every further picture of it, the clock's, changes nothing)
            c.shown(t + ms(guard - 1));
            assert!(!c.tick(t + ms(stays - 1)) && c.asking().is_some());
            assert_eq!(c.press(Act::Reboot, t + ms(guard)), Step::Go);
        }
    }

    #[test]
    fn suspend_asks_at_once_and_another_button_asks_its_own_question() {
        let t = Instant::now();
        let mut c = Confirm::default();
        assert_eq!(c.press(Act::Suspend, t), Step::Ask);
        c.shown(t);
        assert_eq!((c.asking(), c.says().as_str()), (Some(Act::Suspend), "Suspend now?"));
        assert_eq!(c.press(Act::Suspend, t + ms(150)), Step::Nothing);
        assert_eq!(c.press(Act::Reboot, t + ms(500)), Step::Look, "a question of its own");
        assert_eq!(c.asking(), None);
        assert_eq!(c.press(Act::Suspend, t + ms(600)), Step::Ask);
        c.shown(t + ms(600));
        assert!(!answered(&mut c, Answer::Free, t + ms(700)), "nobody waits for that any more");
        assert_eq!(c.asking(), Some(Act::Suspend));
        assert_eq!(c.press(Act::Suspend, t + ms(1000)), Step::Go);
    }

    #[test]
    fn a_question_is_taken_back_by_escape_or_by_time() {
        let t = Instant::now();
        for (answer, stays) in [(Answer::Free, 10_000), (broken(), 120_000)] {
            let mut c = restart(answer.clone(), t);
            assert!(c.cancel());
            assert!(!c.cancel(), "nothing left to take back");
            assert_eq!((c.asking(), c.notice()), (None, None));
            assert_eq!(c.press(Act::Reboot, t + ms(1000)), Step::Look, "asks again after Escape");

            let mut c = restart(answer.clone(), t);
            assert!(!c.tick(t + ms(stays - 1)));
            assert_eq!(c.asking(), Some(Act::Reboot));
            assert!(!c.tick(t + ms(stays)));
            assert_eq!((c.asking(), c.notice()), (None, None));

            let mut c = restart(answer, t);
            assert_eq!(c.press(Act::Reboot, t + ms(stays)), Step::Look, "a late press asks again rather than restarting");
        }
    }

    /// Whatever is done while the look lasts: only the question somebody still waits for comes, and one look serves for it.
    #[test]
    fn an_answer_that_nobody_waits_for_any_more_is_not_shown() {
        let t = Instant::now();
        let mut c = Confirm::default();
        c.press(Act::Reboot, t);
        assert!(c.cancel(), "Escape while it looks");
        assert!(!answered(&mut c, broken(), t + ms(100)));
        assert_eq!((c.asking(), c.notice()), (None, None));

        assert_eq!(c.press(Act::Reboot, t + ms(200)), Step::Look);
        assert_eq!(c.press(Act::PowerOff, t + ms(300)), Step::Nothing, "the same look finds out what stands in the way of this one");
        assert!(answered(&mut c, Answer::Free, t + ms(400)));
        assert_eq!(c.asking(), Some(Act::PowerOff));
    }

    #[test]
    fn a_hold_is_told_and_nothing_is_asked() {
        let t = Instant::now();
        let mut c = restart(Answer::Held(vec![update(61)]), t);
        assert_eq!((c.asking(), title(&c)), (None, Some("Programs are being updated")));
        assert_eq!(c.press(Act::Reboot, t + ms(399)), Step::Nothing, "a double-click");
        // the button again: the numbers of now
        assert_eq!(c.press(Act::Reboot, t + ms(400)), Step::Look);
        assert_eq!(c.notice(), None);
        assert!(answered(&mut c, Answer::Held(vec![update(62)]), t + ms(500)));
        assert_eq!(c.notice().unwrap().text, "62 of 290 are done. The computer can restart once it is done.");
        // it goes when it is touched, with Escape, for another button, and after half a minute
        assert!(c.touched());
        assert_eq!(c.notice(), None);
        for (ends, goes) in [
            (Confirm::cancel as fn(&mut Confirm) -> bool, true),
            (|c| c.press(Act::Suspend, Instant::now()) == Step::Ask, true),
            (|c| c.press(Act::PowerOff, Instant::now()) == Step::Look, true),
        ] {
            let mut c = restart(Answer::Held(vec![copy()]), t);
            assert_eq!((ends(&mut c), c.notice()), (goes, None));
        }
        let mut c = restart(Answer::Held(vec![copy()]), t);
        assert!(!c.tick(t + ms(29_999)) && c.notice().is_some());
        assert!(!c.tick(t + ms(30_000)) && c.notice().is_none());
    }

    #[test]
    fn a_note_is_there_to_be_read_before_a_press_counts() {
        let t = Instant::now();
        let mut c = restart(broken(), t);
        assert_eq!((c.asking(), title(&c)), (Some(Act::Reboot), Some("This computer may not start again")));
        assert!(!c.touched(), "somebody touches what they read");
        assert!(c.asking().is_some() && c.notice().is_some());
        assert_eq!(restart(broken(), t).press(Act::Reboot, t + ms(699)), Step::Nothing);
        assert_eq!(c.press(Act::Reboot, t + ms(700)), Step::Go);
        assert_eq!((c.asking(), c.notice()), (None, None));
        // another button is asked about for itself
        let mut c = restart(broken(), t);
        assert_eq!(c.press(Act::PowerOff, t + ms(5000)), Step::Look);
        assert_eq!((c.asking(), c.notice()), (None, None));
    }

    #[test]
    fn whoever_goes_on_clicking_at_a_note_restarts_nothing() {
        let t = Instant::now();
        let mut c = restart(broken(), t);
        for click in 1..50 {
            assert_eq!(c.press(Act::Reboot, t + ms(click * 200)), Step::Nothing, "click {click}");
        }
        let last = t + ms(49 * 200);
        // (one that was made before the last and comes after it does not make the time shorter)
        assert_eq!(c.press(Act::Reboot, last - ms(100)), Step::Nothing);
        assert_eq!(c.press(Act::Reboot, last + ms(699)), Step::Nothing);
        assert_eq!(c.press(Act::Reboot, last + ms(699 + 700)), Step::Go);
        // not on the screen yet: its time has not begun, and no press begins it
        let mut c = Confirm::default();
        c.press(Act::Reboot, t);
        c.answer(broken());
        assert_eq!(c.press(Act::Reboot, t + ms(5000)), Step::Nothing);
        c.shown(t + ms(6000));
        assert_eq!(c.press(Act::Reboot, t + ms(6700)), Step::Go);
    }

    /// A busctl that hangs in the kernel, on a disk that is gone.
    #[test]
    fn a_look_that_never_ends_keeps_nobody_from_switching_off() {
        let t = Instant::now();
        let mut c = Confirm::default();
        assert_eq!(c.press(Act::PowerOff, t), Step::Look);
        assert!(!c.tick(t + ms(3999)) && c.asking().is_none());
        assert!(c.tick(t + ms(4000)), "the question comes without it");
        c.shown(t + ms(4000));
        assert_eq!(c.asking(), Some(Act::PowerOff));
        assert_eq!(c.press(Act::PowerOff, t + ms(4399)), Step::Nothing);
        assert_eq!(c.press(Act::PowerOff, t + ms(4400)), Step::Go);
        // no second one while the first still hangs, and the same way out
        assert_eq!(c.press(Act::PowerOff, t + ms(9000)), Step::Nothing);
        assert!(c.tick(t + ms(13_000)));
        // the answer of the first comes after all: too late to change what is asked
        assert!(!answered(&mut c, broken(), t + ms(13_100)));
        assert_eq!((c.asking(), c.notice()), (Some(Act::PowerOff), None));
        c.cancel();
        assert_eq!(c.press(Act::PowerOff, t + ms(14_000)), Step::Look);
    }

    #[test]
    fn why_it_was_refused_is_told_unless_something_else_is_open() {
        let t = Instant::now();
        let why = || "Programs are being updated.".to_string();
        let mut c = restart(Answer::Free, t);
        assert_eq!(c.press(Act::Reboot, t + ms(1000)), Step::Go);
        assert!(c.refused(Act::Reboot, why()));
        c.shown(t + ms(1100));
        assert_eq!((c.asking(), title(&c), c.notice().unwrap().text.as_str()), (None, Some("Restart was refused"), why().as_str()));
        let n = c.notice().unwrap();
        assert!(n.answer.is_empty() && n.command.is_empty() && !n.broken, "nothing is asked and nothing is broken: {n:?}");
        assert_eq!(c.press(Act::Reboot, t + ms(1200)), Step::Nothing, "still the click that did it");
        assert!(c.touched());
        // a look, a question or a box since then is what somebody is at
        for answer in [None, Some(Answer::Free), Some(broken()), Some(Answer::Held(vec![copy()]))] {
            let mut c = Confirm::default();
            c.press(Act::PowerOff, t);
            answer.into_iter().for_each(|a| assert!(answered(&mut c, a, t)));
            let before = (c.asking(), c.notice().cloned());
            assert!(!c.refused(Act::Suspend, why()));
            assert_eq!((c.asking(), c.notice().cloned()), before);
        }
    }

    #[test]
    fn the_box_says_what_holds_and_what_can_be_done_then() {
        let text = |a: Act, held: &[Hold]| {
            let mut c = Confirm::default();
            c.press(a, Instant::now());
            c.answer(Answer::Held(held.to_vec()));
            let n = c.notice().unwrap().clone();
            assert!(n.command.is_empty() && n.answer.is_empty() && !n.broken);
            format!("{}|{}", n.title, n.text)
        };
        assert_eq!(
            text(Act::PowerOff, &[update(290)]),
            "Programs are being updated|The last steps are left. The computer can shut down once it is done."
        );
        assert_eq!(
            text(Act::Reboot, &[Hold { far: None, ..update(0) }, copy()]),
            "Programs are being updated|Minos keeps the computer on too. The computer can restart once all of that is done."
        );
        assert_eq!(
            text(Act::Reboot, &[copy()]),
            "A program is still busy|Minos keeps the computer on: \"Copying 3 files\". The computer can restart once it is done."
        );
        assert_eq!(
            text(Act::PowerOff, &[copy(), copy(), copy()]),
            "Programs are still busy|Minos keeps the computer on: \"Copying 3 files\". 2 other programs keep the computer on too. \
             The computer can shut down once all of that is done."
        );
    }

    /// In one go, so that nothing of it is cut off by what comes next.
    #[test]
    fn a_reader_reads_the_whole_box_and_then_the_question() {
        let t = Instant::now();
        assert_eq!(
            restart(broken(), t).says(),
            "This computer may not start again. No kernel is installed.\nTo repair it, sign in and run this in a terminal:\n\
             run0 labyrinth-package-hold repair\nRestart now? Click it again or press Enter; Escape cancels"
        );
        assert_eq!(
            restart(Answer::Held(vec![update(61)]), t).says(),
            "Programs are being updated. 61 of 290 are done. The computer can restart once it is done."
        );
        let unread = Note { title: "This computer may not start again".into(), text: "It cannot be read.".into(), command: String::new() };
        assert_eq!(
            restart(Answer::Broken(unread), t).says(),
            "This computer may not start again. It cannot be read.\nRestart now? Click it again or press Enter; Escape cancels"
        );
    }

    /// Every order of five of these, from what a person sees and what they do: a press only does something when its question has been
    /// on the screen long enough and not too long, one look at a time, and from wherever it ended the computer can still be switched
    /// off.
    #[test]
    fn in_every_order_only_a_question_that_was_there_to_be_read_is_answered() {
        #[derive(Clone, Debug)]
        enum Do {
            Press(Act),
            Answer(Answer),
            Refused,
            Escape,
            Touch,
            Wait(u64),
            /// From here on nothing new comes to the screen.
            Dark,
        }
        let all = [
            Do::Press(Act::Reboot),
            Do::Press(Act::PowerOff),
            Do::Press(Act::Suspend),
            Do::Answer(Answer::Free),
            Do::Answer(broken()),
            Do::Answer(Answer::Held(vec![update(61)])),
            Do::Refused,
            Do::Escape,
            Do::Touch,
            Do::Wait(450),
            Do::Wait(4000),
            Do::Wait(40_000),
            Do::Dark,
        ];
        let t0 = Instant::now();
        let seen = |c: &Confirm| (c.asking(), c.notice().cloned());
        for order in 0..all.len().pow(5) {
            let steps: Vec<&Do> = (0..5).map(|i| &all[order / all.len().pow(i) % all.len()]).collect();
            let (mut c, mut now) = (Confirm::default(), t0);
            // since when what is open has been on the screen, whether a look is under way, and which button waits for one
            let (mut since, mut looks, mut waits, mut dark) = (None, false, None, false);
            for step in &steps {
                let before = seen(&c);
                match step {
                    Do::Press(a) => {
                        let there = since.map(|s| now.duration_since(s));
                        let (from, to) = if before.1.is_some() { (ms(700), ms(120_000)) } else { (ms(400), ms(10_000)) };
                        match c.press(*a, now) {
                            Step::Go => {
                                assert_eq!(before.0, Some(*a), "{steps:?}: that was never asked");
                                assert!(there.is_some_and(|t| t >= from && t < to), "{steps:?}: after {there:?}");
                                assert_eq!(seen(&c), (None, None), "{steps:?}");
                            }
                            Step::Look => {
                                assert!(!std::mem::replace(&mut looks, true), "{steps:?}: a second look");
                                assert_ne!(*a, Act::Suspend, "{steps:?}");
                                waits = Some(*a);
                            }
                            Step::Ask => assert_eq!((*a, seen(&c)), (Act::Suspend, (Some(*a), None)), "{steps:?}"),
                            Step::Nothing if looks && *a != Act::Suspend && seen(&c) == (None, None) => waits = Some(*a),
                            Step::Nothing => assert_eq!(seen(&c), before, "{steps:?}"),
                        }
                        // too soon at a note: from now on
                        if before.0 == Some(*a) && before.1.is_some() && seen(&c) == before {
                            since = since.map(|_| now);
                        }
                    }
                    // (only a look that is under way answers)
                    Do::Answer(_) if !looks => continue,
                    Do::Answer(answer) => {
                        looks = false;
                        let asked = matches!(answer, Answer::Free | Answer::Broken(_)).then_some(waits).flatten();
                        assert_eq!(c.answer(answer.clone()), waits.is_some(), "{steps:?}: only what is waited for");
                        if waits.is_some() {
                            assert_eq!((c.asking(), c.notice().is_some()), (asked, *answer != Answer::Free), "{steps:?}");
                        } else {
                            assert_eq!(seen(&c), before, "{steps:?}");
                        }
                    }
                    Do::Refused => {
                        let free = before == (None, None) && waits.is_none();
                        assert_eq!(c.refused(Act::PowerOff, "Why.".into()), free, "{steps:?}");
                        assert_eq!(seen(&c) != before, free, "{steps:?}");
                    }
                    Do::Escape => {
                        assert_eq!(c.cancel(), before != (None, None) || waits.is_some(), "{steps:?}");
                        assert_eq!(seen(&c), (None, None), "{steps:?}");
                    }
                    Do::Touch => {
                        let goes = before.0.is_none() && before.1.is_some();
                        assert_eq!(c.touched(), goes, "{steps:?}");
                        assert_eq!(seen(&c), if goes { (None, None) } else { before.clone() }, "{steps:?}");
                    }
                    Do::Wait(t) => {
                        now += ms(*t);
                        let late = c.tick(now);
                        assert_eq!(late, *t >= 4000 && waits.is_some(), "{steps:?}: a look that lasts too long");
                    }
                    Do::Dark => dark = true,
                }
                if seen(&c) != before {
                    since = None;
                }
                if !dark {
                    c.shown(now);
                    since = since.or(Some(now));
                }
                if seen(&c) != (None, None) || matches!(step, Do::Escape) {
                    waits = None;
                }
            }
            // whatever happened: away with it, and the button does it
            c.cancel();
            now += ms(1000);
            c.press(Act::PowerOff, now);
            if looks {
                now += ms(4000);
                assert!(c.tick(now), "{steps:?}");
            } else {
                assert!(c.answer(Answer::Silent), "{steps:?}");
            }
            c.shown(now);
            assert_eq!(c.press(Act::PowerOff, now + ms(1000)), Step::Go, "{steps:?}");
        }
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
