//! Frame pacing per screen (YGG-151), on the headless backend with screens of their own rates: each screen sends the frame
//! callbacks of what it shows at its own (simulated) flips; a window takes the rate of the screen that shows the most of it,
//! steadily when it straddles two; a commit draws only its own screen, a menu's and a resize's too; a commit right after a key press is shown at the next
//! vblank, not a refresh later, and a full screen game's frame is not kept back by what was drawn over it before (YGG-445); a program that commits nothing in a loop gets at most a pass a refresh; a covered window and
//! one on a dark screen get about one frame a second while they ask, and nothing runs once they stop; a wallpaper gets its next
//! frame only when somebody sees it; the frame-times
//! stream; a colour filter keeps each screen's rate. The ctl client runs only with --socket (the harness's own socket).

mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::*;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::xdg::shell::client::xdg_positioner::{Anchor as PAnchor, Gravity, XdgPositioner};

const RED: u32 = 0xffff0000;
const GREEN: u32 = 0xff00ff00;
const BLUE: u32 = 0xff0000ff;
const YELLOW: u32 = 0xffffff00;

/// Dispatch what has come, then wait up to `timeout` for more and dispatch that.
fn pump(c: &mut Client, timeout: Duration) {
    c.queue.dispatch_pending(&mut c.state).expect("dispatch");
    let _ = c.conn.flush();
    if let Some(guard) = c.queue.prepare_read() {
        let mut fd = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd that lives through the call
        if unsafe { libc::poll(&mut fd, 1, timeout.as_millis() as i32) } > 0 {
            let _ = guard.read();
        }
    }
    c.queue.dispatch_pending(&mut c.state).expect("dispatch");
}

/// A surface that draws itself again at each frame callback, as a video does: two pictures in turn. `key` counts its
/// callbacks in the client's `frames`.
struct Beat {
    surface: WlSurface,
    key: usize,
    size: (i32, i32),
    bufs: [WlBuffer; 2],
    drawn: usize,
    seen: u32,
    /// when each callback came (in the test)
    times: Vec<Instant>,
}

impl Beat {
    fn new(c: &Client, surface: &WlSurface, key: usize, size: (i32, i32)) -> Beat {
        let bufs = [c.buffer(size.0, size.1, 0xffff_00ff), c.buffer(size.0, size.1, 0xff00_ffff)];
        Beat { surface: surface.clone(), key, size, bufs, drawn: 0, seen: 0, times: vec![] }
    }

    /// The next picture, with a frame callback asked for.
    fn draw(&mut self, c: &Client) {
        self.surface.frame(&c.qh, self.key);
        self.surface.attach(Some(&self.bufs[self.drawn % 2]), 0, 0);
        self.surface.damage_buffer(0, 0, self.size.0, self.size.1);
        self.surface.commit();
        self.drawn += 1;
    }

    /// The gaps between its callbacks.
    fn gaps(&self) -> Vec<Duration> {
        self.times.windows(2).map(|w| w[1] - w[0]).collect()
    }
}

/// The beats run for `d`: each draws again as soon as its callback comes. Each one's `times` are those of this run.
fn beat_for(c: &mut Client, beats: &mut [Beat], d: Duration) {
    for b in beats.iter_mut() {
        b.seen = c.state.frames.get(&b.key).copied().unwrap_or(0);
        b.times.clear();
        b.draw(c);
    }
    let end = Instant::now() + d;
    while Instant::now() < end {
        pump(c, Duration::from_millis(2));
        for b in beats.iter_mut() {
            let n = c.state.frames.get(&b.key).copied().unwrap_or(0);
            if n > b.seen {
                b.seen = n;
                b.times.push(Instant::now());
                b.draw(c);
            }
        }
    }
    // the last callbacks asked for come, so the next run starts from rest
    let end = Instant::now() + Duration::from_millis(300);
    while Instant::now() < end {
        pump(c, Duration::from_millis(5));
    }
}

/// A heartbeat surface: 16x16 on the overlay layer of output `output`.
fn heartbeat(c: &mut Client, output: usize, key: usize) -> Beat {
    let l = c.layer_with(
        output,
        Layer::Overlay,
        &format!("test-hb-{key}"),
        Anchor::Top | Anchor::Left,
        (16, 16),
        0,
        KeyboardInteractivity::None,
    );
    Beat::new(c, &l.surface, key, (16, 16))
}

/// A window's number in `clients`.
fn id_of(comp: &Compositor, app: &str) -> String {
    comp.must("clients").iter().find(|l| l.split('\t').nth(1) == Some(app)).unwrap().split('\t').next().unwrap().to_string()
}

/// A screen's counts from `frames`: (passes that drew it, frames with a change, flips).
fn counts(comp: &Compositor, name: &str) -> (u64, u64, u64) {
    let lines = comp.must("frames");
    let line = lines.iter().find(|l| l.starts_with(&format!("output {name} "))).unwrap_or_else(|| panic!("{name} in {lines:?}"));
    let n = |key: &str| line.split(' ').find_map(|w| w.strip_prefix(key)).unwrap().parse().unwrap();
    (n("passes="), n("drawn="), n("flips="))
}

