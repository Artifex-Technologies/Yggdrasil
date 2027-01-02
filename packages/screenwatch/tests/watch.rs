//! The watch on a made-up computer: its clock is a number, so a freeze of minutes takes no time.

use std::cell::Cell;
use std::time::Duration;

use yggdrasil_screenwatch::note::Note;
use yggdrasil_screenwatch::record::{End, Record};
use yggdrasil_screenwatch::watch::{left_open, Again, Desk, Next, Press, Watch, World};

const PID: u32 = 812;

struct Made {
    now: f64,
    slept: f64,
    /// each screen and when its frame did not come; when the note was written (None: there is none)
    stuck: Vec<(&'static str, f64)>,
    written: Option<f64>,
    /// the compositor goes on writing the note
    keeps: bool,
    runs: bool,
    shown: Option<bool>,
    desk: Option<Desk>,
    asked: Cell<u32>,
    said: Vec<String>,
    kept: Vec<Record>,
    offers: Vec<String>,
    /// the button of each of them
    agains: Vec<Again>,
    press: Option<Press>,
    taken_back: u32,
}

impl World for Made {
    fn now(&self) -> Duration {
        Duration::from_secs_f64(self.now)
    }
    fn slept(&self) -> Duration {
        Duration::from_secs_f64(self.slept)
    }
    fn wall(&self) -> u64 {
        1_000_000 + (self.now + self.slept) as u64
    }
    fn boot(&self) -> String {
        "this".into()
    }
    fn note(&self) -> Option<(Note, Duration)> {
        let at = self.written?;
        // (the compositor's own clock stands still in sleep)
        let screens = self.stuck.iter().map(|(n, s)| (n.to_string(), Duration::from_secs_f64((at - self.slept - s).max(0.0)))).collect();
        Some((Note { pid: PID, screens }, Duration::from_secs_f64(self.now + self.slept - at)))
    }
    fn runs(&self, pid: u32) -> bool {
        self.runs && pid == PID
    }
    fn shown(&self, _: u32) -> Option<bool> {
        self.shown
    }
    fn desk(&self) -> Option<Desk> {
        self.asked.set(self.asked.get() + 1);
        self.desk.clone()
    }
    fn say(&mut self, line: &str) {
        self.said.push(line.into());
    }
    fn keep(&mut self, r: &Record) {
        self.kept.push(r.clone());
    }
    fn offer(&mut self, screens: &str, again: &Again) {
        self.offers.push(screens.into());
        self.agains.push(again.clone());
    }
    fn pressed(&mut self) -> Option<Press> {
        self.press.take()
    }
    fn take_back(&mut self) {
        self.taken_back += 1;
    }
}

impl Made {
    fn new() -> Made {
        Made {
            now: 100.0,
            slept: 0.0,
            stuck: vec![],
            written: None,
            keeps: true,
            runs: true,
            shown: Some(true),
            desk: Some(Desk {
                main: "DP-1".into(),
                locked: false,
                screens: ["DP-1", "DP-2", "HDMI-A-1"].map(String::from).into(),
                again: ["DP-1", "HDMI-A-1"].map(String::from).into(),
                windows: vec!["Letter".into(), "Music".into()],
            }),
            asked: Cell::new(0),
            said: vec![],
            kept: vec![],
            offers: vec![],
            agains: vec![],
            press: None,
            taken_back: 0,
        }
    }

    /// The compositor's part: the note is there from 2 s after the frame, and written anew every 10 s.
    fn compositor(&mut self) {
        if !self.keeps {
            return;
        }
        let late = self.stuck.iter().any(|(_, s)| self.now - s >= 2.0);
        self.written = match self.written {
            _ if !late => None,
            Some(at) if self.now + self.slept - at < 10.0 => Some(at),
            _ => Some(self.now + self.slept),
        };
    }

