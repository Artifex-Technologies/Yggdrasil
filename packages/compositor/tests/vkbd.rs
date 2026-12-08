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

/// The kernel code of A (linux/input-event-codes.h).
const KEY_A: u32 = 30;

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

/// A file for the keymap, removed when the test's folder goes.
fn tempfile_in(dir: &std::path::Path) -> std::fs::File {
    let p = dir.join("osk-keymap");
    std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(p).unwrap()
}
