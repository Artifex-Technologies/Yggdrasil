//! Where a program's menus (xdg_popup) go (src/state.rs `menu_place`, YGG-711): where the program asks, turned over, moved or made
//! smaller where they would leave the room of the screen they hang on. And when they are over (src/menus.rs, YGG-712).
mod common;

use std::os::fd::AsFd;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::*;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::shell::client::xdg_popup::{self, XdgPopup};
use wayland_protocols::xdg::shell::client::xdg_positioner::{Anchor as Edge, ConstraintAdjustment as May, Gravity, XdgPositioner};
use wayland_protocols::xdg::shell::client::xdg_surface::XdgSurface;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity};

/// A place in the parent's coordinates and a size, as the compositor last told the menu.
type Place = (i32, i32, i32, i32);
type Told = Arc<Mutex<Heard>>;

#[derive(Default)]
struct Heard {
    places: Vec<Place>,
    /// It was told that it is over (popup_done), as the how manieth.
    over: Option<usize>,
}

impl Dispatch<XdgPopup, Told> for State {
    fn event(_: &mut Self, _: &XdgPopup, event: xdg_popup::Event, told: &Told, _: &Connection, _: &QueueHandle<Self>) {
        static OVER: AtomicUsize = AtomicUsize::new(0);
        match event {
            xdg_popup::Event::Configure { x, y, width, height } => told.lock().unwrap().places.push((x, y, width, height)),
            xdg_popup::Event::PopupDone => told.lock().unwrap().over = Some(OVER.fetch_add(1, Ordering::Relaxed)),
            _ => {}
        }
    }
}

struct Menu {
    popup: XdgPopup,
    xdg: XdgSurface,
    surface: WlSurface,
    told: Told,
}

impl Menu {
    fn over(&self) -> Option<usize> {
        self.told.lock().unwrap().over
    }

    fn close(self, c: &mut Client) {
        self.popup.destroy();
        self.xdg.destroy();
        self.surface.destroy();
        c.roundtrip();
    }
}

/// Everything a program may allow.
fn all() -> May {
    May::FlipX | May::FlipY | May::SlideX | May::SlideY | May::ResizeX | May::ResizeY
}

/// A right-click menu of `size` that opens down and to the right of the point `at`.
fn asks(c: &Client, at: (i32, i32), size: (i32, i32), may: May) -> XdgPositioner {
    let pos = c.wm_base.create_positioner(&c.qh, ());
    pos.set_size(size.0, size.1);
    pos.set_anchor_rect(at.0, at.1, 1, 1);
    pos.set_anchor(Edge::TopLeft);
    pos.set_gravity(Gravity::BottomRight);
    pos.set_constraint_adjustment(may);
    pos
}

/// A menu opened with `pos`, drawn, and where it was put. `panel`: it belongs to that panel instead of a window or menu.
fn open(c: &mut Client, parent: Option<&XdgSurface>, panel: Option<&LayerSurf>, pos: &XdgPositioner) -> (Menu, Place) {
    open_as(c, parent, panel, pos, false)
}

/// `grab`: it asks to be told when it is over, as toolkits do for menus and not for tooltips.
fn open_as(c: &mut Client, parent: Option<&XdgSurface>, panel: Option<&LayerSurf>, pos: &XdgPositioner, grab: bool) -> (Menu, Place) {
    let index = c.state.wins.len();
    c.state.wins.push(Win::default());
    let surface = c.compositor.create_surface(&c.qh, ());
    let xdg = c.wm_base.get_xdg_surface(&surface, &c.qh, index);
    let told = Told::default();
    let popup = xdg.get_popup(parent, pos, &c.qh, told.clone());
    if let Some(l) = panel {
        l.layer.get_popup(&popup);
    }
    if grab {
        popup.grab(&c.seat, c.state.button_serial);
    }
    surface.commit();
    c.until("the menu's configure", |s| s.wins[index].configured);
    let place = *told.lock().unwrap().places.last().expect("the menu's place");
    let buf = c.buffer(place.2, place.3, 0xffff00ff);
    surface.attach(Some(&buf), 0, 0);
    surface.damage_buffer(0, 0, place.2, place.3);
    surface.commit();
    c.roundtrip();
    (Menu { popup, xdg, surface, told }, place)
}

