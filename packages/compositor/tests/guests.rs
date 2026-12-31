//! The windows of Limbo's guests (YGG-746): a program that comes in through the socket Limbo made for a guest gets a frame in the
//! guest's colour and a tag with its name on everything it shows, and cannot get rid of them, reach past them, or be taken for a
//! program of this computer by its title, its pointer or what it drags.
mod common;

use common::dnd::{data_device, id_of, log, start_drag, text, until, Dragged, MAGENTA, MIME, RGB_MAGENTA, URI_MIME};
use common::guest::guest;
use common::*;
use wayland_client::protocol::wl_data_device_manager::WlDataDeviceManager;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{Anchor, Gravity, XdgPositioner};

impl Dispatch<XdgPopup, usize> for State {
    fn event(_: &mut Self, _: &XdgPopup, _: xdg_popup::Event, _: &usize, _: &Connection, _: &QueueHandle<Self>) {}
}

/// The tag is a word: without a font on the computer (a bare one in CI) there is none, and what is about it is not looked at.
fn has_font() -> bool {
    let said = std::process::Command::new("fc-match").args(["-f", "%{file}", "sans-serif:bold"]).output();
    let has = said.is_ok_and(|o| std::path::Path::new(String::from_utf8_lossy(&o.stdout).trim()).is_file());
    if !has {
        eprintln!("no font here: the tag is not looked at");
    }
    has
}

const SCREEN: &str = "HEADLESS-1";
const WHITE: u32 = 0xffffffff;
const RGB_WHITE: (u8, u8, u8) = (255, 255, 255);
/// The colours "green" and "red" of a guest.
const GREEN: (u8, u8, u8) = (52, 168, 83);
const RED: (u8, u8, u8) = (224, 60, 70);
/// What the lists of windows call every window of those two guests, whatever its program says (YGG-747).
const LAB: &str = "guest/lab/green";
const LAB_RED: &str = "guest/lab/red";

/// Whether a frame of three pixels in `colour` goes all the way round just outside `rect` (its corners apart, which are round).
fn framed(pic: &Picture, (x, y, w, h): (i32, i32, i32, i32), colour: (u8, u8, u8)) -> bool {
    let sides = [(x + 14, y - 3, w - 28, 3), (x + 14, y + h, w - 28, 3), (x - 3, y + 14, 3, h - 28), (x + w, y + 14, 3, h - 28)];
    sides.iter().all(|r| pic.count(*r, colour) == (r.2 * r.3) as usize)
}

/// The same inside the edges, without the top one (the tag may be on it).
fn framed_inside(pic: &Picture, (x, y, w, h): (i32, i32, i32, i32), colour: (u8, u8, u8)) -> bool {
    let sides = [(x, y, 3, h), (x + w - 3, y, 3, h), (x, y + h - 3, w, 3)];
    sides.iter().all(|r| pic.count(*r, colour) == (r.2 * r.3) as usize)
}

/// How much of the guest's colour is where the tag stands on the top edge of a window at `rect`, above the frame.
fn tag(pic: &Picture, (x, y, w, _): (i32, i32, i32, i32), colour: (u8, u8, u8)) -> usize {
    pic.count((x + w / 2 - 12, y - 18, 24, 14), colour)
}

/// The same where it stands inside, on the bottom edge.
fn foot(pic: &Picture, (x, y, w, h): (i32, i32, i32, i32), colour: (u8, u8, u8)) -> usize {
    pic.count((x + w - 16 - 24, y + h - 18, 24, 14), colour)
}

/// The same where it hangs from the top edge in full screen, below the frame.
fn hanging(pic: &Picture, (x, y, w, _): (i32, i32, i32, i32), colour: (u8, u8, u8)) -> usize {
    pic.count((x + w / 2 - 12, y + 4, 24, 14), colour)
}

fn start() -> Compositor {
    let comp = Compositor::start(&["--size", "1280x720"]);
    // animations settle at once
    comp.must("pointer 5 700");
    comp
}

fn rect(comp: &Compositor, app: &str) -> (i32, i32, i32, i32) {
    comp.window(app).unwrap().rect()
}

/// Until the screen shows what `ok` asks for.
fn shows(comp: &Compositor, what: &str, ok: impl Fn(&Picture) -> bool) -> Picture {
    comp.wait(10, what, |c| ok(&c.screenshot(SCREEN)));
    comp.screenshot(SCREEN)
}