    /// Lets time pass, looking when the watch asked to: after a while, or when there is a new note.
    fn run(&mut self, watch: &mut Watch, secs: f64) {
        let end = self.now + secs;
        let mut next = self.now;
        while self.now < end {
            let before = self.written;
            self.compositor();
            let new = self.written.is_some() && self.written != before;
            if self.now >= next || next == f64::MAX && new {
                next = match watch.look(self) {
                    Next::After(d) => self.now + d.as_secs_f64(),
                    Next::Note => f64::MAX,
                };
            }
            self.now += 0.5;
        }
    }

    /// Somebody presses the notice's button.
    fn presses(&mut self, screen: &str, refused: Option<&str>) {
        self.press = Some(Press { at: self.now(), screen: screen.into(), refused: refused.map(String::from) });
    }

    fn last(&self) -> &Record {
        self.kept.last().expect("nothing was written down")
    }
}

#[test]
fn a_late_frame_is_nothing() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 11.0);
    m.stuck.clear();
    m.run(&mut w, 60.0);
    assert!(m.said.is_empty() && m.kept.is_empty() && m.offers.is_empty(), "{:?}", m.said);
    assert_eq!(m.asked.get(), 0, "the compositor was asked although nothing stood still");
    assert_eq!(w.look(&mut m), Next::Note);
}

#[test]
fn a_frozen_screen_is_written_down_at_15_s_and_told_once_at_30_s() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 14.0);
    assert!(m.kept.is_empty());
    m.run(&mut w, 3.0);
    let r = m.last().clone();
    assert_eq!((r.screens, r.end, r.pid, r.boot.as_str()), (vec!["HDMI-A-1".to_string()], End::Open, PID, "this"));
    assert!(r.since.abs_diff(1_000_100) <= 1, "{}", r.since);
    assert_eq!(r.windows, ["Letter", "Music"]);
    assert!(m.offers.is_empty());
    m.run(&mut w, 12.0);
    assert!(m.offers.is_empty());
    m.run(&mut w, 300.0);
    assert_eq!(m.offers, ["The screen HDMI-A-1 is"]);
    assert_eq!(m.said.len(), 1, "{:?}", m.said);
    // it is seen to last, and nothing calls it ended
    assert!(m.last().last > 1_000_400 && m.last().end == End::Open);
    assert_eq!(m.taken_back, 0);
}

/// The screen is off and on again while the compositor waits for the driver: no answer for TIME, and the note stays as it was; then
/// the note goes, with the screen still off for a while.
fn turned(m: &mut Made, w: &mut Watch, time: f64) {
    let desk = m.desk.take();
    m.keeps = false;
    m.run(w, time);
    m.desk = desk;
    // (it answers a moment before the old note is gone)
    m.run(w, 1.0);
    m.stuck.clear();
    (m.keeps, m.written) = (true, None);
    let all = m.desk.as_ref().unwrap().screens.clone();
    m.desk.as_mut().unwrap().screens.retain(|s| s != "HDMI-A-1");
    m.run(w, 8.0);
    m.desk.as_mut().unwrap().screens = all;
}

#[test]
fn a_screen_that_the_button_helped_is_back() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    assert_eq!(m.agains, [Again::Button("HDMI-A-1".into())]);
    m.presses("HDMI-A-1", None);
    // (longer than a note counts)
    turned(&mut m, &mut w, 35.0);
    assert_eq!(m.last().end, End::Open, "{:?}", m.said);
    m.run(&mut w, 120.0);
    assert_eq!((m.last().end, m.offers.len(), m.taken_back), (End::Back, 1, 0), "{:?}", m.said);
    assert!(m.said.last().unwrap().contains("shows frames again") && !m.said.iter().any(|s| s.contains("not known")), "{:?}", m.said);
    assert!(!m.said.iter().any(|s| s.contains("does not answer")), "{:?}", m.said);
    // frozen again soon: no second try; much later: one
    for (wait, again) in [(60.0, Again::InVain), (900.0, Again::Button("HDMI-A-1".into()))] {
        m.run(&mut w, wait);
        m.stuck = vec![("HDMI-A-1", m.now)];
        m.run(&mut w, 60.0);
        assert_eq!(m.agains.last(), Some(&again));
        m.stuck.clear();
        m.run(&mut w, 30.0);
    }
}

