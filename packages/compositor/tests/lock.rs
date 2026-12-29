//! The session lock's order of things (src/state/lock.rs), on the headless backend with the tests' own small lockers: when a
//! locker is told `locked`, screens coming and going, a second locker, a lock given up, lockers that die, and a new lock screen
//! asked for when nobody holds the lock. What the lock covers and keeps from the windows is in tests/behaviour.rs; the real lock
//! screen in tests/apps.rs; the compositor, yggdrasil-idle and the lock screen together in packages/idle/tests/lock_again.rs.
//!
//! The simulated page flips are held back with the control socket's `flips` command: a frame drawn is not on the screen until its
//! flip, as on the hardware.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::*;
use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;

const RED: u32 = 0xffff0000;
const BLUE: u32 = 0xff0000ff;
const RGB_RED: (u8, u8, u8) = (255, 0, 0);
const RGB_BLUE: (u8, u8, u8) = (0, 0, 255);
const BLACK: (u8, u8, u8) = (0, 0, 0);

/// The line the compositor writes when it confirmed a lock without some screen.
fn late(comp: &Compositor) -> Option<String> {
    comp.log.lock().unwrap().iter().find(|l| l.contains("not every screen has shown it")).cloned()
}

/// A test of what comes before the time limit (a second): run again when the computer was so busy that the limit came first
/// (`body` says so with false).
fn in_time(body: impl Fn() -> bool) {
    assert!((0..6).any(|_| body()), "the time limit came first every time");
}

/// The lock is not confirmed now: false when it is, but only because the time limit came first; a failure when it is without.
fn still_waits(comp: &Compositor, l: &mut Locker, why: &str) -> bool {
    if !l.told() {
        return true;
    }
    // (the line is read by another thread)
    std::thread::sleep(Duration::from_millis(300));
    assert!(late(comp).is_some(), "told `locked` {why}");
    false
}

/// A count of a screen's in the `frames` command's answer: passes, drawn or flips (0 before its first pass).
fn count(comp: &Compositor, screen: &str, what: &str) -> u64 {
    let lines = comp.must("frames");
    let Some(line) = lines.iter().find_map(|l| l.strip_prefix(&format!("output {screen} "))) else { return 0 };
    line.split(' ').find_map(|p| p.strip_prefix(&format!("{what}="))).unwrap().parse().unwrap()
}

/// Wait until no frame is on its way to a screen.
fn at_rest(comp: &Compositor, screen: &str) {
    comp.wait(10, "the screen at rest", |c| {
        let frames = || (count(c, screen, "drawn"), count(c, screen, "flips"));
        let before = frames();
        std::thread::sleep(Duration::from_millis(100));
        before.1 > 0 && frames() == before
    });
}

/// Hold a screen's page flips back, with no frame on its way to it.
fn hold(comp: &Compositor, screen: &str) {
    at_rest(comp, screen);
    comp.must(&format!("flips {screen} stop"));
}

/// Let one page flip of a screen through, and wait until it came.
fn flip(comp: &Compositor, screen: &str) {
    let before = count(comp, screen, "flips");
    comp.must(&format!("flips {screen} one"));
    comp.wait(10, "the page flip", |c| count(c, screen, "flips") == before + 1);
}

/// A window of the session, blue, and the client it is of.
fn session(comp: &Compositor) -> (Client, Window) {
    let mut c = comp.connect();
    let (_k, _p) = c.input();
    let w = c.window("test.secret", "Secret");
    c.draw(&w, (400, 300), BLUE);
    c.roundtrip();
    assert_eq!(comp.focus(), "window\ttest.secret\tSecret");
    (c, w)
}

fn blue(comp: &Compositor, screen: &str) -> usize {
    let pic = comp.screenshot(screen);
    pic.count((0, 0, pic.w as i32, pic.h as i32), RGB_BLUE)
}

