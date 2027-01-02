//! When a screen counts as standing still, and what follows.
//!
//! The note alone proves little: the compositor may have stopped keeping it, another terminal may have the screens, and right after
//! the computer woke every frame may be late. So a screen stands still when the note of this session's compositor names it, its frame
//! has been missing for `STILL`, the session is the one shown, and the computer has been awake for `AWAKE`. When one of
//! these cannot be asked, nothing is concluded from that look.
//!
//! From then on the watcher's own clock counts: `RECORD` after the frame that did not come it is written down, and `OFFER` after it a
//! notice offers a restart, when the main screen works (that is where notices are). Then nothing more, however long it lasts.
//!
//! When it is one screen and the compositor says that it may be turned off and on, the notice has a button for that, too. Only the
//! button does it, and once: a screen that is frozen after it, or again soon, gets a notice that offers the restart alone.

use std::time::Duration;

use crate::note::Note;
use crate::record::{End, Record};

const fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The kernel itself gives a frame up after ten seconds.
pub const STILL: Duration = secs(12);
pub const RECORD: Duration = secs(15);
pub const OFFER: Duration = secs(30);
/// A note is written anew every ten seconds; an older one is not kept any more.
pub const KEPT: Duration = secs(15);
/// After waking.
pub const AWAKE: Duration = secs(30);
/// A screen that leaves the note is back when it stays out of it for this long: one that was only set up again is late again, and
/// in the note, after two to three seconds.
pub const BACK: Duration = secs(5);
/// For this long after the button a screen that is off is on its way back, and the compositor may wait for the driver.
pub const TRY: Duration = secs(60);
/// A screen that freezes again within this time was not helped by it.
pub const HELPED: Duration = secs(600);
/// How often what is written down says that it still lasts.
const AGAIN: Duration = secs(10);

/// What the compositor says when it is asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desk {
    /// the screen that notices come on
    pub main: String,
    pub locked: bool,
    /// the screens that are plugged in and on
    pub screens: Vec<String>,
    /// those of them that the compositor turns off and on when asked: none that is streamed or shows a copy
    pub again: Vec<String>,
    /// the open windows' titles
    pub windows: Vec<String>,
}

/// The notice's button for a screen that is turned off and on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Again {
    /// there is none
    No,
    /// for this screen
    Button(String),
    /// it was pressed, and the screen is frozen all the same
    InVain,
    /// it was pressed, and the compositor did not do it: why, as the end of a sentence ("it's off"), or empty
    Refused(String),
}

/// A press of that button: when, for which screen, and why the compositor did not do it (as in `Again::Refused`) if it did not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Press {
    pub at: Duration,
    pub screen: String,
    pub refused: Option<String>,
}

pub trait World {
    /// A clock that stands still while the computer sleeps, and how long it has slept so far.
    fn now(&self) -> Duration;
    fn slept(&self) -> Duration;
    /// Seconds since 1970.
    fn wall(&self) -> u64;
    fn boot(&self) -> String;
    /// The note, and how long ago it was written.
    fn note(&self) -> Option<(Note, Duration)>;
    /// Whether this process is a compositor that runs.
    fn runs(&self, pid: u32) -> bool;
    /// Whether the session of this process is the one its seat shows, and the computer is not about to sleep.
    /// None: nobody answers.
    fn shown(&self, pid: u32) -> Option<bool>;
    /// None: the compositor does not answer.
    fn desk(&self) -> Option<Desk>;
    fn say(&mut self, line: &str);
    fn keep(&mut self, r: &Record);
    /// The notice with its buttons, and its end when the screen is back.
    fn offer(&mut self, screens: &str, again: &Again);
    /// The press since the last time this was asked.
    fn pressed(&mut self) -> Option<Press>;
    fn take_back(&mut self);
}

/// When to look again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// when there is a new note
    Note,
    After(Duration),
}

/// A screen that stands still.
#[derive(Debug)]
struct Still {
    name: String,
    /// when its frame did not come, by `World::now`
    since: Duration,
    /// since when the note does not name it any more
    missing: Option<Duration>,
}