/// Wait until nothing is drawn any more on any screen (150 ms with no pass).
fn settle(comp: &Compositor) {
    let passes = |comp: &Compositor| comp.must("frames")[1].clone();
    let mut last = passes(comp);
    loop {
        std::thread::sleep(Duration::from_millis(150));
        let now = passes(comp);
        if now == last {
            return;
        }
        last = now;
    }
}

/// A window put at `x`,`y` (logical, in the space of all screens) at 200x200, floating, drawn at the size it was given.
fn placed(comp: &Compositor, c: &mut Client, w: &Window, app: &str, x: i32, y: i32) -> (i32, i32) {
    comp.must(&format!("place {} {x} {y} 200 200", id_of(comp, app)));
    comp.wait(5, "the window placed", |comp| comp.window(app).is_some_and(|i| (i.rect().0, i.rect().1) == (x, y)));
    c.roundtrip();
    let size = c.state.wins[w.index].size;
    let size = if size.0 > 0 && size.1 > 0 { size } else { (200, 200) };
    c.draw(w, size, BLUE);
    size
}

/// A full screen window, drawn at the screen's size `size`.
fn full_screen(comp: &Compositor, c: &mut Client, app: &str, size: (i32, i32)) -> Window {
    let w = c.window(app, "Game");
    c.draw(&w, (200, 100), BLUE);
    w.toplevel.set_fullscreen(None);
    c.until("the full screen size", |s| s.wins[w.index].size == size);
    c.draw(&w, size, BLUE);
    comp.wait(10, "the window in full screen", |comp| comp.window(app).is_some_and(|i| i.has("fullscreen")));
    w
}

/// The frame-times stream of a screen, read in a thread: the header first, then a line per flip.
fn frame_times(comp: &Compositor, name: &str) -> mpsc::Receiver<String> {
    let mut s = UnixStream::connect(&comp.ctl).unwrap();
    s.write_all(format!("frame-times {name}\n").as_bytes()).unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(s).lines() {
            let Ok(l) = l else { return };
            if tx.send(l).is_err() {
                return;
            }
        }
    });
    rx
}

/// The value of `key` in a frame-times line.
fn field(line: &str, key: &str) -> Option<u64> {
    line.split(' ').find_map(|w| w.strip_prefix(&format!("{key}=")))?.parse().ok()
}

/// The next flip line within `secs`.
fn next_flip(rx: &mpsc::Receiver<String>, secs: f64) -> String {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let l = rx.recv_timeout(left).expect("a flip line");
        if l.starts_with("flip ") {
            return l;
        }
    }
}

/// Over `ms` of nothing happening: the passes over the screens, and how often the compositor's main thread woke up.
fn idle_for(comp: &Compositor, ms: u64) -> (u64, u64) {
    let pid = comp.child.id();
    let woke = || {
        let st = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/status")).unwrap();
        st.lines().find_map(|l| l.strip_prefix("voluntary_ctxt_switches:")).and_then(|v| v.trim().parse::<u64>().ok()).unwrap()
    };
    let passes = |comp: &Compositor| -> u64 { comp.must("frames")[1].strip_prefix("passes ").unwrap().parse().unwrap() };
    let before = passes(comp);
    std::thread::sleep(Duration::from_millis(200));
    let woke_before = woke();
    std::thread::sleep(Duration::from_millis(ms));
    let woken = woke() - woke_before;
    (passes(comp) - before, woken)
}

#[test]
fn each_screen_sends_the_frames_of_what_it_shows_at_its_own_rate() {
    let _l = limit(60, "each screen's own rate");
    let comp = Compositor::start(&["--output", "640x480@1@30", "--output", "640x480@1@60"]);
    let mut c = comp.connect();
    let mut beats = [heartbeat(&mut c, 0, 9001), heartbeat(&mut c, 1, 9002)];
    beat_for(&mut c, &mut beats, Duration::from_millis(300));
    beat_for(&mut c, &mut beats, Duration::from_secs(2));
    let (n30, n60) = (beats[0].times.len() as f64, beats[1].times.len() as f64);
    assert!((45.0..=75.0).contains(&n30), "{n30} frames in 2 s on the 30 Hz screen");
    assert!((1.6..=2.4).contains(&(n60 / n30)), "{n60} frames on the 60 Hz screen against {n30} on the 30 Hz one");
    // a callback about every 33 ms on the slower screen (the median: a busy machine delays one now and then)
    let mut gaps = beats[0].gaps();
    gaps.sort();
    let median = gaps[gaps.len() / 2];
    assert!((25..=45).contains(&median.as_millis()), "the 30 Hz screen's frames {median:?} apart");
}