/// `locked` comes once each screen that is on has shown a frame made after the lock was asked for. A frame of the desktop still
/// on its way to a screen then is not one, though it is shown after the request: with every other screen's answer there, it is
/// what the lock goes on waiting for.
#[test]
fn locked_is_told_once_every_screen_has_shown_a_frame_of_the_lock() {
    let _l = limit(120, "locked once shown");
    in_time(|| {
        let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
        let (mut c, w) = session(&comp);
        hold(&comp, "HEADLESS-1");
        hold(&comp, "HEADLESS-2");
        // a frame of the desktop is drawn and waits for its flip
        let drawn = count(&comp, "HEADLESS-1", "drawn");
        c.draw(&w, (420, 300), BLUE);
        comp.wait(10, "the desktop's frame drawn", |c| count(c, "HEADLESS-1", "drawn") > drawn);

        let mut l = Locker::ask(&comp);
        assert_eq!(comp.must("lock")[0], "locked", "locked for the session from the request on");
        if !still_waits(&comp, &mut l, "with nothing shown yet") {
            return false;
        }
        flip(&comp, "HEADLESS-2");
        if !still_waits(&comp, &mut l, "with the first screen still showing the desktop") {
            return false;
        }
        flip(&comp, "HEADLESS-1");
        if !still_waits(&comp, &mut l, "when the desktop's last frame was shown") {
            return false;
        }
        flip(&comp, "HEADLESS-1");
        l.until_told();
        if late(&comp).is_some() {
            return false;
        }
        comp.must("flips HEADLESS-1 run");
        comp.must("flips HEADLESS-2 run");
        l.unlock(&comp);
        true
    });
}

/// A screen that never shows a frame holds the answer back for a second, no longer; the log says which screen it was. After
/// that, and after a lock all screens answered, nothing goes on: no frame is drawn and the compositor sleeps.
#[test]
fn a_screen_that_does_not_answer_is_waited_for_a_second_and_nothing_goes_on_after() {
    let _l = limit(90, "the time limit");
    let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
    hold(&comp, "HEADLESS-2");
    let asked = Instant::now();
    let mut l = Locker::ask(&comp);
    l.until_told();
    let after = asked.elapsed();
    assert!(after >= Duration::from_millis(950), "waited for the second screen: {after:?}");
    assert!(after < Duration::from_secs(3), "and no longer than yggdrasil-idle waits: {after:?}");
    comp.wait(5, "the line in the log", |c| late(c).is_some());
    let line = late(&comp).unwrap();
    assert!(line.contains("HEADLESS-2") && !line.contains("HEADLESS-1"), "{line}");

    let quiet = |what: &str| {
        std::thread::sleep(Duration::from_millis(300));
        let pid = comp.child.id();
        // how often its loop slept and was woken, and how long it was at work (in hundredths of a second)
        let woken = || -> u64 {
            let s = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/status")).unwrap();
            s.lines().find_map(|l| l.strip_prefix("voluntary_ctxt_switches:")).unwrap().trim().parse().unwrap()
        };
        let worked = || -> u64 {
            let s = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/stat")).unwrap();
            s.rsplit(") ").next().unwrap().split(' ').skip(11).take(2).map(|n| n.parse::<u64>().unwrap()).sum()
        };
        let (frames, before) = (comp.must("frames"), (woken(), worked()));
        std::thread::sleep(Duration::from_millis(1500));
        let (woken, worked) = (woken() - before.0, worked() - before.1);
        // (the few are the question asked here)
        assert!(woken <= 5 && worked <= 10, "{what}: the compositor sleeps: woken {woken} times, at work {worked}0 ms");
        assert_eq!(comp.must("frames"), frames, "{what}: no frame is drawn");
    };
    quiet("a screen that does not answer");
    comp.must("flips HEADLESS-2 run");
    l.unlock(&comp);
    let mut l = Locker::ask(&comp);
    l.until_told();
    quiet("every screen answered");
    assert_eq!(comp.log.lock().unwrap().iter().filter(|l| l.contains("not every screen has shown it")).count(), 1);
    l.unlock(&comp);
}