const MENU: (i32, i32) = (200, 150);
const MAGENTA: (u8, u8, u8) = (255, 0, 255);

/// A screen of 1600 x 900 with a bar of 32 above and a dock of 60 below, and a window at 900,300 of 640 x 480.
fn start() -> (Compositor, Client, Window, LayerSurf) {
    let comp = Compositor::start(&["--size", "1600x900"]);
    let mut c = comp.connect();
    let across = Anchor::Left | Anchor::Right;
    let bar = c.layer_with(0, Layer::Top, "test-bar", Anchor::Top | across, (0, 32), 32, KeyboardInteractivity::None);
    c.draw_layer(&bar, 0xffff0000);
    let dock = c.layer_with(0, Layer::Top, "test-dock", Anchor::Bottom | across, (0, 60), 60, KeyboardInteractivity::None);
    c.draw_layer(&dock, 0xff00ff00);
    let w = c.window("test.app", "Menus");
    c.draw(&w, (640, 480), 0xff0000ff);
    comp.wait(5, "the window is listed", |c| c.window("test.app").is_some());
    place(&comp, (900, 300, 640, 480));
    (comp, c, w, bar)
}

fn place(comp: &Compositor, r: Place) {
    let list = comp.must("clients");
    let id = list.iter().find(|l| l.contains("test.app")).and_then(|l| l.split('\t').next()).expect("the window's number");
    comp.must(&format!("place {id} {} {} {} {}", r.0, r.1, r.2, r.3));
    comp.wait(5, "the window at its place", |c| c.window("test.app").is_some_and(|w| w.rect() == r));
}

#[test]
fn a_menu_stays_in_the_room_the_bar_and_the_dock_leave() {
    let _l = limit(60, "menus at the edges");
    let (comp, mut c, w, _bar) = start();
    let mut at = |what: &str, at: (i32, i32), size: (i32, i32), may: May, want: Place| {
        let pos = asks(&c, at, size, may);
        let (m, got) = open(&mut c, Some(&w.xdg), None, &pos);
        assert_eq!(got, want, "{what}");
        // and it is drawn there: a point just inside its first and its last corner
        comp.wait(5, what, |c| {
            let pic = c.screenshot("HEADLESS-1");
            let seen = |x: i32, y: i32| !(0..1600).contains(&x) || !(0..900).contains(&y) || pic.at(x as usize, y as usize) == MAGENTA;
            seen(900 + got.0 + 2, 300 + got.1 + 2) && seen(900 + got.0 + got.2 - 3, 300 + got.1 + got.3 - 3)
        });
        m.close(&mut c);
    };
    at("room enough: where it was asked for", (100, 100), MENU, all(), (100, 100, 200, 150));
    at("at the right edge: to the left of the pointer", (600, 100), MENU, all(), (401, 100, 200, 150));
    at("above the dock: over the pointer", (100, 450), MENU, all(), (100, 301, 200, 150));
    at("in the corner: both", (600, 450), MENU, all(), (401, 301, 200, 150));
    at("a program that lets it only be moved", (600, 100), MENU, May::SlideX, (500, 100, 200, 150));
    at("a program that allows nothing", (600, 100), MENU, May::empty(), (600, 100, 200, 150));
    at("taller than the room: all of the room", (100, 100), (200, 900), all(), (100, -268, 200, 808));
}

