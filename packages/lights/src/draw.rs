//! The effects a device does not have, drawn here frame by frame for a device that takes a whole frame of colours (OpenRazer's
//! custom matrix): flame on every such device, and stars and breathing on one without its own (a mouse).
//!
//! Each frame is a function of the time alone (`pixels`): no state is kept between frames, a frame for any moment can be
//! worked out again (the tests do), and the randomness is a hash of the light, the moment and the effect, so it never repeats
//! in a way the eye catches. `run` sends the frames: `FPS` a second while a job is there and the lights are not held off, and
//! nothing at all otherwise (it then waits on its channel, so an idle service draws nothing and wakes for nothing).

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use yggdrasil_conf::lighting::{Colours, Speed};

use crate::razer::Paint;

/// Frames a second: enough for a flame on LEDs, a quarter of a screen's.
pub const FPS: u32 = 15;

/// One breath, in and out, in seconds (as long as a Razer keyboard's own).
const BREATH: f64 = 4.0;

/// An effect drawn here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    Flame,
    Stars,
    Breathing,
}

impl Drawn {
    pub fn label(self) -> &'static str {
        match self {
            Drawn::Flame => "flame",
            Drawn::Stars => "stars",
            Drawn::Breathing => "breathing",
        }
    }
}

/// What one device is drawn: its id on the bus, its rows and columns, the effect, its colours and speed.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: String,
    pub rows: u8,
    pub cols: u8,
    pub effect: Drawn,
    pub paint: Paint,
    pub speed: Speed,
}