/// Two programs on one screen, the second a few milliseconds slower to draw: the first one's commit is drawn at once and is on
/// its way when the second one's comes, which so waits for the next flip. Its callback comes with that flip, as it is drawn
/// right then, and not a refresh later with the flip that shows it: both keep the screen's rate (YGG-447).
#[test]
fn a_program_slower_to_draw_keeps_the_screens_rate_beside_a_faster_one() {
    let _l = limit(60, "two programs at the screen's rate");
    let comp = Compositor::start(&["--output", "640x480@1@30"]);
    let mut c = comp.connect();
    let mut beats = [heartbeat(&mut c, 0, 9001), heartbeat(&mut c, 0, 9002)];
    for b in &mut beats {
        b.draw(&c);
    }
    // the second's pictures take 12 ms of the 33 a refresh has
    let (start, mut ready) = (Instant::now(), None);
    while start.elapsed() < Duration::from_secs(3) {
        pump(&mut c, Duration::from_millis(1));
        for (i, b) in beats.iter_mut().enumerate() {
            let n = c.state.frames.get(&b.key).copied().unwrap_or(0);
            if n > b.seen {
                b.seen = n;
                b.times.push(Instant::now());
                match i {
                    0 => b.draw(&c),
                    _ => ready = Some(Instant::now() + Duration::from_millis(12)),
                }
            }
        }
        if ready.is_some_and(|at| at <= Instant::now()) {
            ready = None;
            beats[1].draw(&c);
            let _ = c.conn.flush();
        }
    }
    let (fast, slow) = (beats[0].times.len() as f64, beats[1].times.len() as f64);
    eprintln!("{fast} and {slow} frames in 3 s");
    assert!(fast >= 65.0, "{fast} frames in 3 s on a 30 Hz screen");
    assert!(slow >= 0.8 * fast, "{slow} frames for the slower program against {fast}");
}

#[test]
fn a_window_takes_the_rate_of_the_screen_that_shows_the_most_of_it() {
    let _l = limit(90, "a window's rate");
    let comp = Compositor::start(&["--output", "640x480@1@30", "--output", "640x480@1@60"]);
    let outputs = comp.must("outputs");
    assert!(outputs.iter().any(|l| l.starts_with("HEADLESS-2 ") && l.contains("at=640,0")), "side by side: {outputs:?}");
    let mut c = comp.connect();
    let w = c.window("test.pace", "Pace");
    c.draw(&w, (200, 200), BLUE);
    comp.wait(5, "the window", |c| c.window("test.pace").is_some());
    // callbacks a second with the window at x
    let rate_at = |c: &mut Client, x: i32| -> f64 {
        let size = placed(&comp, c, &w, "test.pace", x, 100);
        let mut beat = [Beat::new(c, &w.surface, w.index, size)];
        beat_for(c, &mut beat, Duration::from_millis(300));
        beat_for(c, &mut beat, Duration::from_millis(1500));
        beat[0].times.len() as f64 / 1.5
    };
    let on_30 = rate_at(&mut c, 100);
    assert!((22.0..=38.0).contains(&on_30), "{on_30} frames a second on the 30 Hz screen");
    let on_60 = rate_at(&mut c, 740);
    assert!((45.0..=75.0).contains(&on_60), "{on_60} frames a second when moved to the 60 Hz screen");
    // half on each: the faster screen's rate
    let half = rate_at(&mut c, 540);
    assert!((45.0..=75.0).contains(&half), "{half} frames a second straddling half and half");
    // three quarters on the 30 Hz screen: its rate, steadily (not the sum of both screens, nor flipping between them)
    let most = rate_at(&mut c, 490);
    assert!((22.0..=38.0).contains(&most), "{most} frames a second with three quarters on the 30 Hz screen");
}

#[test]
fn a_commit_draws_only_its_own_screen() {
    let _l = limit(60, "a commit's own screen");
    let comp = Compositor::start(&["--output", "640x480", "--output", "640x480"]);
    let mut c = comp.connect();
    let w = c.window("test.own", "Own");
    c.draw(&w, (200, 200), BLUE);
    comp.wait(5, "the window", |c| c.window("test.own").is_some());
    placed(&comp, &mut c, &w, "test.own", 100, 100);
    settle(&comp);
    let (other, _, _) = counts(&comp, "HEADLESS-2");
    let (own, _, _) = counts(&comp, "HEADLESS-1");
    for i in 0..20 {
        let size = c.state.wins[w.index].size;
        c.draw(&w, size, if i % 2 == 0 { RED } else { BLUE });
        std::thread::sleep(Duration::from_millis(20));
    }
    settle(&comp);
    assert!(counts(&comp, "HEADLESS-1").0 > own, "its own screen drawn");
    assert_eq!(counts(&comp, "HEADLESS-2").0, other, "20 commits on HEADLESS-1 draw nothing on HEADLESS-2");
    // moved across the edge: both screens drawn
    let (a, b) = (counts(&comp, "HEADLESS-1").0, counts(&comp, "HEADLESS-2").0);
    placed(&comp, &mut c, &w, "test.own", 540, 100);
    settle(&comp);
    assert!(counts(&comp, "HEADLESS-1").0 > a && counts(&comp, "HEADLESS-2").0 > b, "both screens drawn after the move");
}

