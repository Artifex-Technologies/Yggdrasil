//! The frame-times stream (YGG-151): one line for each page flip of a screen, for whoever measures how frames reach it (a
//! frame-pacing comparison, a frame generator's tuning). `frame-times NAME` on the control socket keeps the connection open
//! and writes, after the header `frame-times NAME refresh_mhz=N`:
//!
//!   flip seq=N t_us=N since_us=N game=0|1 game_since_us=N commit_us=N direct=0|1 vrr=0|1
//!
//! - `seq`: the kernel's frame number of the flip (0 on a driver that gives none; the headless backend counts its own)
//! - `t_us`: when it flipped, on CLOCK_MONOTONIC, in microseconds
//! - `since_us`: since the screen's flip before (not on the first one heard)
//! - `game`: the flip shows a new frame of the full screen window
//! - `game_since_us`: since the last flip that showed one, and `commit_us`: from that window's last commit before the frame
//!   was queued to the flip; both only with game=1, and each only when known
//! - `direct`: the frame went to the screen directly (scanout, no copy); `vrr`: variable refresh was on for it
//!
//! Nothing is worked out for a screen nobody watches. A watcher that does not keep up (its socket full) or has gone is let
//! go: the compositor never waits on one.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// One flip of a screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Record {
    pub seq: u32,
    /// on CLOCK_MONOTONIC
    pub t: Duration,
    pub since: Option<Duration>,
    pub game: bool,
    pub game_since: Option<Duration>,
    pub commit_to_flip: Option<Duration>,
    pub direct: bool,
    pub vrr: bool,
}

/// A record's line, without its newline.
pub fn line(r: &Record) -> String {
    let mut l = format!("flip seq={} t_us={}", r.seq, r.t.as_micros());
    if let Some(d) = r.since {
        l += &format!(" since_us={}", d.as_micros());
    }
    l += &format!(" game={}", u8::from(r.game));
    if r.game {
        if let Some(d) = r.game_since {
            l += &format!(" game_since_us={}", d.as_micros());
        }
        if let Some(d) = r.commit_to_flip {
            l += &format!(" commit_us={}", d.as_micros());
        }
    }
    l + &format!(" direct={} vrr={}", u8::from(r.direct), u8::from(r.vrr))
}

/// The connections watching a screen's flips, by its name.
#[derive(Default)]
pub struct Watchers(Vec<(String, UnixStream)>);

impl Watchers {
    /// Whether someone watches the screen `name`: only then is a record made.
    pub fn watching(&self, name: &str) -> bool {
        self.0.iter().any(|(n, _)| n == name)
    }

    /// A connection that watches `name` from now on: made non-blocking and told the header. False when it could not be.
    pub fn add(&mut self, name: &str, refresh_mhz: i32, stream: UnixStream) -> bool {
        let mut s = &stream;
        let ok = stream.set_nonblocking(true).is_ok()
            && s.write_all(format!("frame-times {name} refresh_mhz={refresh_mhz}\n").as_bytes()).is_ok();
        if ok {
            self.0.push((name.to_string(), stream));
        }
        ok
    }

    /// A flip of the screen `name`, written to each of its watchers; one that has gone, or whose socket is full, is let go.
    pub fn push(&mut self, name: &str, r: &Record) {
        let text = line(r) + "\n";
        self.0.retain(|(n, s)| {
            let mut s = s;
            n != name || s.write_all(text.as_bytes()).is_ok()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flip_is_one_line() {
        let ms = Duration::from_millis;
        let r = Record { seq: 7, t: ms(1000), since: Some(ms(16)), direct: true, ..Default::default() };
        assert_eq!(line(&r), "flip seq=7 t_us=1000000 since_us=16000 game=0 direct=1 vrr=0");
        // a game's frame: how long since its last one, and from its commit to the screen
        let r = Record { game: true, game_since: Some(ms(33)), commit_to_flip: Some(Duration::from_micros(8_500)), vrr: true, ..r };
        assert_eq!(line(&r), "flip seq=7 t_us=1000000 since_us=16000 game=1 game_since_us=33000 commit_us=8500 direct=1 vrr=1");
        // the first flip heard, and a game frame with nothing known before it
        let r = Record { seq: 0, t: ms(5), game: true, ..Default::default() };
        assert_eq!(line(&r), "flip seq=0 t_us=5000 game=1 direct=0 vrr=0");
        // the extra fields belong to game frames only
        let r = Record { game_since: Some(ms(1)), commit_to_flip: Some(ms(1)), ..Default::default() };
        assert_eq!(line(&r), "flip seq=0 t_us=0 game=0 direct=0 vrr=0");
    }

    #[test]
    fn a_watcher_that_stops_reading_is_let_go() {
        let mut w = Watchers::default();
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let (other, reader) = UnixStream::pair().unwrap();
        assert!(w.add("DP-1", 60_000, ours));
        assert!(w.add("DP-2", 144_000, other));
        let mut header = [0u8; 30];
        std::io::Read::read_exact(&mut theirs, &mut header).unwrap();
        assert_eq!(&header, b"frame-times DP-1 refresh_mhz=6");
        assert!(w.watching("DP-1") && w.watching("DP-2") && !w.watching("HDMI-A-1"));
        // the reader of DP-1 reads nothing more: its socket fills, the write would block, and it is let go; DP-2's stays
        let r = Record { seq: 1, ..Default::default() };
        for _ in 0..100_000 {
            w.push("DP-1", &r);
            if !w.watching("DP-1") {
                break;
            }
        }
        assert!(!w.watching("DP-1"), "a full socket ends the watch");
        assert!(w.watching("DP-2"));
        // one that has gone is let go at the next flip. A program that another test starts has a copy of the socket for a moment,
        // and it is gone only when that is
        drop(reader);
        let start = std::time::Instant::now();
        while w.watching("DP-2") && start.elapsed() < Duration::from_secs(5) {
            w.push("DP-2", &r);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!w.watching("DP-2"));
    }
}
