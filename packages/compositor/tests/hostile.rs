//! Programs that send what the protocols forbid or never expect: the compositor must survive each (a crash ends the whole
//! session) and keep serving the other programs. Each case is a client of its own, which first shows an ordinary window and
//! then sends the bad requests without waiting for an answer: a protocol error ending that client is a fine answer.

mod common;

use std::time::Duration;

use common::*;

const GREEN: u32 = 0xff00ff00;

/// The compositor is still there, and an ordinary program's window still listed.
fn still_serving(comp: &mut Compositor, what: &str) {
    std::thread::sleep(Duration::from_millis(300));
    assert!(comp.child.try_wait().unwrap().is_none(), "the compositor ended after {what}: {}", comp.log_tail(200));
    assert!(comp.window("test.bystander").is_some(), "after {what}: {:?}", comp.ctl("windows"));
}

#[test]
fn hostile_requests_do_not_bring_the_compositor_down() {
    let _l = limit(90, "hostile requests");
    let mut comp = Compositor::start(&["--size", "800x600"]);
    let mut b = comp.connect();
    let bystander = b.window("test.bystander", "Bystander");
    b.draw(&bystander, (300, 200), GREEN);
    b.roundtrip();

    // a region with a negative size, as input and opaque region (Smithay master guards against it)
    {
        let mut c = comp.connect();
        let w = c.window("test.region", "Region");
        c.draw(&w, (200, 100), GREEN);
        let r = c.compositor.create_region(&c.qh, ());
        r.add(0, 0, -100, -100);
        r.subtract(10, 10, -5, i32::MAX);
        r.add(i32::MAX, i32::MAX, i32::MAX, i32::MAX);
        w.surface.set_input_region(Some(&r));
        w.surface.set_opaque_region(Some(&r));
        w.surface.commit();
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(200));
        still_serving(&mut comp, "the region requests");
        comp.must("pointer 100 100");
        comp.must("click");
    }
    still_serving(&mut comp, "a region with a negative size");

    // negative minimum and maximum sizes, and a minimum above the maximum
    for (min, max) in [((-5, -5), (-1, -1)), ((500, 400), (100, 80)), ((i32::MAX, i32::MAX), (0, 0))] {
        let mut c = comp.connect();
        let w = c.window("test.hints", "Hints");
        c.draw(&w, (200, 100), GREEN);
        w.toplevel.set_min_size(min.0, min.1);
        w.toplevel.set_max_size(max.0, max.1);
        w.surface.commit();
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(200));
        let _ = comp.ctl("maximize-active");
        still_serving(&mut comp, &format!("size hints min {min:?} max {max:?}"));
    }

    // a window geometry of no size, a negative one, and one far outside its buffer
    for (x, y, w_, h_) in [(0, 0, 0, 0), (0, 0, -50, -50), (i32::MAX, i32::MAX, i32::MAX, i32::MAX), (-1000000, -1000000, 10, 10)] {
        let mut c = comp.connect();
        let w = c.window("test.geometry", "Geometry");
        c.draw(&w, (200, 100), GREEN);
        w.xdg.set_window_geometry(x, y, w_, h_);
        w.surface.commit();
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(200));
        still_serving(&mut comp, &format!("window geometry {x},{y} {w_}x{h_}"));
    }

    // damage far outside the buffer, and a huge buffer scale
    {
        let mut c = comp.connect();
        let w = c.window("test.damage", "Damage");
        c.draw(&w, (200, 100), GREEN);
        let b2 = c.buffer(200, 100, GREEN);
        w.surface.attach(Some(&b2), 0, 0);
        w.surface.damage_buffer(i32::MAX - 1, i32::MAX - 1, i32::MAX, i32::MAX);
        w.surface.damage(-1000, -1000, i32::MAX, i32::MAX);
        w.surface.commit();
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(200));
        still_serving(&mut comp, "damage outside the buffer");
    }
    // buffer scales the protocol forbids (zero, negative) and one far too big for the buffer
    for scale in [0, -1, 1 << 20] {
        let mut c = comp.connect();
        let w = c.window("test.scale", "Scale");
        c.draw(&w, (200, 100), GREEN);
        w.surface.set_buffer_scale(scale);
        let b2 = c.buffer(200, 100, GREEN);
        w.surface.attach(Some(&b2), 0, 0);
        w.surface.commit();
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(200));
        still_serving(&mut comp, &format!("buffer scale {scale}"));
    }

    // a menu whose positioner has no size or a negative one (forbidden), anchored far outside the window
    for (pw, ph) in [(0, 0), (-10, -10)] {
        let mut c = comp.connect();
        let w = c.window("test.popup", "Popup");
        c.draw(&w, (200, 100), GREEN);
        let p = c.wm_base.create_positioner(&c.qh, ());
        p.set_size(pw, ph);
        p.set_anchor_rect(i32::MAX - 1, i32::MAX - 1, i32::MAX, i32::MAX);
        p.set_offset(i32::MIN, i32::MIN);
        let s = c.compositor.create_surface(&c.qh, ());
        let xs = c.wm_base.get_xdg_surface(&s, &c.qh, usize::MAX);
        let _popup = xs.get_popup(Some(&w.xdg), &p, &c.qh, ());
        s.commit();
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(200));
        still_serving(&mut comp, &format!("a positioner of {pw}x{ph}"));
    }

    // panels asking for absurd sizes, margins and reserved zones (Smithay main fixed integer overflows in arranging them)
    use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
    let all = Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right;
    let cases: [(Anchor, (u32, u32), i32, i32); 5] = [
        (all, (u32::MAX, u32::MAX), i32::MAX, i32::MAX),
        (all, (0, 0), i32::MIN, i32::MIN),
        (Anchor::Top | Anchor::Left | Anchor::Right, (0, u32::MAX), i32::MAX, i32::MAX),
        (Anchor::Bottom, (u32::MAX, 30), i32::MAX, i32::MIN),
        (Anchor::Left, (i32::MAX as u32, i32::MAX as u32), -2, i32::MAX),
    ];
    for (i, (anchor, size, zone, margin)) in cases.into_iter().enumerate() {
        let c = comp.connect();
        let s = c.compositor.create_surface(&c.qh, ());
        let ls = c.layer_shell.get_layer_surface(&s, Some(&c.wl_outputs[0]), Layer::Top, "test-hostile".into(), &c.qh, 10_000 + i);
        ls.set_anchor(anchor);
        ls.set_size(size.0, size.1);
        ls.set_exclusive_zone(zone);
        ls.set_margin(margin, margin, margin, margin);
        s.commit();
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(200));
        still_serving(&mut comp, &format!("panel case {i} alone"));
        // a second panel and a maximised window make the compositor arrange around the first one again
        let mut d = comp.connect();
        let _bar = d.layer(30);
        let _ = comp.ctl("maximize-active");
        still_serving(&mut comp, &format!("panel case {i}: size {size:?} zone {zone} margin {margin}"));
    }
    still_serving(&mut comp, "all of it");
}