/// A screen that is switched off, or is switched off meanwhile, is not waited for; with none on the answer comes at once. It
/// counts as off once it is dark, not when that was asked for: until then it shows the session.
#[test]
fn screens_that_are_off_are_not_waited_for() {
    let _l = limit(120, "locked with screens off");
    in_time(|| {
        let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
        let (mut c, w) = session(&comp);
        for o in ["HEADLESS-1", "HEADLESS-2"] {
            hold(&comp, o);
            comp.must(&format!("power {o} off"));
        }
        // none on
        let mut l = Locker::ask(&comp);
        l.until_told();
        if late(&comp).is_some() {
            return false;
        }
        l.unlock(&comp);
        // one on: that one is waited for
        for o in ["HEADLESS-1", "HEADLESS-2"] {
            comp.must(&format!("flips {o} run"));
        }
        comp.must("power HEADLESS-1 on");
        std::thread::sleep(Duration::from_millis(200));
        hold(&comp, "HEADLESS-1");
        let drawn = count(&comp, "HEADLESS-1", "drawn");
        c.draw(&w, (420, 300), BLUE);
        comp.wait(10, "the desktop's frame drawn", |c| count(c, "HEADLESS-1", "drawn") > drawn);
        let mut l = Locker::ask(&comp);
        if !still_waits(&comp, &mut l, "before the screen that is on has shown it") {
            return false;
        }
        // and not any more when it goes off (yggdrasil-idle's black screens before a sleep), the only screen there is by now:
        // that is after the desktop's frame on its way to it, and needs no other
        comp.must("remove-output HEADLESS-2");
        comp.must("power HEADLESS-1 off");
        if !still_waits(&comp, &mut l, "with the screen about to go off still showing the desktop") {
            return false;
        }
        flip(&comp, "HEADLESS-1");
        l.until_told();
        if late(&comp).is_some() {
            return false;
        }
        l.unlock(&comp);
        true
    });
}

/// A frame the GPU refused was not shown, and a pass after it that finds nothing new to draw does not say it was: the screen
/// goes on showing the desktop. It is drawn again, whole, a refresh later and no sooner, until the GPU takes it; that frame's
/// flip counts, with nothing else changed on the screen. The same for a screen its GPU does not switch off.
#[test]
fn a_frame_the_gpu_refuses_does_not_count_as_shown() {
    let _l = limit(120, "refused frames");
    for power in ["on", "off"] {
        in_time(|| {
            let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
            let (_c, _w) = session(&comp);
            at_rest(&comp, "HEADLESS-1");
            comp.must("refuse-frames HEADLESS-1 on");
            let (tries, since) = (count(&comp, "HEADLESS-1", "passes"), Instant::now());
            let mut l = Locker::ask(&comp);
            comp.must(&format!("power HEADLESS-1 {power}"));
            std::thread::sleep(Duration::from_millis(150));
            // the screens are looked at again, with nothing changed on them
            comp.must("flips HEADLESS-1 run");
            std::thread::sleep(Duration::from_millis(150));
            if !still_waits(&comp, &mut l, "with the desktop still on a screen whose GPU refuses its frames") {
                return false;
            }
            let (tries, refreshes) = (count(&comp, "HEADLESS-1", "passes") - tries, since.elapsed().as_millis() as u64 * 60 / 1000);
            assert!((3..=refreshes + 2).contains(&tries), "switched {power}: tried {tries} times in {refreshes} refreshes");
            comp.must("refuse-frames HEADLESS-1 off");
            l.until_told();
            if late(&comp).is_some() {
                return false;
            }
            l.unlock(&comp);
            true
        });
    }
}

