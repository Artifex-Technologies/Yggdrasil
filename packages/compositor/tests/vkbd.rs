//! An on-screen keyboard (wvkbd in tablet mode) types through zwp_virtual_keyboard_v1 (YGG-159): its keys reach the focused
//! window with its own keymap, and a real key afterwards brings the configured keymap back. (Sandboxed clients are not offered
//! the virtual keyboard at all: tests/security.rs.)
mod common;

use std::io::Write;
use std::os::fd::AsFd;
use std::time::Duration;

use common::*;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;

impl Dispatch<ZwpVirtualKeyboardManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpVirtualKeyboardManagerV1,
        _: <ZwpVirtualKeyboardManagerV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<ZwpVirtualKeyboardV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpVirtualKeyboardV1,
        _: <ZwpVirtualKeyboardV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// The kernel codes of A, Tab and the left Alt (linux/input-event-codes.h).
const KEY_A: u32 = 30;
const KEY_TAB: u32 = 15;
const KEY_LEFTALT: u32 = 56;

#[test]
fn an_on_screen_keyboard_types_into_the_focused_window_with_its_own_keymap() {
    let _l = limit(60, "virtual keyboard");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let mut win = comp.connect();
    let w = win.window("test.app", "Typed into");
    win.draw(&w, (400, 300), 0xff202020);
    let (_kb, _ptr) = win.input();
    win.until("the window has the keyboard", |s| s.kb_focus.is_some() && !s.keymap_text.is_empty());
    let configured = win.state.keymap_text.clone();

    // the on-screen keyboard: another client, its keymap a copy of the configured one under a name of its own
    let mut osk = comp.connect();
    let mgr: ZwpVirtualKeyboardManagerV1 = osk.globals.bind(&osk.qh, 1..=1, ()).expect("zwp_virtual_keyboard_manager_v1");
    let seat: &WlSeat = &osk.seat;
    let vk = mgr.create_virtual_keyboard(seat, &osk.qh, ());
    // (xkbcommon writes the name back with "_" for "+")
    let own = configured.replacen("xkb_symbols \"", "xkb_symbols \"onscreen+", 1);
    assert_ne!(own, configured, "the keymap has a symbols section to name");
    let mut file = tempfile_in(&osk.dir);
    file.write_all(own.as_bytes()).unwrap();
    file.write_all(&[0]).unwrap();
    vk.keymap(1, file.as_fd(), own.len() as u32 + 1); // 1: XKB_KEYMAP_FORMAT_TEXT_V1
    osk.roundtrip();
    vk.key(1, KEY_A, 1);
    vk.key(2, KEY_A, 0);
    osk.roundtrip();

    win.until("the virtual key reached the window", |s| s.keys.iter().any(|(_, k)| *k == KEY_A));
    assert_eq!(win.state.keys.last().map(|(f, _)| Some(f.clone())), Some(win.state.kb_focus.clone()), "the focused window");
    assert!(win.state.keymap_text.contains("onscreen"), "the window was given the on-screen keyboard's keymap first");
    assert_eq!(comp.must("leds"), ["num=on caps=off scroll=off"], "its keymap did not turn Num Lock off");
    // its modifiers, with nothing locked (as wtype sends them): Num Lock stays the seat's
    vk.modifiers(0, 0, 0, 0);
    osk.roundtrip();
    assert_eq!(comp.must("leds"), ["num=on caps=off scroll=off"], "its modifiers did not turn Num Lock off");

    // a real key: the configured keymap again
    let keymaps = win.state.keymaps;
    comp.must("key x");
    win.until("the configured keymap is back", |s| s.keymaps > keymaps && !s.keymap_text.contains("onscreen"));
    std::thread::sleep(Duration::from_millis(50));
    win.roundtrip();
    assert!(!win.state.keymap_text.contains("onscreen"));
    assert_eq!(comp.must("leds"), ["num=on caps=off scroll=off"], "nor did the configured keymap's return");
}

