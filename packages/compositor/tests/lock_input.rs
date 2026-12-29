//! What is held as the lock begins (src/state/lock.rs, `let_go_of_input`): a mouse button (a pen's tip is the same one), fingers,
//! a window being moved or resized, a game that holds the pointer, a key that repeats, the window switcher. Each ends there:
//! nothing of it goes on behind the lock or starts again at the unlock, and no program of the session hears anything of the
//! mouse, the wheel or the touchscreen while locked: the lock screen does. (A drag: tests/dnd.rs; a virtual keyboard:
//! tests/vkbd.rs.)

mod common;

use std::time::{Duration, Instant};

use common::*;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::Proxy;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass};
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

const RED: u32 = 0xffff0000;
const BLUE: u32 = 0xff0000ff;
const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;

/// A program of the session: a window of 300 x 200 at 100,100, the pointer on it with a picture of the program's own.
struct Program {
    c: Client,
    w: Window,
    pointer: WlPointer,
}

fn program(comp: &Compositor) -> Program {
    let mut c = comp.connect();
    let (_k, pointer) = c.input();
    if c.state.seat_caps & 4 != 0 {
        c.touch();
    }
    let w = c.window("test.held", "Held");
    c.draw(&w, (300, 200), BLUE);
    comp.must(&format!("place {} 100 100 300 200", id_of(comp, "test.held")));
    c.roundtrip();
    comp.must("pointer 200 200");
    c.until("the pointer on the window", |s| s.pointer_on == Some(w.surface.id()));
    let picture = c.compositor.create_surface(&c.qh, ());
    picture.attach(Some(&c.buffer(10, 10, RED)), 0, 0);
    picture.commit();
    pointer.set_cursor(c.state.pointer_serial, Some(&picture), 0, 0);
    c.roundtrip();
    assert_eq!(comp.must("pointer-look"), ["surface\t10x10\t0,0"]);
    Program { c, w, pointer }
}

/// The control socket's number for a window, by its app id.
fn id_of(comp: &Compositor, app: &str) -> String {
    let lines = comp.must("clients");
    let line = lines.iter().find(|l| l.split('\t').nth(1) == Some(app)).unwrap_or_else(|| panic!("{app} in {lines:?}"));
    line.split('\t').next().unwrap().to_string()
}

/// A lock screen drawn on every screen, told `locked`, that hears the keyboard, the mouse and the touchscreen.
fn locked(comp: &Compositor) -> Locker {
    let mut l = Locker::ask(comp);
    l.c.input();
    if l.c.state.seat_caps & 4 != 0 {
        l.c.touch();
    }
    (0..l.surfaces.len()).for_each(|i| l.draw(i, RED));
    l.until_told();
    l
}

/// All a program was told of the mouse, the touchscreen and the keys so far.
fn heard(c: &mut Client) -> String {
    c.roundtrip();
    let s = &c.state;
    let mouse = (&s.pointer_on, s.pointer_at, &s.buttons, &s.released, &s.axis, &s.relative, &s.held);
    format!("{mouse:?} {:?} {:?}", s.touches, s.kb_log)
}

/// The pointer is the plain arrow, no program's picture and no closed hand.
fn arrow(comp: &Compositor) -> bool {
    comp.must("pointer-look")[0].ends_with("\tdefault")
}

