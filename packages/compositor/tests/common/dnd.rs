//! Drag and drop as the test's own programs do it (tests/dnd.rs with the mouse and a finger, tests/tablet.rs with the pen): what
//! the dragging and the receiving Wayland program were told, a drag's icon on the screen, and X11 programs that speak XDND.

use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use super::*;
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_data_source::{self, WlDataSource};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SelectionNotifyEvent,
    SelectionRequestEvent, Window as XWindow, WindowClass, SELECTION_NOTIFY_EVENT,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

pub const MIME: &str = "text/plain;charset=utf-8";
pub const WORDS: &[u8] = b"dropped from one program into another";
/// A file, as a file manager drags one: its URI (text/uri-list: one per line, each line ending in CR LF).
pub const URI_MIME: &str = "text/uri-list";
pub const URI: &[u8] = b"file:///tmp/dropped%20file.txt\r\n";

/// What the receiving and the dragging program were told (each test runs on a thread of its own, with a log of its own).
#[derive(Default)]
pub struct Log {
    /// the receiver: the offer it was given when the drag came in, with its serial, and the types it offers
    pub entered: Option<(u32, WlDataOffer)>,
    pub mimes: Vec<String>,
    pub dropped: bool,
    /// the receiver: told the drag left it (wl_data_device.leave)
    pub left: bool,
    /// the receiver: the clipboard it was offered
    pub clipboard: Option<WlDataOffer>,
    /// the dragging program: the action the receiver chose, data asked for, the drop finished
    pub action: Option<DndAction>,
    pub sent: usize,
    pub finished: bool,
    pub cancelled: bool,
    /// the dragging program: the file it drags, when not the one of `URI`
    pub file: Option<String>,
    /// the dragging (or copying) program is a slow one (`hold`): asked for its data, it keeps the pipe for later (`held`)
    pub hold: bool,
    pub held: Option<OwnedFd>,
    /// a program's looks at the serial counter (`look`), the serial of the last finger down it was told of, and whether it was
    /// told a finger lifted
    pub looks: Vec<u32>,
    pub touched: Option<u32>,
    pub lifted: bool,
}

thread_local! {
    static LOG: RefCell<Log> = RefCell::default();
}

pub fn log<T>(f: impl FnOnce(&mut Log) -> T) -> T {
    LOG.with(|l| f(&mut l.borrow_mut()))
}

/// Our own user data types, so these handlers sit beside the harness's ignoring ones.
pub struct Receiver;
pub struct Offered;
pub struct Dragged;

impl Dispatch<WlDataDevice, Receiver> for State {
    fn event(_: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, _: &Receiver, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_device::Event::Enter { serial, id: Some(offer), .. } => log(|l| l.entered = Some((serial, offer))),
            wl_data_device::Event::Drop => log(|l| l.dropped = true),
            wl_data_device::Event::Leave => log(|l| l.left = true),
            wl_data_device::Event::Selection { id } => log(|l| l.clipboard = id),
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Offered),
    ]);
}

impl Dispatch<WlDataOffer, Offered> for State {
    fn event(_: &mut Self, _: &WlDataOffer, event: wl_data_offer::Event, _: &Offered, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            log(|l| l.mimes.push(mime_type));
        }
    }
}

impl Dispatch<WlDataSource, Dragged> for State {
    fn event(_: &mut Self, _: &WlDataSource, event: wl_data_source::Event, _: &Dragged, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                if log(|l| l.hold) {
                    log(|l| l.held = Some(fd));
                } else {
                    let file = log(|l| l.file.clone()).map(|f| format!("file://{f}\r\n"));
                    let what = match mime_type.as_str() {
                        MIME => WORDS,
                        URI_MIME => file.as_deref().map_or(URI, str::as_bytes),
                        _ => &[],
                    };
                    let _ = std::fs::File::from(fd).write_all(what);
                }
                log(|l| l.sent += 1);
            }
            wl_data_source::Event::Action { dnd_action: WEnum::Value(a) } => log(|l| l.action = Some(a)),
            wl_data_source::Event::DndFinished => log(|l| l.finished = true),
            wl_data_source::Event::Cancelled => log(|l| l.cancelled = true),
            _ => {}
        }
    }
}

/// Dispatches the programs until `done`, at most 5 s.
pub fn until(programs: &mut [&mut Client], what: &str, done: impl Fn(&Log) -> bool) {
    until_in(5, programs, what, done);
}