#[derive(Debug, Default)]
pub struct Watch {
    pid: u32,
    still: Vec<Still>,
    record: Option<Record>,
    /// the screens that the notice names (none: there is none)
    offered: Vec<String>,
    /// the last press of the notice's button for each screen, while it counts (`HELPED`)
    presses: Vec<Press>,
    /// the compositor's silence was written down
    silent: bool,
    kept_at: Duration,
    slept: Duration,
    woke: Option<Duration>,
}

/// "DP-1", "DP-1 and DP-2", "DP-1, DP-2 and DP-3".
pub fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// "The screen DP-1 stands", "The screens DP-1 and DP-2 stand".
pub fn screens(names: &[String], one: &str, more: &str) -> String {
    match names.len() {
        1 => format!("The screen {} {one}", names[0]),
        _ => format!("The screens {} {more}", list(names)),
    }
}

impl Press {
    fn going(&self, now: Duration) -> bool {
        self.refused.is_none() && now.saturating_sub(self.at) < TRY
    }
}

impl Watch {
    pub fn new(w: &impl World) -> Watch {
        Watch { slept: w.slept(), ..Watch::default() }
    }

    /// The screen of the notice's button is being turned off and on.
    fn tries(&self, now: Duration) -> bool {
        self.presses.iter().any(|p| p.going(now))
    }

    fn names(&self) -> Vec<String> {
        self.still.iter().map(|s| s.name.clone()).collect()
    }

    /// One look at everything. It asks nothing of anybody while no note says that a frame is long overdue.
    pub fn look(&mut self, w: &mut impl World) -> Next {
        let (now, slept) = (w.now(), w.slept());
        if slept.saturating_sub(self.slept) >= secs(1) {
            self.woke = Some(now);
            self.lose(w, "the computer slept");
        }
        self.slept = slept;
        if let Some(p) = w.pressed() {
            // (the answer has ended the notice)
            self.offered.clear();
            w.say(&format!(
                "{}: {}",
                p.screen,
                if p.refused.is_none() { "to be turned off and on, as the notice's button says" } else { "it was not turned off and on" }
            ));
            self.presses.retain(|q| q.screen != p.screen && now.saturating_sub(q.at) < HELPED);
            self.presses.push(p);
        }

        let note = w.note();
        if let Some((n, _)) = &note {
            if !w.runs(n.pid) {
                // its compositor has ended: what was written down stays open, for the next sign-in
                self.forget(w);
                return Next::Note;
            }
        } else if self.still.is_empty() {
            return Next::Note;
        }
        if let Some(woke) = self.woke {
            if now.saturating_sub(woke) < AWAKE {
                return Next::After(AWAKE - now.saturating_sub(woke));
            }
            self.woke = None;
        }

        let long = |n: &Note, age: Duration| n.screens.iter().any(|(_, s)| *s + age >= STILL);
        if self.still.is_empty() {
            match &note {
                // (nothing begins with a note that is not kept any more: it may be from before another terminal had the screens)
                Some((_, age)) if *age > KEPT => return Next::Note,
                Some((n, age)) if long(n, *age) => {}
                _ => return Next::After(secs(1)),
            }
        }
        let pid = note.as_ref().map_or(self.pid, |(n, _)| n.pid);
        if !w.runs(pid) {
            self.forget(w);
            return Next::Note;
        }
        match w.shown(pid) {
            Some(true) => {}
            Some(false) => {
                self.lose(w, "another terminal has the screens");
                return Next::After(secs(5));
            }
            None => return Next::After(secs(5)),
        }
        self.pid = pid;
        if let Some((n, age)) = &note {
            if *age > KEPT {
                if self.tries(now) {
                    // (not asked either: as it goes on, it takes this old note away)
                    return Next::After(secs(1));
                }
                if self.silent {
                    // (it is not asked again: a new note says when it goes on)
                    return Next::After(secs(5));
                }
                if w.desk().is_some() {
                    // it answers and keeps no note: this one says nothing any more (or the clock was set: the next one will)
                    if *age > KEPT * 2 {
                        self.lose(w, "the desktop says nothing of it any more");
                        return Next::Note;
                    }
                    return Next::After(secs(5));
                }
                // it hangs itself, since it wrote that
                self.silent = true;
                w.say("the desktop does not answer any more");
            } else {
                if std::mem::take(&mut self.silent) {
                    // (nor does its silence say that a screen is back when the note stayed for another one)
                    for x in self.still.iter_mut().filter(|x| x.missing.is_some()) {
                        x.missing = Some(now);
                    }
                }
            }
            for (name, s) in &n.screens {
                match self.still.iter_mut().find(|x| x.name == *name) {
                    Some(x) => x.missing = None,
                    None if *s + *age >= STILL => {
                        self.still.push(Still { name: name.clone(), since: now.saturating_sub(*s + *age), missing: None })
                    }
                    None => {}
                }
            }
        }
        let named = |name: &str| note.as_ref().is_some_and(|(n, _)| n.screens.iter().any(|(s, _)| s == name));
        for x in self.still.iter_mut().filter(|x| !named(&x.name)) {
            x.missing.get_or_insert(now);
        }
        self.back(w, now);
        self.tell(w, now)
    }