/// While the lock waits, a screen that comes is waited for as well, and one that goes (unplugged: at once, not when it is given
/// up two seconds later) no longer.
#[test]
fn screens_that_come_and_go_while_the_lock_waits() {
    let _l = limit(120, "screens while the lock waits");
    in_time(|| {
        let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
        let first = ["HEADLESS-1", "HEADLESS-2"];
        first.iter().for_each(|o| hold(&comp, o));
        let mut l = Locker::ask(&comp);
        // one picture a second: its first is not shown before its flips are held back
        comp.must("add-output 800x600@1@1 NEW");
        comp.must("flips NEW stop");
        first.iter().for_each(|o| flip(&comp, o));
        if !still_waits(&comp, &mut l, "with the new screen's first frame not shown") {
            return false;
        }
        // (the next frames of the others are on their way, so nothing is drawn on them as the new one goes)
        for (i, o) in first.into_iter().enumerate() {
            let drawn = count(&comp, o, "drawn");
            l.draw(i, RED);
            comp.wait(5, "the lock's own frame drawn", |c| count(c, o, "drawn") > drawn);
        }
        comp.must("remove-output NEW");
        l.until_told();
        if late(&comp).is_some() {
            return false;
        }
        for o in first {
            comp.must(&format!("flips {o} run"));
        }
        l.unlock(&comp);

        // the link of the screen that is missing goes
        hold(&comp, "HEADLESS-2");
        let mut l = Locker::ask(&comp);
        at_rest(&comp, "HEADLESS-1");
        if !still_waits(&comp, &mut l, "with the second screen missing") {
            return false;
        }
        comp.must("unplug HEADLESS-2");
        l.until_told();
        if late(&comp).is_some() {
            return false;
        }
        l.unlock(&comp);
        true
    });
}

/// The only screen's link is gone (its monitor sleeps without one) for longer than any other screen would be kept: it stays, and
/// shows nothing, so the answer comes at once.
#[test]
fn the_last_screen_is_not_waited_for_while_its_link_is_gone() {
    let _l = limit(90, "locked with the only screen's link gone");
    in_time(|| {
        let comp = Compositor::start(&["--size", "800x600"]);
        hold(&comp, "HEADLESS-1");
        comp.must("unplug HEADLESS-1");
        std::thread::sleep(Duration::from_millis(2600));
        assert_eq!(comp.must("outputs").len(), 1, "the last one stays");
        let mut l = Locker::ask(&comp);
        l.until_told();
        if late(&comp).is_some() {
            return false;
        }
        l.unlock(&comp);
        // back, it is waited for as ever
        comp.must("replug HEADLESS-1");
        let mut l = Locker::ask(&comp);
        if !still_waits(&comp, &mut l, "before the screen that is back has shown it") {
            return false;
        }
        comp.must("flips HEADLESS-1 run");
        l.until_told();
        l.unlock(&comp);
        true
    });
}

/// While a lock waits for its answer another locker is refused, as after it, and can neither unlock the session nor give up the
/// lock of the first.
#[test]
fn a_second_locker_is_refused_while_the_first_waits() {
    let _l = limit(120, "a second locker while the first waits");
    in_time(|| {
        let comp = Compositor::start(&["--size", "800x600"]);
        let (_c, _w) = session(&comp);
        hold(&comp, "HEADLESS-1");
        let mut first = Locker::ask(&comp);
        let mut second = Locker::ask(&comp);
        if !still_waits(&comp, &mut first, "before anything was shown") {
            return false;
        }
        assert!(second.c.state.lock_finished && !second.c.state.locked, "the second is refused");
        second.lock.destroy();
        second.c.roundtrip();
        let third = Locker::ask(&comp);
        assert!(third.c.state.lock_finished, "and so is a third");
        third.lock.unlock_and_destroy();
        let _ = third.c.conn.flush();
        comp.must("flips HEADLESS-1 run");
        first.until_told();
        if late(&comp).is_some() {
            return false;
        }
        assert_eq!(comp.must("lock")[0], "locked");
        assert_eq!(comp.focus(), "lock\tHEADLESS-1");
        assert_eq!(blue(&comp, "HEADLESS-1"), 0);
        first.unlock(&comp);
        assert!(blue(&comp, "HEADLESS-1") > 0);
        true
    });
}

