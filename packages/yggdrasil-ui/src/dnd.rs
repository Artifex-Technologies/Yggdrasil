//! Drag and drop between windows and programs on Wayland (Minos's, shared since 2026-11-18 for Settings > Appearance > Fonts).
//! winit (what egui runs on) has no drag and drop on Wayland at all, so this speaks the protocol itself, on its own event queue
//! on the window's connection: files dragged out of a window leave as a `text/uri-list` (any other window, the desktop, another
//! Minos can take them), and files dropped on it from anywhere come back as `DndEvent::Drop`. Dragging inside one window is still egui's own (it needs no protocol).

use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use eframe::egui;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::backend::WaylandError;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_data_source::{self, WlDataSource};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};

const URI_LIST: &str = "text/uri-list";

/// The same list of what is still inside an archive (`/home/me/a.zip/note.txt`), which only a Minos can take out.
const IN_ARCHIVES: &str = "application/x-minos-in-archives";

pub enum DndEvent {
    /// Something is being dragged over the window, at this point (logical pixels).
    Hover((f32, f32)),
    /// The drag left the window without dropping.
    Leave,
    /// Files were dropped at this point; `moved` is whether the drag asked for a move rather than a copy.
    Drop { paths: Vec<PathBuf>, at: (f32, f32), moved: bool },
    /// Our own drag out of the window ended (dropped somewhere, or cancelled).
    Finished,
}

struct St {
    ctx: egui::Context,
    tx: Sender<DndEvent>,
    /// The seat's mouse, while it has one.
    pointer: Option<WlPointer>,
    serial: Arc<AtomicU32>,
    down: Arc<AtomicBool>,
    /// Offers announced and not yet taken up by a drag entering (each with the types it offers).
    offers: HashMap<ObjectId, (WlDataOffer, Vec<String>)>,
    entered: Option<(WlDataOffer, Option<&'static str>)>,
    /// The types of list this window takes, the one it likes best first.
    takes: &'static [&'static str],
    /// Drops whose list of files is still being written by the other program.
    coming: Vec<Coming>,
    action: DndAction,
    pos: (f32, f32),
    out_paths: Arc<Mutex<Vec<PathBuf>>>,
    /// The tile that travels with a drag out, destroyed when the drag ends (dropping the proxies alone left each one in the
    /// compositor, found 2026-11-09 with the panel's buffers).
    icon: Arc<Mutex<Option<(WlSurface, WlBuffer)>>>,
}

struct Coming {
    offer: WlDataOffer,
    from: UnixStream,
    text: Vec<u8>,
    at: (f32, f32),
    moved: bool,
}

/// Belongs in the window's App: eframe drops that before the window and its connection, which nothing here may outlive (`drop`).
pub struct Dnd {
    ctx: egui::Context,
    qh: QueueHandle<St>,
    seat: WlSeat,
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    compositor: WlCompositor,
    shm: WlShm,
    surface: WlSurface,
    conn: Connection,
    serial: Arc<AtomicU32>,
    down: Arc<AtomicBool>,
    out_paths: Arc<Mutex<Vec<PathBuf>>>,
    /// The last drag out of the window, and the tile that travels with it.
    source: Option<WlDataSource>,
    icon: Arc<Mutex<Option<(WlSurface, WlBuffer)>>>,
    pub events: Receiver<DndEvent>,
    dragging_out: bool,
    /// A drag out of the window has begun and egui has not heard yet that the button is let go (`raw_input`).
    let_go: bool,
    /// An eventfd: written to, it ends the thread.
    end: Arc<File>,
    thread: Option<JoinHandle<()>>,
}

/// Connect to the window's Wayland connection. `None` when the window is not a Wayland one.
pub fn init(frame: &eframe::Frame, ctx: &egui::Context) -> Option<Dnd> {
    start(frame, ctx, &[URI_LIST])
}

/// `init` of a window that also takes what is still inside an archive, as Minos's paths.
pub fn init_with_archives(frame: &eframe::Frame, ctx: &egui::Context) -> Option<Dnd> {
    start(frame, ctx, &[URI_LIST, IN_ARCHIVES])
}

fn start(frame: &eframe::Frame, ctx: &egui::Context, takes: &'static [&'static str]) -> Option<Dnd> {
    let RawDisplayHandle::Wayland(d) = frame.display_handle().ok()?.as_raw() else { return None };
    let RawWindowHandle::Wayland(w) = frame.window_handle().ok()?.as_raw() else { return None };
    // SAFETY: the pointers come from the live window, and the App, which holds what this gives, is dropped before it
    unsafe { connect(d.display.as_ptr(), w.surface.as_ptr(), ctx, takes) }
}

/// `init` for a window's `wl_display` and `wl_surface`, which must outlive what this gives.
unsafe fn connect(display: *mut c_void, surface: *mut c_void, ctx: &egui::Context, takes: &'static [&'static str]) -> Option<Dnd> {
    // SAFETY: the caller's; the connection is only borrowed (never closed by us)
    let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(display.cast()) });
    // SAFETY: the caller's
    let surface = WlSurface::from_id(&conn, unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) }.ok()?).ok()?;
    let (globals, mut queue) = registry_queue_init::<St>(&conn).ok()?;
    let qh = queue.handle();
    let seat: WlSeat = globals.bind(&qh, 5..=8, ()).ok()?;
    let manager: WlDataDeviceManager = globals.bind(&qh, 3..=3, ()).ok()?;
    let compositor: WlCompositor = globals.bind(&qh, 4..=6, ()).ok()?;
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).ok()?;
    let device = manager.get_data_device(&seat, &qh, ());

    let (tx, events) = channel();
    let serial = Arc::new(AtomicU32::new(0));
    let down = Arc::new(AtomicBool::new(false));
    let out_paths = Arc::new(Mutex::new(vec![]));
    let icon = Arc::new(Mutex::new(None));
    let mut st = St {
        ctx: ctx.clone(),
        tx,
        pointer: None,
        serial: serial.clone(),
        down: down.clone(),
        offers: HashMap::new(),
        entered: None,
        takes,
        coming: vec![],
        action: DndAction::empty(),
        pos: (0.0, 0.0),
        out_paths: out_paths.clone(),
        icon: icon.clone(),
    };
    queue.roundtrip(&mut st).ok()?;
    // SAFETY: a new descriptor, given to one owner
    let end = Arc::new(match unsafe { libc::eventfd(0, libc::EFD_CLOEXEC) } {
        -1 => return None,
        fd => unsafe { File::from_raw_fd(fd) },
    });
    let ended = end.clone();
    let given = device.clone();
    let work = move || pump(&mut queue, &mut st, &ended, &given);
    let thread = Some(std::thread::Builder::new().name("yggdrasil-dnd".into()).spawn(work).ok()?);
    Some(Dnd {
        ctx: ctx.clone(),
        qh,
        seat,
        manager,
        device,
        compositor,
        shm,
        surface,
        conn,
        serial,
        down,
        out_paths,
        source: None,
        icon,
        events,
        dragging_out: false,
        let_go: false,
        end,
        thread,
    })
}