#[test]
fn a_screen_that_the_button_did_not_help_gets_a_notice_with_the_restart_alone() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    m.presses("HDMI-A-1", None);
    let pressed = m.now;
    turned(&mut m, &mut w, 20.0);
    m.stuck = vec![("HDMI-A-1", m.now)];
    m.run(&mut w, pressed + 58.0 - m.now);
    assert_eq!(m.offers.len(), 1, "not while it is tried");
    m.run(&mut w, 300.0);
    assert_eq!(m.agains, [Again::Button("HDMI-A-1".into()), Again::InVain]);
    assert_eq!(m.last().end, End::Open);
    // the driver answers, and refuses each frame since: the note names the screen again 2 s later
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    m.presses("HDMI-A-1", None);
    m.stuck = vec![("HDMI-A-1", m.now + 0.5)];
    m.run(&mut w, 300.0);
    assert_eq!(m.agains, [Again::Button("HDMI-A-1".into()), Again::InVain]);
    assert!(m.last().end == End::Open && !m.said.iter().any(|s| s.contains("shows frames again")), "{:?}", m.said);
    // one that stays off is not called back
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    m.presses("HDMI-A-1", None);
    m.stuck.clear();
    m.desk.as_mut().unwrap().screens.pop();
    m.run(&mut w, 55.0);
    assert_eq!(m.last().end, End::Open);
    m.run(&mut w, 30.0);
    assert_eq!(m.last().end, End::Unknown);
}

#[test]
fn a_press_that_was_refused_is_told_at_once() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    m.presses("HDMI-A-1", Some("it's off"));
    m.run(&mut w, 10.0);
    assert_eq!(m.agains, [Again::Button("HDMI-A-1".into()), Again::Refused("it's off".into())]);
    // it came to nothing, so the next freeze has the button
    m.stuck.clear();
    m.run(&mut w, 30.0);
    assert_eq!(m.last().end, End::Back);
    m.stuck = vec![("HDMI-A-1", m.now)];
    m.run(&mut w, 60.0);
    assert_eq!(m.agains.last(), Some(&Again::Button("HDMI-A-1".into())));
}

#[test]
fn a_press_is_about_its_own_screen() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.desk.as_mut().unwrap().again.push("DP-2".into());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    m.presses("HDMI-A-1", None);
    turned(&mut m, &mut w, 5.0);
    m.run(&mut w, 30.0);
    assert_eq!(m.last().end, End::Back, "{:?}", m.said);
    m.stuck = vec![("DP-2", m.now)];
    m.run(&mut w, 60.0);
    assert_eq!(m.agains.last(), Some(&Again::Button("DP-2".into())));
    // nor does a press for that one end what the first says
    m.presses("DP-2", None);
    m.stuck.clear();
    m.run(&mut w, 30.0);
    m.stuck = vec![("HDMI-A-1", m.now)];
    m.run(&mut w, 60.0);
    assert_eq!(m.agains.last(), Some(&Again::InVain));
    // another screen that is unplugged during a try is not awaited
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    m.presses("HDMI-A-1", None);
    m.stuck.push(("DP-2", m.now - 20.0));
    m.run(&mut w, 5.0);
    m.stuck.pop();
    m.desk.as_mut().unwrap().screens.retain(|s| s != "DP-2");
    m.run(&mut w, 15.0);
    assert!(m.said.iter().any(|s| s.starts_with("DP-2: not known whether")), "{:?}", m.said);
}

#[test]
fn the_button_is_for_one_screen_that_may_be_turned_off_and_on() {
    // DP-2 may not (a streamed one, or a copy), and with two of them it would not be that one screen
    for stuck in [vec![("DP-2", 100.0)], vec![("HDMI-A-1", 100.0), ("DP-2", 100.0)]] {
        let (mut m, mut w) = (Made::new(), Watch::default());
        m.stuck = stuck;
        m.run(&mut w, 120.0);
        assert_eq!(m.agains, [Again::No]);
    }
}

