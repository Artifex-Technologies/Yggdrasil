//! The windows of Limbo's guests (YGG-746): a program that comes in through the socket Limbo made for a guest gets a frame in the
//! guest's colour and a tag with its name on everything it shows, and cannot get rid of them, reach past them, or be taken for a
//! program of this computer by its title, its pointer or what it drags.
mod common;

use std::os::fd::AsFd;
use std::os::unix::net::UnixListener;

use common::dnd::{start_drag, MAGENTA, MIME, RGB_MAGENTA};
use common::*;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::security_context::v1::client::wp_security_context_manager_v1::WpSecurityContextManagerV1;
use wayland_protocols::wp::security_context::v1::client::wp_security_context_v1::WpSecurityContextV1;
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{Anchor, Gravity, XdgPositioner};

impl Dispatch<XdgPopup, usize> for State {
    fn event(_: &mut Self, _: &XdgPopup, _: xdg_popup::Event, _: &usize, _: &Connection, _: &QueueHandle<Self>) {}
}

struct Plain;

impl Dispatch<WlRegistry, GlobalListContents> for Plain {
    fn event(_: &mut Self, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
macro_rules! says_nothing {
    ($($t:ty),*) => {$(impl Dispatch<$t, ()> for Plain {
        fn event(_: &mut Self, _: &$t, _: <$t as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    })*};
}
says_nothing!(WpSecurityContextManagerV1, WpSecurityContextV1);

/// A program behind a socket made as Limbo makes it for a guest; it lives as long as what comes with it.
fn guest(comp: &Compositor, app_id: &str) -> (Client, std::io::PipeWriter) {
    let path = comp.dir.join(format!("{}.sock", app_id.replace('/', "-")));
    let listener = UnixListener::bind(&path).unwrap();
    let (close_read, close_write) = std::io::pipe().unwrap();
    let conn = Connection::from_socket(std::os::unix::net::UnixStream::connect(&comp.wayland).unwrap()).unwrap();
    let (globals, mut queue) = registry_queue_init::<Plain>(&conn).unwrap();
    let qh = queue.handle();
    let mgr: WpSecurityContextManagerV1 = globals.bind(&qh, 1..=1, ()).unwrap();
    let ctx = mgr.create_listener(listener.as_fd(), close_read.as_fd(), &qh, ());
    ctx.set_sandbox_engine("io.github.artifex_technologies.limbo".into());
    ctx.set_app_id(app_id.into());
    ctx.set_instance_id("1".into());
    ctx.commit();
    queue.roundtrip(&mut Plain).unwrap();
    (Client::connect(&path), close_write)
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

/// How much of the guest's colour is where the tag of a window at `rect` hangs, below the frame.
fn tag(pic: &Picture, (x, y, w, _): (i32, i32, i32, i32), colour: (u8, u8, u8)) -> usize {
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
    let w = c.window("test.guest", "Files");
    c.draw(&w, (500, 300), WHITE);
    comp.wait(10, "both windows", |c| c.window("test.own").is_some() && c.window("test.guest").is_some());
    comp.must(&format!("place {} 40 80 300 200", common::dnd::id_of(&comp, "test.own")));
    comp.must(&format!("place {} 500 100 500 300", common::dnd::id_of(&comp, "test.guest")));
    let r = rect(&comp, "test.guest");
    let pic = shows(&comp, "the guest's frame", |p| framed(p, r, GREEN));
    let had = tag(&pic, r, GREEN);
    assert!(had > 100, "the tag: {had}");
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

    // the tag gives way to the pointer and is there again after it; the press goes to the program
    c.input();
    let on_tag = (r.0 + r.2 / 2, r.1 + 10);
    comp.must(&format!("pointer {} {}", on_tag.0, on_tag.1));
    shows(&comp, "what is under the tag", |p| tag(p, r, GREEN) == 0 && framed(p, r, GREEN));
    comp.must("click");
    c.until("the press", |s| !s.buttons.is_empty());
    comp.must("pointer 5 700");
    shows(&comp, "the tag again", |p| tag(p, r, GREEN) == had);

    // maximized: inside its edges, with the tag
    w.toplevel.set_maximized();
    c.until("its new size", |s| s.wins[w.index].size.0 > 1000);
    c.draw(&w, (0, 0), WHITE);
    comp.wait(5, "maximized", |c| c.window("test.guest").is_some_and(|w| w.has("maximized")));
    let r = rect(&comp, "test.guest");
    shows(&comp, "the frame of the maximized window", |p| framed_inside(p, r, GREEN) && tag(p, r, GREEN) > 100);

    // full screen: the frame stays, the tag goes after its time
    comp.must("clock stop");
    w.toplevel.set_fullscreen(None);
    // (without a panel a maximized window has that size already)
    c.roundtrip();
    c.until("the whole screen", |s| s.wins[w.index].size == (1280, 720));
    c.draw(&w, (0, 0), WHITE);
    comp.wait(5, "full screen", |c| c.window("test.guest").is_some_and(|w| w.has("fullscreen")));
    comp.must("clock +1000");
    let all = (0, 0, 1280, 720);
    shows(&comp, "the frame and the tag in full screen", |p| framed_inside(p, all, GREEN) && tag(p, all, GREEN) > 100);
    comp.must("clock +6000");
    let pic = shows(&comp, "the frame alone", |p| framed_inside(p, all, GREEN) && tag(p, all, GREEN) == 0);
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
    comp.wait(10, "the window", |c| c.window("test.guest").is_some());
    comp.must(&format!("place {} 200 100 400 300", common::dnd::id_of(&comp, "test.guest")));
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
    comp.wait(10, "the window", |c| c.window("test.guest").is_some());
    comp.must(&format!("place {} 200 100 400 300", common::dnd::id_of(&comp, "test.guest")));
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
    comp.wait(10, "the window", |c| c.window("test.guest").is_some());
    comp.must("clock stop");
    w.toplevel.set_fullscreen(None);
    c.roundtrip();
    c.until("the whole screen", |s| s.wins[w.index].size.0 >= 800);
    let (sw, sh) = c.draw(&w, (0, 0), WHITE);
    comp.wait(5, "full screen", |c| c.window("test.guest").is_some_and(|w| w.has("fullscreen")));
    let on = comp.window("test.guest").unwrap().at;
    let all = (0, 0, sw, sh);
    comp.must("clock +1000");
    let shot = |c: &Compositor| c.screenshot(SCREEN);
    assert_eq!(on, (0, 0), "on the first screen");
    comp.wait(5, "the tag", |c| tag(&shot(c), all, GREEN) > 100);
    for _ in 0..3 {
        comp.must("clock +2000");
        comp.screenshot("HEADLESS-2");
    }
    comp.wait(5, "no tag after its time", |c| tag(&shot(c), all, GREEN) == 0 && framed_inside(&shot(c), all, GREEN));
}