/// Takes in what the compositor says until `end` is written to or the connection is over.
///
/// It sleeps without a time limit, though the window's own thread (and the clipboard's) reads the same socket: what another one
/// reads for us waits in libwayland's queue, and while something waits there `prepare_read` gives nothing; from `prepare_read`
/// until we read or give up nobody takes anything from the socket, so it stays readable for all. That holds only while nobody else
/// dispatches this connection of ours: what is dispatched goes on into the `EventQueue`, where `prepare_read` does not look.
fn pump(queue: &mut EventQueue<St>, st: &mut St, end: &File, device: &WlDataDevice) {
    loop {
        if queue.dispatch_pending(st).is_err() {
            return;
        }
        let room = match queue.flush() {
            Ok(()) => 0,
            // the socket is full: nobody else may come to send the rest
            Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => libc::POLLOUT,
            // the compositor is gone, or said that we made a mistake (what we read or dispatched ends up here too)
            Err(_) => return,
        };
        let Some(guard) = queue.prepare_read() else { continue };
        let on = |fd: RawFd, events| libc::pollfd { fd, events, revents: 0 };
        let mut polled = vec![on(guard.connection_fd().as_raw_fd(), libc::POLLIN | room), on(end.as_raw_fd(), libc::POLLIN)];
        polled.extend(st.coming.iter().map(|c| on(c.from.as_raw_fd(), libc::POLLIN)));
        // SAFETY: as many valid pollfds as it is told (interrupted, it leaves them all at 0)
        unsafe { libc::poll(polled.as_mut_ptr(), polled.len() as libc::nfds_t, -1) };
        if polled[1].revents != 0 {
            // Still between `prepare_read` and giving up, so nobody reads: an offer read for a queue that then goes would end the
            // program with its next event, and an offer given back must not be named to a device that is still there.
            device.release();
            st.give_back();
            return;
        }
        if polled[0].revents & !libc::POLLOUT != 0 {
            let _ = guard.read();
        } else {
            drop(guard);
        }
        for i in (0..st.coming.len()).rev().filter(|i| polled[2 + i].revents != 0) {
            st.more_came(i);
        }
    }
}

impl Drop for Dnd {
    /// The window goes, and its connection after it: before that the thread has ended, and what was made at the compositor is
    /// given back (dropping the proxies alone sends nothing).
    fn drop(&mut self) {
        let _ = (&*self.end).write(&1u64.to_ne_bytes());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(source) = self.source.take() {
            source.destroy();
        }
        if let Some((s, b)) = self.icon.lock().ok().and_then(|mut icon| icon.take()) {
            s.destroy();
            b.destroy();
        }
        self.seat.release();
        let _ = self.conn.flush();
    }
}

impl Dnd {
    /// Whether the main button is held and the compositor gave us its serial (needed to start a drag).
    pub fn can_start(&self) -> bool {
        !self.dragging_out && self.down.load(Ordering::Relaxed) && self.serial.load(Ordering::Relaxed) != 0
    }

    pub fn dragging_out(&self) -> bool {
        self.dragging_out
    }

    pub fn finished(&mut self) {
        self.dragging_out = false;
    }

    /// The files of the drag this window started (what it hands over when they are let go anywhere).
    pub fn out_paths(&self) -> Vec<PathBuf> {
        self.out_paths.lock().unwrap().clone()
    }

    /// Hand these files to the compositor as a drag, so they can be dropped on another window or the desktop. Not `on_disk`: they are
    /// inside an archive, and only a window of `init_with_archives` is offered them; any other program could open none of them.
    pub fn start_drag(&mut self, paths: Vec<PathBuf>, on_disk: bool) {
        if paths.is_empty() || !self.can_start() {
            return;
        }
        *self.out_paths.lock().unwrap() = paths;
        let source = self.manager.create_data_source(&self.qh, ());
        if on_disk {
            source.offer(URI_LIST.into());
            source.offer("text/plain".into());
        } else {
            source.offer(IN_ARCHIVES.into());
        }
        source.offer("application/x-minos-drag".into());
        source.set_actions(DndAction::Copy | DndAction::Move);
        let icon = self.icon();
        self.device.start_drag(Some(&source), &self.surface, icon.as_ref().map(|(s, _)| s), self.serial.load(Ordering::Relaxed));
        if let Some((s, b)) = std::mem::replace(&mut *self.icon.lock().unwrap(), icon) {
            s.destroy();
            b.destroy();
        }
        let _ = self.conn.flush();
        self.source = Some(source);
        self.dragging_out = true;
        self.down.store(false, Ordering::Relaxed);
        self.let_go = true;
        self.ctx.request_repaint();
    }

    /// Belongs in the window's `raw_input_hook`. The button's release goes to the compositor's drag and never to the window, so egui
    /// would hold the button for pressed, and with it what was dragged, until the next click: the drag after this one did not start
    /// (YGG-653). It hears of the release here as the drag begins.
    pub fn raw_input(&mut self, raw: &mut egui::RawInput) {
        if std::mem::take(&mut self.let_go) {
            let pos = self.ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos())).unwrap_or_default();
            let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
            raw.events.insert(0, egui::Event::PointerButton { pos, button, pressed: false, modifiers });
        }
    }

    /// A small tile in the accent that travels with the pointer.
    fn icon(&self) -> Option<(WlSurface, WlBuffer)> {
        const N: i32 = 40;
        let mut px = Vec::with_capacity((N * N * 4) as usize);
        let a = yggdrasil_conf::appearance::load().accent();
        for y in 0..N {
            for x in 0..N {
                let edge = x < 2 || y < 2 || x >= N - 2 || y >= N - 2;
                let c: [u8; 4] = if edge { [255, 255, 255, 230] } else { [a[0], a[1], a[2], 200] };
                px.extend_from_slice(&[c[2], c[1], c[0], c[3]]); // ARGB8888, little-endian
            }
        }
        let path = std::env::temp_dir().join(format!("minos-dnd-icon-{}", std::process::id()));
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).ok()?;
        f.write_all(&px).ok()?;
        let _ = std::fs::remove_file(&path);
        let pool = self.shm.create_pool(f.as_fd(), px.len() as i32, &self.qh, ());
        let buf = pool.create_buffer(0, N, N, N * 4, wl_shm::Format::Argb8888, &self.qh, ());
        pool.destroy();
        let s = self.compositor.create_surface(&self.qh, ());
        s.attach(Some(&buf), 0, 0);
        s.commit();
        Some((s, buf))
    }
}