/// The left button held on a window as the lock begins: the window hears the pointer leave, its picture of the pointer goes, and
/// it hears no motion, no other button and no wheel while locked; the lock screen does, on whichever screen the pointer is. The
/// button's release reaches nobody, let go while locked or after the unlock, when the window has the pointer again.
#[test]
fn a_button_held_as_the_lock_begins_ends_there() {
    let _l = limit(90, "a button held as the lock begins");
    for let_go_while_locked in [true, false] {
        let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
        let mut p = program(&comp);
        comp.must("press");
        p.c.until("the press", |s| s.buttons == [LEFT]);

        let mut l = locked(&comp);
        p.c.roundtrip();
        assert_eq!(p.c.state.pointer_on, None, "the window hears the pointer leave");
        assert!(arrow(&comp), "and its picture of the pointer goes: {:?}", comp.must("pointer-look"));
        let before = heard(&mut p.c);
        for (to, screen) in [("300 250", 0), ("900 100", 1), ("150 150", 0)] {
            comp.must(&format!("pointer {to}"));
            comp.must("click right");
            comp.must("scroll 3");
            l.c.roundtrip();
            assert_eq!(l.c.state.pointer_on, Some(l.surfaces[screen].0.id()), "the lock screen has the pointer at {to}");
        }
        if let_go_while_locked {
            comp.must("release");
        }
        assert_eq!(heard(&mut p.c), before, "the window hears nothing while locked");
        l.c.roundtrip();
        let s = &l.c.state;
        assert_eq!((&s.buttons[..], &s.released[..], s.axis.len()), (&[RIGHT; 3][..], &[RIGHT; 3][..], 3), "the lock screen hears its own");

        l.unlock(&comp);
        p.c.until("the pointer on the window again", |s| s.pointer_on.is_some());
        comp.must("pointer 160 160");
        if !let_go_while_locked {
            comp.must("release");
        }
        p.c.roundtrip();
        assert_eq!(p.c.state.released, [0; 0], "it hears no release: that press ended as the lock began");
        comp.must("click");
        p.c.until("a click after the unlock", |s| s.buttons == [LEFT, LEFT] && s.released == [LEFT]);
    }
}

/// A button whose release got lost (a mouse that went with the button down) and that is pressed again counts once: after the next
/// lock a click is whole.
#[test]
fn a_release_that_got_lost_costs_no_click_after_the_lock() {
    let _l = limit(60, "a release that got lost");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut p = program(&comp);
    comp.must("press");
    comp.must("click");
    p.c.until("both presses and the release", |s| s.buttons == [LEFT, LEFT] && s.released == [LEFT]);
    let l = locked(&comp);
    l.unlock(&comp);
    p.c.until("the pointer on the window again", |s| s.pointer_on.is_some());
    comp.must("click");
    p.c.until("a whole click after the unlock", |s| s.buttons == [LEFT; 3] && s.released == [LEFT; 2]);
}

/// The mouse at rest while the screen under it is replaced, goes, or has its lock surface made anew: the lock surface that is
/// under it then has the pointer at once, where it is, so a click on the lock screen's own keyboard counts without a move first.
#[test]
fn a_click_counts_on_a_lock_surface_that_came_under_a_mouse_at_rest() {
    let _l = limit(90, "a click on a new lock surface");
    let comp = Compositor::start(&["--output", "800x600", "--output", "640x480"]);
    let mut l = locked(&comp);
    comp.must("pointer 200 200");
    let click = |l: &mut Locker, i: usize, what: &str| {
        l.c.roundtrip();
        let (surface, clicks) = (l.surfaces[i].0.id(), l.c.state.buttons.len());
        assert_eq!(l.c.state.pointer_on, Some(surface), "{what}: the pointer is on it");
        assert_eq!(l.c.state.pointer_at, (200.0, 200.0), "{what}: where the mouse is");
        comp.must("click");
        l.c.until(what, |s| s.buttons.len() == clicks + 1);
    };
    click(&mut l, 0, "a click on the first screen's");

    // the lock screen makes it anew
    let (surface, role) = l.surfaces[0].clone();
    role.destroy();
    surface.destroy();
    l.cover(&l.c.wl_outputs[0].clone());
    l.draw(2, RED);
    click(&mut l, 2, "a click on the one made anew");

    // another monitor on that connector
    comp.must("unplug HEADLESS-1");
    comp.must("replug HEADLESS-1 1024x768");
    comp.wait(10, "the new monitor", |c| c.must("outputs").iter().any(|l| l.contains("1024x768")));
    l.cover_newest();
    l.draw(3, RED);
    click(&mut l, 3, "a click on the new screen's");

    // it goes, and the other screen is where it was
    comp.must("remove-output HEADLESS-1");
    click(&mut l, 1, "a click on the screen that moved under the mouse");
    l.unlock(&comp);
}