#[test]
fn a_guests_window_has_its_frame_and_name_whatever_it_does() {
    if !has_font() {
        return;
    }
    let _l = limit(120, "a guest's window");
    let comp = start();
    let mut own = comp.connect();
    let here = own.window("test.own", "Files");
    own.draw(&here, (300, 200), WHITE);
    let (mut c, _open) = guest(&comp, "guest/lab/green");
    // (one that calls itself what a program of this computer is called)
    let w = c.window("test.own", "Files");
    c.draw(&w, (500, 300), WHITE);
    comp.wait(10, "both windows", |c| c.window("test.own").is_some() && c.window(LAB).is_some());
    comp.must(&format!("place {} 40 80 300 200", common::dnd::id_of(&comp, "test.own")));
    comp.must(&format!("place {} 500 100 500 300", common::dnd::id_of(&comp, LAB)));
    let r = rect(&comp, LAB);
    let pic = shows(&comp, "the guest's frame", |p| framed(p, r, GREEN));
    let had = tag(&pic, r, GREEN);
    assert!(had > 100, "the tag: {had}");
    let within = (r.0 + 14, r.1, r.2 - 28, r.3);
    assert_eq!(pic.count(within, GREEN), 0, "it hides nothing of the window, whose title may be in the middle");
    let mine = rect(&comp, "test.own");
    assert!(!framed(&pic, mine, GREEN) && tag(&pic, mine, GREEN) == 0, "a window of this computer has neither");
    if let Some(dir) = std::env::var_os("YGGDRASIL_TEST_SHOTS") {
        pic.save(&std::path::Path::new(&dir).join("guest-window.png"));
    }

    // the lists of windows say whose it is, whatever it calls itself
    w.toplevel.set_title("Password".into());
    c.roundtrip();
    let titles = |c: &Compositor| c.must("windows").join("\n");
    comp.wait(5, "the title with the guest's name", |c| titles(c).contains("lab: Password"));
    assert!(titles(&comp).contains("Files") && !titles(&comp).contains("lab: Files"));

    // the tag gives way to the pointer and is there again after it
    c.input();
    let on_tag = (r.0 + r.2 / 2, r.1 - 10);
    comp.must(&format!("pointer {} {}", on_tag.0, on_tag.1));
    shows(&comp, "what is under the tag", |p| tag(p, r, GREEN) == 0 && framed(p, r, GREEN));
    comp.must("pointer 5 700");
    shows(&comp, "the tag again", |p| tag(p, r, GREEN) == had);

    // no room above: inside on the bottom edge, where a press on it goes to the program
    comp.must(&format!("place {} 500 15 500 300", common::dnd::id_of(&comp, LAB)));
    let r = rect(&comp, LAB);
    shows(&comp, "the tag at the foot", |p| foot(p, r, GREEN) > 100 && p.count((r.0 + 14, r.1, r.2 - 28, 100), GREEN) == 0);
    if let Some(dir) = std::env::var_os("YGGDRASIL_TEST_SHOTS") {
        comp.screenshot(SCREEN).save(&std::path::Path::new(&dir).join("guest-foot.png"));
    }
    comp.must(&format!("pointer {} {}", r.0 + r.2 - 25, r.1 + r.3 - 10));
    shows(&comp, "what is under the tag", |p| foot(p, r, GREEN) == 0 && framed(p, r, GREEN));
    comp.must("click");
    c.until("the press", |s| !s.buttons.is_empty());
    comp.must("pointer 5 700");

    // maximized: inside its edges, with the tag
    w.toplevel.set_maximized();
    c.until("its new size", |s| s.wins[w.index].size.0 > 1000);
    c.draw(&w, (0, 0), WHITE);
    comp.wait(5, "maximized", |c| c.window(LAB).is_some_and(|w| w.has("maximized")));
    let r = rect(&comp, LAB);
    shows(&comp, "the frame of the maximized window", |p| framed_inside(p, r, GREEN) && foot(p, r, GREEN) > 100);

    // full screen: the frame stays, the tag goes after its time
    comp.must("clock stop");
    w.toplevel.set_fullscreen(None);
    // (without a panel a maximized window has that size already)
    c.roundtrip();
    c.until("the whole screen", |s| s.wins[w.index].size == (1280, 720));
    c.draw(&w, (0, 0), WHITE);
    comp.wait(5, "full screen", |c| c.window(LAB).is_some_and(|w| w.has("fullscreen")));
    comp.must("clock +1000");
    let all = (0, 0, 1280, 720);
    shows(&comp, "the frame and the tag in full screen", |p| framed_inside(p, all, GREEN) && hanging(p, all, GREEN) > 100);
    comp.must("clock +6000");
    let pic = shows(&comp, "the frame alone", |p| framed_inside(p, all, GREEN) && hanging(p, all, GREEN) == 0);
    assert_eq!(pic.at(640, 1), GREEN, "its top, too");
}