#[test]
fn a_frozen_main_screen_gets_no_notice() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("DP-1", 100.0)];
    m.run(&mut w, 120.0);
    assert!(m.offers.is_empty() && m.last().end == End::Open);
}

#[test]
fn no_notice_while_locked_and_one_after() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.desk.as_mut().unwrap().locked = true;
    m.run(&mut w, 120.0);
    assert!(m.offers.is_empty() && !m.kept.is_empty());
    m.desk.as_mut().unwrap().locked = false;
    m.run(&mut w, 60.0);
    assert_eq!(m.offers.len(), 1);
}

#[test]
fn a_screen_that_comes_back_takes_the_notice_back() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    m.stuck.clear();
    m.run(&mut w, 3.0);
    // (set up again and late again: that is no "back")
    assert_eq!(m.last().end, End::Open);
    m.run(&mut w, 20.0);
    assert_eq!((m.last().end, m.taken_back), (End::Back, 1));
    assert!(m.said.last().unwrap().starts_with("HDMI-A-1 shows frames again after about 6"), "{:?}", m.said);
    assert_eq!(w.look(&mut m), Next::Note);
}

#[test]
fn a_screen_set_up_again_in_vain_goes_on_standing_still() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 40.0);
    m.stuck = vec![("HDMI-A-1", m.now)];
    m.run(&mut w, 40.0);
    assert_eq!((m.offers.len(), m.taken_back, m.last().end), (1, 0, End::Open));
    assert!(m.last().since.abs_diff(1_000_100) <= 1);
}

#[test]
fn a_second_screen_joins_the_record() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 20.0);
    let (second, wall) = (m.now, m.wall());
    m.stuck.push(("DP-2", second));
    m.run(&mut w, 40.0);
    assert_eq!(m.last().screens, ["HDMI-A-1", "DP-2"]);
    assert_eq!(m.offers.len(), 1);
    // one of them back: the other still stands still
    m.stuck.retain(|(n, _)| *n == "DP-2");
    m.run(&mut w, 30.0);
    assert_eq!((m.last().end, m.taken_back), (End::Open, 1));
    assert_eq!(m.last().screens, ["DP-2"], "the other one came back");
    assert!(m.last().since.abs_diff(wall) <= 1, "since when this one stands still: {} {wall}", m.last().since);
    // a notice of its own takes the place of the one that named the other
    assert!(m.offers.len() == 2 && !m.offers[1].contains("HDMI-A-1") && m.offers[1].contains("DP-2"), "{:?}", m.offers);
    // and it freezes again: said again
    let said = m.said.len();
    m.stuck.push(("HDMI-A-1", m.now));
    m.run(&mut w, 30.0);
    assert_eq!((m.last().screens.len(), m.said.len()), (2, said + 1), "{:?}", m.said);
}

#[test]
fn a_frame_that_comes_just_before_it_would_be_written_down_leaves_nothing() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", m.now)];
    m.run(&mut w, 13.5);
    m.stuck.clear();
    m.run(&mut w, 30.0);
    assert!(m.kept.is_empty() && m.offers.is_empty(), "{:?}", m.said);
    assert!(!m.said.iter().any(|s| s.contains("stands still")), "{:?}", m.said);
}

#[test]
fn silence_of_the_compositor_is_no_sign_that_a_screen_is_back() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    // the screen is set up again, and that hangs in the driver for 10 s: no note, no answer
    let desk = m.desk.take();
    (m.keeps, m.written) = (false, None);
    m.run(&mut w, 10.0);
    // then its next frame is late again
    (m.keeps, m.desk) = (true, desk);
    m.stuck = vec![("HDMI-A-1", m.now)];
    m.run(&mut w, 40.0);
    assert_eq!((m.last().end, m.taken_back, m.offers.len()), (End::Open, 0, 1), "{:?}", m.said);
}