/// The key that lights the dark screens is no part of the password, as nobody saw the field; the next one is typed.
#[test]
fn the_key_that_lights_the_lock_screen_is_not_typed() {
    let _l = limit(60, "a key on a dark lock screen");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut l = locked(&comp);
    comp.must("power HEADLESS-1 off");
    comp.must("key a");
    assert!(!comp.must("outputs").iter().any(|l| l.contains("power=off")), "the screen is on");
    comp.must("key b");
    l.c.until("the next key", |s| !s.keys.is_empty());
    let keys: Vec<u32> = l.c.state.keys.iter().map(|k| k.1).collect();
    assert_eq!(keys, [48], "only B, in the kernel's numbers");
    l.unlock(&comp);
}

/// A button pressed on the lock screen and still held as it unlocks: the window under it hears the pointer come, and neither the
/// press nor its release, which it would take for a click's.
#[test]
fn a_button_held_as_the_lock_ends_stays_the_lock_screens() {
    let _l = limit(60, "a button held as the lock ends");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut p = program(&comp);
    let mut l = locked(&comp);
    comp.must("pointer 210 210");
    comp.must("press");
    l.c.until("the press on the lock screen", |s| s.buttons == [LEFT]);
    l.unlock(&comp);
    p.c.until("the pointer on the window again", |s| s.pointer_on == Some(p.w.surface.id()));
    comp.must("pointer 220 220");
    p.c.until("it hears the pointer move", |s| s.pointer_at != (0.0, 0.0));
    let at = p.c.state.pointer_at;
    comp.must("release");
    comp.must("pointer 230 230");
    p.c.until("and goes on hearing it", |s| s.pointer_at != at);
    assert_eq!((&p.c.state.buttons, &p.c.state.released), (&vec![], &vec![]), "no part of the lock screen's press");
    comp.must("click");
    p.c.until("a click after it", |s| s.buttons == [LEFT] && s.released == [LEFT]);
}

/// Fingers on a window as the lock begins: the window is told they are cancelled. While they stay down nothing of them, or of
/// another finger, reaches it: the lock screen hears the new one. After the unlock the old ones move and lift unheard.
#[test]
fn fingers_down_as_the_lock_begins_are_cancelled() {
    let _l = limit(60, "fingers down as the lock begins");
    let comp = Compositor::start(&["--size", "800x600"]);
    // (the seat has a touchscreen once one was used)
    comp.must("touch-down 0 700 500");
    comp.must("touch-up 0");
    let mut p = program(&comp);
    comp.must("touch-down 0 200 200");
    comp.must("touch-down 1 220 220");
    p.c.until("both fingers", |s| s.touches.iter().filter(|t| t.0 == "down").count() == 2);

    let mut l = locked(&comp);
    p.c.roundtrip();
    assert_eq!(p.c.state.touches.iter().filter(|t| t.0 == "cancel").count(), 1, "cancelled: {:?}", p.c.state.touches);
    let before = heard(&mut p.c);
    for line in ["touch-move 0 250 250", "touch-down 2 210 210", "touch-move 2 230 240", "touch-up 2", "touch-up 1"] {
        comp.must(line);
    }
    assert_eq!(heard(&mut p.c), before, "the window hears no finger while locked");
    l.c.roundtrip();
    let lock: Vec<_> = l.c.state.touches.iter().filter(|t| t.0 != "frame").copied().collect();
    assert_eq!(
        lock,
        [("down", 2, 210.0, 210.0), ("motion", 2, 230.0, 240.0), ("up", 2, 0.0, 0.0)],
        "the lock screen hears the new one alone"
    );

    l.unlock(&comp);
    p.c.roundtrip();
    let n = p.c.state.touches.len();
    comp.must("touch-move 0 260 260");
    comp.must("touch-up 0");
    p.c.roundtrip();
    assert_eq!(p.c.state.touches[n..], [], "nothing of the old fingers after the unlock");
    comp.must("touch-down 0 200 200");
    p.c.until("the next finger", |s| s.touches.len() > n);
}