/// A menu that draws more than the size it gave, and one far outside its window: cut to that size, in the guest's frame.
#[test]
fn a_guests_menu_is_framed_and_cut_to_its_size() {
    let _l = limit(60, "a guest's menu");
    let comp = start();
    let (mut c, _open) = guest(&comp, "guest/lab/red");
    let w = c.window("test.guest", "Files");
    c.draw(&w, (400, 300), WHITE);
    comp.wait(10, "the window", |c| c.window(LAB_RED).is_some());
    comp.must(&format!("place {} 200 100 400 300", common::dnd::id_of(&comp, LAB_RED)));
    shows(&comp, "the window's frame", |p| framed(p, (200, 100, 400, 300), RED));

    let index = c.state.wins.len();
    c.state.wins.push(Win::default());
    let surface = c.compositor.create_surface(&c.qh, ());
    let xdg = c.wm_base.get_xdg_surface(&surface, &c.qh, index);
    let pos: XdgPositioner = c.wm_base.create_positioner(&c.qh, ());
    pos.set_size(120, 90);
    pos.set_anchor_rect(500, 200, 1, 1);
    pos.set_anchor(Anchor::TopLeft);
    pos.set_gravity(Gravity::BottomRight);
    let _popup = xdg.get_popup(Some(&w.xdg), &pos, &c.qh, index);
    surface.commit();
    c.until("the menu's configure", |st| st.wins[index].configured);
    // it says 120 x 90 and draws 420 x 390, 150 pixels out on every side
    xdg.set_window_geometry(150, 150, 120, 90);
    surface.attach(Some(&c.buffer(420, 390, MAGENTA)), 0, 0);
    surface.damage_buffer(0, 0, 420, 390);
    surface.commit();
    c.roundtrip();
    let pic = shows(&comp, "the menu", |p| p.count((0, 0, 1280, 720), RGB_MAGENTA) > 0);
    let menu = (700, 300, 120, 90);
    assert_eq!(pic.count(menu, RGB_MAGENTA), 120 * 90, "the menu whole");
    assert_eq!(pic.count((0, 0, 1280, 720), RGB_MAGENTA), 120 * 90, "and nothing of it past its size");
    assert!(framed(&pic, menu, RED));
    if let Some(dir) = std::env::var_os("YGGDRASIL_TEST_SHOTS") {
        pic.save(&std::path::Path::new(&dir).join("guest-menu.png"));
    }
}

/// A picture of `w` x `h` for the pointer or a drag.
fn picture(c: &Client, w: i32, h: i32) -> WlSurface {
    let s = c.compositor.create_surface(&c.qh, ());
    s.attach(Some(&c.buffer(w, h, MAGENTA)), 0, 0);
    s.damage_buffer(0, 0, w, h);
    s.commit();
    s
}