#[test]
fn a_record_never_loses_its_last_screen_to_one_that_is_not_due_yet() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    let start = m.now;
    m.stuck = vec![("HDMI-A-1", start)];
    m.run(&mut w, 20.0);
    m.stuck.push(("DP-2", start + 20.0));
    m.run(&mut w, 8.0);
    // the first is back while the second is not late enough to be written down, and that one is back soon after
    m.stuck.remove(0);
    m.run(&mut w, 5.5);
    m.stuck.clear();
    m.run(&mut w, 30.0);
    assert!(m.kept.iter().all(|r| !r.screens.is_empty()), "{:?}", m.kept);
    assert_eq!((m.last().screens.as_slice(), m.last().end), (["HDMI-A-1".to_string()].as_slice(), End::Back));
}

#[test]
fn a_long_silence_with_another_screen_in_the_note_is_no_sign_either() {
    // (the first look after it falls anywhere in the watch's rhythm)
    for silence in [21.0, 22.0, 23.0, 24.0, 25.0, 26.0] {
        let (mut m, mut w) = (Made::new(), Watch::default());
        let start = m.now;
        m.stuck = vec![("HDMI-A-1", start), ("DP-2", start)];
        m.run(&mut w, 40.0);
        // the first is set up again: out of the note at once, and that hangs in the driver
        m.stuck.remove(0);
        m.written = Some(m.now);
        let desk = m.desk.take();
        m.keeps = false;
        m.run(&mut w, silence);
        // it goes on, writes its note, and names the first again when its new frame is late
        (m.keeps, m.desk) = (true, desk);
        m.written = Some(m.now);
        m.run(&mut w, 3.0);
        m.stuck.push(("HDMI-A-1", m.now - 3.0));
        m.run(&mut w, 40.0);
        assert!(!m.said.iter().any(|s| s.contains("shows frames again")), "{silence}: {:?}", m.said);
        assert_eq!((m.last().end, m.last().screens.len(), m.taken_back, m.offers.len()), (End::Open, 2, 0, 1), "{silence}");
    }
}

#[test]
fn another_terminal_or_no_answer_from_logind_concludes_nothing() {
    for shown in [Some(false), None] {
        let (mut m, mut w) = (Made::new(), Watch::default());
        m.stuck = vec![("HDMI-A-1", 100.0)];
        m.shown = shown;
        m.run(&mut w, 120.0);
        assert!(m.kept.is_empty() && m.offers.is_empty() && m.said.is_empty(), "{shown:?}: {:?}", m.said);
    }
}

#[test]
fn a_switch_to_another_terminal_ends_what_is_known() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    m.shown = None;
    m.run(&mut w, 20.0);
    assert_eq!((m.last().end, m.taken_back), (End::Open, 0));
    m.shown = Some(false);
    m.run(&mut w, 20.0);
    assert_eq!((m.last().end, m.taken_back), (End::Unknown, 1));
}

#[test]
fn after_sleep_it_waits_and_calls_nothing_back() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    let kept = m.kept.len();
    // asleep for an hour; right after, all frames are late for a good while, and the note says so
    m.slept = 3600.0;
    m.stuck = vec![("HDMI-A-1", m.now), ("DP-1", m.now)];
    m.run(&mut w, 28.0);
    assert!(m.written.is_some());
    assert_eq!((m.kept.len(), m.last().end, m.taken_back), (kept + 1, End::Unknown, 1));
    // and then nothing is wrong
    m.stuck.clear();
    m.run(&mut w, 60.0);
    assert_eq!((m.kept.len(), m.offers.len()), (kept + 1, 1));
}

#[test]
fn a_freeze_long_after_waking_is_written_down_in_time() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    assert_eq!(w.look(&mut m), Next::Note);
    m.slept = 3600.0;
    // (waking ends the wait: `Waiter`)
    assert_eq!(w.look(&mut m), Next::Note);
    m.now += 7200.0;
    m.stuck = vec![("HDMI-A-1", m.now)];
    m.run(&mut w, 17.0);
    assert_eq!(m.last().screens, ["HDMI-A-1"]);
    // one that lasts from right after waking on is written down when it may be
    let (mut m, mut w) = (Made::new(), Watch::default());
    w.look(&mut m);
    m.slept = 3600.0;
    m.stuck = vec![("HDMI-A-1", m.now)];
    m.run(&mut w, 29.0);
    assert!(m.kept.is_empty());
    m.run(&mut w, 4.0);
    assert_eq!(m.last().screens, ["HDMI-A-1"]);
}