/// A window being moved or resized as the lock begins, with the mouse (Super and a button) or by a finger on its own title bar,
/// stays as the lock found it: while locked, after the unlock, and once the button or finger is let go.
#[test]
fn a_window_being_moved_or_resized_stays_as_the_lock_found_it() {
    let _l = limit(120, "a window moved as the lock begins");
    let comp = Compositor::start(&["--size", "800x600"]);
    comp.must("touch-down 0 700 500");
    comp.must("touch-up 0");
    let mut p = program(&comp);
    // where the window is, drawn at the size its program was last told
    let place = |p: &mut Program| {
        p.c.roundtrip();
        let size = p.c.state.wins[p.w.index].size;
        p.c.draw(&p.w, size, BLUE);
        comp.window("test.held").unwrap().rect()
    };
    for (what, button) in [("moved with the mouse", Some("left")), ("resized with the mouse", Some("right")), ("moved by a finger", None)] {
        comp.must("pointer 350 250");
        let start = place(&mut p);
        match button {
            Some(b) => {
                comp.must("key-down super");
                comp.must(&format!("press {b}"));
                comp.must("pointer 370 260");
            }
            None => {
                let n = p.c.state.touches.len();
                comp.must("touch-down 0 200 200");
                p.c.until("the finger", |s| s.touches.len() > n);
                p.w.toplevel._move(&p.c.seat, p.c.state.touch_serial);
                p.c.roundtrip();
                comp.must("touch-move 0 220 210");
            }
        }
        let held = place(&mut p);
        assert_ne!(held, start, "{what}: it follows");
        let mut go_on = |to: (i32, i32)| {
            match button {
                Some(_) => comp.must(&format!("pointer {} {}", to.0, to.1)),
                None => comp.must(&format!("touch-move 0 {} {}", to.0, to.1)),
            };
            assert_eq!(place(&mut p), held, "{what}: as the lock found it");
        };
        let l = locked(&comp);
        go_on((500, 400));
        l.unlock(&comp);
        go_on((450, 420));
        match button {
            Some(b) => {
                comp.must(&format!("release {b}"));
                comp.must("key-up super");
            }
            None => _ = comp.must("touch-up 0"),
        }
        go_on((300, 300));
        // (back where the next round presses on it)
        comp.must(&format!("place {} 100 100 300 200", id_of(&comp, "test.held")));
        p.c.roundtrip();
    }
}

/// A game that holds the pointer, a button down as the lock begins: its hold ends there (told `unlocked`), it hears no relative
/// motion while locked, and the pointer moves on the lock screen as ever. On the window again after the unlock, it holds the
/// pointer as before.
#[test]
fn a_game_that_holds_the_pointer_lets_go_of_it_as_the_lock_begins() {
    let _l = limit(60, "a game that holds the pointer");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut p = program(&comp);
    p.c.relative_motion(&p.pointer);
    p.c.lock_pointer(&p.w, &p.pointer);
    comp.must("press");
    comp.must("pointer-move 5 5");
    p.c.until("the game holds the pointer", |s| s.held == ["locked"] && !s.relative.is_empty() && s.buttons == [LEFT]);
    let mut l = locked(&comp);
    p.c.roundtrip();
    assert_eq!(p.c.state.held, ["locked", "unlocked"], "its hold ends");
    let before = heard(&mut p.c);
    let at = |comp: &Compositor| comp.must("cursor");
    let from = at(&comp);
    comp.must("pointer-move 40 30");
    assert_ne!(at(&comp), from, "the pointer moves on the lock screen");
    comp.must("release");
    assert_eq!(heard(&mut p.c), before, "the game hears nothing while locked");
    l.c.roundtrip();
    assert_eq!(l.c.state.pointer_on, Some(l.surfaces[0].0.id()));
    l.unlock(&comp);
    comp.must("pointer 200 200");
    comp.must("pointer-move 1 1");
    p.c.until("the game holds the pointer again", |s| s.held == ["locked", "unlocked", "locked"]);
    assert_eq!(p.c.state.released, [0; 0]);
}