/// YGG-448: a window's menu (an xdg_popup) draws only the screens it and its window are on, and so does a window that changes
/// size: 20 commits of a menu on HEADLESS-1, and 20 of a window growing and shrinking there, leave HEADLESS-2 as it was; a menu
/// that reaches across the edge draws both.
#[test]
fn a_menus_commits_and_a_resize_draw_only_their_own_screens() {
    let _l = limit(60, "a menu's own screens");
    let comp = Compositor::start(&["--output", "640x480", "--output", "640x480"]);
    let mut c = comp.connect();
    let w = c.window("test.menu", "Menu");
    c.draw(&w, (200, 200), BLUE);
    comp.wait(5, "the window", |c| c.window("test.menu").is_some());
    placed(&comp, &mut c, &w, "test.menu", 100, 100);
    // a menu of the window, `size` from its point `at` (no constraint: it goes where it is put)
    let menu = |c: &mut Client, at: (i32, i32), size: (i32, i32)| {
        let index = c.state.wins.len();
        c.state.wins.push(Win::default());
        let surface = c.compositor.create_surface(&c.qh, ());
        let xdg = c.wm_base.get_xdg_surface(&surface, &c.qh, index);
        let pos: XdgPositioner = c.wm_base.create_positioner(&c.qh, ());
        pos.set_size(size.0, size.1);
        pos.set_anchor_rect(at.0, at.1, 1, 1);
        pos.set_anchor(PAnchor::TopLeft);
        pos.set_gravity(Gravity::BottomRight);
        let popup = xdg.get_popup(Some(&w.xdg), &pos, &c.qh, ());
        surface.commit();
        c.until("the menu's configure", |st| st.wins[index].configured);
        (surface, xdg, popup)
    };
    let draw = |c: &mut Client, s: &WlSurface, size: (i32, i32), colour: u32| {
        let buf = c.buffer(size.0, size.1, colour);
        s.attach(Some(&buf), 0, 0);
        s.damage_buffer(0, 0, size.0, size.1);
        s.commit();
        c.roundtrip();
    };

    // on HEADLESS-1 only: the window at 100,100, its menu from 120,120 to 270,220
    let (s, xdg, popup) = menu(&mut c, (20, 20), (150, 100));
    draw(&mut c, &s, (150, 100), RED);
    settle(&comp);
    let (own, other) = (counts(&comp, "HEADLESS-1").0, counts(&comp, "HEADLESS-2").0);
    for i in 0..20 {
        draw(&mut c, &s, (150, 100), if i % 2 == 0 { GREEN } else { RED });
        std::thread::sleep(Duration::from_millis(20));
    }
    settle(&comp);
    assert!(counts(&comp, "HEADLESS-1").0 > own, "the menu's screen drawn");
    assert_eq!(counts(&comp, "HEADLESS-2").0, other, "20 commits of a menu on HEADLESS-1 draw nothing on HEADLESS-2");
    popup.destroy();
    xdg.destroy();
    s.destroy();
    c.roundtrip();
    settle(&comp);

    // the window grows and shrinks within HEADLESS-1
    let (own, other) = (counts(&comp, "HEADLESS-1").0, counts(&comp, "HEADLESS-2").0);
    for i in 0..20 {
        c.draw(&w, if i % 2 == 0 { (260, 240) } else { (200, 200) }, BLUE);
        std::thread::sleep(Duration::from_millis(20));
    }
    settle(&comp);
    assert!(counts(&comp, "HEADLESS-1").0 > own, "the window's screen drawn");
    assert_eq!(counts(&comp, "HEADLESS-2").0, other, "a window changing size on HEADLESS-1 draws nothing on HEADLESS-2");

    // a menu from 380,120 to 680,220: past HEADLESS-1's edge at 640, so both screens are drawn
    let (s, _xdg, _popup) = menu(&mut c, (280, 20), (300, 100));
    draw(&mut c, &s, (300, 100), RED);
    settle(&comp);
    let (own, other) = (counts(&comp, "HEADLESS-1").0, counts(&comp, "HEADLESS-2").0);
    draw(&mut c, &s, (300, 100), GREEN);
    settle(&comp);
    assert!(counts(&comp, "HEADLESS-1").0 > own && counts(&comp, "HEADLESS-2").0 > other, "a menu across the edge draws both screens");
}

#[test]
fn a_commit_right_after_a_key_is_shown_at_the_next_vblank() {
    let _l = limit(60, "a commit after a key");
    // 10 Hz: a refresh is 100 ms, so a frame kept back a refresh shows
    let comp = Compositor::start(&["--output", "640x480@1@10"]);
    let mut c = comp.connect();
    let w = full_screen(&comp, &mut c, "test.game", (640, 480));
    let rx = frame_times(&comp, "HEADLESS-1");
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "frame-times HEADLESS-1 refresh_mhz=10000");
    for (i, colour) in [RED, GREEN, BLUE].into_iter().enumerate() {
        // a frame shown and all at rest, then a key (input: nothing on the screen changes, a hold comes of it) and at once
        // the game's new frame
        c.draw(&w, (640, 480), YELLOW);
        settle(&comp);
        std::thread::sleep(Duration::from_millis(30));
        while rx.try_recv().is_ok() {}
        comp.must("key a");
        c.draw(&w, (640, 480), colour);
        let flip = next_flip(&rx, 2.0);
        assert_eq!(field(&flip, "game"), Some(1), "{flip}");
        let commit = field(&flip, "commit_us").unwrap_or_else(|| panic!("commit_us in {flip}"));
        assert!(commit < 150_000, "try {i}: from the commit to the flip {commit} µs (a refresh later would be about 200000): {flip}");
    }
    // a window not in full screen: its frame callback comes at the next vblank too (the game leaves full screen once it has drawn
    // itself at its own size)
    w.toplevel.unset_fullscreen();
    c.until("its own size", |s| s.wins[w.index].size != (640, 480));
    c.draw(&w, (200, 100), BLUE);
    comp.wait(10, "the game out of full screen", |comp| comp.window("test.game").is_some_and(|i| !i.has("fullscreen")));
    let v = c.window("test.win", "Win");
    c.draw(&v, (200, 200), BLUE);
    comp.wait(5, "the window", |c| c.window("test.win").is_some());
    for i in 0..3 {
        let before = c.frames(&v);
        c.frame(&v);
        c.until("its callback", |s| s.frames.get(&v.index).copied().unwrap_or(0) > before);
        comp.must("key a");
        let t = Instant::now();
        let before = c.frames(&v);
        v.surface.frame(&c.qh, v.index);
        let b = c.buffer(200, 200, if i % 2 == 0 { RED } else { GREEN });
        v.surface.attach(Some(&b), 0, 0);
        v.surface.damage_buffer(0, 0, 200, 200);
        v.surface.commit();
        c.until("its callback", |s| s.frames.get(&v.index).copied().unwrap_or(0) > before);
        let took = t.elapsed();
        assert!(took < Duration::from_millis(150), "try {i}: the window's frame came {took:?} after its commit");
    }
}