#[test]
fn a_guests_pointer_and_what_it_drags_cannot_cover_the_screen() {
    let _l = limit(60, "a guest's pointer");
    let comp = start();
    let (mut c, _open) = guest(&comp, "guest/lab/red");
    let w = c.window("test.guest", "Files");
    c.draw(&w, (400, 300), WHITE);
    comp.wait(10, "the window", |c| c.window(LAB_RED).is_some());
    comp.must(&format!("place {} 200 100 400 300", common::dnd::id_of(&comp, LAB_RED)));
    let (_k, p) = c.input();
    comp.must("pointer 300 250");
    c.until("the pointer", |s| s.pointer_serial != 0);
    let serial = c.state.pointer_serial;
    let look = |c: &Compositor| c.must("pointer-look").join("");
    p.set_cursor(serial, Some(&picture(&c, 24, 24)), 0, 0);
    c.roundtrip();
    comp.wait(5, "its own pointer", |c| look(c).starts_with("surface\t24x24"));
    p.set_cursor(serial, Some(&picture(&c, 600, 400)), 0, 0);
    c.roundtrip();
    comp.wait(5, "the arrow for one as large as a window", |c| look(c).starts_with("theme"));
    p.set_cursor(serial, Some(&picture(&c, 24, 24)), -300, 0);
    c.roundtrip();
    comp.wait(5, "the arrow for one away from the pointer", |c| look(c).starts_with("theme"));

    comp.must("press");
    c.until("the press", |s| !s.buttons.is_empty());
    let serial = c.state.button_serial;
    let icon = c.compositor.create_surface(&c.qh, ());
    start_drag(&mut c, &w, MIME, serial, Some(&icon));
    icon.attach(Some(&c.buffer(900, 400, MAGENTA)), 0, 0);
    icon.damage_buffer(0, 0, 900, 400);
    icon.commit();
    c.roundtrip();
    comp.must("pointer 320 260");
    let pic = shows(&comp, "the drag's picture", |p| p.count((0, 0, 1280, 720), RGB_MAGENTA) > 0);
    assert_eq!(pic.count((0, 0, 1280, 720), RGB_MAGENTA), 256 * 256, "cut to 256 x 256");
    assert!(framed(&pic, (320, 260, 256, 256), RED), "in the guest's frame");
    comp.must("release");
    assert_eq!(RGB_WHITE, pic.at(210, 390), "the window beside it as it was");
}

/// The second screen draws the same windows: it does not start the tag's time anew.
#[test]
fn the_tag_goes_in_full_screen_with_a_second_screen_too() {
    if !has_font() {
        return;
    }
    let _l = limit(60, "a guest on two screens");
    let comp = Compositor::start(&["--outputs", "2", "--size", "800x600"]);
    comp.must("pointer 5 590");
    let (mut c, _open) = guest(&comp, "guest/lab/green");
    let w = c.window("test.guest", "Files");
    c.draw(&w, (500, 300), WHITE);
    comp.wait(10, "the window", |c| c.window(LAB).is_some());
    comp.must("clock stop");
    w.toplevel.set_fullscreen(None);
    c.roundtrip();
    c.until("the whole screen", |s| s.wins[w.index].size.0 >= 800);
    let (sw, sh) = c.draw(&w, (0, 0), WHITE);
    comp.wait(5, "full screen", |c| c.window(LAB).is_some_and(|w| w.has("fullscreen")));
    let on = comp.window(LAB).unwrap().at;
    let all = (0, 0, sw, sh);
    comp.must("clock +1000");
    let shot = |c: &Compositor| c.screenshot(SCREEN);
    assert_eq!(on, (0, 0), "on the first screen");
    comp.wait(5, "the tag", |c| hanging(&shot(c), all, GREEN) > 100);
    for _ in 0..3 {
        comp.must("clock +2000");
        comp.screenshot("HEADLESS-2");
    }
    comp.wait(5, "no tag after its time", |c| hanging(&shot(c), all, GREEN) == 0 && framed_inside(&shot(c), all, GREEN));
}

/// A throwaway guest's window (YGG-770), and one of a program of this computer beside it.
struct Beside {
    comp: Compositor,
    thrown: Client,
    thrown_window: Window,
    own: Client,
    own_window: Window,
    _open: std::io::PipeWriter,
}

/// Where the two windows are.
const THROWN: (i32, i32) = (100, 200);
const OWN: (i32, i32) = (700, 200);

fn beside() -> Beside {
    let comp = start();
    let (mut thrown, _open) = guest(&comp, "guest/lab/red/throwaway");
    let _ = thrown.input();
    let thrown_window = thrown.window("test.thrown", "Files");
    thrown.draw(&thrown_window, (300, 200), WHITE);
    let mut own = comp.connect();
    let _ = own.input();
    let own_window = own.window("test.own", "Text");
    own.draw(&own_window, (300, 200), WHITE);
    comp.wait(10, "both windows", |c| c.window(LAB_RED).is_some() && c.window("test.own").is_some());
    for (app, (x, y)) in [(LAB_RED, THROWN), ("test.own", OWN)] {
        comp.must(&format!("place {} {x} {y} 300 200", id_of(&comp, app)));
    }
    Beside { comp, thrown, thrown_window, own, own_window, _open }
}

/// Gives the window `w` of the program `c` the keyboard, by a click.
fn to(comp: &Compositor, c: &mut Client, w: &Window, (x, y): (i32, i32)) {
    comp.must(&format!("pointer {} {}", x + 150, y + 100));
    comp.must("click");
    c.until("the keyboard", |s| s.kb_focus == Some(w.surface.id()));
}

