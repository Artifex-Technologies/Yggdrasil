//! yggdrasil-lock: the screen locker.
//!
//!   yggdrasil-lock          lock the screen now; returns (exit 0) when the right password was typed
//!
//! It speaks the standard Wayland session-lock protocol (`ext-session-lock-v1`): the compositor shows nothing of the session
//! except what this program draws, and keeps the session locked even if this program crashes or is killed. A password is checked
//! through PAM (see auth.rs); Escape only clears what was typed; a few wrong passwords in a row make you wait.
//!
//! The on-screen keyboard (osk.rs, YGG-32): the button beside the field shows or hides a keyboard the lock draws itself, whose
//! keys a click or a tap presses; it shows at once when the screen locks in tablet mode with no keyboard plugged in (the tablet
//! watcher's answer, `tablet_wants_keyboard`).
//!
//! Exit status: 0 unlocked, 1 the compositor refused or ended the lock without an unlock, 2 setup problem.

mod a11y;
// the test build checks passwords with a stand-in: PAM's half is left unused there
#[cfg_attr(feature = "test-auth", allow(dead_code))]
mod auth;
mod design;
mod draw;
mod osk;
mod state;

use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use calloop::channel::{channel, Event as ChanEvent};
use calloop::timer::{TimeoutAction, Timer};
use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use memmap2::MmapMut;
use tiny_skia::Pixmap;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_compositor::WlCompositor,
    wl_keyboard::{self, WlKeyboard},
    wl_output::WlOutput,
    wl_pointer::{self, WlPointer},
    wl_registry,
    wl_seat::{self, WlSeat},
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
    wl_surface::WlSurface,
    wl_touch::{self, WlTouch},
};
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1,
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1},
    ext_session_lock_v1::{self, ExtSessionLockV1},
};
use xkbcommon::xkb;

use auth::Authenticator;
use state::{Action, Key, Lock};

struct LockSurf {
    wl: WlSurface,
    w: u32,
    h: u32,
    /// Pictures handed to the compositor that it has not given back yet.
    in_flight: u32,
    /// Where its keyboard button and keys were last drawn, for clicks and taps.
    hits: design::Hits,
}

/// A new picture every second, each in a buffer of its own that is destroyed when the compositor gives it back. One that does not
/// give them back (a screen switched off may draw nothing until it is on again) would gather a screenful a second all night;
/// with this many still out, a frame is left out (the next second draws again).
const MAX_IN_FLIGHT: u32 = 3;