/// The tools are told whether the session is locked and whether a lock screen is there to unlock it, from its request on
/// (yggdrasil-idle starts one by it, and no second one).
#[test]
fn the_tools_hear_whether_a_lock_screen_is_there() {
    let _l = limit(120, "whether a lock screen is there");
    in_time(|| {
        let comp = Compositor::start(&["--size", "800x600"]);
        let is = |word: &str| assert_eq!(comp.must("locker"), [word]);
        is("unlocked");
        hold(&comp, "HEADLESS-1");
        let mut l = Locker::ask(&comp);
        if !still_waits(&comp, &mut l, "before anything was shown") {
            return false;
        }
        is("waiting");
        comp.must("flips HEADLESS-1 run");
        l.until_told();
        is("locked");
        drop(l);
        comp.wait(5, "the locker gone", |c| c.must("locker") == ["missing"]);
        let mut l = Locker::ask(&comp);
        l.until_told();
        is("locked");
        l.unlock(&comp);
        is("unlocked");
        true
    });
}

/// A lock given up before its answer: the session it alone had locked is usable again. In a session whose earlier locker died it
/// changes nothing: that one is locked until a locker unlocks it. Asking to unlock before the answer is a protocol error.
#[test]
fn a_lock_given_up_before_its_answer_unlocks_only_what_it_locked() {
    let _l = limit(120, "a lock given up before its answer");
    in_time(|| {
        let comp = Compositor::start(&["--size", "800x600"]);
        let (mut c, _w) = session(&comp);
        hold(&comp, "HEADLESS-1");
        let mut l = Locker::ask(&comp);
        if !still_waits(&comp, &mut l, "before anything was shown") {
            return false;
        }
        l.lock.destroy();
        l.c.roundtrip();
        assert_eq!(comp.must("lock"), ["unlocked"], "it was not locked before");
        assert_eq!(comp.focus(), "window\ttest.secret\tSecret");
        comp.must("flips HEADLESS-1 run");
        assert!(blue(&comp, "HEADLESS-1") > 0);
        comp.must("type a");
        c.roundtrip();
        assert_eq!(c.state.keys.len(), 1, "the window hears the keys again");
        // nothing is left of it: no answer, and no limit that ends later
        std::thread::sleep(Duration::from_millis(1200));
        l.c.roundtrip();
        assert!(!l.c.state.locked && late(&comp).is_none());

        // locked, and the locker dies
        let mut dead = Locker::ask(&comp);
        dead.until_told();
        dead.draw(0, RED);
        hold(&comp, "HEADLESS-1");
        drop(dead);
        comp.wait(5, "its lock surface gone", |c| c.must("lock") == ["locked"]);
        let mut l = Locker::ask(&comp);
        if !still_waits(&comp, &mut l, "taking over, before anything was shown") {
            return false;
        }
        l.lock.destroy();
        l.c.roundtrip();
        assert_eq!(comp.must("lock"), ["locked"], "given up in a session locked before: it stays locked");
        // unlocking without having been told `locked`
        let mut l = Locker::ask(&comp);
        if !still_waits(&comp, &mut l, "the next one, before anything was shown") {
            return false;
        }
        l.lock.unlock_and_destroy();
        l.c.protocol_error("unlocking before the answer");
        drop(l);
        assert_eq!(comp.must("lock"), ["locked"]);
        assert_eq!(comp.focus(), "none");
        comp.must("flips HEADLESS-1 run");
        assert_eq!(blue(&comp, "HEADLESS-1"), 0, "nothing of the session shows");
        // the next one unlocks it, once told
        let mut l = Locker::ask(&comp);
        l.until_told();
        l.unlock(&comp);
        assert!(blue(&comp, "HEADLESS-1") > 0);
        true
    });
}