#[test]
fn a_program_that_commits_nothing_in_a_loop_gets_a_pass_a_refresh() {
    let _l = limit(60, "commits of nothing");
    let comp = Compositor::start(&["--output", "640x480@1@10"]);
    let mut c = comp.connect();
    let spin = |c: &mut Client, w: &Window| {
        settle(&comp);
        let (t, (before, _, _)) = (Instant::now(), counts(&comp, "HEADLESS-1"));
        // 200 commits with nothing new in 0.5 s, 5 refreshes at 10 Hz: longer on a busy computer, with as many more refreshes
        for _ in 0..200 {
            w.surface.commit();
            let _ = c.conn.flush();
            std::thread::sleep(Duration::from_micros(2500));
        }
        c.roundtrip();
        settle(&comp);
        let passes = counts(&comp, "HEADLESS-1").0 - before;
        let refreshes = t.elapsed().as_millis() as u64 / 100;
        assert!(refreshes < 60, "a computer this busy ({:?}) shows nothing", t.elapsed());
        (passes, refreshes)
    };
    let game = full_screen(&comp, &mut c, "test.game", (640, 480));
    let (passes, refreshes) = spin(&mut c, &game);
    assert!(passes <= refreshes + 3, "{passes} passes for a full screen window's 200 empty commits in {refreshes} refreshes");
    game.toplevel.unset_fullscreen();
    c.roundtrip();
    let size = c.state.wins[game.index].size;
    c.draw(&game, if size.0 > 0 { size } else { (200, 200) }, BLUE);
    comp.wait(5, "out of full screen", |comp| comp.window("test.game").is_some_and(|i| !i.has("fullscreen")));
    let (passes, refreshes) = spin(&mut c, &game);
    assert!(passes <= refreshes + 3, "{passes} passes for a window's 200 empty commits in {refreshes} refreshes");
}

#[test]
fn a_window_no_screen_shows_gets_about_a_frame_a_second_while_it_asks() {
    let _l = limit(60, "frames of a covered window");
    let comp = Compositor::start(&["--output", "640x480"]);
    let mut c = comp.connect();
    let hidden = c.window("test.hidden", "Hidden");
    c.draw(&hidden, (200, 200), RED);
    comp.wait(5, "the window", |c| c.window("test.hidden").is_some());
    placed(&comp, &mut c, &hidden, "test.hidden", 150, 150);
    // an opaque window over all of it
    let cover = c.window("test.cover", "Cover");
    c.draw(&cover, (200, 200), BLUE);
    comp.wait(5, "the cover", |c| c.window("test.cover").is_some());
    comp.must(&format!("place {} 50 50 400 400", id_of(&comp, "test.cover")));
    c.until("the cover's new size", |s| s.wins[cover.index].size == (400, 400));
    let region = c.compositor.create_region(&c.qh, ());
    region.add(0, 0, 400, 400);
    cover.surface.set_opaque_region(Some(&region));
    c.draw(&cover, (400, 400), BLUE);
    comp.wait(5, "the cover placed", |comp| comp.window("test.cover").is_some_and(|i| i.rect() == (50, 50, 400, 400)));
    settle(&comp);
    // asking for its next frame each time one comes, for 2.5 s
    let ask = |c: &mut Client| -> u32 {
        let start = c.frames(&hidden);
        let mut seen = start;
        c.frame(&hidden);
        let end = Instant::now() + Duration::from_millis(2500);
        while Instant::now() < end {
            pump(c, Duration::from_millis(10));
            let n = c.frames(&hidden);
            if n > seen {
                seen = n;
                c.frame(&hidden);
            }
        }
        seen - start
    };
    let covered = ask(&mut c);
    assert!((1..=4).contains(&covered), "{covered} frames in 2.5 s for a covered window (about one a second)");
    comp.must("power HEADLESS-1 off");
    settle(&comp);
    let dark = ask(&mut c);
    assert!((1..=4).contains(&dark), "{dark} frames in 2.5 s for a window on a screen switched off");
    // once it stops asking (its last request answered), nothing runs
    let end = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < end {
        pump(&mut c, Duration::from_millis(20));
    }
    assert_eq!(idle_for(&comp, 2500), (0, 0), "passes and wake-ups in 2.5 s once nothing asks");
}