/// Dispatches the programs until `done`, at most `secs` seconds.
pub fn until_in(secs: u64, programs: &mut [&mut Client], what: &str, done: impl Fn(&Log) -> bool) {
    let start = Instant::now();
    while !log(|l| done(l)) {
        for p in programs.iter_mut() {
            p.roundtrip();
        }
        assert!(start.elapsed() < Duration::from_secs(secs), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The control socket's number for a window, by its app id (an X11 window's: its WM_CLASS class).
pub fn id_of(comp: &Compositor, app: &str) -> String {
    let lines = comp.must("clients");
    let line = lines.iter().find(|l| l.split('\t').nth(1) == Some(app)).unwrap_or_else(|| panic!("{app} in {lines:?}"));
    line.split('\t').next().unwrap().to_string()
}

/// The receiving program's data device, made before the drag comes.
pub fn data_device(t: &mut Client) -> WlDataDevice {
    let m: WlDataDeviceManager = t.globals.bind(&t.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device = m.get_data_device(&t.seat, &t.qh, Receiver);
    t.roundtrip();
    device
}

/// The program drags `mime` out of its window `w`, offered as a copy, with the press (a button, a finger, the pen's tip) it was
/// told of with `serial`.
pub fn start_drag(s: &mut Client, w: &Window, mime: &str, serial: u32, icon: Option<&WlSurface>) {
    let m: WlDataDeviceManager = s.globals.bind(&s.qh, 3..=3, ()).expect("wl_data_device_manager 3");
    let device: WlDataDevice = m.get_data_device(&s.seat, &s.qh, ());
    let source: WlDataSource = m.create_data_source(&s.qh, Dragged);
    source.offer(mime.into());
    source.set_actions(DndAction::Copy);
    device.start_drag(Some(&source), &w.surface, icon, serial);
    s.roundtrip();
}

/// A new source of the program `c`'s text, offered as a copy.
pub fn text(c: &Client, m: &WlDataDeviceManager) -> WlDataSource {
    let source = m.create_data_source(&c.qh, Dragged);
    source.offer(MIME.into());
    source.set_actions(DndAction::Copy);
    source
}

/// Drag icons' colours (ARGB, and as a screenshot shows them).
pub const RED: u32 = 0xffff0000;
pub const MAGENTA: u32 = 0xffff00ff;
pub const RGB_RED: (u8, u8, u8) = (255, 0, 0);
pub const RGB_MAGENTA: (u8, u8, u8) = (255, 0, 255);

/// A drag's icon of the program `c`: a 20 x 20 picture of one colour, drawn with its corner at the pointer or the finger.
pub fn icon(c: &Client, argb: u32) -> WlSurface {
    let icon = c.compositor.create_surface(&c.qh, ());
    icon.attach(Some(&c.buffer(20, 20, argb)), 0, 0);
    icon.damage_buffer(0, 0, 20, 20);
    icon.commit();
    icon
}

/// Where the screen shows a drag's icon of that colour: its corner, the one 20 x 20 square of the colour there is; None when
/// none is drawn.
pub fn icon_at(comp: &Compositor, rgb: (u8, u8, u8)) -> Option<(i32, i32)> {
    let pic = comp.screenshot("HEADLESS-1");
    let (x, y) = (0..pic.h).flat_map(|y| (0..pic.w).map(move |x| (x, y))).find(|&(x, y)| pic.at(x, y) == rgb)?;
    let (x, y) = (x as i32, y as i32);
    let all = pic.count((0, 0, pic.w as i32, pic.h as i32), rgb);
    assert_eq!((pic.count((x, y, 20, 20), rgb), all), (400, 400), "one icon of {rgb:?}, whole, at {x},{y}");
    Some((x, y))
}

/// The XDND version the test's X11 programs speak (the newest).
pub const XDND: u32 = 5;

/// An X11 program on the compositor's XWayland, with XDND's atoms and the clipboard's.
pub struct X11 {
    pub conn: RustConnection,
    pub root: XWindow,
    pub aware: Atom,
    pub enter: Atom,
    pub position: Atom,
    pub status: Atom,
    pub leave: Atom,
    pub drop: Atom,
    pub finished: Atom,
    pub selection: Atom,
    pub copy: Atom,
    pub uri: Atom,
    pub clipboard: Atom,
    pub targets: Atom,
}

impl X11 {
    pub fn connect(display: &str) -> X11 {
        let (conn, screen) = x11rb::connect(Some(display)).expect("connect to XWayland");
        let root = conn.setup().roots[screen].root;
        let atom = |name: &str| conn.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
        X11 {
            root,
            aware: atom("XdndAware"),
            enter: atom("XdndEnter"),
            position: atom("XdndPosition"),
            status: atom("XdndStatus"),
            leave: atom("XdndLeave"),
            drop: atom("XdndDrop"),
            finished: atom("XdndFinished"),
            selection: atom("XdndSelection"),
            copy: atom("XdndActionCopy"),
            uri: atom(URI_MIME),
            clipboard: atom("CLIPBOARD"),
            targets: atom("TARGETS"),
            conn,
        }
    }

    /// A 300x200 window with `class` as its WM_CLASS, hearing `events`, shown.
    pub fn window(&self, class: &[u8], events: EventMask) -> XWindow {
        let win = self.conn.generate_id().unwrap();
        let aux = CreateWindowAux::new().background_pixel(0x00ff00).event_mask(events);
        self.conn
            .create_window(x11rb::COPY_DEPTH_FROM_PARENT, win, self.root, 0, 0, 300, 200, 0, WindowClass::INPUT_OUTPUT, 0, &aux)
            .unwrap();
        self.conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        self.conn.map_window(win).unwrap();
        self.conn.flush().unwrap();
        win
    }

    /// The XDND version a window takes (its XdndAware), if it takes XDND.
    pub fn aware_of(&self, w: XWindow) -> Option<u32> {
        self.conn.get_property(false, w, self.aware, AtomEnum::ATOM, 0, 1).ok()?.reply().ok()?.value32()?.next()
    }

    /// The window under the pointer that takes XDND, as an XDND source looks for its target: from the top window there down
    /// (the window manager frames X11 windows, so a program's own window is inside its frame).
    pub fn target_under_pointer(&self) -> Option<XWindow> {
        let mut w = self.root;
        loop {
            w = self.conn.query_pointer(w).ok()?.reply().ok()?.child;
            if w == x11rb::NONE || self.aware_of(w).is_some() {
                return Some(w).filter(|w| *w != x11rb::NONE);
            }
        }
    }

    /// The top window at a point of the X screen, if it takes XDND.
    pub fn target_at(&self, at: (i32, i32)) -> Option<XWindow> {
        let child = self.conn.translate_coordinates(self.root, self.root, at.0 as i16, at.1 as i16).ok()?.reply().ok()?.child;
        Some(child).filter(|w| *w != x11rb::NONE && self.aware_of(*w).is_some())
    }

    /// An XDND message `kind` to the window `to`.
    pub fn send(&self, to: XWindow, kind: Atom, data: [u32; 5]) {
        self.conn.send_event(false, to, EventMask::NO_EVENT, ClientMessageEvent::new(32, to, kind, data)).unwrap();
        self.conn.flush().unwrap();
    }

    /// Waits (at most 5 s) for the event `want` picks, dispatching the Wayland programs meanwhile; the events before it are
    /// passed over.
    pub fn until<T>(&self, programs: &mut [&mut Client], what: &str, mut want: impl FnMut(&Event) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            while let Some(e) = self.conn.poll_for_event().expect("the X11 connection") {
                if let Some(t) = want(&e) {
                    return t;
                }
            }
            for p in programs.iter_mut() {
                p.roundtrip();
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The data of the next XDND message `kind` the program is sent.
    pub fn message(&self, programs: &mut [&mut Client], kind: Atom, what: &str) -> [u32; 5] {
        self.until(programs, what, |e| match e {
            Event::ClientMessage(m) if m.type_ == kind => Some(m.data.as_data32()),
            _ => None,
        })
    }

    /// The time the program hears the pointer move to `at` (on the X screen).
    pub fn motion(&self, programs: &mut [&mut Client], at: (i32, i32)) -> u32 {
        self.until(programs, &format!("the X11 program hears the pointer at {at:?}"), |e| match e {
            Event::MotionNotify(m) if (m.root_x as i32, m.root_y as i32) == at => Some(m.time),
            _ => None,
        })
    }

    /// The time the program hears a finger move to `at`, give or take a pixel: XWayland passes a finger to a program as the
    /// pointer (`x11_finger_drag_from`), through its touch device's range (0 to 65535 across the screen), which loses one.
    pub fn finger_motion(&self, programs: &mut [&mut Client], at: (i32, i32)) -> u32 {
        self.until(programs, &format!("the X11 program hears the finger at {at:?}"), |e| match e {
            Event::MotionNotify(m) if (m.root_x as i32 - at.0).abs() <= 1 && (m.root_y as i32 - at.1).abs() <= 1 => Some(m.time),
            _ => None,
        })
    }

    /// The next request for `selection` (XdndSelection: what it drags; the clipboard: what it copied), which this program owns.
    pub fn asked(&self, programs: &mut [&mut Client], selection: Atom) -> SelectionRequestEvent {
        self.until(programs, "the X11 program asked for what it owns", |e| match e {
            Event::SelectionRequest(r) if r.selection == selection => Some(*r),
            _ => None,
        })
    }

    /// Answers a request for the selection with `data`, as its owner.
    pub fn give(&self, asked: &SelectionRequestEvent, data: &[u8]) {
        self.conn.change_property8(PropMode::REPLACE, asked.requestor, asked.property, asked.target, data).unwrap();
        self.answered(asked);
    }

    /// Answers a request for the types the selection comes in (TARGETS) with `types`, as its owner.
    pub fn give_types(&self, asked: &SelectionRequestEvent, types: &[Atom]) {
        self.conn.change_property32(PropMode::REPLACE, asked.requestor, asked.property, AtomEnum::ATOM, types).unwrap();
        self.answered(asked);
    }

    /// Tells the program that asked that the answer is in its property (SelectionNotify).
    pub fn answered(&self, asked: &SelectionRequestEvent) {
        let given = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: asked.time,
            requestor: asked.requestor,
            selection: asked.selection,
            target: asked.target,
            property: asked.property,
        };
        self.conn.send_event(false, asked.requestor, EventMask::NO_EVENT, given).unwrap();
        self.conn.flush().unwrap();
    }
}

/// The events an X11 program that drags hears: the pointer and its buttons.
pub fn pointer_events() -> EventMask {
    EventMask::ENTER_WINDOW | EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE
}

/// Waits until the X11 window placed at `at` is drawn there (the green X11::window gives it): only then has XWayland made its
/// surface, so the pointer and a drag can be in it.
pub fn x11_drawn(comp: &Compositor, at: (i32, i32)) {
    comp.wait(10, "the X11 window drawn where it was placed", |c| {
        c.screenshot("HEADLESS-1").count((at.0 + 20, at.1 + 20, 50, 50), (0, 255, 0)) == 50 * 50
    });
}

/// The X11 program takes XdndSelection with its press (heard at `pressed`), as an X11 program starting a drag does. The window
/// manager's stand-in for the Wayland windows comes: a window of its own that takes XDND, over the whole screen while the drag
/// lasts (looked for at `over`). The stand-in.
pub fn x11_takes_the_drag(x: &X11, win: XWindow, pressed: u32, over: (i32, i32)) -> XWindow {
    x.conn.set_selection_owner(win, x.selection, pressed).unwrap();
    assert_eq!(x.conn.get_selection_owner(x.selection).unwrap().reply().unwrap().owner, win, "XdndSelection taken");
    let start = Instant::now();
    loop {
        if let Some(stand_in) = x.target_at(over) {
            return stand_in;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "no window that takes XDND at {over:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A point on the X screen as XDND gives it: x in the high 16 bits, y in the low ones.
pub fn xy(x: i32, y: i32) -> u32 {
    ((x as u32) << 16) | (y as u32 & 0xffff)
}

/// What comes through the pipe until it is closed (at most 5 s).
pub fn read_all(mut from: std::io::PipeReader) -> Vec<u8> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut got = vec![];
        let _ = from.read_to_end(&mut got);
        let _ = tx.send(got);
    });
    rx.recv_timeout(Duration::from_secs(5)).expect("the pipe closed")
}

/// Places the X11 program's window `app` at `at` once XWayland has made its surface. The window is listed a moment before
/// that, and it takes the keyboard when its surface comes: a window made after this keeps the keyboard.
pub fn place_x11(comp: &Compositor, app: &str, at: (i32, i32)) {
    comp.wait(10, &format!("{app} managed"), |c| c.window(app).is_some());
    comp.wait(10, &format!("{app} placed"), |c| c.ctl(&format!("place {} {} {} 300 200", id_of(c, app), at.0, at.1)).is_ok());
}
