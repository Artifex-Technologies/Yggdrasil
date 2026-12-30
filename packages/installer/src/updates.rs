//! The updates since the medium was made, as the window sees them: the install program fetches them while the person answers the
//! pages (its `UPDATES` lines, docs/INSTALLER.md), and they go in with the install when all of them are there. When some are
//! still missing at the Install click, the person is asked: wait, or install now and update after the first start. Waiting needs
//! nothing of the install program: it gets the rest of the choices later.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The speed is that of the last half minute.
const LOOK_BACK: Duration = Duration::from_secs(30);

/// How far the download is, by the last `UPDATES` line.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum State {
    /// Nothing was said of updates: the OS does not ask for them, or the disk part has not come to it.
    #[default]
    None,
    /// What is in and what there is, packages and bytes; no packages at all while the list is worked out.
    Fetching { packages: u64, of: u64, bytes: u64, of_bytes: u64 },
    /// All are in and checked.
    Ready,
    /// There are none with this install, and why.
    Off(String),
    /// They are in the new system.
    Installed,
}

/// What follows `UPDATES `.
pub fn parse(rest: &str) -> Option<State> {
    if rest == "READY" {
        return Some(State::Ready);
    }
    if rest == "INSTALLED" {
        return Some(State::Installed);
    }
    if let Some(why) = rest.strip_prefix("OFF ") {
        return Some(State::Off(why.to_string()));
    }
    let n: Vec<u64> = rest.split(' ').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let [packages, of, bytes, of_bytes] = n[..] else { return None };
    Some(State::Fetching { packages, of, bytes, of_bytes })
}

/// The question at the Install click.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    Ask,
    /// The person waits: the install goes on by itself once they are ready, or cannot be had.
    Waiting,
}

#[derive(Default)]
pub struct Updates {
    pub state: State,
    /// They went into the new system already, before the Install click; what is chosen since is still fetched.
    in_system: bool,
    pub ask: Option<Ask>,
    /// "Install now, update after the first start" was chosen.
    pub left_out: bool,
    /// When how many bytes were in.
    seen: VecDeque<(Instant, u64)>,
    /// The choices (browsers, optional parts) that the install program was told, and as they are now since when.
    told: Option<String>,
    wanted: Option<(String, Instant)>,
}

impl Updates {
    pub fn heard(&mut self, state: State, now: Instant) {
        if let State::Fetching { bytes, .. } = state {
            // a new list counts anew
            if self.seen.back().is_some_and(|(_, b)| *b > bytes) {
                self.seen.clear();
            }
            self.seen.push_back((now, bytes));
        }
        match state {
            State::Installed => self.in_system = true,
            State::Off(_) => self.in_system = false,
            _ => {}
        }
        self.state = state;
    }

    /// Whether the install program fetches what is chosen together with the updates: then `--prefetch` does not.
    pub fn fetches(&self) -> bool {
        self.in_system || matches!(self.state, State::Fetching { .. } | State::Ready)
    }

    /// Once a frame: the choices, when the install program does not know them yet and they have stayed put for a moment (or
    /// `settled`: the pages they are made on are behind). Only a program that spoke of updates takes such a line.
    pub fn tell_now(&mut self, choices: &str, settled: bool, now: Instant) -> bool {
        if self.wanted.as_ref().is_none_or(|(w, _)| w != choices) {
            self.wanted = Some((choices.to_string(), now));
        }
        let settled = settled || self.wanted.as_ref().is_some_and(|(_, since)| now.duration_since(*since) >= crate::prefetch::SETTLE);
        let tell = self.fetches() && settled && self.told.as_deref() != Some(choices);
        if tell {
            self.told = Some(choices.to_string());
        }
        tell
    }

    /// How long until the choices have stayed put for long enough to be told: the window is not drawn again by itself (None: nothing waits for that).
    pub fn settles_in(&self, now: Instant) -> Option<std::time::Duration> {
        let (choices, since) = self.wanted.as_ref()?;
        let waits = self.fetches() && self.told.as_ref() != Some(choices);
        crate::prefetch::SETTLE.checked_sub(now.duration_since(*since)).filter(|left| waits && !left.is_zero())
    }

    /// Whether the Install click has to ask first. A chosen browser alone is no reason: the install fetches what is missing.
    pub fn missing(&self) -> bool {
        !self.in_system && matches!(self.state, State::Fetching { .. })
    }

    /// How much of the download is in, 0 to 1.
    pub fn share(&self) -> f32 {
        match self.state {
            State::Fetching { bytes, of_bytes, .. } if of_bytes > 0 => (bytes as f64 / of_bytes as f64).min(1.0) as f32,
            State::Ready => 1.0,
            _ => 0.0,
        }
    }