/// A program that is killed while its on-screen keyboard holds a key: the key is let go as the keyboard is taken down, before
/// the program's windows are. Alt's release there chose the switcher's card, one of those windows, which was given the keyboard
/// (an event to a program that is going) and ended the compositor.
#[test]
fn a_killed_programs_virtual_key_is_let_go_and_the_session_lives() {
    let _l = limit(60, "a killed program's virtual key");
    let mut comp = Compositor::start(&["--size", "1280x720"]);
    let mut b = comp.connect();
    let w = b.window("test.bystander", "Bystander");
    b.draw(&w, (300, 200), 0xff202020);
    let (_k, _p) = b.input();
    b.until("the keymap", |s| !s.keymap_text.is_empty());

    let mut c = comp.connect();
    let mgr: ZwpVirtualKeyboardManagerV1 = c.globals.bind(&c.qh, 1..=1, ()).expect("zwp_virtual_keyboard_manager_v1");
    let vk = mgr.create_virtual_keyboard(&c.seat, &c.qh, ());
    let mut file = tempfile_in(&c.dir);
    file.write_all(b.state.keymap_text.as_bytes()).unwrap();
    file.write_all(&[0]).unwrap();
    vk.keymap(1, file.as_fd(), b.state.keymap_text.len() as u32 + 1);
    // two windows, then its keyboard: taken down after the virtual one, in this order
    for n in ["test.one", "test.two"] {
        let w = c.window(n, n);
        c.draw(&w, (200, 150), 0xff404040);
    }
    let (_ck, _cp) = c.input();
    vk.key(1, KEY_LEFTALT, 1);
    vk.modifiers(8, 0, 0, 0); // Mod1: Alt
    vk.key(2, KEY_TAB, 1);
    vk.key(3, KEY_TAB, 0);
    c.roundtrip();
    assert_eq!(comp.must("switcher").len(), 3, "Alt+Tab opened the switcher");
    drop(c); // its connection closes, as a killed program's

    comp.wait(5, "its windows gone", |x| x.windows().len() == 1);
    assert!(comp.child.try_wait().unwrap().is_none(), "the compositor lives: {}", comp.log_tail(20));
    assert_eq!(comp.must("switcher"), [""; 0], "Alt is up: the switcher closed");
    assert_eq!(comp.focus(), "window\ttest.bystander\tBystander");
    b.state.keys.clear();
    comp.must("type s");
    b.until("a key reaches the window that is left", |s| s.keys.len() == 2 || s.keys.iter().any(|(_, k)| *k == 31));
}

/// An on-screen keyboard's keys (wvkbd's on a tablet that is locked) go where the real one's do: to the lock screen while the
/// session is locked, never to a window; a key it held as the lock began goes on in no window. A real key after them is of the
/// configured keymap again, for the password.
#[test]
fn a_virtual_keyboard_types_into_the_lock_screen_and_no_window() {
    let _l = limit(60, "a virtual keyboard while locked");
    let comp = Compositor::start(&["--size", "1280x720"]);
    let mut win = comp.connect();
    let (_kb, _ptr) = win.input();
    let w = win.window("test.app", "Typed into");
    win.draw(&w, (400, 300), 0xff202020);
    win.until("the window has the keyboard", |s| s.kb_focus.is_some() && !s.keymap_text.is_empty());
    let mut osk = comp.connect();
    let mgr: ZwpVirtualKeyboardManagerV1 = osk.globals.bind(&osk.qh, 1..=1, ()).expect("zwp_virtual_keyboard_manager_v1");
    let vk = mgr.create_virtual_keyboard(&osk.seat, &osk.qh, ());
    let own = win.state.keymap_text.replacen("xkb_symbols \"", "xkb_symbols \"onscreen+", 1);
    let mut file = tempfile_in(&osk.dir);
    file.write_all(own.as_bytes()).unwrap();
    file.write_all(&[0]).unwrap();
    vk.keymap(1, file.as_fd(), own.len() as u32 + 1);
    vk.key(1, KEY_A, 1);
    osk.roundtrip();
    win.until("its key reached the window", |s| s.keys.len() == 1);

    let mut l = Locker::ask(&comp);
    l.c.input();
    l.until_told();
    win.roundtrip();
    let told = win.state.kb_log.len();
    vk.key(2, KEY_A, 0);
    vk.modifiers(1, 0, 0, 0);
    vk.key(3, KEY_TAB, 1);
    vk.key(4, KEY_TAB, 0);
    vk.modifiers(0, 0, 0, 0);
    osk.roundtrip();
    l.c.until("its key reached the lock screen", |s| s.keys.iter().map(|k| k.1).eq([KEY_TAB]));
    comp.must("type a");
    l.c.until("a real key", |s| s.keys.last().is_some_and(|k| k.1 == KEY_A) && !s.keymap_text.contains("onscreen"));
    win.roundtrip();
    assert_eq!(win.state.kb_log[told..], [], "the window hears nothing of the keyboards");
    l.unlock(&comp);
}

/// A file for the keymap, removed when the test's folder goes.
fn tempfile_in(dir: &std::path::Path) -> std::fs::File {
    let p = dir.join("osk-keymap");
    std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(p).unwrap()
}