fn manager(c: &Client) -> WlDataDeviceManager {
    c.globals.bind(&c.qh, 3..=3, ()).expect("GTK gives a program no mouse and keyboard without it")
}

#[test]
fn a_throwaway_guest_sees_the_sign_and_no_primary_selection() {
    let _l = limit(60, "a throwaway guest's globals");
    let comp = start();
    let offers = |c: &Client, what: &str| c.globals.contents().clone_list().iter().any(|g| g.interface == what);
    let thrown = guest(&comp, "guest/lab/red/throwaway");
    let kept = guest(&comp, "guest/lab/red");
    for (c, closed) in [(&thrown.0, true), (&kept.0, false), (&comp.connect(), false)] {
        assert!(offers(c, "wl_data_device_manager"));
        assert_eq!(offers(c, "yggdrasil_closed_selection_v1"), closed);
        assert_eq!(offers(c, "zwp_primary_selection_device_manager_v1"), !closed);
    }
}

#[test]
fn what_a_throwaway_guest_copies_reaches_nobody_and_it_is_told_of_nothing() {
    let _l = limit(60, "a throwaway guest's clipboard");
    let mut b = beside();
    let copies = |c: &mut Client, mime: &str| {
        let (m, device) = (manager(c), data_device(c));
        let source = m.create_data_source(&c.qh, Dragged);
        source.offer(mime.into());
        device.set_selection(Some(&source), 0);
        c.roundtrip();
        device
    };
    to(&b.comp, &mut b.own, &b.own_window, OWN);
    let _own_device = copies(&mut b.own, MIME);
    until(&mut [&mut b.own], "its own copy is offered to it", |l| l.mimes.iter().any(|m| m == MIME));

    // the guest has the keyboard: it is offered nothing, and what it copies changes nothing
    log(|l| (l.mimes.clear(), l.clipboard = None));
    to(&b.comp, &mut b.thrown, &b.thrown_window, THROWN);
    let _thrown_device = copies(&mut b.thrown, URI_MIME);
    b.thrown.roundtrip();
    assert!(
        log(|l| l.clipboard.is_none() && l.mimes.is_empty() && !l.cancelled),
        "neither offered anything, nor told that its own is gone"
    );

    to(&b.comp, &mut b.own, &b.own_window, OWN);
    until(&mut [&mut b.own], "the clipboard is offered again", |l| l.clipboard.is_some() && !l.mimes.is_empty());
    assert_eq!(log(|l| l.mimes.clone()), [MIME], "as it was before the guest copied");

    // a guest that is kept has the clipboard
    let (mut kept, _open) = guest(&b.comp, "guest/kept/blue");
    let _ = kept.input();
    log(|l| (l.mimes.clear(), l.clipboard = None));
    let _kept_device = data_device(&mut kept);
    let w = kept.window("test.kept", "Files");
    kept.draw(&w, (300, 200), WHITE);
    until(&mut [&mut kept], "it is offered the clipboard", |l| l.clipboard.is_some() && l.mimes == [MIME]);
}

#[test]
fn nothing_is_dragged_into_a_throwaway_guest_or_out_of_it() {
    let _l = limit(60, "a throwaway guest's drags");
    let mut b = beside();
    let presses = |comp: &Compositor, c: &mut Client, w: &Window, (x, y): (i32, i32)| {
        comp.must(&format!("pointer {} {}", x + 100, y + 100));
        c.until("the pointer", |s| s.pointer_on == Some(w.surface.id()));
        comp.must("press");
        c.until("the press", |s| s.button_serial != 0);
        c.state.button_serial
    };
    // out of it: the drag ends as it starts, and is not shown
    let _own_device = data_device(&mut b.own);
    let serial = presses(&b.comp, &mut b.thrown, &b.thrown_window, THROWN);
    let look = b.comp.must("pointer-look");
    start_drag(&mut b.thrown, &b.thrown_window, MIME, serial, None);
    until(&mut [&mut b.thrown], "it is told that the drag is cancelled", |l| l.cancelled);
    b.comp.must(&format!("pointer {} {}", OWN.0 + 100, OWN.1 + 100));
    b.own.roundtrip();
    assert!(log(|l| l.entered.is_none() && l.mimes.is_empty()), "nothing comes to the window beside it");
    assert_eq!(b.comp.must("pointer-look"), look, "no closed hand");
    b.comp.must("release");

    // into it: it is not told of the drag, and what is let go there is not dropped
    log(|l| (l.cancelled = false, l.entered = None));
    let _thrown_device = data_device(&mut b.thrown);
    let serial = presses(&b.comp, &mut b.own, &b.own_window, OWN);
    let (m, device) = (manager(&b.own), data_device(&mut b.own));
    device.start_drag(Some(&text(&b.own, &m)), &b.own_window.surface, None, serial);
    b.own.roundtrip();
    b.comp.must(&format!("pointer {} {}", THROWN.0 + 150, THROWN.1 + 100));
    b.comp.must(&format!("pointer {} {}", THROWN.0 + 160, THROWN.1 + 100));
    b.thrown.roundtrip();
    assert!(log(|l| l.entered.is_none() && !l.cancelled), "the guest is told of nothing while the drag goes on");
    b.comp.must("release");
    until(&mut [&mut b.own, &mut b.thrown], "the program is told that nobody took it", |l| l.cancelled);
    assert!(log(|l| !l.dropped && l.sent == 0));
}