/// A locker that dies while its lock waits leaves the session locked, also one that was not locked before; the next one takes
/// over, waits for its own answer, and unlocks.
#[test]
fn a_locker_killed_before_its_answer_leaves_the_session_locked() {
    let _l = limit(120, "a locker killed before its answer");
    in_time(|| {
        let comp = Compositor::start(&["--size", "800x600"]);
        let (_c, _w) = session(&comp);
        hold(&comp, "HEADLESS-1");
        let mut l = Locker::ask(&comp);
        if !still_waits(&comp, &mut l, "before anything was shown") {
            return false;
        }
        drop(l);
        comp.wait(5, "its lock surface gone", |c| c.must("lock") == ["locked"]);
        // the time the limit would have ended at changes nothing
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(comp.must("lock"), ["locked"]);
        assert!(late(&comp).is_none(), "nobody waits any more");

        let mut next = Locker::ask(&comp);
        if !still_waits(&comp, &mut next, "taking over, before anything was shown") {
            return false;
        }
        comp.must("flips HEADLESS-1 run");
        next.until_told();
        if late(&comp).is_some() {
            return false;
        }
        next.draw(0, RED);
        let pic = comp.screenshot("HEADLESS-1");
        assert_eq!(pic.count((0, 0, 800, 600), RGB_RED), 800 * 600);
        assert_eq!(comp.focus(), "lock\tHEADLESS-1");
        next.unlock(&comp);
        true
    });
}

/// A screen that comes while locked shows nothing of the session in its first picture, at any scale, whatever is there or comes
/// on it; then the lock surface it is given.
#[test]
fn a_screen_that_comes_while_locked_never_shows_the_session() {
    let _l = limit(90, "the first picture of a screen that comes while locked");
    let comp = Compositor::start(&["--size", "800x600"]);
    let (mut c, _w) = session(&comp);
    let mut l = Locker::ask(&comp);
    l.draw(0, RED);
    l.until_told();
    for (n, spec) in ["1024x768", "1024x768@1.25", "1920x1080@1.5", "1366x768@1.75", "1280x1024@2"].iter().enumerate() {
        let name = format!("NEW-{n}");
        comp.must(&format!("add-output {spec} {name}"));
        let all_black = |when: &str| {
            let pic = comp.screenshot(&name);
            let all = (0, 0, pic.w as i32, pic.h as i32);
            assert_eq!(pic.count(all, BLACK), pic.w * pic.h, "{spec}: {when}");
        };
        all_black("its first picture");
        // a wallpaper over the whole of it, and a window opened there
        let mut wall = comp.connect();
        let i = wall.wl_outputs.len() - 1;
        let s = wall.layer_with(i, Layer::Background, "test-wallpaper", Anchor::all(), (0, 0), -1, KeyboardInteractivity::None);
        wall.draw_layer(&s, BLUE);
        let at = comp.must("outputs").iter().find(|l| l.starts_with(&name)).unwrap().split("at=").nth(1).unwrap().to_string();
        let x = pair(at.split(' ').next().unwrap(), ',').0;
        comp.must(&format!("pointer {} 100", x + 100));
        let w = c.window(&format!("test.new{n}"), "New");
        c.draw(&w, (300, 200), BLUE);
        all_black("with a wallpaper and a window on it");
        // the locker covers it
        l.cover_newest();
        let i = l.surfaces.len() - 1;
        l.draw(i, RED);
        let pic = comp.screenshot(&name);
        let all = (0, 0, pic.w as i32, pic.h as i32);
        // (at a fractional scale the last row and column are the lock's only in part)
        assert!(pic.share_not(all, RGB_RED) < 0.01, "{spec}: the lock, all over it");
        assert_eq!(pic.count(all, RGB_BLUE), 0, "{spec}");
        comp.must(&format!("remove-output {name}"));
    }
    l.unlock(&comp);
}