/// Presentation timing (YGG-154): a commit timestamp is 96 bits a program chooses, and Smithay keeps them as they came. None
/// may bring the compositor down (a conversion that panics would end the session), and a program that leaves with commits
/// still held back leaves nothing behind that waits.
#[test]
fn hostile_timing_requests_do_not_bring_the_compositor_down() {
    let _l = limit(60, "hostile timing requests");
    let mut comp = Compositor::start(&["--size", "800x600"]);
    let mut b = comp.connect();
    let bystander = b.window("test.bystander", "Bystander");
    b.draw(&bystander, (300, 200), GREEN);
    b.roundtrip();

    // timestamps that are not times: every field 0xffffffff, nanoseconds past a second, and one ten years ahead
    let ten_years = monotonic_now() + Duration::from_secs(10 * 365 * 24 * 3600);
    let cases = [
        (u32::MAX, u32::MAX, u32::MAX),
        (0, 5, 1_000_000_000),
        (0, 5, u32::MAX),
        (0, 0, 0),
        ((ten_years.as_secs() >> 32) as u32, ten_years.as_secs() as u32, ten_years.subsec_nanos()),
    ];
    for (hi, lo, nsec) in cases {
        let mut c = comp.connect();
        let w = c.window("test.stamp", "Stamp");
        let size = c.draw(&w, (200, 100), GREEN);
        let timer = c.commit_timing().get_timer(&w.surface, &c.qh, ());
        timer.set_timestamp(hi, lo, nsec);
        let buf = c.buffer(size.0, size.1, GREEN);
        w.surface.attach(Some(&buf), 0, 0);
        w.surface.damage_buffer(0, 0, size.0, size.1);
        w.surface.commit();
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(200));
        still_serving(&mut comp, &format!("a commit timestamp of {hi:#x} {lo:#x} {nsec:#x}"));
    }

    // a second fifo object on the same surface (the protocol's already_exists error ends that program)
    {
        let mut c = comp.connect();
        let w = c.window("test.fifo2", "Fifo");
        c.draw(&w, (200, 100), GREEN);
        let m = c.fifo_manager();
        let _a = m.get_fifo(&w.surface, &c.qh, ());
        let _b = m.get_fifo(&w.surface, &c.qh, ());
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(200));
        still_serving(&mut comp, "a second fifo object");
    }

    // a program that leaves with fifo updates and a timed commit held back
    {
        let mut c = comp.connect();
        let w = c.window("test.leaving", "Leaving");
        let size = c.draw(&w, (200, 100), GREEN);
        let fifo = c.fifo_manager().get_fifo(&w.surface, &c.qh, ());
        let timer = c.commit_timing().get_timer(&w.surface, &c.qh, ());
        for i in 0..20 {
            if i == 10 {
                timer.set_timestamp((ten_years.as_secs() >> 32) as u32, ten_years.as_secs() as u32, 0);
            }
            fifo.wait_barrier();
            fifo.set_barrier();
            let buf = c.buffer(size.0, size.1, GREEN);
            w.surface.attach(Some(&buf), 0, 0);
            w.surface.damage_buffer(0, 0, size.0, size.1);
            w.surface.commit();
        }
        let _ = c.conn.flush();
        std::thread::sleep(Duration::from_millis(100));
    }
    still_serving(&mut comp, "a program that left with commits held back");
    // and nothing it left wakes the compositor (its timer went with it)
    std::thread::sleep(Duration::from_millis(1500));
    still_serving(&mut comp, "all of it");
}