    /// The Summary's quiet line; empty: nothing to say.
    pub fn line(&self) -> String {
        const IN: &str = "The updates are installed already";
        match &self.state {
            State::Fetching { packages, of, bytes, of_bytes } if self.in_system && packages < of => {
                let (bytes, of_bytes) = (megabytes(*bytes), megabytes(*of_bytes));
                format!("{IN}. What you chose: {packages} of {of} packages downloaded ({bytes} of {of_bytes})")
            }
            _ if self.in_system => IN.into(),
            State::None | State::Installed => String::new(),
            State::Fetching { of: 0, .. } => "Updates: working out what to download…".into(),
            State::Fetching { packages, of, .. } if packages == of => "Updates: all downloaded, checking them…".into(),
            State::Fetching { packages, of, bytes, of_bytes } => {
                format!("Updates: {packages} of {of} packages downloaded ({} of {})", megabytes(*bytes), megabytes(*of_bytes))
            }
            State::Ready => "The updates are downloaded: they go in with the install".into(),
            State::Off(why) => format!("Without updates ({why}): get them after the first start"),
        }
    }

    /// How much is left, and how long that takes when it can be told.
    pub fn left(&mut self, now: Instant) -> String {
        let State::Fetching { packages, of, bytes, of_bytes } = self.state else { return String::new() };
        if of == 0 {
            return "What there is to download is still being worked out.".into();
        }
        if packages == of {
            return "All of them are downloaded and are being checked.".into();
        }
        while self.seen.len() > 1 && now.duration_since(self.seen[1].0) >= LOOK_BACK {
            self.seen.pop_front();
        }
        let left = of_bytes.saturating_sub(bytes);
        let what = format!("{} of {} are still to be downloaded", megabytes(left), megabytes(of_bytes));
        match self.seen.front().and_then(|(at, from)| time_left(now.duration_since(*at), bytes.saturating_sub(*from), left)) {
            Some(time) => format!("{what}{time}."),
            None => format!("{what}."),
        }
    }

    /// The Done page's line, unless the install program's own notes say it.
    pub fn done_line(&self) -> Option<String> {
        match &self.state {
            _ if self.in_system => Some("The updates that came out since this medium was made are installed, too.".into()),
            _ if self.left_out => {
                Some("The updates that came out since this medium was made are not installed: get them after the first start.".into())
            }
            State::Off(why) => Some(format!("Installed without updates ({why}): get them after the first start.")),
            _ => None,
        }
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1_000_000))
}