#[test]
fn the_frame_times_stream_tells_each_flip_of_its_screen() {
    let _l = limit(60, "the frame-times stream");
    let comp = Compositor::start(&["--output", "640x480@1@30", "--output", "640x480@1@60"]);
    let one = frame_times(&comp, "HEADLESS-1");
    let two = frame_times(&comp, "HEADLESS-2");
    assert_eq!(one.recv_timeout(Duration::from_secs(2)).unwrap(), "frame-times HEADLESS-1 refresh_mhz=30000");
    assert_eq!(two.recv_timeout(Duration::from_secs(2)).unwrap(), "frame-times HEADLESS-2 refresh_mhz=60000");
    let mut c = comp.connect();
    let w = full_screen(&comp, &mut c, "test.game", (640, 480));
    settle(&comp);
    while one.try_recv().is_ok() {}
    while two.try_recv().is_ok() {}
    // the ctl client, on the harness's socket only: it prints the lines as they come
    let bin = std::env::var_os("YGGDRASIL_COMPOSITOR").unwrap_or_else(|| env!("CARGO_BIN_EXE_yggdrasil-compositor").into());
    let mut cmd = std::process::Command::new(bin);
    cmd.args(["ctl", "--socket"])
        .arg(&comp.ctl)
        .args(["frame-times", "HEADLESS-1"])
        .env_clear()
        .env("XDG_RUNTIME_DIR", comp.dir.join("run"))
        .env("HOME", comp.dir.join("home"))
        .stdout(std::process::Stdio::piped());
    let mut ctl = dies_with_test(&mut cmd).spawn().unwrap();
    let mut printed = BufReader::new(ctl.stdout.take().unwrap()).lines();
    assert_eq!(printed.next().unwrap().unwrap(), "frame-times HEADLESS-1 refresh_mhz=30000", "the ctl client's first line");
    // ten frames of the game, each drawn when the last one's callback came
    let mut beat = [Beat::new(&c, &w.surface, w.index, (640, 480))];
    beat_for(&mut c, &mut beat, Duration::from_millis(450));
    let lines: Vec<String> = std::iter::from_fn(|| one.recv_timeout(Duration::from_millis(200)).ok()).collect();
    assert!(lines.len() >= 10, "a line for each of the game's flips: {lines:?}");
    let seqs: Vec<u64> = lines.iter().map(|l| field(l, "seq").unwrap()).collect();
    assert!(seqs.windows(2).all(|p| p[1] == p[0] + 1), "seq rises by one: {seqs:?}");
    let since: Vec<u64> = lines.iter().skip(1).filter_map(|l| field(l, "since_us")).collect();
    let near = since.iter().filter(|s| (30_000..=37_000).contains(*s)).count();
    assert!(near * 10 >= since.len() * 8, "the flips about 33 ms apart: {since:?}");
    assert!(lines.iter().filter(|l| field(l, "game") == Some(1)).count() * 10 >= lines.len() * 8, "game=1: {lines:?}");
    assert!(lines.iter().all(|l| l.ends_with("direct=0 vrr=0")), "{lines:?}");
    assert!(two.recv_timeout(Duration::from_millis(100)).is_err(), "HEADLESS-2's watcher hears nothing of HEADLESS-1");
    let from_ctl = printed.next().unwrap().unwrap();
    assert!(from_ctl.starts_with("flip seq="), "the ctl client printed {from_ctl}");
    let _ = ctl.kill();
    let _ = ctl.wait();
    // an unknown screen
    let mut s = UnixStream::connect(&comp.ctl).unwrap();
    s.write_all(b"frame-times NOPE\n").unwrap();
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).unwrap();
    assert_eq!(answer, "error: no output NOPE\n");
}

/// Over a full screen game something else changes right after a flip (here a small layer surface: the pointer is no damage on the
/// headless backend), then the game commits: its frame is shown at the next vblank, not a refresh later. What changes alone is
/// shown at the next vblank as well, again and again with the game standing still; then nothing runs.
#[test]
fn what_changes_over_a_full_screen_game_does_not_keep_its_frame_back() {
    let _l = limit(60, "a change over a full screen game");
    // 5 Hz: a refresh is 200 ms
    let comp = Compositor::start(&["--output", "640x480@1@5"]);
    let mut c = comp.connect();
    let w = full_screen(&comp, &mut c, "test.game", (640, 480));
    let over = c.layer_with(0, Layer::Overlay, "test-over", Anchor::Top | Anchor::Left, (40, 20), 0, KeyboardInteractivity::None);
    c.draw_layer(&over, RED);
    settle(&comp);
    let rx = frame_times(&comp, "HEADLESS-1");
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "frame-times HEADLESS-1 refresh_mhz=5000");
    let ms = Duration::from_millis;
    let games_flip = || std::iter::repeat_with(|| next_flip(&rx, 2.0)).find(|l| field(l, "game") == Some(1)).unwrap();
    // (the best of three: a busy computer can be late; a try counts only when the game's commit came in the first half of the
    // refresh, for right before the vblank the change is on its way already, and the game's frame rightly goes out after it)
    let (mut took, mut early) = (vec![], 0);
    for (i, colour) in [RED, GREEN, YELLOW].into_iter().cycle().take(20).enumerate() {
        // a flip just now, so the vblanks are known
        settle(&comp);
        while rx.try_recv().is_ok() {}
        c.draw(&w, (640, 480), BLUE);
        games_flip();
        let flipped = Instant::now();
        std::thread::sleep(ms(10));
        c.draw_layer(&over, if i % 2 == 0 { GREEN } else { RED });
        std::thread::sleep(ms(30));
        c.draw(&w, (640, 480), colour);
        let committed = flipped.elapsed();
        let flip = games_flip();
        let t = field(&flip, "commit_us").unwrap_or_else(|| panic!("commit_us in {flip}"));
        took.push((committed, t));
        early += usize::from(committed < ms(100));
        if early == 3 || (committed < ms(100) && t < 200_000) {
            break;
        }
    }
    assert!(early > 0, "no commit of the game in the first half of a refresh: {took:?}");
    let in_time = took.iter().any(|(committed, t)| *committed < ms(100) && *t < 200_000);
    assert!(in_time, "the game's commit after the flip before, and from it to its own flip in µs, at 200000 a refresh: {took:?}");
    // the game stands still: each change is shown by itself, at the vblank after it
    settle(&comp);
    while rx.try_recv().is_ok() {}
    let mut took = vec![];
    for i in 0..6 {
        std::thread::sleep(ms(10));
        let t = Instant::now();
        c.draw_layer(&over, if i % 2 == 0 { BLUE } else { YELLOW });
        let flip = next_flip(&rx, 2.0);
        assert_eq!(field(&flip, "game"), Some(0), "{flip}");
        took.push(t.elapsed());
    }
    assert!(took.iter().filter(|t| **t < ms(230)).count() >= 3, "from a change to its flip: {took:?}");
    settle(&comp);
    let idle = (0..3).map(|_| idle_for(&comp, 1000)).find(|n| *n == (0, 0));
    assert!(idle.is_some(), "passes or wake-ups in a second with nothing going on");
}