    /// The screens that have been out of the note for long enough, while the compositor answered, are back.
    fn back(&mut self, w: &mut impl World, now: Duration) {
        if self.still.iter().all(|x| x.missing.is_none()) {
            return;
        }
        let Some(desk) = w.desk() else {
            // (it hangs, or is ending: while it does not answer it does not name a screen that is late again either)
            for x in self.still.iter_mut().filter(|x| x.missing.is_some()) {
                x.missing = Some(now);
            }
            return;
        };
        for x in self.still.iter_mut().filter(|x| x.missing.is_some() && !desk.screens.contains(&x.name)) {
            if self.presses.iter().any(|p| p.going(now) && p.screen == x.name) {
                // (off, and about to be on again)
                x.missing = Some(now);
            }
        }
        let gone = |x: &Still| x.missing.filter(|m| now.saturating_sub(*m) >= BACK);
        if !self.still.iter().any(|x| gone(x).is_some()) {
            return;
        }
        let mut how = End::Back;
        for x in self.still.iter().filter(|x| gone(x).is_some()) {
            if desk.screens.contains(&x.name) {
                let after = gone(x).unwrap_or_default().saturating_sub(x.since);
                w.say(&format!("{} shows frames again after about {} s", x.name, after.as_secs()));
            } else {
                w.say(&format!("{}: not known whether it still stands still (it is unplugged or off)", x.name));
                how = End::Unknown;
            }
        }
        self.still.retain(|x| gone(x).is_none());
        if self.still.is_empty() {
            return self.end(w, how);
        }
        // the record and the notice are about those that are left
        let names = self.names();
        if self.offered.iter().any(|s| !names.contains(s)) {
            w.take_back();
            self.offered.clear();
        }
        let first = self.still.iter().map(|x| x.since).min().unwrap_or(now);
        if self.record.as_ref().is_some_and(|r| !r.screens.iter().any(|s| names.contains(s))) {
            // (those that are left are not in it yet: they get their own)
            self.close(w, how);
        }
        if let Some(r) = &mut self.record {
            r.screens.retain(|s| names.contains(s));
            r.last = w.wall();
            r.since = r.last.saturating_sub(now.saturating_sub(first).as_secs());
            w.keep(r);
        }
    }