/// How long `left` bytes take when `got` came in `over`; None before that can be told.
fn time_left(over: Duration, got: u64, left: u64) -> Option<String> {
    // (that nothing comes in is only said once it has been so for all of that time)
    if over < if got == 0 { LOOK_BACK } else { Duration::from_secs(3) } {
        return None;
    }
    if got == 0 {
        return Some(", and nothing has come in for half a minute".into());
    }
    let minutes = left as f64 / (got as f64 / over.as_secs_f64()) / 60.0;
    let time = match minutes {
        m if m < 1.0 => "less than a minute".into(),
        m if m < 1.5 => "about a minute".into(),
        m if m < 90.0 => format!("about {} minutes", m.round()),
        m => format!("about {} hours", (m / 60.0).round()),
    };
    Some(format!(", {time} at the speed of the last half minute"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fetching(packages: u64, bytes: u64) -> State {
        State::Fetching { packages, of: 80, bytes, of_bytes: 744_000_000 }
    }

    #[test]
    fn the_install_programs_lines() {
        assert_eq!(parse("3 80 1000 744000000"), Some(fetching(3, 1000)));
        assert_eq!(parse("READY"), Some(State::Ready));
        assert_eq!(parse("INSTALLED"), Some(State::Installed));
        assert_eq!(parse("OFF the connection is metered"), Some(State::Off("the connection is metered".into())));
        for other in ["", "3 80 1000", "3 80 1000 2 5", "3 x 1 1", "SOON"] {
            assert_eq!(parse(other), None, "{other}");
        }
    }

    #[test]
    fn what_is_left_and_how_long_by_the_last_half_minute() {
        let mut u = Updates::default();
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        u.heard(State::Fetching { packages: 0, of: 0, bytes: 0, of_bytes: 0 }, at(0));
        assert!(u.missing() && u.left(at(0)).contains("worked out") && u.share() == 0.0);
        u.heard(fetching(0, 0), at(1));
        assert_eq!(u.left(at(2)), "744 MB of 744 MB are still to be downloaded.", "too early to tell");
        // a fast start, then 1 MB a second
        u.heard(fetching(10, 300_000_000), at(5));
        for s in 1..=40 {
            u.heard(fetching(10, 300_000_000 + s * 1_000_000), at(5 + s));
        }
        assert_eq!(u.left(at(45)), "404 MB of 744 MB are still to be downloaded, about 7 minutes at the speed of the last half minute.");
        assert_eq!(u.left(at(80)), "404 MB of 744 MB are still to be downloaded, and nothing has come in for half a minute.");
        let mut slow = Updates::default();
        slow.heard(fetching(0, 0), at(0));
        assert!(!slow.left(at(29)).contains("nothing has come in") && slow.left(at(31)).contains("nothing has come in for half a minute"));
        // a new list begins anew
        u.heard(fetching(2, 5_000_000), at(81));
        assert_eq!(u.left(at(82)), "739 MB of 744 MB are still to be downloaded.");
        u.heard(fetching(80, 744_000_000), at(90));
        assert!(u.missing() && u.left(at(90)).contains("being checked"));
        u.heard(State::Ready, at(91));
        assert!(!u.missing() && u.share() == 1.0 && u.done_line().is_none());
        // left out while a browser was still missing, and yet all that was ready went in
        u.left_out = true;
        u.heard(State::Installed, at(92));
        assert!(u.done_line().is_some_and(|l| l.contains("are installed")));
    }

    #[test]
    fn the_choices_are_told_once_they_stay_put_and_only_to_a_program_that_fetches() {
        let mut u = Updates::default();
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        assert!(!u.tell_now("a", true, at(0)), "nothing said of updates: an older program, or none");
        u.heard(fetching(0, 0), at(5));
        assert!(u.tell_now("a", false, at(5)) && !u.tell_now("a", false, at(9)));
        assert!(!u.tell_now("b", false, at(10)) && !u.tell_now("b", false, at(11)) && u.tell_now("b", false, at(12)));
        u.heard(State::Ready, at(13));
        assert!(u.tell_now("c", true, at(13)), "the Summary: at once");
        u.heard(State::Off("offline".into()), at(14));
        assert!(!u.tell_now("d", true, at(20)));
    }

    /// They went in while the person was at the pages: the click asks nothing, also while a browser chosen since is fetched, and
    /// the choices are still told. When they come out again (the system was made again without them), all of that ends.
    #[test]
    fn updates_that_are_in_before_the_click() {
        let mut u = Updates::default();
        let at = Instant::now();
        u.heard(State::Ready, at);
        assert_eq!(u.line(), "The updates are downloaded: they go in with the install");
        let some = State::Fetching { packages: 1, of: 3, bytes: 20_000_000, of_bytes: 90_000_000 };
        let none = State::Fetching { packages: 0, of: 0, bytes: 0, of_bytes: 0 };
        let all = State::Fetching { packages: 3, of: 3, bytes: 90_000_000, of_bytes: 90_000_000 };
        for state in [State::Installed, none, some.clone(), all, State::Ready] {
            u.heard(state.clone(), at);
            assert!(u.fetches() && !u.missing(), "{state:?}");
            assert!(u.done_line().is_some_and(|l| l.contains("are installed")), "{state:?}");
            let line = u.line();
            let more = ". What you chose: 1 of 3 packages downloaded (20 MB of 90 MB)";
            assert_eq!(line.strip_prefix("The updates are installed already"), Some(if state == some { more } else { "" }), "{state:?}");
        }
        assert!(u.tell_now("another browser", true, at));
        u.heard(State::Off("they could not be installed: the disk is full".into()), at);
        assert!(!u.fetches() && u.line().starts_with("Without updates (they could not be installed"));
        assert!(u.done_line().is_some_and(|l| l.starts_with("Installed without updates (they could not be installed: the disk is full)")));
    }

    #[test]
    fn times() {
        let s = Duration::from_secs;
        let time_left = |over, got, left| {
            time_left(over, got, left).map(|t| t.trim_start_matches(", ").replace(" at the speed of the last half minute", ""))
        };
        assert_eq!(time_left(s(10), 100, 500).as_deref(), Some("less than a minute"));
        assert_eq!(time_left(s(10), 100, 700).as_deref(), Some("about a minute"));
        assert_eq!(time_left(s(10), 100, 12_000).as_deref(), Some("about 20 minutes"));
        assert_eq!(time_left(s(10), 100, 120_000).as_deref(), Some("about 3 hours"));
    }
}