/// An X11 program's window, its button held as the lock begins: XWayland is a program of the session like any other. The window
/// hears nothing of the mouse or the keyboard while locked, and asking to be the active window, or to be moved with the press it
/// had, does not bring the keyboard to it or move it.
#[test]
fn an_x11_window_hears_and_takes_nothing_behind_the_lock() {
    if !xwayland_installed() {
        eprintln!("skipped: XWayland is not installed");
        return;
    }
    let _l = limit(60, "an X11 window behind the lock");
    let (comp, display) = with_xwayland_on(&["--size", "800x600"], |_| {});
    let (conn, screen) = x11rb::connect(Some(&display)).expect("connect to XWayland");
    let root = conn.setup().roots[screen].root;
    let atom = |n: &str| conn.intern_atom(false, n.as_bytes()).unwrap().reply().unwrap().atom;
    let (active, moveresize) = (atom("_NET_ACTIVE_WINDOW"), atom("_NET_WM_MOVERESIZE"));
    let window = |class: &[u8]| {
        let win = conn.generate_id().unwrap();
        let hears = EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::KEY_PRESS;
        let aux = CreateWindowAux::new().background_pixel(0x00ff00).event_mask(hears);
        conn.create_window(0, win, root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux).unwrap();
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        conn.map_window(win).unwrap();
        conn.flush().unwrap();
        win
    };
    let win = window(b"x11held\0X11held\0");
    comp.wait(10, "the X11 window managed", |c| c.window("X11held").is_some());
    comp.wait(10, "the X11 window placed", |c| c.ctl(&format!("place {} 100 100 300 200", id_of(c, "X11held"))).is_ok());
    comp.wait(10, "the X11 window drawn there", |c| c.screenshot("HEADLESS-1").count((150, 150, 50, 50), (0, 255, 0)) == 2500);
    // the events until the pointer is heard at a point of the screen, in the order they came
    let until_at = |at: (i16, i16)| {
        let (start, mut events) = (Instant::now(), vec![]);
        loop {
            while let Some(e) = conn.poll_for_event().expect("the X11 connection") {
                let here = matches!(&e, Event::MotionNotify(m) if (m.root_x, m.root_y) == at);
                events.push(e);
                if here {
                    return events;
                }
            }
            assert!(start.elapsed() < Duration::from_secs(10), "the X11 window hears the pointer at {at:?}: {events:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    comp.must("pointer 200 200");
    comp.must("press");
    comp.must("pointer 210 210");
    let events = until_at((210, 210));
    assert!(events.iter().any(|e| matches!(e, Event::ButtonPress(_))), "{events:?}");

    let mut l = locked(&comp);
    let place = comp.window("X11held").unwrap().rect();
    for (kind, data) in [(active, [1, 0, 0, 0, 0]), (moveresize, [210, 210, 8, 1, 1])] {
        let event = ClientMessageEvent::new(32, win, kind, data);
        conn.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, event).unwrap();
    }
    // (the window manager reads its events in order: it has read those once it manages a window shown after them)
    window(b"after\0After\0");
    comp.wait(10, "the window shown after the requests managed", |c| c.window("After").is_some());
    comp.must("pointer 250 260");
    comp.must("click right");
    comp.must("scroll 3");
    comp.must("type a");
    comp.must("release");
    assert_eq!(comp.focus(), "lock\tHEADLESS-1");
    assert_eq!(comp.window("X11held").unwrap().rect(), place, "not moved");
    l.c.until("the lock screen hears them", |s| s.buttons == [RIGHT] && s.keys.len() == 1);
    // (off the window: it hears where the pointer is at the unlock)
    comp.must("pointer 700 500");
    l.unlock(&comp);
    comp.must(&format!("activate {}", id_of(&comp, "X11held")));
    comp.must("pointer 220 230");
    let events = until_at((220, 230));
    let heard = events.iter().filter(|e| match e {
        Event::MotionNotify(m) => (m.root_x, m.root_y) == (250, 260),
        Event::ButtonPress(_) | Event::KeyPress(_) => true,
        _ => false,
    });
    assert_eq!(heard.count(), 0, "it heard something of what was done on the lock screen: {events:?}");
}

/// Whatever goes on in the session while it is locked, the lock screen keeps the keyboard: a window opened, a panel that asks
/// for the keyboard alone (the start menu), and Yggdrasil's own tools, which bring a window forward or show another workspace.
#[test]
fn nothing_of_the_session_takes_the_lock_screens_keyboard() {
    let _l = limit(60, "the lock screen's keyboard");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut p = program(&comp);
    let old = id_of(&comp, "test.held");
    let mut l = locked(&comp);
    let mut kept = |what: &str| {
        l.c.roundtrip();
        assert_eq!(comp.focus(), "lock\tHEADLESS-1", "{what}");
        assert!(!l.c.state.kb_log.iter().any(|e| matches!(e, KbEvent::Leave(_))), "{what}: {:?}", l.c.state.kb_log);
    };
    let w = p.c.window("test.new", "New");
    p.c.draw(&w, (200, 150), BLUE);
    kept("a window opened");
    let keys = KeyboardInteractivity::Exclusive;
    let start_menu = p.c.layer_with(0, Layer::Overlay, "test-start", Anchor::Top | Anchor::Left, (200, 200), 0, keys);
    p.c.draw_layer(&start_menu, BLUE);
    kept("a panel that asks for the keyboard alone");
    for line in [&format!("activate {old}"), "workspace 2", "workspace 1", &format!("minimize {old}"), &format!("activate {old}")] {
        comp.must(line);
        kept(line);
    }
    let before = p.c.state.keys.len();
    comp.must("type ab");
    l.c.until("the lock screen hears the keys", |s| s.keys.len() == 2);
    p.c.roundtrip();
    assert_eq!(p.c.state.keys.len(), before, "and no program does");
    l.unlock(&comp);
}

/// A media key works on the lock screen for the program it starts (the volume, the player). Bound to what acts on the windows it
/// does nothing there: `next-window` opened the window switcher behind the lock and took the keyboard, so nobody could type the
/// password.
#[test]
fn a_media_key_bound_to_the_windows_leaves_the_lock_screen_its_keyboard() {
    let _l = limit(60, "a media key bound to the window switcher");
    let comp = Compositor::start_with(&["--size", "800x600"], |dir| {
        let conf = dir.join("home/.config/yggdrasil");
        std::fs::create_dir_all(&conf).unwrap();
        let text = "XF86AudioNext = next-window\nXF86AudioPrev = workspace 3\nXF86AudioStop = close\nXF86AudioPlay = minimize\n";
        std::fs::write(conf.join("shortcuts.conf"), text).unwrap();
    });
    let mut p = program(&comp);
    let mut l = locked(&comp);
    for key in ["XF86AudioNext", "XF86AudioPrev", "XF86AudioStop", "XF86AudioPlay"] {
        comp.must(&format!("key {key}"));
        assert_eq!(comp.focus(), "lock\tHEADLESS-1", "{key}");
    }
    assert_eq!(comp.must("switcher"), [""; 0], "no window switcher behind the lock");
    comp.must("type a");
    l.c.until("the lock screen hears the keys", |s| s.keys.last().is_some_and(|k| k.1 == 30));
    l.unlock(&comp);
    p.c.roundtrip();
    assert_eq!((comp.must("workspace"), p.c.state.wins[0].close_asked), (vec!["1".to_string()], false), "the session as it was");
    assert_eq!(comp.focus(), "window\ttest.held\tHeld");
    // unlocked, the same key opens it
    comp.must("key-down XF86AudioNext");
    assert_eq!(comp.must("switcher").len(), 1);
    comp.must("key-up XF86AudioNext");
}

/// The window switcher, open while Alt is held, and the hint in its place where there is no window, are gone as soon as the
/// session is locked. Alt let go on the lock screen then brings no window forward and leaves the lock screen its keyboard.
#[test]
fn the_window_switcher_and_its_hint_are_gone_behind_the_lock() {
    let _l = limit(60, "the window switcher as the lock begins");
    let comp = Compositor::start(&["--size", "800x600"]);
    comp.must("key alt+Tab");
    assert_eq!(comp.must("hint"), ["No windows open"]);
    let l = locked(&comp);
    assert_eq!(comp.must("hint"), [""; 0]);
    l.unlock(&comp);
    assert_eq!(comp.must("hint"), [""; 0], "nor is it back");

    let p = program(&comp);
    let mut other = comp.connect();
    let w = other.window("test.front", "Front");
    other.draw(&w, (300, 200), BLUE);
    comp.wait(10, "the other window in front", |c| c.focus() == "window\ttest.front\tFront");
    comp.must("key-down alt");
    comp.must("key Tab");
    assert_eq!(comp.must("switcher").len(), 2);
    let l = locked(&comp);
    assert_eq!(comp.must("switcher"), [""; 0]);
    assert_eq!(comp.focus(), "lock\tHEADLESS-1");
    comp.must("key-up alt");
    assert_eq!(comp.focus(), "lock\tHEADLESS-1", "Alt let go chooses no window");
    l.unlock(&comp);
    assert_eq!(comp.focus(), "window\ttest.front\tFront", "the window that was in front");
    drop((p, other));
}

/// A shortcut held down as the lock begins (the magnifier's, which repeats) stops there.
#[test]
fn a_repeating_shortcut_held_as_the_lock_begins_stops() {
    let _l = limit(60, "a held shortcut as the lock begins");
    let dir = std::env::temp_dir().join(format!("ygg-lock-input-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // a stand-in for the magnifier's program: it writes down each call
    std::fs::write(dir.join("text"), format!("#!/bin/sh\necho x >> '{}'\n", dir.join("called").display())).unwrap();
    let ok = std::process::Command::new("install").args(["-m", "755"]).arg(dir.join("text")).arg(dir.join("yggdrasil-zoom")).status();
    assert!(ok.is_ok_and(|s| s.success()));
    let comp = Compositor::start_env(&["--size", "800x600"], &[("PATH", dir.to_str().unwrap())], |_| {});
    let calls = || std::fs::read_to_string(dir.join("called")).unwrap_or_default().len();
    comp.must("key-down super+alt+equal");
    comp.wait(10, "the shortcut repeats", |_| calls() > 6);
    let l = locked(&comp);
    // (those started before the lock end first)
    let quiet = |what: &str| {
        std::thread::sleep(Duration::from_millis(400));
        let (n, start) = (calls(), Instant::now());
        while start.elapsed() < Duration::from_millis(600) {
            assert_eq!(calls(), n, "{what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    quiet("it stops at the lock");
    l.unlock(&comp);
    quiet("and does not go on after it");
    comp.must("key-up super+alt+equal");
    let _ = std::fs::remove_dir_all(&dir);
}
