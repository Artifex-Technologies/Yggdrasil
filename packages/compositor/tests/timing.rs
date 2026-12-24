//! Presentation timing (YGG-154) on the headless backend: the three globals (and the switch that leaves two out), what nested
//! gamescope looks for, presentation feedback answered by the frame that shows a commit (and discarded for one replaced or
//! out of sight), fifo updates shown one a frame (and going on, slowly, out of sight), timed commits shown no sooner than
//! their time and soon after it, and nothing running once nothing waits. Times are checked for order and wide bounds, never
//! exactly: CI is a busy machine. The ctl client runs only with --socket (the harness's own socket).
//!
//! `presented_on_the_hardware_backend` is for the drm VM only (tests/drm-vm.sh): it is ignored, and needs
//! YGG_TIMING_VM_DISPLAY to name the guest compositor's socket, so it can never reach a desktop by accident.

mod common;

use std::time::{Duration, Instant};

use common::*;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::wp::commit_timing::v1::client::wp_commit_timer_v1::WpCommitTimerV1;
use wayland_protocols::wp::presentation_time::client::wp_presentation_feedback::Kind;

const RED: u32 = 0xffff0000;
const GREEN: u32 = 0xff00ff00;
const BLUE: u32 = 0xff0000ff;

/// The flags only a real page flip gives.
const HARDWARE: u32 = Kind::Vsync.bits() | Kind::HwClock.bits() | Kind::HwCompletion.bits();

/// The globals the compositor offers, with their versions.
fn globals(c: &Client) -> Vec<(String, u32)> {
    c.globals.contents().clone_list().into_iter().map(|g| (g.interface, g.version)).collect()
}

fn version(list: &[(String, u32)], name: &str) -> Option<u32> {
    list.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
}

/// A window's number in `clients`.
fn id_of(comp: &Compositor, app: &str) -> String {
    comp.must("clients").iter().find(|l| l.split('\t').nth(1) == Some(app)).unwrap().split('\t').next().unwrap().to_string()
}

/// A window drawn `colour` and on the screen (its first picture presented), and the size it was drawn at.
fn shown(comp: &Compositor, c: &mut Client, app: &str, colour: u32) -> (Window, (i32, i32)) {
    let (p, _) = c.presentation();
    let w = c.window(app, "Timing");
    let first = c.feedback(&p, &w.surface);
    let size = c.draw(&w, (200, 150), colour);
    presented(c.told(&first, 5.0, "the first picture"), "the first picture");
    comp.wait(5, "the window listed", |comp| comp.window(app).is_some());
    (w, size)
}

/// A new picture of `colour` on the surface, committed (not yet sent).
fn paint(c: &Client, s: &WlSurface, size: (i32, i32), colour: u32) {
    let b = c.buffer(size.0, size.1, colour);
    s.attach(Some(&b), 0, 0);
    s.damage_buffer(0, 0, size.0, size.1);
    s.commit();
}

/// The colour in the middle of a window, from a screenshot.
fn colour_of(comp: &Compositor, app: &str) -> (u8, u8, u8) {
    let (x, y, w, h) = comp.window(app).unwrap().rect();
    comp.screenshot("HEADLESS-1").at((x + w / 2) as usize, (y + h / 2) as usize)
}

/// The commit timer's timestamp for `t` on CLOCK_MONOTONIC.
fn stamp(timer: &WpCommitTimerV1, t: Duration) {
    timer.set_timestamp((t.as_secs() >> 32) as u32, t.as_secs() as u32, t.subsec_nanos());
}