struct App {
    qh: QueueHandle<App>,
    conn: Connection,
    shm: WlShm,
    lock: ExtSessionLockV1,
    surfaces: Vec<LockSurf>,
    locked: bool,
    lock_state: Lock,
    xkb: Option<xkb::State>,
    keyboard: Option<WlKeyboard>,
    /// The pointer and the touchscreen: only for the on-screen keyboard and its button.
    pointer: Option<WlPointer>,
    touch: Option<WlTouch>,
    /// The lock surface the pointer is over (its place in `surfaces`), and where.
    pointer_at: Option<(usize, f64, f64)>,
    /// The on-screen keyboard (osk.rs).
    kb: osk::Keyboard,
    auth: Box<dyn Authenticator>,
    user: String,
    /// Drawn in place of a missing account picture.
    initials: Option<String>,
    fonts: draw::Fonts,
    design: design::Design,
    /// The text size and high contrast this account chose in Settings > Accessibility (its own panel.conf, read as it locks).
    look: design::Look,
    wallpaper: Option<tiny_skia::Pixmap>,
    avatar: Option<Pixmap>,
    /// The wallpaper scaled to a screen's size, with its blurred copy, by size.
    walls: std::collections::HashMap<(u32, u32), (Pixmap, Pixmap)>,
    /// Set when the program should end, with its exit status.
    done: Option<i32>,
    /// The lock screen for screen readers (YGG-27).
    a11y: a11y::A11y,
    /// Tests only (feature `test-auth`): keys to type by themselves once the screen is locked, from YGGDRASIL_LOCK_TEST_KEYS.
    #[cfg(feature = "test-auth")]
    test_keys: Option<(Instant, String)>,
    /// Tests only (feature `test-auth`): where the first screen's keyboard button and keys are written down as they are drawn
    /// (`NAME<TAB>X<TAB>Y`, their middles), from YGGDRASIL_LOCK_TEST_KEYMAP, so a test can click them.
    #[cfg(feature = "test-auth")]
    test_keymap: Option<std::path::PathBuf>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(App: WlCompositor);
delegate_noop!(App: ignore WlShm);
delegate_noop!(App: ignore WlShmPool);
delegate_noop!(App: ignore WlSurface);
delegate_noop!(App: ignore WlOutput);
delegate_noop!(App: ExtSessionLockManagerV1);

impl Dispatch<wl_buffer::WlBuffer, usize> for App {
    fn event(app: &mut Self, b: &WlBuffer, e: wl_buffer::Event, idx: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = e {
            b.destroy(); // each frame has its own buffer: it is done with once the compositor lets go
            if let Some(s) = app.surfaces.get_mut(*idx) {
                s.in_flight = s.in_flight.saturating_sub(1);
            }
        }
    }
}

impl Dispatch<ExtSessionLockV1, ()> for App {
    fn event(app: &mut Self, _: &ExtSessionLockV1, e: ext_session_lock_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            ext_session_lock_v1::Event::Locked => {
                app.locked = true;
                app.a11y.say(a11y::LOCKED, "dialog-information");
                // the compositor now shows nothing but the lock: say so to whoever started us (yggdrasil-idle lets the
                // machine go to sleep only after this line)
                use std::io::Write;
                let _ = writeln!(std::io::stdout(), "locked");
                let _ = std::io::stdout().flush();
            }
            ext_session_lock_v1::Event::Finished => {
                // refused (another locker is running) or ended by the compositor
                eprintln!(
                    "yggdrasil-lock: the compositor ended the lock{}",
                    if app.locked { "" } else { " (another locker may be running)" }
                );
                app.done = Some(1);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtSessionLockSurfaceV1, usize> for App {
    fn event(
        app: &mut Self,
        ls: &ExtSessionLockSurfaceV1,
        e: ext_session_lock_surface_v1::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure { serial, width, height } = e {
            ls.ack_configure(serial);
            if let Some(s) = app.surfaces.get_mut(*idx) {
                s.w = width;
                s.h = height;
            }
            app.draw(*idx);
        }
    }
}

impl Dispatch<WlSeat, ()> for App {
    fn event(app: &mut Self, seat: &WlSeat, e: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = e {
            // the pointer and the touchscreen, for the on-screen keyboard (one of each, as for the keyboard below)
            if c.contains(wl_seat::Capability::Pointer) {
                if app.pointer.is_none() {
                    app.pointer = Some(seat.get_pointer(qh, ()));
                }
            } else if let Some(p) = app.pointer.take() {
                app.pointer_at = None;
                if seat.version() >= 3 {
                    p.release();
                }
            }
            if c.contains(wl_seat::Capability::Touch) {
                if app.touch.is_none() {
                    app.touch = Some(seat.get_touch(qh, ()));
                }
            } else if let Some(t) = app.touch.take() {
                if seat.version() >= 3 {
                    t.release();
                }
            }
            // One keyboard at a time. The compositor says the capabilities again when any device comes or goes (a mouse plugged in
            // while locked): a second keyboard object would get every key too, and the password would be typed twice.
            if c.contains(wl_seat::Capability::Keyboard) {
                if app.keyboard.is_none() {
                    app.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            } else if let Some(k) = app.keyboard.take() {
                if seat.version() >= 3 {
                    k.release();
                }
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for App {
    fn event(app: &mut Self, _: &WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            wl_pointer::Event::Enter { surface, surface_x, surface_y, .. } => {
                app.pointer_at = app.surfaces.iter().position(|s| s.wl == surface).map(|i| (i, surface_x, surface_y));
            }
            wl_pointer::Event::Leave { .. } => app.pointer_at = None,
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                if let Some(p) = &mut app.pointer_at {
                    (p.1, p.2) = (surface_x, surface_y);
                }
            }
            // the left button
            wl_pointer::Event::Button { button: 0x110, state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. } => {
                if let Some((i, x, y)) = app.pointer_at {
                    app.click(i, x as f32, y as f32);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlTouch, ()> for App {
    fn event(app: &mut Self, _: &WlTouch, e: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // a tap: the finger down presses what is under it (moves and lifts do nothing)
        if let wl_touch::Event::Down { surface, x, y, .. } = e {
            if let Some(i) = app.surfaces.iter().position(|s| s.wl == surface) {
                app.click(i, x as f32, y as f32);
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for App {
    fn event(app: &mut Self, _: &WlKeyboard, e: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
                // SAFETY: the compositor hands over a read-only descriptor of exactly `size` bytes.
                if let Ok(Some(km)) =
                    unsafe { xkb::Keymap::new_from_fd(&ctx, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) }
                {
                    app.xkb = Some(xkb::State::new(&km));
                }
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if let Some(x) = &mut app.xkb {
                    x.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
            }
            wl_keyboard::Event::Key { key, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } => app.key(key),
            _ => {}
        }
    }
}

impl App {
    fn key(&mut self, code: u32) {
        if !self.locked {
            return;
        }
        let Some(x) = &self.xkb else { return };
        let kc = xkb::Keycode::new(code + 8);
        let sym = x.key_get_one_sym(kc);
        let k = match sym.raw() {
            0xff0d | 0xff8d => Key::Enter, // Return, KP_Enter
            0xff08 => Key::Backspace,      // BackSpace
            0xff1b => Key::Escape,         // Escape
            _ => match x.key_get_utf8(kc).chars().next() {
                Some(c) => Key::Char(c),
                None => return,
            },
        };
        self.apply_key(k);
    }

    /// What a key does once it is known (shared by the keyboard and the test injection).
    fn apply_key(&mut self, k: Key) {
        match self.lock_state.key(k, Instant::now()) {
            Action::Nothing => {}
            Action::Redraw => self.redraw_all(),
            Action::Submit(mut pw) => {
                let ok = self.auth.check(&self.user, &pw).unwrap_or(false);
                zeroize::Zeroize::zeroize(&mut pw);
                self.lock_state.result(ok, Instant::now());
                if ok {
                    self.lock.unlock_and_destroy();
                    let _ = self.conn.roundtrip(); // the compositor must see the unlock before this program ends
                    self.done = Some(0);
                } else {
                    self.a11y.say(a11y::WRONG, "dialog-warning");
                    self.redraw_all();
                }
            }
        }
    }

    /// A click or a tap at (x, y) on lock surface `i`: the keyboard's button shows or hides it, a key is pressed.
    fn click(&mut self, i: usize, x: f32, y: f32) {
        if !self.locked {
            return;
        }
        let Some(hits) = self.surfaces.get(i).map(|s| &s.hits) else { return };
        let (bx, by, bw, bh) = hits.osk_button;
        if x >= bx && x < bx + bw && y >= by && y < by + bh {
            self.toggle_keyboard();
        } else if let Some(cap) = self.kb.hit(&hits.keys, x, y) {
            self.press_cap(cap);
        }
    }

    fn toggle_keyboard(&mut self) {
        if self.kb.shown {
            self.kb.hide();
        } else {
            self.kb.shown = true;
        }
        self.redraw_all();
    }

    /// A key of the on-screen keyboard: what it types goes where a key of the real keyboard goes.
    fn press_cap(&mut self, cap: osk::Cap) {
        match self.kb.press(cap) {
            Some(k) => self.apply_key(k),
            // Shift or the symbols page: the keys change
            None => self.redraw_all(),
        }
    }

    /// The window's parts for a screen reader: the keyboard's button and, while it shows, its keys by name.
    fn shown(&self) -> a11y::Shown {
        let keys = self.surfaces.first().map(|s| s.hits.keys.iter().map(|p| self.kb.name(p.cap)).collect()).unwrap_or_default();
        a11y::Shown { osk: self.kb.shown, keys, ..a11y::Shown::locked(&self.user) }
    }

    fn redraw_all(&mut self) {
        for i in 0..self.surfaces.len() {
            self.draw(i);
        }
    }

    fn draw(&mut self, idx: usize) {
        let (w, h) = (self.surfaces[idx].w, self.surfaces[idx].h);
        if w == 0 || h == 0 || self.surfaces[idx].in_flight >= MAX_IN_FLIGHT {
            return;
        }
        let Some(mut pix) = Pixmap::new(w, h) else { return };
        self.surfaces[idx].hits = self.paint(&mut pix);
        if idx == 0 {
            // (sent on only when it changed)
            let shown = self.shown();
            self.a11y.show(shown);
            #[cfg(feature = "test-auth")]
            self.write_test_keymap();
        }
        // a shared-memory buffer holding the picture, handed to the compositor
        let stride = w * 4;
        let size = (stride * h) as usize;
        let Ok(fd) = rustix::fs::memfd_create(c"yggdrasil-lock", rustix::fs::MemfdFlags::CLOEXEC) else { return };
        if rustix::fs::ftruncate(&fd, size as u64).is_err() {
            return;
        }
        let file = std::fs::File::from(fd);
        let Ok(mut map) = (unsafe { MmapMut::map_mut(&file) }) else { return };
        // tiny-skia is premultiplied RGBA; the Argb8888 buffer wants BGRA bytes
        for (dst, src) in map.as_chunks_mut::<4>().0.iter_mut().zip(pix.data().as_chunks::<4>().0) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        let pool = self.shm.create_pool(file.as_fd(), size as i32, &self.qh, ());
        let buf = pool.create_buffer(0, w as i32, h as i32, stride as i32, wl_shm::Format::Argb8888, &self.qh, idx);
        pool.destroy();
        let s = &mut self.surfaces[idx];
        s.in_flight += 1;
        s.wl.attach(Some(&buf), 0, 0);
        s.wl.damage_buffer(0, 0, w as i32, h as i32);
        s.wl.commit();
    }

    /// Tests only: the first screen's keyboard button and keys, `NAME<TAB>X<TAB>Y` (their middles), for a test to click.
    #[cfg(feature = "test-auth")]
    fn write_test_keymap(&self) {
        let (Some(path), Some(s)) = (&self.test_keymap, self.surfaces.first()) else { return };
        let mid = |r: (f32, f32, f32, f32)| (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        let mut text = String::new();
        let (x, y) = mid(s.hits.osk_button);
        text.push_str(&format!("button\t{x:.0}\t{y:.0}\n"));
        for p in &s.hits.keys {
            let (x, y) = mid(p.rect);
            text.push_str(&format!("{}\t{x:.0}\t{y:.0}\n", self.kb.name(p.cap)));
        }
        let tmp = path.with_extension("new");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    fn paint(&mut self, pix: &mut Pixmap) -> design::Hits {
        let key = (pix.width(), pix.height());
        if !self.walls.contains_key(&key) {
            if let Some(w) = self.wallpaper.as_ref().and_then(|w| design::cover(w, key.0, key.1)) {
                if let Some(b) = design::blur(&w) {
                    self.walls.insert(key, (w, b));
                }
            }
        }
        let (time, date) = design::clock_text();
        let scene = design::Scene {
            fonts: &self.fonts,
            user: &self.user,
            dots: self.lock_state.dots(),
            waiting: self.lock_state.waiting(Instant::now()),
            message: &self.lock_state.message,
            hint: false,
            time,
            date,
            greeting: design::greeting(design::current_hour()),
            wall: self.walls.get(&key).map(|w| &w.0),
            blurred: self.walls.get(&key).map(|w| &w.1),
            avatar: self.avatar.as_ref(),
            initials: self.initials.as_deref(),
            accent: design::accent(),
            power: &[],
            field_focus: true,
            look: self.look,
        };
        design::paint_all(self.design, pix, &scene, &self.kb)
    }
}

fn user_name() -> String {
    std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| {
        let mut buf = vec![0u8; 4096];
        let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
        let mut res: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut res) };
        if rc == 0 && !res.is_null() {
            unsafe { std::ffi::CStr::from_ptr(pw.pw_name) }.to_string_lossy().into_owned()
        } else {
            String::new()
        }
    })
}

/// `yggdrasil-lock --preview DESIGN --out FILE [--size 1280x720] [--typed N] [--message TEXT] [--keyboard]`: draw a design into a
/// picture (with the on-screen keyboard shown: `--keyboard`); nothing is locked.
fn preview(args: &[String]) -> ! {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let Some(d) = get("--preview").and_then(|n| design::Design::parse(&n)) else { die("unknown design (split, classic, zen, poster)") };
    let out = get("--out").unwrap_or_else(|| die("--out FILE is needed"));
    let (w, h) = get("--size")
        .and_then(|s| s.split_once('x').map(|(a, b)| (a.parse().unwrap_or(1280), b.parse().unwrap_or(720))))
        .unwrap_or((1280u32, 720u32));
    let fonts = draw::Fonts::load().unwrap_or_else(|| die("no fonts found"));
    let wall = get("--wallpaper")
        .map(std::path::PathBuf::from)
        .or_else(design::wallpaper_path)
        .and_then(|p| design::load_picture(&p))
        .and_then(|p| design::cover(&p, w, h));
    let blurred = wall.as_ref().and_then(design::blur);
    let avatar = design::avatar_path().and_then(|p| design::load_picture(&p));
    let (time, date) = design::clock_text();
    let user = get("--user").unwrap_or_else(user_name);
    let message = get("--message").unwrap_or_default();
    let initials = design::initials(&design::full_name(&user), &user);
    let scene = design::Scene {
        fonts: &fonts,
        user: &user,
        dots: get("--typed").and_then(|n| n.parse().ok()).unwrap_or(0),
        waiting: false,
        message: &message,
        hint: false,
        time,
        date,
        greeting: design::greeting(design::current_hour()),
        wall: wall.as_ref(),
        blurred: blurred.as_ref(),
        avatar: avatar.as_ref(),
        initials: initials.as_deref(),
        accent: design::accent(),
        power: &[],
        field_focus: true,
        look: design::Look::default(),
    };
    let mut pix = Pixmap::new(w, h).unwrap_or_else(|| die("bad size"));
    let kb = osk::Keyboard { shown: args.iter().any(|a| a == "--keyboard"), ..Default::default() };
    design::paint_all(d, &mut pix, &scene, &kb);
    pix.save_png(&out).unwrap_or_else(|e| die(&format!("cannot write {out}: {e}")));
    std::process::exit(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--preview") {
        preview(&args);
    }
    let conn = match Connection::connect_to_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("yggdrasil-lock: no Wayland display: {e}");
            std::process::exit(2);
        }
    };
    let (globals, queue) = match registry_queue_init::<App>(&conn) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("yggdrasil-lock: {e}");
            std::process::exit(2);
        }
    };
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 1..=6, ()).unwrap_or_else(|_| die("no wl_compositor"));
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).unwrap_or_else(|_| die("no wl_shm"));
    let _seat: WlSeat = globals.bind(&qh, 1..=7, ()).unwrap_or_else(|_| die("no wl_seat"));
    let manager: ExtSessionLockManagerV1 =
        globals.bind(&qh, 1..=1, ()).unwrap_or_else(|_| die("the compositor does not offer ext-session-lock-v1"));
    let outputs: Vec<WlOutput> = globals.contents().with_list(|l| {
        l.iter()
            .filter(|g| g.interface == "wl_output")
            .map(|g| globals.registry().bind::<WlOutput, _, _>(g.name, g.version.min(4), &qh, ()))
            .collect()
    });
    let fonts = draw::Fonts::load().unwrap_or_else(|| die("no fonts found (fc-match sans-serif)"));

    #[cfg(feature = "test-auth")]
    let authenticator: Box<dyn Authenticator> = Box::new(auth::Fake);
    #[cfg(not(feature = "test-auth"))]
    let authenticator: Box<dyn Authenticator> = Box::new(auth::WithDistress {
        inner: auth::Pam { service: std::env::var("YGGDRASIL_LOCK_PAM").unwrap_or_else(|_| "login".into()) },
    });

    // Lock first, then cover every output with a lock surface (the compositor says "locked" once they are shown).
    let lock = manager.lock(&qh, ());
    let (click_tx, clicks) = channel::<a11y::Clicked>();
    let mut app = App {
        qh: qh.clone(),
        conn: conn.clone(),
        shm,
        lock: lock.clone(),
        surfaces: vec![],
        locked: false,
        lock_state: Lock::default(),
        xkb: None,
        keyboard: None,
        pointer: None,
        touch: None,
        pointer_at: None,
        kb: osk::Keyboard::default(),
        auth: authenticator,
        a11y: a11y::A11y::new(a11y::Shown::locked(&user_name()), Some(click_tx)),
        initials: design::initials(&design::full_name(&user_name()), &user_name()),
        user: user_name(),
        fonts,
        design: design::chosen(),
        look: design::Look::own(),
        wallpaper: design::wallpaper_path().and_then(|p| design::load_picture(&p)),
        avatar: design::avatar_path().and_then(|p| design::load_picture(&p)),
        walls: Default::default(),
        done: None,
        #[cfg(feature = "test-auth")]
        test_keys: std::env::var("YGGDRASIL_LOCK_TEST_KEYS").ok().map(|k| (Instant::now(), k)),
        #[cfg(feature = "test-auth")]
        test_keymap: std::env::var_os("YGGDRASIL_LOCK_TEST_KEYMAP").map(std::path::PathBuf::from),
    };
    for (i, out) in outputs.iter().enumerate() {
        let wl = compositor.create_surface(&qh, ());
        lock.get_lock_surface(&wl, out, &qh, i);
        app.surfaces.push(LockSurf { wl, w: 0, h: 0, in_flight: 0, hits: Default::default() });
    }
    if app.surfaces.is_empty() {
        lock.unlock_and_destroy();
        let _ = conn.roundtrip();
        die("no outputs to lock");
    }

    let mut event_loop: EventLoop<App> = EventLoop::try_new().unwrap_or_else(|_| die("no event loop"));
    let signal = event_loop.get_signal();
    WaylandSource::new(conn.clone(), queue).insert(event_loop.handle()).unwrap_or_else(|_| die("cannot watch the Wayland connection"));
    // a screen reader's click on the keyboard's button or a key
    event_loop
        .handle()
        .insert_source(clicks, |e, _, app| match e {
            ChanEvent::Msg(a11y::Clicked::Osk) if app.locked => app.toggle_keyboard(),
            ChanEvent::Msg(a11y::Clicked::Key(i)) if app.locked && app.kb.shown => {
                if let Some(cap) = app.surfaces.first().and_then(|s| s.hits.keys.get(i)).map(|p| p.cap) {
                    app.press_cap(cap);
                }
            }
            _ => {}
        })
        .unwrap_or_else(|_| die("no channel"));
    // in tablet mode with no keyboard plugged in, the keyboard shows at once: the tablet watcher knows (asked off this
    // thread, so the lock never waits for it)
    let (wants_tx, wants) = channel::<bool>();
    std::thread::spawn(move || {
        let _ = wants_tx.send(tablet_wants_keyboard());
    });
    event_loop
        .handle()
        .insert_source(wants, |e, _, app| {
            if let ChanEvent::Msg(true) = e {
                if !app.kb.shown {
                    app.kb.shown = true;
                    app.redraw_all();
                }
            }
        })
        .unwrap_or_else(|_| die("no channel"));
    // the clock
    event_loop
        .handle()
        .insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, app| {
            if app.locked {
                app.redraw_all();
                #[cfg(feature = "test-auth")]
                if let Some((_, keys)) = app.test_keys.take() {
                    for c in keys.chars() {
                        let k = if c == '\n' {
                            Key::Enter
                        } else if c == '\u{8}' {
                            Key::Backspace
                        } else {
                            Key::Char(c)
                        };
                        app.apply_key(k);
                    }
                }
            }
            TimeoutAction::ToDuration(Duration::from_secs(1))
        })
        .unwrap_or_else(|_| die("no timer"));
    let status = loop {
        if event_loop.dispatch(Some(Duration::from_millis(200)), &mut app).is_err() {
            break 1;
        }
        if let Some(code) = app.done {
            break code;
        }
        let _ = &signal;
    };
    std::process::exit(status);
}

/// The tablet watcher's word on whether the on-screen keyboard is wanted now (a 2-in-1 folded into a tablet with no keyboard
/// plugged in: laptop::tablet, `keyboard?` on its socket in the runtime folder). No watcher, or no answer within a second: no.
fn tablet_wants_keyboard() -> bool {
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).filter(|p| p.is_absolute()) else {
        return false;
    };
    let sock = run.join("yggdrasil-tablet.sock");
    yggdrasil_wm::sock::ours(&sock)
        && yggdrasil_wm::sock::request(&sock, b"keyboard?\n", Duration::from_secs(1)).is_some_and(|a| a.trim() == "yes")
}

fn die(msg: &str) -> ! {
    eprintln!("yggdrasil-lock: {msg}");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_clock_has_two_parts() {
        let (t, d) = crate::design::clock_text();
        assert_eq!(t.len(), 5);
        assert!(d.contains(' '));
    }
}