/// A program that is killed takes only itself along, whatever it had: libwayland ends its objects one after another, and an
/// event that names one of those still there (the keyboard going on to the next of its windows: wl_keyboard.enter names the
/// surface) ended the compositor, and with it the session. The keyboard is ended last here, as in a program that took it after
/// it made its windows. What the program had goes back to the one that is left.
#[test]
fn a_program_that_is_killed_does_not_take_the_session_along() {
    let _l = limit(120, "a program killed");
    let mut comp = Compositor::start(&["--size", "1000x700"]);
    let mut b = comp.connect();
    let bystander = b.window("test.bystander", "Bystander");
    b.draw(&bystander, (300, 200), GREEN);
    let (_k, _p) = b.input();
    type Case = (&'static str, fn(&Compositor, &mut Client));
    let cases: [Case; 4] = [
        ("two windows, the one made first in front", |comp, c| {
            for n in ["test.one", "test.two"] {
                let w = c.window(n, n);
                c.draw(&w, (200, 150), GREEN);
            }
            let first = comp.must("clients").iter().find(|l| l.contains("test.one")).unwrap().split('\t').next().unwrap().to_string();
            comp.must(&format!("activate {first}"));
            assert_eq!(comp.focus(), "window\ttest.one\ttest.one");
        }),
        ("a panel with the keyboard over a window", |comp, c| {
            let w = c.window("test.under", "Under");
            c.draw(&w, (200, 150), GREEN);
            let menu =
                c.layer_with(0, Layer::Overlay, "test-menu", Anchor::Top | Anchor::Left, (300, 200), 0, KeyboardInteractivity::Exclusive);
            c.draw_layer(&menu, GREEN);
            assert_eq!(comp.focus(), "layer\ttest-menu\tHEADLESS-1");
        }),
        ("a window under a panel with the keyboard", |comp, c| {
            let menu =
                c.layer_with(0, Layer::Overlay, "test-menu", Anchor::Top | Anchor::Left, (300, 200), 0, KeyboardInteractivity::Exclusive);
            let w = c.window("test.under", "Under");
            c.draw(&w, (200, 150), GREEN);
            c.draw_layer(&menu, GREEN);
            assert_eq!(comp.focus(), "layer\ttest-menu\tHEADLESS-1");
        }),
        ("windows in the open switcher", |comp, c| {
            for n in ["test.one", "test.two", "test.three"] {
                let w = c.window(n, n);
                c.draw(&w, (200, 150), GREEN);
            }
            comp.must("key-down alt");
            comp.must("key Tab");
            assert_eq!(comp.must("switcher").len(), 4);
        }),
    ];
    for (what, open) in cases {
        let mut c = comp.connect();
        open(&comp, &mut c);
        let (_ck, _cp) = c.input();
        drop(c); // its connection closes, as a killed program's
        still_serving(&mut comp, what);
        comp.wait(5, "its windows and panels gone", |x| x.windows().len() == 1 && x.layers().is_empty());
        comp.must("key-up alt");
        assert_eq!(comp.focus(), "window\ttest.bystander\tBystander", "after {what}");
        b.state.keys.clear();
        comp.must("type s");
        b.roundtrip();
        assert_eq!(b.state.keys.len(), 1, "after {what}: keys reach the window that is left");
    }
}