/// The keyboard is on a lock surface whenever there is one: also when the only one is not the main screen's, when the one that
/// had it goes with its screen or is destroyed, and when none was left for a while.
#[test]
fn the_keyboard_is_on_a_lock_surface_whenever_there_is_one() {
    let _l = limit(60, "the lock's keyboard");
    let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
    let (mut c, _w) = session(&comp);
    // a lock surface on the second screen only
    let mut k = comp.connect();
    let (_kb, _p) = k.input();
    let mgr: ExtSessionLockManagerV1 = k.globals.bind(&k.qh, 1..=1, ()).unwrap();
    let lock = mgr.lock(&k.qh, ());
    let mut l = Locker { surfaces: vec![], lock, c: k };
    let outputs = l.c.wl_outputs.clone();
    l.cover(&outputs[1]);
    l.until_told();
    assert_eq!(comp.focus(), "lock\tHEADLESS-2", "the only one, not on the main screen");
    // the main screen's takes it
    l.cover(&outputs[0]);
    l.c.roundtrip();
    assert_eq!(comp.focus(), "lock\tHEADLESS-1");
    // destroyed: the other has it
    let (s, role) = l.surfaces.pop().unwrap();
    role.destroy();
    s.destroy();
    l.c.roundtrip();
    assert_eq!(comp.focus(), "lock\tHEADLESS-2");
    assert_eq!(comp.must("lock"), ["locked", "HEADLESS-2\t0x0"]);
    // its screen goes: nobody has it, and no window
    comp.must("remove-output HEADLESS-2");
    assert_eq!(comp.focus(), "none");
    assert_eq!(comp.must("lock"), ["locked"]);
    // the next lock surface has it at once
    l.c.roundtrip();
    l.cover(&outputs[0]);
    l.c.roundtrip();
    assert_eq!(comp.focus(), "lock\tHEADLESS-1");
    comp.must("type x");
    l.c.roundtrip();
    c.roundtrip();
    assert_eq!(l.c.state.keys.len(), 1);
    assert!(c.state.keys.is_empty(), "no key reached the window");
    l.unlock(&comp);
}

/// A locker gives a lock surface up by its role object alone and keeps the wl_surface: it is none any more. Its screen shows the
/// plain colour, not its last picture, and the keyboard is on another one. The wl_surface can be a lock surface again, on the
/// same screen or, given up and taken again in one go, on another.
#[test]
fn a_lock_surface_given_up_by_its_role_alone_is_none_any_more() {
    let _l = limit(60, "a lock surface without its role");
    let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
    let mut l = Locker::ask(&comp);
    (0..2).for_each(|i| l.draw(i, RED));
    l.until_told();
    assert_eq!(comp.focus(), "lock\tHEADLESS-1");
    let outputs = l.c.wl_outputs.clone();
    let (surface, role) = l.surfaces[0].clone();
    role.destroy();
    l.c.roundtrip();
    assert_eq!(comp.must("lock"), ["locked", "HEADLESS-2\t640x480"]);
    assert_eq!(comp.focus(), "lock\tHEADLESS-2");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((0, 0, 800, 600), BLACK), 800 * 600, "its screen shows the plain colour");

    // (a surface with a picture cannot be made a lock surface)
    let again = |l: &mut Locker, on: usize| {
        surface.attach(None, 0, 0);
        surface.commit();
        let role = l.lock.get_lock_surface(&surface, &outputs[on], &l.c.qh, l.surfaces.len());
        l.surfaces.push((surface.clone(), role));
        l.surfaces.len() - 1
    };
    let i = again(&mut l, 0);
    l.draw(i, RED);
    assert_eq!(comp.must("lock"), ["locked", "HEADLESS-2\t640x480", "HEADLESS-1\t800x600"]);
    assert_eq!(comp.focus(), "lock\tHEADLESS-1");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((0, 0, 800, 600), RGB_RED), 800 * 600);

    // from the first screen onto the second, whose own is given up as well
    l.surfaces[1].1.destroy();
    l.surfaces[i].1.destroy();
    let i = again(&mut l, 1);
    l.draw(i, RED);
    assert_eq!(comp.must("lock"), ["locked", "HEADLESS-2\t640x480"], "on that one alone");
    let pic = comp.screenshot("HEADLESS-1");
    assert_eq!(pic.count((0, 0, 800, 600), BLACK), 800 * 600);
    l.unlock(&comp);
}

/// A folder with a stand-in for loginctl alone, for the compositor's PATH: it writes down when it is called, and how.
struct StandIn(PathBuf);