/// Under a colour filter drawn through its shader (OpenGL ES on Mesa's software device; skipped without it) the windows are
/// drawn in the filter's pass, not as the frame's elements: their screen still times them.
#[test]
fn a_colour_filter_keeps_each_screen_s_rate() {
    if !smithay::backend::egl::EGLDevice::enumerate().is_ok_and(|mut all| all.any(|d| d.is_software())) {
        eprintln!("no software EGL device (Mesa): skipped");
        return;
    }
    let _l = limit(60, "a filter's rate");
    let conf = "reduce_motion = yes\ncolor_filter = greyscale\n";
    let comp = Compositor::start_env(&["--output", "320x200@1@30"], &[("YGGDRASIL_COMPOSITOR_RENDERER", "gles")], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/panel.conf"), conf).unwrap()
    });
    let mut c = comp.connect();
    let mut beats = [heartbeat(&mut c, 0, 9003)];
    beat_for(&mut c, &mut beats, Duration::from_millis(300));
    beat_for(&mut c, &mut beats, Duration::from_secs(2));
    let n = beats[0].times.len();
    assert!((45..=75).contains(&n), "{n} frames in 2 s on a 30 Hz screen under a colour filter");
}

/// A window moved wholly onto a screen no faster than its own (HEADLESS-1 is drawn before HEADLESS-2 in a pass) gets the
/// frame it asked for before the move from the new screen at once. The old screen's last render still showed all of it: had
/// the compare believed that, the new screen would have left it to the old one, which then drew without it, and the window
/// would have waited for the fallback's second.
#[test]
fn a_window_moved_to_a_screen_no_faster_gets_its_owed_frame_at_once() {
    let _l = limit(60, "a moved window's frame");
    // 10 Hz: the frame asked for is still owed when the move is drawn
    let comp = Compositor::start(&["--output", "640x480@1@10", "--output", "640x480@1@10"]);
    let mut c = comp.connect();
    let w = c.window("test.move", "Move");
    c.draw(&w, (200, 200), BLUE);
    comp.wait(5, "the window", |c| c.window("test.move").is_some());
    let id = id_of(&comp, "test.move");
    for (i, colour) in [RED, GREEN, YELLOW].into_iter().enumerate() {
        placed(&comp, &mut c, &w, "test.move", 740, 100);
        let before = c.frames(&w);
        c.frame(&w);
        c.until("a frame on HEADLESS-2", |s| s.frames.get(&w.index).copied().unwrap_or(0) > before);
        // a new picture with its frame asked for, and at once the move
        let before = c.frames(&w);
        w.surface.frame(&c.qh, w.index);
        let b = c.buffer(200, 200, colour);
        w.surface.attach(Some(&b), 0, 0);
        w.surface.damage_buffer(0, 0, 200, 200);
        w.surface.commit();
        let _ = c.conn.flush();
        let t = Instant::now();
        comp.must(&format!("place {id} 100 100 200 200"));
        c.until("the frame asked for before the move", |s| s.frames.get(&w.index).copied().unwrap_or(0) > before);
        let took = t.elapsed();
        assert!(took < Duration::from_millis(500), "try {i}: the owed frame came {took:?} after the move");
    }
}

/// A window that asks for a frame before it has a picture is sent none until it shows (as Smithay sends them), and keeps
/// no timer going meanwhile.
#[test]
fn a_frame_asked_for_before_the_first_picture_keeps_nothing_running() {
    let _l = limit(30, "a frame before the first picture");
    let comp = Compositor::start(&["--output", "640x480"]);
    let mut c = comp.connect();
    let w = c.window("test.early", "Early");
    c.frame(&w);
    // a pass for the commit, a fallback tick a second after it at most, then rest
    std::thread::sleep(Duration::from_millis(1500));
    settle(&comp);
    assert_eq!(idle_for(&comp, 2500), (0, 0), "passes and wake-ups in 2.5 s with a frame asked for and no picture");
    assert_eq!(c.frames(&w), 0);
}