fn encode(p: &std::path::Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

fn decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        // (a stray % may stand right before a letter of several bytes)
        if let Some(Ok(v)) = s.get(i + 1..i + 3).filter(|_| b[i] == b'%').map(|h| u8::from_str_radix(h, 16)) {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// The files in a `text/uri-list`.
pub fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("file://"))
        .map(|rest| rest.strip_prefix("localhost").unwrap_or(rest))
        .map(|p| PathBuf::from(std::ffi::OsString::from_vec(decode(p))))
        .collect()
}

impl Dispatch<wayland_client::protocol::wl_registry::WlRegistry, GlobalListContents> for St {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WlSeat, ()> for St {
    fn event(st: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(has) } = event else { return };
        // (asking a seat that never had a mouse for one ends the connection, and with it the window)
        if has.contains(wl_seat::Capability::Pointer) {
            st.pointer.get_or_insert_with(|| seat.get_pointer(qh, ()));
        } else if let Some(p) = st.pointer.take() {
            p.release();
            st.down.store(false, Ordering::Relaxed);
        }
    }
}
impl Dispatch<WlPointer, ()> for St {
    fn event(st: &mut Self, _: &WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_pointer::Event::Button { serial, button, state, .. } = event {
            if button == 0x110 {
                // BTN_LEFT
                st.down.store(matches!(state, WEnum::Value(wl_pointer::ButtonState::Pressed)), Ordering::Relaxed);
                if matches!(state, WEnum::Value(wl_pointer::ButtonState::Pressed)) {
                    st.serial.store(serial, Ordering::Relaxed);
                }
            }
        }
    }
}
impl St {
    /// Destroys the offers that were announced and not taken up (dropping their proxies alone sends nothing).
    fn forget_offers(&mut self) {
        for (_, (o, _)) in self.offers.drain() {
            o.destroy();
        }
    }

    /// Reads on in the list of the drop `i`; when it is whole, the other program is told and the window gets the files.
    fn more_came(&mut self, i: usize) {
        let mut part = [0; 4096];
        match self.coming[i].from.read(&mut part) {
            Ok(n) if n > 0 => return self.coming[i].text.extend_from_slice(&part[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => return,
            _ => {}
        }
        let Coming { offer, text, at, moved, .. } = self.coming.remove(i);
        offer.finish();
        offer.destroy();
        let paths = parse_uri_list(&String::from_utf8(text).unwrap_or_default());
        if !paths.is_empty() {
            let _ = self.tx.send(DndEvent::Drop { paths, at, moved });
        }
        self.ctx.request_repaint();
    }

    /// At the end: what this side made or was given at the compositor and still has.
    fn give_back(&mut self) {
        self.forget_offers();
        let over = self.entered.take().map(|(o, _)| o);
        for o in over.into_iter().chain(self.coming.drain(..).map(|c| c.offer)) {
            o.destroy();
        }
        if let Some(p) = self.pointer.take() {
            p.release();
        }
    }
}

impl Dispatch<WlDataDevice, ()> for St {
    fn event(st: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                st.offers.insert(id.id(), (id, vec![]));
            }
            wl_data_device::Event::Enter { serial, x, y, id: Some(offer), .. } => {
                let mimes = st.offers.remove(&offer.id()).map(|o| o.1).unwrap_or_default();
                st.forget_offers(); // only the one entering is in use
                                    // a drag that entered without leaving first: the old offer goes
                if let Some((o, _)) = st.entered.take() {
                    o.destroy();
                }
                let files = st.takes.iter().copied().find(|t| mimes.iter().any(|m| m == t));
                if let Some(list) = files {
                    let ours = mimes.iter().any(|m| m == "application/x-minos-drag");
                    offer.accept(serial, Some(list.into()));
                    offer.set_actions(DndAction::Copy | DndAction::Move, if ours { DndAction::Move } else { DndAction::Copy });
                } else {
                    offer.accept(serial, None);
                }
                st.pos = (x as f32, y as f32);
                st.entered = Some((offer, files));
                if files.is_some() {
                    let _ = st.tx.send(DndEvent::Hover(st.pos));
                }
                st.ctx.request_repaint();
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                st.pos = (x as f32, y as f32);
                if matches!(st.entered, Some((_, Some(_)))) {
                    let _ = st.tx.send(DndEvent::Hover(st.pos));
                    st.ctx.request_repaint();
                }
            }
            wl_data_device::Event::Leave => {
                if let Some((o, _)) = st.entered.take() {
                    o.destroy();
                }
                let _ = st.tx.send(DndEvent::Leave);
                st.ctx.request_repaint();
            }
            wl_data_device::Event::Drop => {
                let Some((offer, files)) = st.entered.take() else { return };
                let Some(list) = files else { return offer.destroy() };
                let Ok((from, to)) = UnixStream::pair() else { return offer.destroy() };
                offer.receive(list.into(), to.as_fd());
                st.coming.push(Coming { offer, from, text: vec![], at: st.pos, moved: st.action.contains(DndAction::Move) });
            }
            // The clipboard: egui reads it through its own data device, this one only does drag and drop. Every copy made anywhere
            // while Minos has the keyboard announces a new offer here; they were never destroyed, so the compositor kept each one.
            wl_data_device::Event::Selection { id } => {
                st.forget_offers();
                if let Some(o) = id {
                    o.destroy();
                }
            }
            _ => {}
        }
    }
    event_created_child!(St, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}
impl Dispatch<WlDataOffer, ()> for St {
    fn event(st: &mut Self, offer: &WlDataOffer, event: wl_data_offer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_offer::Event::Offer { mime_type } => {
                if let Some(o) = st.offers.get_mut(&offer.id()) {
                    o.1.push(mime_type);
                }
            }
            wl_data_offer::Event::Action { dnd_action: WEnum::Value(a) } => st.action = a,
            _ => {}
        }
    }
}
impl Dispatch<WlDataSource, ()> for St {
    fn event(st: &mut Self, source: &WlDataSource, event: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                let paths = st.out_paths.lock().unwrap().clone();
                let text = match mime_type.as_str() {
                    URI_LIST | IN_ARCHIVES => paths.iter().map(|p| encode(p) + "\r\n").collect(),
                    "text/plain" => paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\n"),
                    _ => return,
                };
                // on a thread that has nothing but the pipe: the other program may be slow to read, or be this window
                std::thread::spawn(move || File::from(fd).write_all(text.as_bytes()));
            }
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished => {
                source.destroy();
                if let Some((s, b)) = st.icon.lock().unwrap().take() {
                    s.destroy();
                    b.destroy();
                }
                st.down.store(false, Ordering::Relaxed);
                let _ = st.tx.send(DndEvent::Finished);
                st.ctx.request_repaint();
            }
            _ => {}
        }
    }
}
delegate_noop!(St: WlDataDeviceManager);
delegate_noop!(St: WlCompositor);
delegate_noop!(St: ignore WlSurface);
delegate_noop!(St: ignore WlShm);
delegate_noop!(St: WlShmPool);
delegate_noop!(St: ignore WlBuffer);