impl StandIn {
    fn new() -> StandIn {
        let dir = std::env::temp_dir().join(format!("ygg-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // shell built-ins only: nothing else is on this PATH
        let text = format!("#!/bin/sh\necho \"$*\" >> '{}'\n", dir.join("called").display());
        std::fs::write(dir.join("text"), text).unwrap();
        // (installed by another process: a script this one still had open to write could not be run)
        let ok = std::process::Command::new("install").args(["-m", "755"]).arg(dir.join("text")).arg(dir.join("loginctl")).status();
        assert!(ok.is_ok_and(|s| s.success()));
        StandIn(dir)
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.0.join("called")).unwrap_or_default().lines().map(String::from).collect()
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A session locked with no locker asks logind to lock it again (yggdrasil-idle starts the lock screen then): three seconds
/// after the locker went, whether it died with the lock or before its answer, then with growing pauses, until a locker comes.
/// Never while one holds the lock or once it is unlocked.
#[test]
fn a_locked_session_without_a_locker_asks_for_one() {
    let _l = limit(120, "asking for a lock screen");
    let stand_in = StandIn::new();
    let comp = Compositor::start_env(&["--size", "800x600"], &[("PATH", stand_in.0.to_str().unwrap())], |_| {});
    let wait_calls = |n: usize, since: Instant| {
        comp.wait(20, "logind asked", |_| stand_in.calls().len() >= n);
        assert_eq!(stand_in.calls(), vec!["lock-session"; n]);
        since.elapsed()
    };
    let mut l = Locker::ask(&comp);
    l.until_told();
    let died = Instant::now();
    drop(l);
    let first = wait_calls(1, died);
    assert!(first >= Duration::from_millis(2900), "yggdrasil-idle has a second to start its own again: {first:?}");
    assert!(first < Duration::from_secs(8), "{first:?}");
    let second = wait_calls(2, died);
    assert!(second - first >= Duration::from_millis(5000), "a longer pause: {first:?}, then {second:?}");
    // a locker takes over (and is there for longer than the pauses so far): nothing more is asked
    let mut l = Locker::ask(&comp);
    l.until_told();
    std::thread::sleep(Duration::from_secs(4));
    l.unlock(&comp);
    // unlocked, and locked again by one that dies before its answer: from the first pause on
    hold(&comp, "HEADLESS-1");
    let l = Locker::ask(&comp);
    let died = Instant::now();
    drop(l);
    let third = wait_calls(3, died);
    assert!(third >= Duration::from_millis(2900) && third < Duration::from_secs(8), "{third:?}");
    let mut l = Locker::ask(&comp);
    l.until_told();
    l.unlock(&comp);
    std::thread::sleep(Duration::from_secs(7));
    assert_eq!(stand_in.calls().len(), 3, "unlocked: nothing is asked");
}

/// A locker that answers nothing is ended ten seconds after somebody pressed something, not before and not at rest; one that answers
/// stays, though it is told the size it has once more, and may go on painting in it.
#[test]
fn a_locker_that_hangs_is_ended_when_somebody_presses_something() {
    let _l = limit(120, "a locker that hangs");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut l = Locker::ask(&comp);
    l.draw(0, RED);
    l.until_told();
    // it answers late, and paints before it has seen the question
    comp.must("key a");
    std::thread::sleep(Duration::from_secs(3));
    let b = l.c.buffer(800, 600, BLUE);
    l.surfaces[0].0.attach(Some(&b), 0, 0);
    l.surfaces[0].0.damage_buffer(0, 0, 800, 600);
    l.surfaces[0].0.commit();
    l.c.roundtrip();
    l.draw(0, RED);
    std::thread::sleep(Duration::from_secs(9));
    l.c.roundtrip();
    assert_eq!(comp.must("locker"), ["locked"], "it answered");
    // at rest it may be silent
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(comp.must("locker"), ["locked"], "nobody asked");
    let from = Instant::now();
    comp.must("touch-down 0 100 100");
    comp.must("touch-up 0");
    comp.wait(20, "it is ended", |c| c.must("locker") == ["missing"]);
    assert!(from.elapsed() > Duration::from_secs(9), "{:?}", from.elapsed());
    assert_eq!(comp.must("lock"), ["locked"], "nothing of the session shows");
    let mut new = Locker::ask(&comp);
    new.draw(0, RED);
    new.until_told();
    new.unlock(&comp);
}
