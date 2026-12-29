//! Several fingers on a touchpad (src/gestures.rs, YGG-644), made up on the headless backend: three up and down are the start
//! menu's, every other gesture goes to the program under the pointer.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use common::*;

const BLUE: u32 = 0xff0000ff;

/// The panel's own connection to the control socket, past the line it begins with.
fn panel(comp: &Compositor) -> BufReader<UnixStream> {
    let mut s = UnixStream::connect(&comp.ctl).unwrap();
    s.write_all(b"watch panel\n").unwrap();
    s.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
    let mut r = BufReader::new(s);
    assert_eq!(heard(&mut r), ["desktops"]);
    r
}

/// What came until nothing more does.
fn heard(r: &mut BufReader<UnixStream>) -> Vec<String> {
    let mut all = vec![];
    let mut line = String::new();
    while r.read_line(&mut line).is_ok_and(|n| n > 0) {
        all.push(std::mem::take(&mut line).trim_end().to_string());
    }
    all
}

#[test]
fn three_fingers_are_the_start_menus_and_the_rest_the_programs() {
    let _l = limit(90, "gestures");
    let comp = Compositor::start(&["--size", "800x600"]);
    let mut c = comp.connect();
    let (_k, p) = c.input();
    let _asked = c.gestures(&p);
    let w = c.window("test.app", "App");
    c.draw(&w, (400, 300), BLUE);
    comp.must("pointer 400 300");
    c.until("the pointer on the window", |s| s.pointer_on.is_some());
    let told = |c: &mut Client, command: &str| {
        comp.must(command);
        c.roundtrip();
        std::mem::take(&mut c.state.gestures).join(" ")
    };
    // nobody listens for the menu: all of it is the program's
    assert_eq!(told(&mut c, "swipe 3 0 -200"), "swipe-begin 3 swipe 0,-200 swipe-end");
    let mut desk = panel(&comp);
    assert_eq!(told(&mut c, "swipe 3 10 -200"), "");
    assert_eq!(heard(&mut desk), ["start-open"]);
    assert_eq!(told(&mut c, "swipe 3 -10 200"), "");
    assert_eq!(heard(&mut desk), ["start-close"]);
    assert_eq!(told(&mut c, "swipe 3 200 10") + &told(&mut c, "swipe 3 0 -40"), "", "sideways, and too short");
    assert_eq!(told(&mut c, "swipe 2 0 -200"), "swipe-begin 2 swipe 0,-200 swipe-end");
    assert_eq!(told(&mut c, "swipe 4 0 -200"), "swipe-begin 4 swipe 0,-200 swipe-end");
    assert_eq!(told(&mut c, "pinch 2 1.5"), "pinch-begin 2 pinch 1.5 pinch-end");
    assert_eq!(told(&mut c, "hold 3"), "hold-begin 3 hold-end");
    assert_eq!(heard(&mut desk), [] as [String; 0]);

    // locked: no menu, and nothing for the program behind the lock
    let mut l = Locker::ask(&comp);
    l.until_told();
    assert_eq!(told(&mut c, "swipe 3 0 -200"), "");
    l.unlock(&comp);
    assert_eq!(heard(&mut desk), ["locked", "unlocked"]);

    // the switch off: the program's again
    std::fs::write(comp.dir.join("home/.config/yggdrasil/panel.conf"), "start_swipe = no\nreduce_motion = yes\n").unwrap();
    comp.must("reload");
    comp.must("pointer 401 300");
    c.until("the pointer on the window again", |s| s.pointer_on.is_some());
    assert_eq!(told(&mut c, "swipe 3 0 -200"), "swipe-begin 3 swipe 0,-200 swipe-end");
    assert_eq!(heard(&mut desk), [] as [String; 0]);
}