#[test]
fn a_menu_of_a_menu_a_moved_menu_and_a_panels_menu_stay_on_the_screen() {
    let _l = limit(60, "menus of menus");
    let (_comp, mut c, w, bar) = start();
    let pos = asks(&c, (600, 100), MENU, all());
    let (first, _) = open(&mut c, Some(&w.xdg), None, &pos);
    // a menu beside the first one's row: there is room only on its left
    let pos = c.wm_base.create_positioner(&c.qh, ());
    pos.set_size(MENU.0, MENU.1);
    pos.set_anchor_rect(0, 10, 200, 20);
    pos.set_anchor(Edge::TopRight);
    pos.set_gravity(Gravity::BottomRight);
    pos.set_constraint_adjustment(all());
    let (second, got) = open(&mut c, Some(&first.xdg), None, &pos);
    assert_eq!(got, (-200, 10, 200, 150), "beside its parent, on the left");
    second.close(&mut c);
    // the program puts the open menu elsewhere
    if first.popup.version() >= 3 {
        let pos = asks(&c, (600, 450), MENU, all());
        first.popup.reposition(&pos, 7);
        c.until("the menu's new place", |_| first.told.lock().unwrap().places.last() == Some(&(401, 301, 200, 150)));
    } else {
        panic!("xdg_wm_base is older than 3");
    }
    first.close(&mut c);
    // a panel's menu at the end of the bar
    let pos = c.wm_base.create_positioner(&c.qh, ());
    pos.set_size(MENU.0, MENU.1);
    pos.set_anchor_rect(1580, 0, 20, 32);
    pos.set_anchor(Edge::BottomLeft);
    pos.set_gravity(Gravity::BottomRight);
    pos.set_constraint_adjustment(all());
    let (menu, got) = open(&mut c, None, Some(&bar), &pos);
    assert_eq!(got, (1400, 32, 200, 150), "it ends where the bar ends");
    menu.close(&mut c);
}

#[test]
fn a_menu_belongs_to_the_screen_it_hangs_on_and_a_full_screen_window_has_all_of_it() {
    let _l = limit(60, "menus and screens");
    let (comp, mut c, w, _bar) = start();
    comp.must("virtual-output add HEADLESS-2 1600x900");
    // half of the window on each screen
    place(&comp, (1300, 300, 640, 480));
    for (what, x, want) in [("on the first screen it turns", 250, 51), ("on the second it has room", 340, 340)] {
        let pos = asks(&c, (x, 100), MENU, all());
        let (m, got) = open(&mut c, Some(&w.xdg), None, &pos);
        assert_eq!(got, (want, 100, 200, 150), "{what}");
        m.close(&mut c);
    }
    place(&comp, (900, 300, 640, 480));
    w.toplevel.set_fullscreen(None);
    c.until("full screen", |s| s.wins[w.index].size == (1600, 900));
    c.draw(&w, (1600, 900), 0xff0000ff);
    comp.wait(5, "the window over the whole screen", |c| c.window("test.app").is_some_and(|w| w.rect() == (0, 0, 1600, 900)));
    for (what, y, want) in [("over the dock's place", 740, 740), ("at the lower edge it turns", 800, 651)] {
        let pos = asks(&c, (100, y), MENU, all());
        let (m, got) = open(&mut c, Some(&w.xdg), None, &pos);
        assert_eq!(got, (100, want, 200, 150), "{what}");
        m.close(&mut c);
    }
}

delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ZwpVirtualKeyboardV1);

/// A menu of the window with one of its own, and a tooltip.
fn menus(c: &mut Client, w: &Window) -> [Menu; 3] {
    let pos = asks(c, (100, 100), MENU, all());
    let (menu, _) = open_as(c, Some(&w.xdg), None, &pos, true);
    let (sub, _) = open_as(c, Some(&menu.xdg), None, &pos, true);
    let (tip, _) = open(c, Some(&w.xdg), None, &pos);
    [menu, sub, tip]
}

/// `what` was done: the menus are told that they are over, the last one first, and the tooltip nothing.
fn are_over(c: &mut Client, what: &str, menus: [Menu; 3]) {
    let [menu, sub, tip] = menus;
    c.until(what, |_| menu.over().is_some());
    assert!(sub.over().unwrap() < menu.over().unwrap() && tip.over().is_none(), "{what}: {:?} {:?}", sub.over(), menu.over());
    for m in [tip, sub, menu] {
        m.close(c);
    }
}