/// A whole number mixed into another (a splitmix-like hash): the same light and moment always give the same.
fn hash(a: u32, b: u32, salt: u32) -> u32 {
    let mut x = (a as u64) << 32 | b as u64;
    x ^= (salt as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (x ^ (x >> 31)) as u32
}

/// 0 to 1, from the hash.
fn unit(a: u32, b: u32, salt: u32) -> f64 {
    hash(a, b, salt) as f64 / u32::MAX as f64
}

/// Smooth noise along `x` (0 to 1), one lane of it per `lane`: random values at whole numbers, eased between them.
fn noise(x: f64, lane: u32) -> f64 {
    let i = x.floor();
    let f = x - i;
    let s = f * f * (3.0 - 2.0 * f);
    let i = i as i64 as u32;
    let (a, b) = (unit(i, lane, 1), unit(i.wrapping_add(1), lane, 1));
    a + (b - a) * s
}

fn mix(a: [u8; 3], b: [u8; 3], k: f64) -> [u8; 3] {
    let k = k.clamp(0.0, 1.0);
    std::array::from_fn(|i| (a[i] as f64 + (b[i] as f64 - a[i] as f64) * k).round() as u8)
}

fn scale(c: [u8; 3], k: f64) -> [u8; 3] {
    mix([0; 3], c, k)
}

/// A bright colour of the hue at `h` (0 to 1).
fn hue(h: f64) -> [u8; 3] {
    yggdrasil_conf::lighting::hsl(h * 360.0, 1.0, 0.5)
}

/// A flame's colour for a heat from 0 (nothing) to 1 (its core). One colour: dark at the tips, the colour, then paler towards
/// white in the core. Two: the second colour at the tips, the first in the core.
fn flame_colour(paint: &Paint, heat: f64) -> [u8; 3] {
    let heat = heat.clamp(0.0, 1.0);
    match paint.colours {
        Colours::Two => {
            if heat < 0.45 {
                scale(paint.second, heat / 0.45)
            } else {
                mix(paint.second, paint.first, (heat - 0.45) / 0.55)
            }
        }
        _ => {
            if heat < 0.65 {
                scale(paint.first, heat / 0.65)
            } else {
                mix(paint.first, mix(paint.first, [255; 3], 0.5), (heat - 0.65) / 0.35)
            }
        }
    }
}

/// How long one star lasts, from coming to going, in seconds.
fn star_time(speed: Speed) -> f64 {
    match speed {
        Speed::Fast => 0.9,
        Speed::Medium => 1.6,
        Speed::Slow => 2.6,
    }
}

/// Every light's colour at `t` seconds, row by row (the top row first).
pub fn pixels(job: &Job, t: f64) -> Vec<[u8; 3]> {
    let (rows, cols) = (job.rows.max(1) as usize, job.cols.max(1) as usize);
    let mut out = Vec::with_capacity(rows * cols);
    match job.effect {
        Drawn::Breathing => {
            let n = (t / BREATH).floor();
            // in and out once a breath, eased at both ends (LEDs look linear only near full brightness)
            let level = (1.0 - (std::f64::consts::TAU * (t / BREATH - n)).cos()) / 2.0;
            let level = level * level;
            let n = n as i64 as u32;
            let colour = match job.paint.colours {
                Colours::One => job.paint.first,
                Colours::Two if n.is_multiple_of(2) => job.paint.first,
                Colours::Two => job.paint.second,
                Colours::Random => hue(unit(n, 0, 7)),
            };
            out.resize(rows * cols, scale(colour, level));
        }
        Drawn::Stars => {
            let life = star_time(job.speed);
            for i in 0..(rows * cols) as u32 {
                // each light on its own clock: in each of its turns it is a star or not, and then of one colour
                let own = t / life + unit(i, 0, 3);
                let turn = own.floor() as i64 as u32;
                let lit = unit(i, turn, 4) < 0.4;
                let level = if lit { (std::f64::consts::PI * (own - own.floor())).sin().powi(2) } else { 0.0 };
                let colour = match job.paint.colours {
                    Colours::One => job.paint.first,
                    Colours::Two if hash(i, turn, 5).is_multiple_of(2) => job.paint.first,
                    Colours::Two => job.paint.second,
                    Colours::Random => hue(unit(i, turn, 6)),
                };
                out.push(scale(colour, level));
            }
        }
        Drawn::Flame => {
            for r in 0..rows {
                // 0 at the bottom row, 1 at the top
                let height = if rows > 1 { (rows - 1 - r) as f64 / (rows - 1) as f64 } else { 0.0 };
                for c in 0..cols as u32 {
                    // each column's tongue rises and falls, slowly and quickly at once
                    let tongue = 0.35 + 0.65 * (0.6 * noise(t * 1.3, c) + 0.4 * noise(t * 3.1, c + 1000));
                    let heat = if rows > 1 {
                        let body = (1.0 - height / tongue.max(0.05)).clamp(0.0, 1.0).powf(0.8);
                        body * (0.8 + 0.2 * noise(t * 8.0, c * 31 + r as u32 + 2000))
                    } else {
                        // a row of lights alone (a mouse): embers that glow and flare
                        tongue
                    };
                    out.push(flame_colour(&job.paint, heat));
                }
            }
        }
    }
    out
}

/// One frame as OpenRazer's `setKeyRow` takes it, into `out`: for each row its number, its first and last column, then its
/// colours (red, green, blue each).
pub fn frame(job: &Job, t: f64, out: &mut Vec<u8>) {
    let (rows, cols) = (job.rows.max(1), job.cols.max(1));
    let px = pixels(job, t);
    out.clear();
    for r in 0..rows {
        out.extend_from_slice(&[r, 0, cols - 1]);
        for p in &px[r as usize * cols as usize..(r as usize + 1) * cols as usize] {
            out.extend_from_slice(p);
        }
    }
}

/// What the drawing is told.
pub enum Cmd {
    /// Draw these from now on (none: draw nothing); answered once the frames of the old ones have stopped.
    Jobs(Vec<Job>, Sender<()>),
    /// The lights are held off for a dimmed screen (true) or not: nothing is drawn while they are.
    Hold(bool),
}

/// Draws until the channel closes: each job's frame `FPS` times a second through `send` (the device's id, the frame), none
/// while there is no job or the lights are held off. A frame the same as the device's last one is not sent again. A device
/// that refuses a frame (unplugged, the daemon gone) is dropped until the next jobs come.
pub fn run(rx: Receiver<Cmd>, mut send: impl FnMut(&str, &[u8]) -> Result<(), String>) {
    let tick = Duration::from_secs(1) / FPS;
    let start = Instant::now();
    // each job with the last frame it was sent
    let mut jobs: Vec<(Job, Vec<u8>)> = vec![];
    let mut held = false;
    let mut next = Instant::now();
    let mut buf = vec![];
    loop {
        let cmd = if jobs.is_empty() || held {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        match cmd {
            Some(Cmd::Jobs(new, done)) => {
                jobs = new.into_iter().map(|j| (j, vec![])).collect();
                next = Instant::now();
                let _ = done.send(());
                continue;
            }
            Some(Cmd::Hold(h)) => {
                // back from being held: every device gets a whole frame again
                if held && !h {
                    jobs.iter_mut().for_each(|(_, last)| last.clear());
                }
                held = h;
                next = Instant::now();
                continue;
            }
            None => {}
        }
        let t = start.elapsed().as_secs_f64();
        jobs.retain_mut(|(job, last)| {
            frame(job, t, &mut buf);
            if *last == buf {
                return true;
            }
            match send(&job.id, &buf) {
                Ok(()) => {
                    std::mem::swap(last, &mut buf);
                    true
                }
                Err(e) => {
                    eprintln!("yggdrasil-lights: {} is no longer drawn: {e}", job.effect.label());
                    false
                }
            }
        });
        next += tick;
        let now = Instant::now();
        if next < now {
            // fell behind (a slow device, a busy machine): the next frame a tick from now, none made up for
            next = now + tick;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};

    const PURPLE: [u8; 3] = [0x7c, 0x54, 0xd6];

    fn job(id: &str, rows: u8, cols: u8, effect: Drawn, paint: Paint) -> Job {
        Job { id: id.into(), rows, cols, effect, paint, speed: Speed::Medium }
    }

    fn two(a: [u8; 3], b: [u8; 3]) -> Paint {
        Paint { colours: Colours::Two, first: a, second: b }
    }

    /// The share of a colour in `c`, 0 to 1: how far `c` is the colour scaled down (black is 0).
    fn level_of(c: [u8; 3], of: [u8; 3]) -> f64 {
        c[0] as f64 / of[0] as f64
    }

    #[test]
    fn a_frame_is_openrazers_rows_with_their_columns() {
        let j = job("K", 2, 3, Drawn::Breathing, Paint::one([200, 100, 50]));
        let mut out = vec![];
        frame(&j, BREATH / 2.0, &mut out);
        assert_eq!(out, [0, 0, 2, 200, 100, 50, 200, 100, 50, 200, 100, 50, 1, 0, 2, 200, 100, 50, 200, 100, 50, 200, 100, 50]);
        // the keyboard's 6 x 22 and the mouse's 1 x 13
        frame(&job("K", 6, 22, Drawn::Flame, Paint::one(PURPLE)), 1.0, &mut out);
        assert_eq!(out.len(), 6 * (3 + 22 * 3));
        assert_eq!((out[0], out[1], out[2], out[69], out[70], out[71]), (0, 0, 21, 1, 0, 21));
        frame(&job("M", 1, 13, Drawn::Stars, Paint::one(PURPLE)), 1.0, &mut out);
        assert_eq!((out.len(), out[0], out[2]), (3 + 13 * 3, 0, 12));
    }

    #[test]
    fn breathing_goes_in_and_out_once_a_breath() {
        let j = job("M", 1, 13, Drawn::Breathing, Paint::one([200, 100, 50]));
        let at = |t: f64| pixels(&j, t);
        assert!(at(0.0).iter().all(|p| *p == [0; 3]), "out at the start of a breath");
        assert!(at(BREATH / 2.0).iter().all(|p| *p == [200, 100, 50]), "full at its middle");
        assert!(at(BREATH).iter().all(|p| *p == [0; 3]), "out again");
        let (a, b) = (level_of(at(BREATH * 0.25)[0], [200, 100, 50]), level_of(at(BREATH * 0.4)[0], [200, 100, 50]));
        assert!(0.0 < a && a < b && b < 1.0, "rising: {a} {b}");
        assert!(at(1.3).windows(2).all(|w| w[0] == w[1]), "every light the same");
        // two colours: a breath in each by turns
        let j = job("M", 1, 13, Drawn::Breathing, two([200, 0, 0], [0, 0, 200]));
        assert_eq!(pixels(&j, BREATH / 2.0)[0], [200, 0, 0]);
        assert_eq!(pixels(&j, BREATH * 1.5)[0], [0, 0, 200]);
        assert_eq!(pixels(&j, BREATH * 2.5)[0], [200, 0, 0]);
        // random: a bright colour of its own each breath, not the same for long
        let j = job("M", 1, 13, Drawn::Breathing, Paint { colours: Colours::Random, ..Paint::one(PURPLE) });
        let tops: Vec<[u8; 3]> = (0..8).map(|n| pixels(&j, BREATH * (n as f64 + 0.5))[0]).collect();
        assert!(tops.iter().all(|c| c.iter().max() == Some(&255)), "{tops:?}");
        assert!(tops.windows(2).filter(|w| w[0] != w[1]).count() >= 5, "{tops:?}");
    }

    #[test]
    fn stars_come_and_go_here_and_there() {
        let j = job("M", 1, 13, Drawn::Stars, Paint::one([0, 0, 240]));
        let frames: Vec<Vec<[u8; 3]>> = (0..300).map(|i| pixels(&j, i as f64 / FPS as f64)).collect();
        // every lit light is the colour, scaled; some lit, never all, and each light lit at some time and dark at another
        for f in &frames {
            assert!(f.iter().all(|p| p[0] == 0 && p[1] == 0), "only the colour: {f:?}");
            assert!(f.iter().filter(|p| p[2] > 0).count() < 13);
        }
        for i in 0..13 {
            assert!(frames.iter().any(|f| f[i][2] > 120) && frames.iter().any(|f| f[i][2] == 0), "light {i}");
        }
        // the same moment, the same frame
        assert_eq!(pixels(&j, 7.25), pixels(&j, 7.25));
        // faster stars change more between two frames
        let change = |speed| {
            let j = Job { speed, ..j.clone() };
            (0..150)
                .map(|i| {
                    pixels(&j, i as f64 / 15.0)
                        .iter()
                        .zip(pixels(&j, (i + 1) as f64 / 15.0))
                        .map(|(a, b)| a[2].abs_diff(b[2]) as u32)
                        .sum::<u32>()
                })
                .sum::<u32>()
        };
        assert!(change(Speed::Fast) > change(Speed::Slow), "fast {} slow {}", change(Speed::Fast), change(Speed::Slow));
        // two colours: each star in one of them; random ones: many
        let j = job("K", 6, 22, Drawn::Stars, two([240, 0, 0], [0, 240, 0]));
        let all: Vec<[u8; 3]> = (0..60).flat_map(|i| pixels(&j, i as f64 * 0.37)).filter(|p| *p != [0; 3]).collect();
        assert!(all.iter().all(|p| p[2] == 0 && (p[0] == 0) != (p[1] == 0)), "one of the two, never mixed");
        assert!(all.iter().any(|p| p[0] > 0) && all.iter().any(|p| p[1] > 0));
        let j = Job { paint: Paint { colours: Colours::Random, ..j.paint }, ..j };
        let mut hues: Vec<[u8; 3]> = (0..60).flat_map(|i| pixels(&j, i as f64 * 0.37)).filter(|p| p.iter().max() > Some(&200)).collect();
        hues.sort();
        hues.dedup();
        assert!(hues.len() > 20, "{}", hues.len());
    }

    #[test]
    fn a_flame_is_hot_at_the_bottom_and_flickers() {
        let red = [220, 30, 0];
        let j = job("K", 6, 22, Drawn::Flame, Paint::one(red));
        let mean_row =
            |px: &[[u8; 3]], r: usize| px[r * 22..(r + 1) * 22].iter().map(|p| p.iter().map(|v| *v as u32).sum::<u32>()).sum::<u32>();
        let mut bottom = 0;
        let mut top = 0;
        for i in 0..100 {
            let px = pixels(&j, i as f64 / FPS as f64);
            bottom += mean_row(&px, 5);
            top += mean_row(&px, 0);
        }
        assert!(bottom > 3 * top, "the bottom row burns brighter than the top: {bottom} {top}");
        // it moves: two frames a tick apart differ, and no light stays the same for a second
        assert_ne!(pixels(&j, 2.0), pixels(&j, 2.0 + 1.0 / FPS as f64));
        // one colour: its own hue, paler in the core, never another colour
        for p in (0..50).flat_map(|i| pixels(&j, i as f64 * 0.21)) {
            assert!(p[2] <= p[1] + 2 && p[1] <= p[0], "{p:?}");
        }
        // two colours: the first in the core, the second at the tips
        let j = job("K", 6, 22, Drawn::Flame, two([255, 220, 0], [200, 0, 0]));
        assert_eq!(flame_colour(&j.paint, 1.0), [255, 220, 0]);
        assert_eq!(flame_colour(&j.paint, 0.45), [200, 0, 0]);
        assert_eq!(flame_colour(&j.paint, 0.0), [0; 3]);
        // a mouse's single row: embers, never dark all at once, never the same for long
        let m = job("M", 1, 13, Drawn::Flame, Paint::one(red));
        let frames: Vec<Vec<[u8; 3]>> = (0..60).map(|i| pixels(&m, i as f64 / FPS as f64)).collect();
        assert!(frames.iter().all(|f| f.iter().any(|p| p[0] > 60)));
        assert!(frames.windows(2).filter(|w| w[0] != w[1]).count() > 50);
    }

    /// The drawing driven by its channel, with a `send` that records (no bus).
    fn drawing() -> (Sender<Cmd>, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
        let (tx, rx) = channel();
        let sent: Arc<Mutex<Vec<String>>> = Arc::default();
        let s = sent.clone();
        let h = std::thread::spawn(move || {
            run(rx, |id, _| {
                s.lock().unwrap().push(id.to_string());
                if id == "GONE" {
                    Err("no such device".into())
                } else {
                    Ok(())
                }
            })
        });
        (tx, sent, h)
    }

    fn set(tx: &Sender<Cmd>, jobs: Vec<Job>) {
        let (done, wait) = channel();
        tx.send(Cmd::Jobs(jobs, done)).unwrap();
        wait.recv_timeout(Duration::from_secs(2)).expect("the drawing took the jobs");
    }

    #[test]
    fn frames_only_while_there_is_something_to_draw_and_the_lights_are_on() {
        let (tx, sent, h) = drawing();
        std::thread::sleep(Duration::from_millis(200));
        assert!(sent.lock().unwrap().is_empty(), "no job: nothing");
        set(&tx, vec![job("K", 6, 22, Drawn::Flame, Paint::one(PURPLE)), job("GONE", 1, 13, Drawn::Flame, Paint::one(PURPLE))]);
        std::thread::sleep(Duration::from_millis(600));
        let n = sent.lock().unwrap().iter().filter(|i| *i == "K").count();
        assert!((6..=11).contains(&n), "about {FPS} a second: {n} in 0.6 s");
        assert_eq!(sent.lock().unwrap().iter().filter(|i| *i == "GONE").count(), 1, "a device that refuses is dropped");
        // held off: nothing; back: frames again
        tx.send(Cmd::Hold(true)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let before = sent.lock().unwrap().len();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(sent.lock().unwrap().len(), before, "held off: no frame");
        tx.send(Cmd::Hold(false)).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(sent.lock().unwrap().len() > before);
        // no jobs any more: once answered, not one frame more
        set(&tx, vec![]);
        let after = sent.lock().unwrap().len();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(sent.lock().unwrap().len(), after);
        drop(tx);
        h.join().unwrap();
    }

    #[test]
    fn a_frame_that_did_not_change_is_not_sent_again() {
        let (tx, sent, h) = drawing();
        // breathing in black: every frame the same
        set(&tx, vec![job("K", 6, 22, Drawn::Breathing, Paint::one([0; 3]))]);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(*sent.lock().unwrap(), ["K"], "the first frame only");
        drop(tx);
        h.join().unwrap();
    }

    /// Frames reach the stand-in OpenRazer daemon (razer.rs) through the real calls.
    #[test]
    fn frames_reach_the_stand_in_daemon() {
        let w = crate::razer::tests::world();
        let (tx, rx) = channel();
        let bus = w.bus.clone();
        let h = std::thread::spawn(move || run(rx, |id, f| crate::razer::draw_on(&bus, id, f)));
        set(&tx, vec![job("MSE0001", 1, 13, Drawn::Flame, Paint::one(PURPLE))]);
        std::thread::sleep(Duration::from_millis(300));
        drop(tx);
        h.join().unwrap();
        let log = w.log.lock().unwrap();
        assert!(log.len() >= 4 && log.len().is_multiple_of(2), "{log:?}");
        assert!(log.chunks(2).all(|c| c[0] == "setKeyRow 42 [0, 0, 12]" && c[1] == "setCustom"), "{log:?}");
    }

    /// The thread's own processor time.
    fn thread_cpu() -> Duration {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: a valid pointer to a timespec, a clock that always exists on Linux
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
        Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    }

    fn process_cpu() -> Duration {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: as above
        unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
        Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    }

    /// The cost of drawing, measured: `cargo test --release measure -- --ignored --nocapture`. A flame on a 6 x 22 keyboard and
    /// a 1 x 13 mouse at once, the frames sent through the real calls to the stand-in daemon on a private connection (no bus,
    /// no device): the drawing thread's own processor time, and the whole test process's (which includes the stand-in daemon
    /// answering and both ends' connection threads, so it is more than the service spends).
    #[test]
    #[ignore]
    fn measure() {
        let kbd = job("KBD0001", 6, 22, Drawn::Flame, Paint::one(PURPLE));
        let mse = job("MSE0001", 1, 13, Drawn::Flame, Paint::one(PURPLE));
        // the frames alone
        let mut buf = vec![];
        let t0 = Instant::now();
        let n = 20_000;
        for i in 0..n {
            frame(&kbd, i as f64 / FPS as f64, &mut buf);
        }
        let per = t0.elapsed() / n;
        println!("one keyboard frame (6 x 22 flame) worked out: {per:?}");
        // the loop, through the stand-in
        let secs = 20;
        let w = crate::razer::tests::world();
        let (tx, rx) = channel();
        let bus = w.bus.clone();
        let h = std::thread::spawn(move || {
            let c0 = thread_cpu();
            run(rx, |id, f| crate::razer::draw_on(&bus, id, f));
            thread_cpu() - c0
        });
        set(&tx, vec![kbd, mse]);
        let (p0, wall) = (process_cpu(), Instant::now());
        std::thread::sleep(Duration::from_secs(secs));
        drop(tx);
        let thread = h.join().unwrap();
        let (process, wall) = (process_cpu() - p0, wall.elapsed());
        let frames = w.log.lock().unwrap().iter().filter(|l| *l == "setCustom").count();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0 / wall.as_secs_f64();
        println!("{frames} frames in {wall:.1?} ({:.1} a second over both devices)", frames as f64 / wall.as_secs_f64());
        println!("the drawing thread: {:.2} ms of processor time a second ({:.3} % of one core)", ms(thread), ms(thread) / 10.0);
        println!("the whole process, the stand-in daemon too: {:.2} ms a second ({:.3} % of one core)", ms(process), ms(process) / 10.0);
        // idle: no job, nothing spent
        let (tx, rx) = channel::<Cmd>();
        let h = std::thread::spawn(move || {
            let c0 = thread_cpu();
            run(rx, |_, _| Ok(()));
            thread_cpu() - c0
        });
        std::thread::sleep(Duration::from_secs(5));
        drop(tx);
        println!("no job, 5 s: the drawing thread spent {:?}", h.join().unwrap());
    }
}
