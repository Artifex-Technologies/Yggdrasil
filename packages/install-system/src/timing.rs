//! How long the install takes, step by step (Labyrinth LAB-65): the clock starts with the program, each `STEP` line carries
//! the milliseconds since then, and at the end the install writes `/var/log/yggdrasil-install-timing.json` into the new
//! system and prints the same as a `TIMING` line. Step names and milliseconds only: nothing about the disk, the account or the
//! computer.
//!
//! With a two-part plan the program starts at the Disk page's confirmation, and the person then answers the later pages: the
//! time from `READY` until the rest of the plan came is `waiting_ms` (it is in `total_ms`, not in any step), and
//! `install_to_done_ms` runs from the moment the rest of the plan came (the Install click) to the end. With a whole plan the
//! program starts at the Install click, and the two totals are the same.

use crate::pyjson::{dict, int, s, Py};
use crate::sys::Clock;

/// Where the record goes, inside the new system.
pub const FILE: &str = "/var/log/yggdrasil-install-timing.json";

pub struct Timing {
    clock: Clock,
    start: u64,
    /// Each step: its number, its name and when it began.
    steps: Vec<(usize, &'static str, u64)>,
    /// The parts timed inside steps (a program or a group of them): name and milliseconds, in the order they ended.
    parts: Vec<(&'static str, u64)>,
    /// A two-part plan: when READY was said, and when the rest of the plan came.
    ready: Option<u64>,
    rest: Option<u64>,
}

impl Timing {
    pub fn new(clock: Clock) -> Timing {
        let start = clock();
        Timing { clock, start, steps: vec![], parts: vec![], ready: None, rest: None }
    }

    /// The clock itself (for a thread of the program's own).
    pub fn clock(&self) -> Clock {
        self.clock.clone()
    }

    /// Milliseconds since the program started, for a reading of the clock.
    pub fn since_start(&self, at: u64) -> u64 {
        at.saturating_sub(self.start)
    }

    /// Milliseconds since the program started.
    pub fn now(&self) -> u64 {
        self.since_start((self.clock)())
    }

    /// Step `n` begins now: the milliseconds since the start.
    pub fn step(&mut self, n: usize, name: &'static str) -> u64 {
        let at = self.now();
        self.steps.push((n, name, at));
        at
    }

    pub fn part(&mut self, name: &'static str, ms: u64) {
        self.parts.push((name, ms));
    }

    /// READY was said; the rest of the plan came at `rest` (milliseconds since the start; earlier than READY when the
    /// Install click came while steps 1 to 7 were still running).
    pub fn ready(&mut self, ready: u64, rest: u64) {
        self.ready = Some(ready);
        self.rest = Some(rest);
    }

    /// The time spent waiting for the rest of the plan after READY.
    fn waiting(&self) -> u64 {
        match (self.ready, self.rest) {
            (Some(ready), Some(rest)) => rest.saturating_sub(ready),
            _ => 0,
        }
    }

    /// The record, `end` milliseconds after the start.
    pub fn record(&self, end: u64) -> Py {
        let waiting = self.waiting();
        let steps = self
            .steps
            .iter()
            .enumerate()
            .map(|(i, (n, name, at))| {
                let until = self.steps.get(i + 1).map_or(end, |next| next.2);
                let mut ms = until.saturating_sub(*at);
                if self.ready.is_some_and(|r| *at <= r && r < until) {
                    ms = ms.saturating_sub(waiting);
                }
                dict(vec![("step", int(*n as i128)), ("name", s(name)), ("ms", int(ms as i128))])
            })
            .collect();
        let parts = self.parts.iter().map(|(name, ms)| dict(vec![("name", s(name)), ("ms", int(*ms as i128))])).collect();
        dict(vec![
            ("steps", Py::List(steps)),
            ("parts", Py::List(parts)),
            ("waiting_ms", int(waiting as i128)),
            ("install_to_done_ms", int(end.saturating_sub(self.rest.unwrap_or(0)) as i128)),
            ("total_ms", int(end as i128)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    #[test]
    fn steps_parts_and_the_wait_for_the_rest() {
        let t = Arc::new(AtomicU64::new(5000));
        let c = t.clone();
        let mut timing = Timing::new(Arc::new(move || c.load(Ordering::SeqCst)));
        let at = |ms: u64| t.store(5000 + ms, Ordering::SeqCst);
        assert_eq!(timing.step(1, "One"), 0);
        at(100);
        timing.step(2, "Two");
        at(250);
        timing.part("a program", 120);
        // READY at 300, the rest came at 10300, step 3 began at 10310
        timing.ready(300, 10_300);
        at(10_310);
        timing.step(3, "Three");
        let r = timing.record(10_400);
        assert_eq!(
            r.dumps(),
            r#"{"steps": [{"step": 1, "name": "One", "ms": 100}, {"step": 2, "name": "Two", "ms": 210}, {"step": 3, "name": "Three", "ms": 90}], "parts": [{"name": "a program", "ms": 120}], "waiting_ms": 10000, "install_to_done_ms": 100, "total_ms": 10400}"#
        );
        // the Install click before READY: no waiting, and the time from the click includes the rest of the first part
        let mut early = Timing::new(Arc::new(|| 0));
        early.step(1, "One");
        early.ready(300, 120);
        assert_eq!(early.record(1000).at("waiting_ms"), &int(0));
        assert_eq!(early.record(1000).at("install_to_done_ms"), &int(880));
        // a whole plan: from the start
        let whole = Timing::new(Arc::new(|| 7));
        assert_eq!(whole.record(1000).at("install_to_done_ms"), &int(1000));
    }
}