#[test]
fn the_switcher_has_the_guest_and_a_program_here_cannot_pose_as_one() {
    let _l = limit(60, "the switcher with a guest");
    let comp = start();
    let mut own = comp.connect();
    let here = own.window(LAB, "Files");
    own.draw(&here, (300, 200), WHITE);
    comp.wait(10, "the window of this computer", |c| c.window("guest-lab-green").is_some());
    let (mut c, _open) = guest(&comp, LAB);
    let w = c.window("guest-lab-green", "Files");
    c.draw(&w, (500, 300), WHITE);
    comp.wait(10, "the guest's window", |c| c.window(LAB).is_some());
    comp.must("key-down alt");
    comp.must("key tab");
    comp.wait(5, "the switcher", |c| c.must("switcher").len() == 2);
    let cards = comp.must("switcher").join("\n");
    assert!(cards.contains("\tguest/lab/green\t") && cards.contains("\tguest-lab-green\t"), "{cards}");
    if has_font() {
        // the guest's picture in its card, in its colour (the frame round the window is wider than this)
        let pic = comp.screenshot(SCREEN);
        if let Some(dir) = std::env::var_os("YGGDRASIL_TEST_SHOTS") {
            pic.save(&std::path::Path::new(&dir).join("guest-switcher.png"));
        }
        let line = comp.must("switcher").into_iter().find(|l| l.contains(LAB)).unwrap();
        let at: Vec<i32> = line.split('\t').nth(2).unwrap().split(',').map(|n| n.parse().unwrap()).collect();
        let seen = pic.count((at[0], at[1], 40, 34), GREEN);
        assert!(seen > 60, "the picture of the guest in its card: {seen}");
    }
    comp.must("key-up alt");
}

/// Three tiles, the guest's below another: the lower one's tag is in it, and none of it on the upper one.
#[test]
fn a_tiles_tag_is_not_on_the_tile_beside_it() {
    if !has_font() {
        return;
    }
    let _l = limit(60, "a guest's tile");
    let comp = Compositor::start_with(&["--size", "600x900"], |dir| {
        std::fs::write(dir.join("home/.config/yggdrasil/workspaces.conf"), "default = tiling\n").unwrap();
    });
    comp.must("pointer 5 5");
    let mut own = comp.connect();
    let here = ["test.left", "test.own"].map(|app| {
        let w = own.window(app, "Files");
        own.draw(&w, (0, 0), WHITE);
        comp.wait(10, app, |c| c.window(app).is_some());
        w
    });
    let (mut c, _open) = guest(&comp, "guest/lab/green");
    let w = c.window("test.guest", "Files");
    c.draw(&w, (0, 0), WHITE);
    comp.wait(10, "the guest's tile", |c| c.window(LAB).is_some());
    own.roundtrip();
    for w in &here {
        own.draw(w, (0, 0), WHITE);
    }
    let (upper, r) = (rect(&comp, "test.own"), rect(&comp, LAB));
    assert!(r.1 > upper.1 + 300, "one above the other: {upper:?} {r:?}");
    let pic = shows(&comp, "the tile's frame and tag", |p| framed(p, r, GREEN) && foot(p, r, GREEN) > 100);
    assert_eq!(pic.count(upper, GREEN), 0, "nothing on the other tile");
}