    /// What is due by now.
    fn tell(&mut self, w: &mut impl World, now: Duration) -> Next {
        // (one that has left the note may be back: nothing begins with it)
        let late: Vec<&Still> = self.still.iter().filter(|x| x.missing.is_none()).collect();
        let Some(first) = late.iter().map(|x| x.since).min() else { return Next::After(secs(1)) };
        let lasted = now.saturating_sub(first);
        if lasted < RECORD {
            return Next::After(secs(1));
        }
        let names: Vec<String> = late.iter().map(|x| x.name.clone()).collect();
        let new = self.record.as_ref().is_none_or(|r| !names.iter().all(|n| r.screens.contains(n)));
        if new {
            let old = self.record.take();
            let desk = w.desk();
            let mut r = old.unwrap_or_else(|| Record {
                since: w.wall().saturating_sub(lasted.as_secs()),
                boot: w.boot(),
                pid: self.pid,
                ..Record::default()
            });
            r.last = w.wall();
            r.screens.extend(names.iter().filter(|n| !r.screens.contains(n)).cloned().collect::<Vec<_>>());
            let open = desk.map_or("the desktop does not answer".to_string(), |d| {
                r.asked = w.wall();
                r.windows = d.windows;
                match r.windows.len() {
                    1 => "1 window is open".to_string(),
                    n => format!("{n} windows are open"),
                }
            });
            w.keep(&r);
            self.record = Some(r);
            self.kept_at = now;
            let what = screens(&names, "stands", "stand");
            w.say(&format!("{what} still for {} s: the graphics driver has not shown a frame; {open}", lasted.as_secs()));
        } else if now.saturating_sub(self.kept_at) >= AGAIN {
            if let Some(r) = &mut self.record {
                r.last = w.wall();
                w.keep(r);
            }
            self.kept_at = now;
        }
        if lasted >= OFFER && self.offered.is_empty() && !self.tries(now) && self.still.iter().all(|x| x.missing.is_none()) {
            // (locked, or no answer: at a later look)
            if let Some(d) = w.desk().filter(|d| !d.locked) {
                if !names.contains(&d.main) {
                    let pressed = |n: &String| self.presses.iter().find(|p| p.screen == *n && now.saturating_sub(p.at) < HELPED);
                    let again = match &names[..] {
                        [one] => match pressed(one) {
                            Some(Press { refused: Some(why), .. }) => Again::Refused(why.clone()),
                            Some(_) => Again::InVain,
                            None if d.again.contains(one) => Again::Button(one.clone()),
                            None => Again::No,
                        },
                        _ => Again::No,
                    };
                    w.offer(&screens(&names, "is", "are"), &again);
                    self.offered = names;
                }
            }
        }
        Next::After(if lasted < OFFER || self.still.iter().any(|x| x.missing.is_some()) { secs(1) } else { secs(5) })
    }

    /// Nobody knows how it goes on.
    fn lose(&mut self, w: &mut impl World, why: &str) {
        if !self.still.is_empty() {
            w.say(&format!("{}: not known whether it still stands still ({why})", list(&self.names())));
            self.end(w, End::Unknown);
        }
    }

    fn close(&mut self, w: &mut impl World, how: End) {
        if let Some(mut r) = self.record.take() {
            (r.end, r.last) = (how, w.wall());
            w.keep(&r);
        }
    }

    fn end(&mut self, w: &mut impl World, how: End) {
        self.close(w, how);
        self.forget(w);
    }

    fn forget(&mut self, w: &mut impl World) {
        if !self.offered.is_empty() {
            w.take_back();
        }
        (self.still, self.record, self.offered, self.silent) = (vec![], None, vec![], false);
        // (one that came to nothing says nothing of the next freeze)
        self.presses.retain(|p| p.refused.is_none());
    }
}

/// At a start, what the last freeze left open, to be told once (`Record::told`). A session that goes on (this watcher alone was
/// started again) is no next sign-in: then the note, if there is one, tells the rest. Only a freeze ever wrote it down, so after an
/// ordinary crash or power cut there is nothing here.
pub fn left_open(w: &mut impl World, r: Option<Record>) -> Option<Record> {
    let r = r.filter(|r| r.end == End::Open && !r.told)?;
    if r.boot == w.boot() && w.runs(r.pid) {
        w.keep(&Record { end: End::Unknown, ..r });
        return None;
    }
    Some(r)
}