#[test]
fn a_press_elsewhere_ends_a_menu() {
    let _l = limit(60, "presses beside a menu");
    let (comp, mut c, w, _bar) = start();
    let mut b = comp.connect();
    let bw = b.window("test.other", "Other");
    b.draw(&bw, (300, 300), 0xff00ffff);
    comp.wait(5, "the other window is listed", |c| c.window("test.other").is_some());
    let id = comp.must("clients").iter().find(|l| l.contains("test.other")).and_then(|l| l.split('\t').next()).unwrap().to_string();
    comp.must(&format!("place {id} 100 300 300 300"));
    let (_k, _p) = c.input();
    let (_bk, _bp) = b.input();
    let panel = b.layer_with(0, Layer::Top, "panel", Anchor::Top, (200, 100), 0, KeyboardInteractivity::None);
    b.draw_layer(&panel, 0xffffff00);
    let press = |at: &str| {
        comp.must(&format!("pointer {at}"));
        comp.must("click");
    };
    press("950 750");
    c.until("the keyboard", |s| s.kb_focus == Some(w.surface.id()));

    let m = menus(&mut c, &w);
    press("950 750");
    press("1010 410");
    c.roundtrip();
    assert!(m[0].over().is_none(), "presses in the menu and in its own window are for the program");
    press("200 400");
    are_over(&mut c, "a press on another program's window", m);
    b.until("it still does what it does there", |s| s.kb_focus == Some(bw.surface.id()) && s.button_serial > 0);

    for (what, at) in [("on the desktop", "500 200"), ("on a panel", "700 100")] {
        press("950 750");
        let m = menus(&mut c, &w);
        press(at);
        are_over(&mut c, what, m);
    }
    press("950 750");
    let m = menus(&mut c, &w);
    comp.must("touch-down 1 500 200");
    comp.must("touch-up 1");
    are_over(&mut c, "a finger on the desktop", m);
}

#[test]
fn a_menu_is_over_when_the_keyboard_goes_elsewhere() {
    let _l = limit(60, "the keyboard and a menu");
    let (comp, mut c, w, bar) = start();
    let (_k, _p) = c.input();
    c.until("the keyboard", |s| s.kb_focus == Some(w.surface.id()));
    let m = menus(&mut c, &w);
    comp.must("workspace 2");
    are_over(&mut c, "another desktop", m);
    comp.must("workspace 1");
    c.until("the keyboard", |s| s.kb_focus == Some(w.surface.id()));

    let m = menus(&mut c, &w);
    let mut b = comp.connect();
    let bw = b.window("test.other", "Other");
    b.draw(&bw, (300, 300), 0xff00ffff);
    are_over(&mut c, "a new window", m);

    // a menu of a panel that never had the keyboard, and one of another program after it
    let pos = asks(&c, (100, 0), MENU, all());
    let (of_bar, _) = open_as(&mut c, None, Some(&bar), &pos, true);
    let pos = asks(&b, (10, 10), MENU, all());
    let (of_other, _) = open_as(&mut b, Some(&bw.xdg), None, &pos, true);
    c.until("only one program has menus open", |_| of_bar.over().is_some());
    let _locker = Locker::ask(&comp);
    b.until("the lock ends it", |_| of_other.over().is_some());
    let pos = asks(&b, (50, 10), MENU, all());
    let (under, _) = open_as(&mut b, Some(&bw.xdg), None, &pos, true);
    b.until("none opens under the lock", |_| under.over().is_some());
}

#[test]
fn the_on_screen_keyboard_types_into_a_menu() {
    let _l = limit(60, "a menu with a field");
    let (comp, mut c, w, _bar) = start();
    let (_k, _p) = c.input();
    c.until("the keyboard and its keymap", |s| s.kb_focus == Some(w.surface.id()) && !s.keymap_text.is_empty());
    let mut osk = comp.connect();
    let keys = osk.layer_with(0, Layer::Top, "keys", Anchor::Top | Anchor::Left, (300, 200), 0, KeyboardInteractivity::None);
    osk.draw_layer(&keys, 0xffffff00);
    let mgr: ZwpVirtualKeyboardManagerV1 = osk.globals.bind(&osk.qh, 1..=1, ()).expect("zwp_virtual_keyboard_manager_v1");
    let vk = mgr.create_virtual_keyboard(&osk.seat, &osk.qh, ());
    let map = osk.dir.join("keymap");
    std::fs::write(&map, format!("{}\0", c.state.keymap_text)).unwrap();
    vk.keymap(1, std::fs::File::open(&map).unwrap().as_fd(), c.state.keymap_text.len() as u32 + 1);
    osk.roundtrip();

    let m = menus(&mut c, &w);
    comp.must("touch-down 1 100 150");
    comp.must("touch-up 1");
    c.roundtrip();
    assert!(m[0].over().is_none());
    // once it types no more it is a panel like any other
    vk.destroy();
    osk.roundtrip();
    comp.must("touch-down 1 100 150");
    are_over(&mut c, "a finger on a panel", m);
}