/// The pointer's picture is drawn on every screen it overlaps: one whose hotspot is just inside HEADLESS-1's right edge
/// reaches into HEADLESS-2, so moving it away draws HEADLESS-2 again (its piece of the pointer goes). Far from the edge a
/// move draws only the screen under it.
#[test]
fn a_pointer_near_an_edge_is_drawn_and_taken_away_on_both_screens() {
    let _l = limit(30, "a pointer near an edge");
    let comp = Compositor::start(&["--output", "640x480", "--output", "640x480"]);
    let passes = |comp: &Compositor| counts(comp, "HEADLESS-2").0;
    comp.must("pointer 300 100");
    settle(&comp);
    let far = passes(&comp);
    comp.must("pointer 250 120");
    settle(&comp);
    assert_eq!(passes(&comp), far, "a move far from the edge draws HEADLESS-2");
    comp.must("pointer 637 100");
    settle(&comp);
    let near = passes(&comp);
    assert!(near > far, "the pointer reaching into HEADLESS-2 is drawn there");
    comp.must("pointer 300 100");
    settle(&comp);
    assert!(passes(&comp) > near, "its piece on HEADLESS-2 is taken away when it leaves the edge");
}

/// A picture's empty commit with a frame callback asked for: how a wallpaper or a lock screen finds out whether anybody sees it.
fn asks(c: &mut Client, surface: &WlSurface, key: usize) {
    surface.frame(&c.qh, key);
    surface.commit();
    c.roundtrip();
}

/// The callbacks that came for `key`, once `d` has gone by or the first of them is there.
fn came(c: &mut Client, key: usize, d: Duration) -> u32 {
    let end = Instant::now() + d;
    while Instant::now() < end && c.state.frames.get(&key).is_none_or(|n| *n == 0) {
        pump(c, Duration::from_millis(10));
    }
    c.state.frames.remove(&key).unwrap_or(0)
}

/// YGG-612: a wallpaper is told of its next frame when a screen shows it, and never otherwise: not under windows, not on a dark
/// screen, not behind the lock. So it can wait for that and draws nothing that nobody sees.
#[test]
fn a_wallpaper_nobody_sees_waits_for_its_frame_until_somebody_does() {
    let _l = limit(120, "a wallpaper's frames");
    let comp = Compositor::start(&["--output", "640x480"]);
    let mut c = comp.connect();
    let all = Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right;
    let wall = c.layer_with(0, Layer::Background, "wallpaper", all, (0, 0), -1, KeyboardInteractivity::None);
    c.draw_layer(&wall, GREEN);
    let (key, soon, never) = (9100, Duration::from_secs(20), Duration::from_millis(2500));
    asks(&mut c, &wall.surface, key);
    assert_eq!(came(&mut c, key, soon), 1, "it is seen: a commit that changes nothing is answered too");
    // it lies wholly under a window
    let game = full_screen(&comp, &mut c, "test.game", (640, 480));
    let region = c.compositor.create_region(&c.qh, ());
    region.add(0, 0, 640, 480);
    game.surface.set_opaque_region(Some(&region));
    c.draw(&game, (640, 480), BLUE);
    settle(&comp);
    asks(&mut c, &wall.surface, key);
    assert_eq!(came(&mut c, key, never), 0, "nothing under a full screen window");
    assert_eq!(idle_for(&comp, 1500), (0, 0), "and nothing runs for one that waits");
    game.toplevel.unset_fullscreen();
    assert_eq!(came(&mut c, key, soon), 1, "the window left full screen");
    game.toplevel.destroy();
    game.xdg.destroy();
    game.surface.destroy();
    c.roundtrip();
    comp.must("power HEADLESS-1 off");
    settle(&comp);
    asks(&mut c, &wall.surface, key);
    assert_eq!(came(&mut c, key, never), 0, "nothing on a dark screen");
    comp.must("power HEADLESS-1 on");
    assert_eq!(came(&mut c, key, soon), 1, "the screen is lit again");
    // a lock screen on it: the wallpaper waits, and so does the lock screen once the screen is dark
    let mut locker = Locker::ask(&comp);
    locker.draw(0, BLUE);
    locker.until_told();
    settle(&comp);
    asks(&mut c, &wall.surface, key);
    assert_eq!(came(&mut c, key, never), 0, "nothing behind the lock");
    asks(&mut locker.c, &locker.surfaces[0].0, key);
    assert_eq!(came(&mut locker.c, key, soon), 1, "a lock screen that is lit");
    comp.must("power HEADLESS-1 off");
    settle(&comp);
    asks(&mut locker.c, &locker.surfaces[0].0, key);
    assert_eq!(came(&mut locker.c, key, never), 0, "nothing for a lock screen in the dark");
    comp.must("power HEADLESS-1 on");
    assert_eq!(came(&mut locker.c, key, soon), 1, "it is lit again");
    locker.unlock(&comp);
    assert_eq!(came(&mut c, key, soon), 1, "the wallpaper after the lock");
}