fn presented(told: Told, what: &str) -> (Duration, u32, u64, u32) {
    match told {
        Told::Presented { t, refresh, seq, flags } => (t, refresh, seq, flags),
        other => panic!("{what}: {other:?}"),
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
fn the_three_timing_globals_are_offered() {
    let _l = limit(30, "the timing globals");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let list = globals(&c);
    assert_eq!(version(&list, "wp_presentation"), Some(2), "{list:?}");
    assert_eq!(version(&list, "wp_fifo_manager_v1"), Some(1), "{list:?}");
    assert_eq!(version(&list, "wp_commit_timing_manager_v1"), Some(1), "{list:?}");
    // its times are on CLOCK_MONOTONIC
    let (_p, clock) = c.presentation();
    assert_eq!(*clock.lock().unwrap(), Some(libc::CLOCK_MONOTONIC as u32));
}

#[test]
fn the_fifo_switch_leaves_two_out() {
    let _l = limit(30, "the fifo switch");
    let comp = Compositor::start_env(&["--size", "800x600"], &[("YGGDRASIL_COMPOSITOR_FIFO", "0")], |_| {});
    let c = comp.connect();
    let list = globals(&c);
    assert_eq!(version(&list, "wp_presentation"), Some(2), "presentation stays: {list:?}");
    assert_eq!(version(&list, "wp_fifo_manager_v1"), None, "{list:?}");
    assert_eq!(version(&list, "wp_commit_timing_manager_v1"), None, "{list:?}");
}

/// What gamescope 3.17's Wayland backend binds before it starts (WaylandBackend.cpp): nested gamescope, a common Steam launch
/// option, stops at "Couldn't create Wayland objects" without one of them. zwp_linux_dmabuf_v1 (version 3 or later) is the one
/// more it needs, offered only where there is a GPU (the hardware and nested backends), so not here: running gamescope itself
/// is the owner's check on the desktop.
#[test]
fn gamescopes_wayland_backend_finds_what_it_needs() {
    let _l = limit(30, "what gamescope binds");
    let comp = Compositor::start(&["--size", "800x600"]);
    let c = comp.connect();
    let list = globals(&c);
    for (name, at_least) in [
        ("wl_compositor", 4),
        ("wl_subcompositor", 1),
        ("xdg_wm_base", 1),
        ("wp_viewporter", 1),
        ("wp_presentation", 1),
        ("zwp_relative_pointer_manager_v1", 1),
        ("zwp_pointer_constraints_v1", 1),
        ("wl_shm", 1),
        ("wl_output", 4),
    ] {
        assert!(version(&list, name).is_some_and(|v| v >= at_least), "{name} {at_least} or later: {list:?}");
    }
}

#[test]
fn a_commit_is_presented_with_the_frame_that_shows_it() {
    let _l = limit(30, "a presented commit");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (p, _) = c.presentation();
    let (w, size) = shown(&comp, &mut c, "test.present", BLUE);
    let fb = c.feedback(&p, &w.surface);
    let before = monotonic_now();
    paint(&c, &w.surface, size, GREEN);
    let told = c.told(&fb, 5.0, "a commit");
    let after = monotonic_now();
    let (t, refresh, _, flags) = presented(told, "the commit");
    assert!(before <= t && t <= after, "shown at {t:?}, committed at {before:?}, told by {after:?}");
    // the headless screen's 60 Hz, to the nanosecond; no page flip, so none of the hardware's flags
    assert_eq!(refresh, 16_666_666);
    assert_eq!(flags & HARDWARE, 0, "flags {flags:#x}");
    assert!(fb.lock().unwrap().synced, "the output is named first (sync_output)");
}

#[test]
fn a_commit_replaced_before_its_frame_is_discarded() {
    let _l = limit(30, "a replaced commit");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (p, _) = c.presentation();
    let (w, size) = shown(&comp, &mut c, "test.replaced", BLUE);
    // two commits sent together: the second replaces the first before any frame shows it
    let first = c.feedback(&p, &w.surface);
    paint(&c, &w.surface, size, GREEN);
    let second = c.feedback(&p, &w.surface);
    paint(&c, &w.surface, size, RED);
    assert_eq!(c.told(&first, 5.0, "the first commit"), Told::Discarded);
    presented(c.told(&second, 5.0, "the second commit"), "the second commit");
}

#[test]
fn a_minimized_windows_feedback_is_discarded() {
    let _l = limit(30, "a minimized window's feedback");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (p, _) = c.presentation();
    let (w, size) = shown(&comp, &mut c, "test.minimized", BLUE);
    comp.must(&format!("minimize {}", id_of(&comp, "test.minimized")));
    comp.wait(5, "the window minimized", |comp| comp.window("test.minimized").is_some_and(|i| i.has("minimized")));
    let fb = c.feedback(&p, &w.surface);
    paint(&c, &w.surface, size, GREEN);
    // the slow pass discards it at its second tick out of sight
    assert_eq!(c.told(&fb, 4.0, "a minimized window's commit"), Told::Discarded);
}

/// Three fifo updates sent together, each with its feedback: (the feedbacks, when they were sent).
fn three_fifo_updates(c: &mut Client, w: &Window, size: (i32, i32)) -> [Feedback; 3] {
    let (p, _) = c.presentation();
    let fifo = c.fifo_manager().get_fifo(&w.surface, &c.qh, ());
    let fbs = [RED, GREEN, BLUE].map(|colour| {
        let fb = c.feedback(&p, &w.surface);
        fifo.wait_barrier();
        fifo.set_barrier();
        paint(c, &w.surface, size, colour);
        fb
    });
    let _ = c.conn.flush();
    fbs
}

#[test]
fn fifo_shows_every_update_for_a_frame() {
    let _l = limit(30, "fifo updates");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (w, size) = shown(&comp, &mut c, "test.fifo", BLUE);
    let fbs = three_fifo_updates(&mut c, &w, size);
    let seqs: Vec<u64> =
        fbs.iter().enumerate().map(|(i, fb)| presented(c.told(fb, 5.0, "a fifo update"), &format!("update {i}")).2).collect();
    // each in a frame of its own, in order: none was replaced before it was shown
    assert!(seqs.windows(2).all(|s| s[0] < s[1]), "vblanks {seqs:?}");
}

/// The screen's passes and the frames it drew with a change (the `frames` command's line for it).
fn passes_and_drawn(comp: &Compositor, name: &str) -> (u64, u64) {
    let lines = comp.must("frames");
    let line = lines.iter().find(|l| l.starts_with(&format!("output {name} "))).unwrap_or_else(|| panic!("{name} in {lines:?}"));
    let n = |key: &str| line.split(' ').find_map(|w| w.strip_prefix(key)).unwrap().parse().unwrap();
    (n("passes="), n("drawn="))
}

/// YGG-470: fifo updates made while the screen is held after a pass that drew nothing are not let through at the vblank that
/// pass would have gone out at: only what it showed is latched there, and each update is drawn in a frame of its own (CI
/// saw the first one discarded, replaced by the second before any frame showed it).
#[test]
fn fifo_updates_made_during_a_hold_are_each_shown() {
    let _l = limit(30, "fifo updates during a hold");
    // 2 Hz: a hold lasts up to half a second, time enough for the updates to come while it holds
    let comp = Compositor::start(&["--output", "800x600@1@2"]);
    let mut c = comp.connect();
    let (w, size) = shown(&comp, &mut c, "test.fifohold", BLUE);
    // a picture shown at a vblank, and right after it a commit with nothing new: the pass that takes it draws nothing and
    // holds the screen until the next vblank, about half a second on
    let (p, _) = c.presentation();
    let fb = c.feedback(&p, &w.surface);
    paint(&c, &w.surface, size, GREEN);
    presented(c.told(&fb, 5.0, "a new picture"), "a new picture");
    let (passes, drawn) = passes_and_drawn(&comp, "HEADLESS-1");
    w.surface.commit();
    let _ = c.conn.flush();
    comp.wait(5, "the pass that drew nothing", |comp| passes_and_drawn(comp, "HEADLESS-1").0 > passes);
    assert_eq!(passes_and_drawn(&comp, "HEADLESS-1").1, drawn, "that pass drew nothing");
    let fbs = three_fifo_updates(&mut c, &w, size);
    let seqs: Vec<u64> =
        fbs.iter().enumerate().map(|(i, fb)| presented(c.told(fb, 5.0, "a fifo update"), &format!("update {i}")).2).collect();
    assert!(seqs.windows(2).all(|s| s[0] < s[1]), "vblanks {seqs:?}");
}

/// Three fifo updates of a window out of sight: each is answered (discarded), one about a second after the other, so the
/// program goes on instead of waiting forever for a vblank that never comes.
fn fifo_goes_on_out_of_sight(c: &mut Client, w: &Window, size: (i32, i32)) {
    let start = Instant::now();
    let fbs = three_fifo_updates(c, w, size);
    for (i, fb) in fbs.iter().enumerate() {
        assert_eq!(c.told(fb, 8.0, "a fifo update out of sight"), Told::Discarded, "update {i}");
    }
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(1500), "out of sight, the updates came {took:?} after the first: not slowed");
}

#[test]
fn a_fifo_window_that_is_minimized_keeps_going() {
    let _l = limit(40, "a minimized fifo window");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (w, size) = shown(&comp, &mut c, "test.fifomin", BLUE);
    comp.must(&format!("minimize {}", id_of(&comp, "test.fifomin")));
    comp.wait(5, "the window minimized", |comp| comp.window("test.fifomin").is_some_and(|i| i.has("minimized")));
    fifo_goes_on_out_of_sight(&mut c, &w, size);
}

#[test]
fn a_fifo_window_on_another_workspace_keeps_going() {
    let _l = limit(40, "a fifo window on another workspace");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (w, size) = shown(&comp, &mut c, "test.fifows", BLUE);
    comp.must("workspace 2");
    comp.wait(5, "the second workspace shown", |comp| comp.must("workspace") == ["2"]);
    fifo_goes_on_out_of_sight(&mut c, &w, size);
}

#[test]
fn a_timestamped_commit_waits_for_its_time() {
    let _l = limit(30, "a timed commit");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (p, _) = c.presentation();
    let (w, size) = shown(&comp, &mut c, "test.timed", BLUE);
    let timer = c.commit_timing().get_timer(&w.surface, &c.qh, ());
    let at = monotonic_now() + Duration::from_millis(300);
    let fb = c.feedback(&p, &w.surface);
    stamp(&timer, at);
    paint(&c, &w.surface, size, GREEN);
    let _ = c.conn.flush();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(colour_of(&comp, "test.timed"), (0, 0, 255), "a timed commit is not shown before its time");
    let (t, ..) = presented(c.told(&fb, 5.0, "the timed commit"), "the timed commit");
    // no sooner than its time (less the half millisecond a vblank may be early by, and a little for the clock's conversion)
    assert!(t + Duration::from_millis(1) >= at, "shown at {t:?}, timed for {at:?}");
    assert_eq!(colour_of(&comp, "test.timed"), (0, 255, 0));
}

#[test]
fn a_timestamped_commit_on_an_idle_desktop_still_comes() {
    let _l = limit(30, "a timed commit on an idle desktop");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (p, _) = c.presentation();
    let (w, size) = shown(&comp, &mut c, "test.idle", BLUE);
    let timer = c.commit_timing().get_timer(&w.surface, &c.qh, ());
    // nothing else happens: the commit timer alone wakes the screen
    std::thread::sleep(Duration::from_millis(500));
    let at = monotonic_now() + Duration::from_millis(250);
    let fb = c.feedback(&p, &w.surface);
    stamp(&timer, at);
    paint(&c, &w.surface, size, GREEN);
    c.told(&fb, 5.0, "the timed commit");
    let late = monotonic_now().saturating_sub(at);
    assert!(late < Duration::from_millis(150), "told {late:?} after its time");
}

#[test]
fn a_new_windows_first_timestamped_commit_is_not_held_by_the_slow_pass() {
    let _l = limit(30, "a new window's timed commit");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (p, _) = c.presentation();
    let w = c.window("test.newtimed", "Timing");
    // its first picture, timed: no screen shows it yet, so the commit timer itself releases it
    let timer = c.commit_timing().get_timer(&w.surface, &c.qh, ());
    let at = monotonic_now() + Duration::from_millis(200);
    let fb = c.feedback(&p, &w.surface);
    stamp(&timer, at);
    paint(&c, &w.surface, (200, 150), GREEN);
    let (t, ..) = presented(c.told(&fb, 5.0, "the first timed commit"), "the first timed commit");
    assert!(t + Duration::from_millis(1) >= at, "shown at {t:?}, timed for {at:?}");
    let late = monotonic_now().saturating_sub(at);
    assert!(late < Duration::from_millis(150), "told {late:?} after its time");
}

#[test]
fn nothing_is_armed_while_nothing_waits() {
    let _l = limit(30, "nothing armed at rest");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (w, size) = shown(&comp, &mut c, "test.rest", BLUE);
    let fbs = three_fifo_updates(&mut c, &w, size);
    for fb in &fbs {
        c.told(fb, 5.0, "a fifo update");
    }
    // and a timed commit, done
    let (p, _) = c.presentation();
    let timer = c.commit_timing().get_timer(&w.surface, &c.qh, ());
    let fb = c.feedback(&p, &w.surface);
    stamp(&timer, monotonic_now() + Duration::from_millis(50));
    paint(&c, &w.surface, size, RED);
    c.told(&fb, 5.0, "the timed commit");
    // the window's first picture asked for feedback before any screen showed it, so the slow pass looked once, a second
    // later (and found nothing): past that, no pass and no timer at all, the main thread sleeps
    std::thread::sleep(Duration::from_millis(1300));
    assert_eq!(idle_for(&comp, 2000), (0, 0), "(passes, wake-ups) in 2 s at rest");
}

#[test]
fn presented_reports_the_outputs_own_refresh() {
    let _l = limit(30, "a screen's own refresh");
    let comp = Compositor::start(&["--output", "640x480@1@30"]);
    let mut c = comp.connect();
    let (p, _) = c.presentation();
    let (w, size) = shown(&comp, &mut c, "test.rate", BLUE);
    let fb = c.feedback(&p, &w.surface);
    paint(&c, &w.surface, size, GREEN);
    let (_, refresh, ..) = presented(c.told(&fb, 5.0, "a commit"), "a commit");
    assert_eq!(refresh, 33_333_333);
}

/// In the drm VM only (`drm-vm.sh boot 2d`, the compositor on the hardware backend): a commit's feedback comes from the
/// page flip, with the kernel's vblank time and the screen's refresh. YGG_TIMING_VM_DISPLAY names the guest compositor's
/// Wayland socket (a path); without it the test fails at once rather than reach any other compositor.
#[test]
#[ignore]
fn presented_on_the_hardware_backend() {
    let _l = limit(30, "presentation on the hardware backend");
    let socket = std::env::var("YGG_TIMING_VM_DISPLAY").expect("YGG_TIMING_VM_DISPLAY: the guest compositor's socket path");
    let mut c = Client::connect(std::path::Path::new(&socket));
    let (p, _) = c.presentation();
    let w = c.window("test.hardware", "Timing");
    let size = c.draw(&w, (200, 150), BLUE);
    std::thread::sleep(Duration::from_millis(300));
    let fb = c.feedback(&p, &w.surface);
    paint(&c, &w.surface, size, GREEN);
    let (t, refresh, seq, flags) = presented(c.told(&fb, 5.0, "a commit"), "a commit");
    assert_eq!(flags & HARDWARE, HARDWARE, "flags {flags:#x}");
    assert!(refresh > 0, "the mode's refresh");
    assert!(t <= monotonic_now() && seq > 0, "t {t:?} seq {seq}");
    println!("presented refresh={refresh} seq={seq} flags={flags:#x}");
}