/// The compositor's side is played by the test: it writes events into one end of a socket pair and reads back what this side sent.
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::OwnedFd;
    use std::os::unix::thread::JoinHandleExt;
    use std::sync::Condvar;
    use std::time::{Duration, Instant};
    use wayland_client::backend::protocol::Interface;

    // the test binds globals by hand, without the registry's list
    delegate_noop!(St: ignore WlRegistry);

    /// One event on the wire: object, opcode, arguments.
    fn event(obj: u32, opcode: u16, args: &[u8]) -> Vec<u8> {
        let mut m = obj.to_ne_bytes().to_vec();
        m.extend_from_slice(&((((8 + args.len()) as u32) << 16) | opcode as u32).to_ne_bytes());
        m.extend_from_slice(args);
        m
    }

    fn string(s: &str) -> Vec<u8> {
        let mut m = ((s.len() + 1) as u32).to_ne_bytes().to_vec();
        m.extend_from_slice(s.as_bytes());
        m.push(0);
        while !m.len().is_multiple_of(4) {
            m.push(0);
        }
        m
    }

    /// Requests this side sent, as (object id, opcode).
    fn sent(peer: &mut UnixStream) -> Vec<(u32, u16)> {
        peer.set_nonblocking(true).unwrap();
        let mut bytes = vec![];
        let mut chunk = [0u8; 4096];
        while let Ok(n) = peer.read(&mut chunk) {
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..n]);
        }
        let (mut out, mut i) = (vec![], 0);
        while i + 8 <= bytes.len() {
            let word = u32::from_ne_bytes(bytes[i + 4..i + 8].try_into().unwrap());
            out.push((u32::from_ne_bytes(bytes[i..i + 4].try_into().unwrap()), (word & 0xffff) as u16));
            i += ((word >> 16) as usize).max(8);
        }
        out
    }

    fn state() -> St {
        St {
            ctx: egui::Context::default(),
            tx: channel().0,
            pointer: None,
            serial: Default::default(),
            down: Default::default(),
            offers: HashMap::new(),
            entered: None,
            takes: &[URI_LIST],
            coming: vec![],
            action: DndAction::empty(),
            pos: (0.0, 0.0),
            out_paths: Default::default(),
            icon: Default::default(),
        }
    }

    #[test]
    fn a_mouse_is_asked_for_only_while_the_seat_has_one() {
        let (ours, mut peer) = UnixStream::pair().unwrap();
        let conn = Connection::from_socket(ours).unwrap();
        let mut queue = conn.new_event_queue::<St>();
        let qh = queue.handle();
        let registry: WlRegistry = conn.display().get_registry(&qh, ());
        let seat: WlSeat = registry.bind(1, 5, &qh, ());
        conn.flush().unwrap();
        let _ = sent(&mut peer);
        let mut st = state();
        let seat = seat.id().protocol_id();
        let ask = WlSeat::interface().requests.iter().position(|m| m.name == "get_pointer").unwrap() as u16;
        let release = WlPointer::interface().requests.iter().position(|m| m.name == "release").unwrap() as u16;
        // what the seat says it has, and what is sent then
        let mut says = |st: &mut St, has: wl_seat::Capability| {
            peer.set_nonblocking(false).unwrap();
            peer.write_all(&event(seat, wl_seat::EVT_CAPABILITIES_OPCODE, &has.bits().to_ne_bytes())).unwrap();
            while queue.blocking_dispatch(st).unwrap() == 0 {}
            conn.flush().unwrap();
            sent(&mut peer)
        };
        let (mouse, finger) = (wl_seat::Capability::Pointer, wl_seat::Capability::Touch);
        assert_eq!(says(&mut st, finger), [], "a touchscreen alone");
        assert_eq!(says(&mut st, finger | mouse), [(seat, ask)], "a mouse is plugged in");
        assert_eq!(says(&mut st, finger | mouse | wl_seat::Capability::Keyboard), [], "it is still there");
        let pointer = st.pointer.as_ref().unwrap().id().protocol_id();
        st.down.store(true, Ordering::Relaxed);
        assert_eq!(says(&mut st, finger), [(pointer, release)], "and pulled out with its button held");
        assert!(!st.down.load(Ordering::Relaxed), "nothing is held any more");
        assert_eq!(says(&mut st, mouse), [(seat, ask)], "and another one");
    }

    #[test]
    fn clipboard_offers_are_destroyed() {
        let (ours, mut peer) = UnixStream::pair().unwrap();
        let conn = Connection::from_socket(ours).unwrap();
        let mut queue = conn.new_event_queue::<St>();
        let qh = queue.handle();
        let registry: WlRegistry = conn.display().get_registry(&qh, ());
        let seat: WlSeat = registry.bind(1, 5, &qh, ());
        let manager: WlDataDeviceManager = registry.bind(2, 3, &qh, ());
        let device = manager.get_data_device(&seat, &qh, ());
        conn.flush().unwrap();
        let _ = sent(&mut peer);
        let mut st = state();
        // three copies made in other programs: each a new offer (ids the compositor picks), its type, then the selection
        let dev = device.id().protocol_id();
        let offers: Vec<u32> = (0..3).map(|k| 0xff00_0000 + k).collect();
        let mut wire = vec![];
        for &o in &offers {
            wire.extend(event(dev, wl_data_device::EVT_DATA_OFFER_OPCODE, &o.to_ne_bytes()));
            wire.extend(event(o, wl_data_offer::EVT_OFFER_OPCODE, &string("text/plain")));
            wire.extend(event(dev, wl_data_device::EVT_SELECTION_OPCODE, &o.to_ne_bytes()));
        }
        peer.set_nonblocking(false).unwrap();
        peer.write_all(&wire).unwrap();
        while queue.blocking_dispatch(&mut st).unwrap() == 0 {}
        let _ = queue.dispatch_pending(&mut st);
        conn.flush().unwrap();
        let sent = sent(&mut peer);
        let destroy = WlDataOffer::interface().requests.iter().position(|m| m.name == "destroy").unwrap() as u16;
        for o in offers {
            assert!(sent.contains(&(o, destroy)), "offer {o:#x} was not destroyed: {sent:?}");
        }
        assert!(st.offers.is_empty(), "nothing kept on this side either");
    }

    /// How long a test waits for what must come (a crowded computer is slow).
    const LONG: Duration = Duration::from_secs(30);

    fn until(what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + LONG;
        while !done() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The offers the made-up compositor makes, in this order (as libwayland counts them).
    const A: u32 = 0xff00_0000;
    const B: u32 = A + 1;

    /// A made-up compositor for a whole window, on a thread of its own: it answers what is asked as a window starts and notes
    /// every request.
    struct Fake {
        peer: UnixStream,
        seen: Arc<(Mutex<Seen>, Condvar)>,
        /// Held by a test while the compositor is to read nothing.
        busy: Arc<Mutex<()>>,
    }

    #[derive(Default)]
    struct Seen {
        objects: HashMap<u32, &'static Interface>,
        /// Every request: its object and its name.
        sent: Vec<(u32, &'static str)>,
        /// The files that came with them.
        files: Vec<OwnedFd>,
        /// The types a drag was offered as.
        offered: Vec<String>,
    }

    impl Seen {
        /// Notes the first whole request in `wire` and gives the answer to it; `None` when there is none.
        fn next(&mut self, wire: &mut Vec<u8>, globals: &[&'static Interface]) -> Option<Vec<u8>> {
            let word = |b: &[u8]| u32::from_ne_bytes(b.try_into().unwrap());
            let (id, head) = (word(wire.get(..4)?), word(wire.get(4..8)?));
            let len = (head >> 16) as usize;
            let args: Vec<u32> = wire.get(8..len)?.chunks(4).map(word).collect();
            let asked = &self.objects[&id].requests[(head & 0xffff) as usize];
            if asked.name == "offer" {
                // a text's length counts the zero at its end
                self.offered.push(String::from_utf8_lossy(&wire[12..11 + args[0] as usize]).into());
            }
            wire.drain(..len);
            self.sent.push((id, asked.name));
            // the object made: a bind names it last, everything else asked here first
            let made = match asked.name {
                "bind" => Some((args[args.len() - 1], globals[args[0] as usize])),
                _ => asked.child_interface.map(|i| (args[0], i)),
            };
            self.objects.extend(made);
            Some(match asked.name {
                "sync" => [event(args[0], 0, &[0; 4]), event(1, 1, &args[0].to_ne_bytes())].concat(),
                "get_registry" => {
                    let global = |(n, i): (usize, &&Interface)| {
                        event(args[0], 0, &[&(n as u32).to_ne_bytes()[..], &string(i.name), &i.version.to_ne_bytes()].concat())
                    };
                    globals.iter().enumerate().flat_map(global).collect()
                }
                _ => vec![],
            })
        }

        /// The newest object of that kind.
        fn newest(&self, kind: &str) -> Option<u32> {
            self.objects.iter().filter(|(_, i)| i.name == kind).map(|(id, _)| *id).max()
        }
    }

    /// Reads what there is and the files that come with it; `false` at the connection's end.
    fn receive(peer: &UnixStream, wire: &mut Vec<u8>, files: &mut Vec<OwnedFd>) -> bool {
        let (mut bytes, mut control) = ([0u8; 4096], [0u64; 32]);
        let mut iov = libc::iovec { iov_base: bytes.as_mut_ptr().cast(), iov_len: bytes.len() };
        // SAFETY: a msghdr of zeros is an empty one, both buffers outlive the call, and the files that came are ours
        unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            (msg.msg_iov, msg.msg_iovlen) = (&mut iov, 1);
            (msg.msg_control, msg.msg_controllen) = (control.as_mut_ptr().cast(), std::mem::size_of_val(&control) as _);
            let n = libc::recvmsg(peer.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC);
            if n <= 0 {
                return false;
            }
            wire.extend_from_slice(&bytes[..n as usize]);
            let mut c = libc::CMSG_FIRSTHDR(&msg);
            while !c.is_null() {
                let count = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / std::mem::size_of::<RawFd>();
                let first = libc::CMSG_DATA(c).cast::<RawFd>();
                files.extend((0..count).map(|i| OwnedFd::from_raw_fd(first.add(i).read_unaligned())));
                c = libc::CMSG_NXTHDR(&msg, c);
            }
        }
        true
    }

    impl Fake {
        fn start(globals: Vec<&'static Interface>) -> (Fake, Connection) {
            let (ours, peer) = UnixStream::pair().unwrap();
            let fake = Fake { peer: peer.try_clone().unwrap(), seen: Default::default(), busy: Default::default() };
            let (seen, busy) = (fake.seen.clone(), fake.busy.clone());
            let window = Connection::from_socket(ours).unwrap();
            let known = [(1, window.display().id().interface()), (A, WlDataOffer::interface()), (B, WlDataOffer::interface())];
            seen.0.lock().unwrap().objects.extend(known);
            std::thread::spawn(move || {
                let (mut wire, mut files) = (vec![], vec![]);
                loop {
                    drop(busy.lock().unwrap());
                    if !receive(&peer, &mut wire, &mut files) {
                        return;
                    }
                    let mut now = seen.0.lock().unwrap();
                    now.files.append(&mut files);
                    while let Some(answer) = now.next(&mut wire, &globals) {
                        let _ = (&peer).write_all(&answer);
                    }
                    seen.1.notify_all();
                }
            });
            (fake, window)
        }

        fn say(&self, events: &[Vec<u8>]) {
            (&self.peer).write_all(&events.concat()).unwrap();
        }

        /// Waits until `look` finds it in what was seen.
        fn until<T>(&self, what: &str, look: impl Fn(&mut Seen) -> Option<T>) -> T {
            let end = Instant::now() + LONG;
            let mut seen = self.seen.0.lock().unwrap();
            loop {
                if let Some(found) = look(&mut seen) {
                    return found;
                }
                let left = end.saturating_duration_since(Instant::now());
                assert!(!left.is_zero(), "{what}: {:?}", seen.sent);
                seen = self.seen.1.wait_timeout(seen, left).unwrap().0;
            }
        }

        fn newest(&self, kind: &str) -> u32 {
            self.until(kind, |s| s.newest(kind))
        }

        fn told(&self, id: u32, request: &'static str) {
            self.until(&format!("{request} of {id:#x}"), |s| s.sent.contains(&(id, request)).then_some(()));
        }
    }

    fn all() -> Vec<&'static Interface> {
        vec![WlSeat::interface(), WlDataDeviceManager::interface(), WlCompositor::interface(), WlShm::interface()]
    }

    /// A window on a made-up compositor and the drag and drop beside it, which goes first (the last of these), as eframe has it.
    fn open(globals: Vec<&'static Interface>) -> (Connection, Fake, WlSurface, Option<Dnd>) {
        let at = globals.iter().position(|g| g.name == "wl_compositor").unwrap() as u32;
        let (fake, window) = Fake::start(globals);
        let qh = window.new_event_queue::<St>().handle();
        let compositor: WlCompositor = window.display().get_registry(&qh, ()).bind(at, 6, &qh, ());
        let surface = compositor.create_surface(&qh, ());
        // SAFETY: both are the open window's
        let dnd = unsafe {
            connect(window.backend().display_ptr().cast(), surface.id().as_ptr().cast(), &Default::default(), &[URI_LIST, IN_ARCHIVES])
        };
        (window, fake, surface, dnd)
    }

    fn words(all: &[u32]) -> Vec<u8> {
        all.iter().flat_map(|w| w.to_ne_bytes()).collect()
    }

    /// A list of files is dragged in over the window, at 1,2.
    fn files_come(fake: &Fake, surface: &WlSurface) {
        come(fake, surface, URI_LIST);
    }

    fn come(fake: &Fake, surface: &WlSurface, list: &str) {
        let device = fake.newest("wl_data_device");
        fake.say(&[
            event(device, wl_data_device::EVT_DATA_OFFER_OPCODE, &words(&[A])),
            event(A, wl_data_offer::EVT_OFFER_OPCODE, &string(list)),
            event(device, wl_data_device::EVT_ENTER_OPCODE, &words(&[5, surface.id().protocol_id(), 256, 512, A])),
        ]);
    }

    /// They are let go there, to be moved: the end their list is written to.
    fn files_dropped(fake: &Fake) -> File {
        fake.say(&[
            event(A, wl_data_offer::EVT_ACTION_OPCODE, &words(&[DndAction::Move.bits()])),
            event(fake.newest("wl_data_device"), wl_data_device::EVT_DROP_OPCODE, &[]),
        ]);
        fake.until("the list is asked for", |s| s.files.pop()).into()
    }

    fn moves(fake: &Fake, x: u32) {
        fake.say(&[event(fake.newest("wl_data_device"), wl_data_device::EVT_MOTION_OPCODE, &words(&[0, x * 256, 0]))]);
    }

    fn hovers(dnd: &Dnd, at: (f32, f32)) {
        match dnd.events.recv_timeout(LONG) {
            Ok(DndEvent::Hover(p)) => assert_eq!(p, at),
            Ok(_) => panic!("not a hover at {at:?}"),
            Err(e) => panic!("no hover at {at:?}: {e}"),
        }
    }

    /// Waits until the thread has not run at all for a while.
    fn rests(dnd: &Dnd) {
        let ran = || {
            let (mut clock, mut t) = (0, libc::timespec { tv_sec: 0, tv_nsec: 0 });
            // SAFETY: the thread's handle is held, so it is still known; both are ours to write to
            unsafe {
                assert_eq!(libc::pthread_getcpuclockid(dnd.thread.as_ref().unwrap().as_pthread_t(), &mut clock), 0, "it ended");
                assert_eq!(libc::clock_gettime(clock, &mut t), 0, "it ended");
            }
            (t.tv_sec, t.tv_nsec)
        };
        until("the thread never rests", || {
            let before = ran();
            std::thread::sleep(Duration::from_millis(300));
            ran() == before
        });
    }

    #[test]
    fn at_the_end_all_is_given_back_and_nobody_holds_the_connection() {
        let (window, fake, surface, dnd) = open(all());
        let mut dnd = dnd.unwrap();
        // a mouse pressed on the window, and files dragged out of it
        fake.say(&[event(fake.newest("wl_seat"), wl_seat::EVT_CAPABILITIES_OPCODE, &words(&[wl_seat::Capability::Pointer.bits()]))]);
        fake.say(&[event(fake.newest("wl_pointer"), wl_pointer::EVT_BUTTON_OPCODE, &words(&[7, 0, 0x110, 1]))]);
        until("the press is known", || dnd.can_start());
        let mut raw = egui::RawInput::default();
        dnd.raw_input(&mut raw);
        assert!(raw.events.is_empty(), "no drag, no release");
        dnd.start_drag(vec!["/tmp/a file".into()], true);
        // the release is the compositor's from here on: egui hears of one, once (YGG-653)
        assert!(!dnd.can_start());
        dnd.raw_input(&mut raw);
        dnd.raw_input(&mut raw);
        let released =
            |e: &egui::Event| matches!(e, egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. });
        assert!(raw.events.len() == 1 && released(&raw.events[0]), "{:?}", raw.events);
        let device = fake.newest("wl_data_device");
        fake.told(device, "start_drag");
        // a drag over the window, and one more offer nobody took up
        files_come(&fake, &surface);
        hovers(&dnd, (1.0, 2.0));
        fake.say(&[event(device, wl_data_device::EVT_DATA_OFFER_OPCODE, &words(&[B]))]);
        moves(&fake, 3);
        hovers(&dnd, (3.0, 0.0));

        let ours = dnd.conn.backend().downgrade();
        drop(dnd);
        assert!(ours.upgrade().is_none(), "somebody still holds the connection");
        for made in ["wl_data_source", "wl_surface", "wl_buffer"] {
            fake.told(fake.newest(made), "destroy");
        }
        for made in ["wl_data_device", "wl_pointer", "wl_seat"] {
            fake.told(fake.newest(made), "release");
        }
        fake.told(A, "destroy");
        fake.told(B, "destroy");
        window.roundtrip().expect("the window goes on without it");
    }

    #[test]
    fn a_drop_still_being_read_ends_with_the_window() {
        let (_window, fake, surface, dnd) = open(all());
        let dnd = dnd.unwrap();
        files_come(&fake, &surface);
        let mut list = files_dropped(&fake);
        list.write_all(b"file:///tmp/a\r\n").unwrap();
        rests(&dnd);
        let ours = dnd.conn.backend().downgrade();
        drop(dnd);
        assert!(ours.upgrade().is_none(), "somebody still holds the connection");
        fake.told(A, "destroy");
        assert!(!fake.seen.0.lock().unwrap().sent.contains(&(A, "finish")), "it did not get the files");
        assert!(list.write_all(b"file:///tmp/b\r\n").is_err(), "nobody reads any more");
    }

    #[test]
    fn dropped_files_come_when_their_list_is_whole() {
        let (_window, fake, surface, dnd) = open(all());
        let dnd = dnd.unwrap();
        files_come(&fake, &surface);
        hovers(&dnd, (1.0, 2.0));
        let mut list = files_dropped(&fake);
        list.write_all(b"file:///tmp/a%20file\r\nfile:///t").unwrap();
        rests(&dnd);
        list.write_all(b"mp/b\r\n").unwrap();
        drop(list);
        let Ok(DndEvent::Drop { paths, at, moved }) = dnd.events.recv_timeout(LONG) else { panic!("no drop") };
        assert_eq!((paths, at, moved), (vec!["/tmp/a file".into(), "/tmp/b".into()], (1.0, 2.0), true));
        fake.told(A, "finish");
        fake.told(A, "destroy");
    }

    /// YGG-576: only a Minos is offered what is still inside an archive; any other program would get paths it cannot open.
    #[test]
    fn files_in_an_archive_are_offered_to_no_other_program() {
        for (on_disk, types) in [(true, vec![URI_LIST, "text/plain"]), (false, vec![IN_ARCHIVES])] {
            let (_window, fake, _surface, dnd) = open(all());
            let mut dnd = dnd.unwrap();
            fake.say(&[event(fake.newest("wl_seat"), wl_seat::EVT_CAPABILITIES_OPCODE, &words(&[wl_seat::Capability::Pointer.bits()]))]);
            fake.say(&[event(fake.newest("wl_pointer"), wl_pointer::EVT_BUTTON_OPCODE, &words(&[7, 0, 0x110, 1]))]);
            until("the press is known", || dnd.can_start());
            dnd.start_drag(vec!["/tmp/a.zip/note.txt".into()], on_disk);
            fake.told(fake.newest("wl_data_device"), "start_drag");
            let offered = fake.seen.0.lock().unwrap().offered.clone();
            assert_eq!(offered, [types, vec!["application/x-minos-drag"]].concat());
        }
    }

    /// The other side of that.
    #[test]
    fn what_is_in_an_archive_comes_from_another_minos() {
        let (_window, fake, surface, dnd) = open(all());
        let dnd = dnd.unwrap();
        come(&fake, &surface, IN_ARCHIVES);
        hovers(&dnd, (1.0, 2.0));
        files_dropped(&fake).write_all(b"file:///tmp/a.zip/note.txt\r\n").unwrap();
        let Ok(DndEvent::Drop { paths, .. }) = dnd.events.recv_timeout(LONG) else { panic!("no drop") };
        assert_eq!(paths, ["/tmp/a.zip/note.txt"].map(PathBuf::from));
    }

    #[test]
    fn a_stray_percent_sign_in_a_name_is_a_percent_sign() {
        let names = ["/a b", "/100%", "/5%é", "/%aé", "/%zz", "/é"].map(PathBuf::from);
        assert_eq!(parse_uri_list("file:///a%20b\r\nfile:///100%\nfile:///5%é\nfile:///%aé\nfile:///%zz\nfile:///%C3%A9\n"), names);
    }

    #[test]
    fn a_list_that_does_not_come_holds_nothing_up() {
        let (_window, fake, surface, dnd) = open(all());
        let dnd = dnd.unwrap();
        files_come(&fake, &surface);
        hovers(&dnd, (1.0, 2.0));
        let _never = files_dropped(&fake);
        let device = fake.newest("wl_data_device");
        fake.say(&[
            event(device, wl_data_device::EVT_DATA_OFFER_OPCODE, &words(&[B])),
            event(B, wl_data_offer::EVT_OFFER_OPCODE, &string(URI_LIST)),
            event(device, wl_data_device::EVT_ENTER_OPCODE, &words(&[6, surface.id().protocol_id(), 512, 512, B])),
        ]);
        hovers(&dnd, (2.0, 2.0));
        files_dropped(&fake).write_all(b"file:///tmp/b\r\n").unwrap();
        let Ok(DndEvent::Drop { paths, .. }) = dnd.events.recv_timeout(LONG) else { panic!("no drop") };
        assert_eq!(paths, ["/tmp/b"].map(PathBuf::from));
    }

    #[test]
    fn a_program_that_does_not_read_what_it_asked_for_holds_nothing_up() {
        let (window, _fake, _, _) = open(all());
        let qh = window.new_event_queue::<St>().handle();
        let manager: WlDataDeviceManager = window.display().get_registry(&qh, ()).bind(1, 3, &qh, ());
        let source = manager.create_data_source(&qh, ());
        let mut st = state();
        let paths: Vec<PathBuf> = (0..5000).map(|n| format!("/tmp/a folder of its own/{n}").into()).collect();
        *st.out_paths.lock().unwrap() = paths.clone();
        let (mut read, write) = std::io::pipe().unwrap();
        let asked = wl_data_source::Event::Send { mime_type: URI_LIST.into(), fd: write.into() };
        let (tx, answered) = channel();
        std::thread::spawn(move || {
            St::event(&mut st, &source, asked, &(), &window, &qh);
            let _ = tx.send(window);
        });
        let _window = answered.recv_timeout(LONG).expect("it waits for the other program");
        let mut text = String::new();
        read.read_to_string(&mut text).unwrap();
        assert_eq!(parse_uri_list(&text), paths, "and gets it all once it reads");
    }

    /// libwayland's rule, on which the thread's sleep without a time limit rests, as wayland-client keeps it.
    #[test]
    fn what_another_thread_read_for_us_is_found_before_we_sleep() {
        let (ours, mut peer) = UnixStream::pair().unwrap();
        let window = Connection::from_socket(ours).unwrap();
        // SAFETY: the window's connection goes last
        let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(window.backend().display_ptr()) });
        let mut queue = conn.new_event_queue::<St>();
        let qh = queue.handle();
        let seat: WlSeat = conn.display().get_registry(&qh, ()).bind(1, 5, &qh, ());
        let mut st = state();
        let mut has = |what: wl_seat::Capability| {
            peer.write_all(&event(seat.id().protocol_id(), wl_seat::EVT_CAPABILITIES_OPCODE, &words(&[what.bits()]))).unwrap();
        };
        // the window's thread reads: what is ours waits in our queue, and we may not read (nor sleep) before we took it
        has(wl_seat::Capability::Pointer);
        window.prepare_read().unwrap().read().unwrap();
        assert!(queue.prepare_read().is_none(), "an event waits");
        queue.dispatch_pending(&mut st).unwrap();
        assert!(st.pointer.is_some(), "it came");
        // we are about to read: the window's thread takes nothing before we did or gave up, so the socket stays readable for us
        let guard = queue.prepare_read().expect("nothing waits");
        has(wl_seat::Capability::empty());
        std::thread::scope(|s| {
            s.spawn(|| window.prepare_read().unwrap().read().unwrap());
            let mut p = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd
            assert_eq!(unsafe { libc::poll(&mut p, 1, LONG.as_millis() as i32) }, 1, "readable");
            guard.read().unwrap();
        });
        queue.dispatch_pending(&mut st).unwrap();
        assert!(st.pointer.is_none(), "it came too");
    }

    /// The window's own thread reads the same socket all the while, and is always there first: every event still reaches the
    /// sleeping thread. (While that is ready to read, the window's `read` waits for it.)
    #[test]
    fn no_event_is_lost_beside_the_windows_own_reader() {
        let (window, fake, surface, dnd) = open(all());
        let dnd = dnd.unwrap();
        let over = AtomicBool::new(false);
        std::thread::scope(|s| {
            let reader = s.spawn(|| {
                window.roundtrip().unwrap();
                while !over.load(Ordering::Relaxed) {
                    window.prepare_read().expect("nothing waits for the window").read().unwrap();
                }
            });
            let come = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                files_come(&fake, &surface);
                hovers(&dnd, (1.0, 2.0));
                for x in 0..5000 {
                    moves(&fake, x);
                    hovers(&dnd, (x as f32, 0.0));
                }
            }));
            over.store(true, Ordering::Relaxed);
            // (the reader may wait for our thread, and that for something to read: as often as it takes)
            until("the reader ends", || {
                moves(&fake, 0);
                reader.is_finished()
            });
            come.unwrap();
        });
    }

    #[test]
    fn the_thread_sleeps_while_nothing_happens() {
        let (_window, fake, surface, dnd) = open(all());
        let dnd = dnd.unwrap();
        rests(&dnd);
        files_come(&fake, &surface);
        hovers(&dnd, (1.0, 2.0));
        rests(&dnd);
        moves(&fake, 3);
        hovers(&dnd, (3.0, 0.0));
    }

    #[test]
    fn what_does_not_fit_in_the_socket_goes_when_there_is_room() {
        let (window, fake, surface, dnd) = open(all());
        let dnd = dnd.unwrap();
        let device = fake.newest("wl_data_device");
        let busy = fake.busy.lock().unwrap();
        while window.flush().is_ok() {
            for _ in 0..100 {
                surface.damage(0, 0, 1, 1);
            }
        }
        // a copy made elsewhere, whose offer is given back
        fake.say(&[
            event(device, wl_data_device::EVT_DATA_OFFER_OPCODE, &words(&[A])),
            event(device, wl_data_device::EVT_SELECTION_OPCODE, &words(&[A])),
        ]);
        rests(&dnd);
        drop(busy);
        fake.told(A, "destroy");
    }

    #[test]
    fn the_thread_ends_with_the_connection() {
        let ends = |dnd: &Dnd| until("the thread goes on", || dnd.thread.as_ref().unwrap().is_finished());
        // the compositor died
        let (_window, fake, _, dnd) = open(all());
        fake.peer.shutdown(std::net::Shutdown::Both).unwrap();
        ends(&dnd.unwrap());
        // an error, with an event that can no longer be dispatched, and the socket still open
        let (_window, fake, _, dnd) = open(all());
        let offer = event(fake.newest("wl_data_device"), wl_data_device::EVT_DATA_OFFER_OPCODE, &words(&[A]));
        fake.say(&[offer, event(1, 0, &[words(&[1, 0]), string("made up")].concat())]);
        ends(&dnd.unwrap());
    }

    #[test]
    fn without_a_seat_or_a_data_device_the_window_goes_on_alone() {
        for missing in ["wl_seat", "wl_data_device_manager"] {
            let (window, _fake, _, dnd) = open(all().into_iter().filter(|g| g.name != missing).collect());
            assert!(dnd.is_none(), "no {missing}");
            window.roundtrip().unwrap();
        }
    }

    /// Copies are made elsewhere, each a new offer, while the window closes and the clipboard's thread reads the same socket.
    #[test]
    fn offers_that_come_as_the_window_closes_end_nothing() {
        for n in 0..100 {
            let (window, fake, _, dnd) = open(all());
            let device = fake.newest("wl_data_device");
            fake.seen.0.lock().unwrap().objects.extend((A..A + 4000).map(|offer| (offer, WlDataOffer::interface())));
            let (closed, silent) = (AtomicBool::new(false), AtomicBool::new(false));
            std::thread::scope(|s| {
                s.spawn(|| {
                    // SAFETY: the window's connection goes last
                    let clipboard = Connection::from_backend(unsafe { Backend::from_foreign_display(window.backend().display_ptr()) });
                    while !silent.load(Ordering::Relaxed) {
                        if let Some(guard) = clipboard.prepare_read() {
                            guard.read().expect("the connection goes on");
                        }
                    }
                });
                s.spawn(|| {
                    for offer in (A..A + 4000).take_while(|_| !closed.load(Ordering::Relaxed)) {
                        fake.say(&[event(device, wl_data_device::EVT_DATA_OFFER_OPCODE, &words(&[offer]))]);
                        fake.say(&[event(offer, wl_data_offer::EVT_OFFER_OPCODE, &string("text/plain"))]);
                        fake.say(&[event(device, wl_data_device::EVT_SELECTION_OPCODE, &words(&[offer]))]);
                    }
                    silent.store(true, Ordering::Relaxed);
                });
                std::thread::sleep(Duration::from_micros(n % 50 * 10));
                drop(dnd);
                std::thread::sleep(Duration::from_micros(200));
                closed.store(true, Ordering::Relaxed);
            });
        }
    }
}