#[test]
fn a_stuck_screen_that_is_unplugged_is_not_called_back() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    m.stuck.clear();
    m.desk.as_mut().unwrap().screens.pop();
    m.run(&mut w, 20.0);
    assert_eq!((m.last().end, m.taken_back), (End::Unknown, 1));
    assert!(!m.said.iter().any(|s| s.contains("shows frames again")), "{:?}", m.said);
}

#[test]
fn a_note_from_before_another_terminal_starts_nothing() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 5.0);
    (m.shown, m.keeps) = (Some(false), false);
    m.run(&mut w, 300.0);
    // back again, and the compositor is busy with its screens for a moment
    (m.shown, m.desk) = (Some(true), None);
    m.run(&mut w, 10.0);
    assert!(m.said.is_empty() && m.kept.is_empty(), "{:?}", m.said);
}

#[test]
fn a_desktop_that_hangs_too_is_written_down_and_left_alone() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 20.0);
    (m.keeps, m.desk) = (false, None);
    m.run(&mut w, 60.0);
    assert_eq!(m.said.iter().filter(|s| s.contains("does not answer any more")).count(), 1, "{:?}", m.said);
    let asked = m.asked.get();
    m.run(&mut w, 600.0);
    assert_eq!(m.asked.get(), asked, "it was asked again and again");
    assert!(m.offers.is_empty() && m.last().end == End::Open);
}

#[test]
fn a_note_nobody_keeps_any_more_says_nothing() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 60.0)];
    (m.keeps, m.written) = (false, Some(63.0));
    m.run(&mut w, 60.0);
    assert!(m.kept.is_empty() && m.offers.is_empty() && m.said.is_empty(), "{:?}", m.said);
    // of a compositor that has ended: not even asked
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 60.0)];
    m.runs = false;
    m.run(&mut w, 60.0);
    assert_eq!((m.kept.len(), m.asked.get()), (0, 0));
}

#[test]
fn the_end_of_the_session_leaves_the_record_open() {
    let (mut m, mut w) = (Made::new(), Watch::default());
    m.stuck = vec![("HDMI-A-1", 100.0)];
    m.run(&mut w, 60.0);
    // the compositor is ending: the note is gone and it answers no more, for as long as the driver keeps it
    (m.keeps, m.written, m.desk) = (false, None, None);
    m.run(&mut w, 20.0);
    m.runs = false;
    m.run(&mut w, 60.0);
    assert_eq!((m.last().end, m.taken_back), (End::Open, 1));
}

#[test]
fn only_a_freeze_left_open_is_told_at_the_next_sign_in_and_once() {
    let open = Record { since: 5, screens: vec!["DP-1".into()], boot: "before".into(), pid: PID, ..Record::default() };
    let mut m = Made::new();
    // an ordinary crash or power cut leaves nothing here
    assert_eq!(left_open(&mut m, None), None);
    for end in [End::Back, End::Unknown] {
        assert_eq!(left_open(&mut m, Some(Record { end, ..open.clone() })), None);
    }
    assert!(m.kept.is_empty());
    assert_eq!(left_open(&mut m, Some(open.clone())), Some(open.clone()));
    assert_eq!(left_open(&mut m, Some(Record { told: true, ..open.clone() })), None);
    // the same session, the watcher alone started again
    assert_eq!(left_open(&mut m, Some(Record { boot: "this".into(), ..open.clone() })), None);
    assert_eq!((m.last().end, m.last().told), (End::Unknown, false));
    // the same start of the computer, another session
    m.runs = false;
    assert!(left_open(&mut m, Some(Record { boot: "this".into(), ..open })).is_some());
}
