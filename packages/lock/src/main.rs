//! yggdrasil-lock: the screen locker.
//!
//!   yggdrasil-lock          lock the screen now; returns (exit 0) when the right password was typed
//!   yggdrasil-lock --help   what else it can do; nothing is locked
//!
//! It speaks the standard Wayland session-lock protocol (`ext-session-lock-v1`): the compositor shows nothing of the session
//! except what this program draws, and keeps the session locked even if this program crashes or is killed. A password is checked
//! through PAM (see auth.rs), on a thread of its own while the lock screen goes on (check.rs); Escape clears what was typed;
//! a few wrong passwords in a row make you wait. Only the right password unlocks: nothing else, no lack of screens either, asks
//! the compositor to. What the compositor sends is read on another thread (events.rs), whatever this one is at.
//!
//! Split, Classic, Mist and Zen rest until somebody is there: the wallpaper and the clock, without the sign-in. A key, a click, a
//! tap or a scroll brings the sign-in, and Escape in the empty field, or half a minute of nothing, sends it away again (rest.rs).
//! The password is taken in both alike: the key that wakes the lock screen is its first. Nothing is looked at every so often: what
//! the lock waits for wakes it, the clock's next minute (tick.rs) among it.
//!
//! The screens are followed for as long as it runs: one that comes gets a lock surface at once, one that goes takes its own with
//! it, and with none left the lock waits for the next. What was typed, the message and the on-screen keyboard are the lock's, not
//! a screen's: they show on whichever is there.
//!
//! The on-screen keyboard (osk.rs, YGG-32): the button beside the field shows or hides a keyboard the lock draws itself, whose
//! keys a click or a tap presses; in tablet mode with no keyboard plugged in it shows as the screen locks, or with the sign-in where
//! the lock screen rests (the tablet watcher's answer, `tablet_wants_keyboard`).
//!
//! Exit status: 0 unlocked, 1 the lock ended without an unlock (the compositor refused or ended it), 2 setup problem.

mod a11y;
// the test build checks passwords with a stand-in: PAM's half is left unused there
#[cfg_attr(feature = "test-auth", allow(dead_code))]
mod auth;
mod check;
mod daywall;
mod design;
mod draw;
mod events;
mod names;
#[allow(dead_code)]
mod opening;
mod osk;
mod pace;
mod pair;
mod rain;
mod readable;
mod real;
mod rest;
mod state;
mod tick;
mod wall;

use std::os::fd::AsFd;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use calloop::channel::{channel, Event as ChanEvent};
use calloop::generic::Generic;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction};
use memmap2::MmapMut;
use tiny_skia::Pixmap;
use wayland_client::backend::WaylandError;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_callback::{self, WlCallback},
    wl_compositor::WlCompositor,
    wl_keyboard::{self, WlKeyboard},
    wl_output::{self, WlOutput},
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
use zeroize::Zeroizing;

use auth::Authenticator;
use check::Check;
use opening::{Leaf, Opening, Screen};
use pace::{Due, Pace, Turn};
use pair::Pair;
use rain::Rain;
use rest::{Stage, Watch};
use state::{Action, Key, Lock};

/// A screen and its lock surface.
struct LockSurf {
    /// What its events and its buffers' know it by: its place in `surfaces` changes when a screen before it goes.
    id: u64,
    /// The screen's global in the registry, which says when it goes.
    name: u32,
    output: WlOutput,
    /// The compositor's name for it ("DP-1").
    called: Option<String>,
    wl: WlSurface,
    role: ExtSessionLockSurfaceV1,
    w: u32,
    h: u32,
    real: real::Real,
    /// Something changed: it is painted at the end of a turn of the loop, once for all that the turn brought, when `pace` says so.
    due: Due,
    pace: Pace,
    falling: Option<Falling>,
    /// How far it is between the rest and the sign-in (rest.rs), and what it showed last of that.
    stage: Stage,
    at: f32,
    pictures: Pictures,
    /// Pictures handed to the compositor that it has not given back yet.
    in_flight: Vec<WlBuffer>,
    /// Where its keyboard button and keys were last drawn, for clicks and taps.
    hits: design::Hits,
}

/// The finished pictures of a design in two parts, for one screen and for what `App::words` says. They are kept as long as they are of
/// use: at rest the rest and the sign-in's, so that it can come at once, and with the sign-in up only that.
#[derive(Default)]
struct Pictures {
    rest: Option<Rc<Pixmap>>,
    ground: Option<Ground>,
    /// The sign-in with what is typed, while it comes or goes, and the two buffers for that.
    full: Option<Pixmap>,
    way: Option<Way>,
    /// The ground is on the screen, whole: what is typed changes only its part (`design::Place::part`).
    shown: bool,
}

/// The sign-in without what is typed.
struct Ground {
    picture: Rc<Pixmap>,
    place: design::Place,
    /// The on-screen keyboard shows in it.
    keyboard: bool,
}

struct Way {
    frames: Pair,
    /// Which of the two hold what lies outside the part that changes.
    filled: [bool; 2],
}

impl Pictures {
    fn ready(&self, keyboard: bool) -> bool {
        self.rest.is_some() && self.ground.as_ref().is_some_and(|g| g.keyboard == keyboard)
    }

    /// They say something that is past.
    fn forget(&mut self) {
        // (the buffers stay, one of them may be on the screen)
        *self = Pictures { way: self.way.take(), ..Default::default() };
        if let Some(w) = &mut self.way {
            w.filled = [false; 2];
        }
    }
}

impl LockSurf {
    /// What its wallpaper is kept by.
    fn wall_key(&self) -> [u32; 4] {
        let (w, h) = self.real.points((self.w, self.h));
        [self.w, self.h, w, h]
    }
}

/// A picture for each change, each in a buffer of its own that is destroyed when the compositor gives it back. One that does not
/// give them back (a screen switched off may draw nothing until it is on again) would gather a screenful with each;
/// with this many still out, the next one waits.
const MAX_IN_FLIGHT: usize = 3;

/// How long the lock screen waits for its wallpaper before it comes without.
const WALLPAPER: Duration = Duration::from_secs(2);
/// The falling characters of one screen, while they fall (rain.rs).
struct Falling {
    frames: Pair,
    rain: Rain,
    /// The clock and the field, painted when they change.
    over: rain::Layer,
    /// When they last fell on.
    last: Instant,
}

/// What a design says, apart from what stays as it is: it is painted anew when this changes.
#[derive(Clone, PartialEq)]
struct Words {
    time: String,
    date: String,
    greeting: String,
    dots: usize,
    message: String,
    hint: bool,
    waiting: bool,
    accent: draw::Rgba,
    evening: bool,
}

impl Words {
    /// Without what is typed and what is said of it: `design::ground` says the rest.
    fn still(&self) -> Words {
        Words { dots: 0, message: String::new(), hint: false, waiting: false, ..self.clone() }
    }
}

struct App {
    qh: QueueHandle<App>,
    handle: LoopHandle<'static, App>,
    conn: Connection,
    compositor: WlCompositor,
    shm: WlShm,
    lock: ExtSessionLockV1,
    /// One for each screen; what is shown to screen readers is the first one's.
    surfaces: Vec<LockSurf>,
    /// The id the next one gets (never one used before).
    next_id: u64,
    locked: bool,
    lock_state: Lock,
    xkb: Option<xkb::State>,
    keyboard: Option<WlKeyboard>,
    /// The pointer and the touchscreen: only for the on-screen keyboard and its button.
    pointer: Option<WlPointer>,
    touch: Option<WlTouch>,
    /// The lock surface the pointer is over (its id), and where.
    pointer_at: Option<(u64, f64, f64)>,
    /// The on-screen keyboard (osk.rs).
    kb: osk::Keyboard,
    /// To the thread that checks passwords, and the check it is at (check.rs).
    passwords: mpsc::Sender<Zeroizing<String>>,
    checking: Option<Check>,
    /// The name it shows (names.rs).
    user: String,
    /// Drawn in place of a missing account picture.
    initials: Option<String>,
    fonts: draw::Fonts,
    design: design::Design,
    characters: Option<design::Characters>,
    /// The characters fall (not with Reduce motion).
    moving: bool,
    /// Whether the sign-in is up (rest.rs), and whether it moves as it comes and goes (not with Reduce motion).
    watch: Watch,
    may_move: bool,
    /// What the screens say, read when one of them is painted.
    words: Option<Words>,
    /// The design opens to the desktop (not with Reduce motion), and with what: there once a password is checked.
    opens: bool,
    opening: Option<Opening>,
    /// The falling characters' clock and field in it, for each screen.
    over: Vec<rain::Layer>,
    /// The text size and high contrast this account chose in Settings > Accessibility (its own panel.conf, read as it locks).
    look: design::Look,
    wallpaper: Option<daywall::Lit>,
    /// The minute in which the light was last looked at, and where a thread sends the one of now (None: none is at it).
    looked: i64,
    /// It looks different by now, and nobody has made that yet.
    past: bool,
    light: Option<calloop::channel::Sender<daywall::Renewed>>,
    avatar: Option<Pixmap>,
    /// The wallpaper scaled to a screen's size, by size and by the screen's own points.
    walls: std::collections::HashMap<[u32; 4], daywall::Pictures>,
    /// Set when the program should end, with its exit status.
    done: Option<i32>,
    /// The lock screen for screen readers (YGG-27).
    a11y: a11y::A11y,
    /// Tests only (feature `test-auth`): keys to type by themselves once the screen is locked, from YGGDRASIL_LOCK_TEST_KEYS.
    #[cfg(feature = "test-auth")]
    test_keys: Option<(Instant, String)>,
    /// Tests only (feature `test-auth`): where the first screen's keyboard button and keys are written down as they are drawn
    /// (`NAME<TAB>X<TAB>Y`, their middles), from YGGDRASIL_LOCK_TEST_KEYMAP, so a test can click them, with what the screen says
    /// (`message<TAB>TEXT`) and how many characters its field shows (`dots<TAB>N`).
    #[cfg(feature = "test-auth")]
    test_keymap: Option<std::path::PathBuf>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        app: &mut Self,
        registry: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_registry::Event::Global { name, interface, version } if interface == WlOutput::interface().name => {
                app.screen_came(registry, name, version);
            }
            wl_registry::Event::GlobalRemove { name } => app.screen_went(name),
            _ => {}
        }
    }
}
delegate_noop!(App: WlCompositor);
delegate_noop!(App: ignore WlShm);
delegate_noop!(App: ignore WlShmPool);
delegate_noop!(App: ignore WlSurface);
delegate_noop!(App: ExtSessionLockManagerV1);

impl Dispatch<WlOutput, ()> for App {
    fn event(app: &mut Self, o: &WlOutput, e: wl_output::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(s) = app.surfaces.iter_mut().find(|s| s.output == *o) else { return };
        let was = s.wall_key();
        s.real.hear(&e);
        if s.wall_key() != was {
            s.pictures.forget();
            s.due = s.due.max(Due::Words);
        }
        if let wl_output::Event::Name { name } = e {
            s.called = Some(name);
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, u64> for App {
    fn event(app: &mut Self, b: &WlBuffer, e: wl_buffer::Event, id: &u64, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = e {
            b.destroy(); // each frame has its own buffer: it is done with once the compositor lets go
            if let Some(s) = app.surfaces.iter_mut().find(|s| s.id == *id) {
                s.in_flight.retain(|x| x != b);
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

/// One of the two pictures that the characters fall in, or that the sign-in comes in.
impl Dispatch<WlBuffer, (u64, usize)> for App {
    fn event(app: &mut Self, _: &WlBuffer, e: wl_buffer::Event, id: &(u64, usize), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = e {
            let Some(s) = app.surfaces.iter_mut().find(|s| s.id == id.0) else { return };
            let frames = s.falling.as_mut().map(|f| &mut f.frames).or(s.pictures.way.as_mut().map(|w| &mut w.frames));
            if let Some(f) = frames {
                f.released(id.1);
            }
        }
    }
}

/// The compositor is ready for a surface's next frame (pace.rs).
impl Dispatch<WlCallback, (u64, u32)> for App {
    fn event(app: &mut Self, _: &WlCallback, e: wl_callback::Event, id: &(u64, u32), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = e {
            let Some(s) = app.surfaces.iter_mut().find(|s| s.id == id.0) else { return };
            if s.pace.answered(id.1, Instant::now()) {
                if s.due == Due::Light {
                    s.due = Due::Nothing;
                }
                app.renew_light();
            }
        }
    }
}

/// The compositor's word that it has seen the unlock (`App::checked`): only now may this program end.
impl Dispatch<WlCallback, ()> for App {
    fn event(app: &mut Self, _: &WlCallback, e: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = e {
            app.done = Some(0);
        }
    }
}

impl Dispatch<ExtSessionLockSurfaceV1, u64> for App {
    fn event(
        app: &mut Self,
        ls: &ExtSessionLockSurfaceV1,
        e: ext_session_lock_surface_v1::Event,
        id: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure { serial, width, height } = e {
            let Some(i) = app.surfaces.iter().position(|s| s.id == *id) else { return };
            ls.ack_configure(serial);
            // (the size it has: the compositor asks whether the lock screen still answers)
            if (app.surfaces[i].w, app.surfaces[i].h) == (width, height) {
                return;
            }
            (app.surfaces[i].w, app.surfaces[i].h) = (width, height);
            // (what was handed over is for another size)
            app.surfaces[i].falling = None;
            app.surfaces[i].pictures = Pictures::default();
            app.surfaces[i].pace.resized();
            app.opening = None;
            app.drop_old_walls();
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
                app.pointer_at = app.surfaces.iter().find(|s| s.wl == surface).map(|s| (s.id, surface_x, surface_y));
            }
            wl_pointer::Event::Leave { .. } => app.pointer_at = None,
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                if let Some(p) = &mut app.pointer_at {
                    (p.1, p.2) = (surface_x, surface_y);
                }
            }
            // (a click that brings the sign-in presses nothing in it)
            wl_pointer::Event::Button { button, state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. } => {
                let left = button == 0x110;
                if let Some((id, x, y)) = app.pointer_at.filter(|_| !app.somebody() && left) {
                    app.click(id, x as f32, y as f32);
                }
            }
            // the wheel, and two fingers on a trackpad
            wl_pointer::Event::Axis { value, .. } if value != 0.0 => {
                app.somebody();
            }
            _ => {}
        }
    }
}

impl Dispatch<WlTouch, ()> for App {
    fn event(app: &mut Self, _: &WlTouch, e: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // a tap: the finger down presses what is under it (moves and lifts do nothing)
        if let wl_touch::Event::Down { surface, x, y, .. } = e {
            if app.somebody() {
                return;
            }
            if let Some(id) = app.surfaces.iter().find(|s| s.wl == surface).map(|s| s.id) {
                app.click(id, x as f32, y as f32);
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
    /// A screen is there, `name` its global: it gets a lock surface, drawn once the compositor has said its size. One that came
    /// after the list of globals was read is in it and told as well: the second time nothing is done.
    fn screen_came(&mut self, registry: &wl_registry::WlRegistry, name: u32, version: u32) {
        if self.surfaces.iter().any(|s| s.name == name) {
            return;
        }
        self.opening = None;
        let output = registry.bind::<WlOutput, _, _>(name, version.min(4), &self.qh, ());
        let wl = self.compositor.create_surface(&self.qh, ());
        let id = self.next_id;
        self.next_id += 1;
        let role = self.lock.get_lock_surface(&wl, &output, &self.qh, id);
        self.surfaces.push(LockSurf {
            id,
            name,
            output,
            called: None,
            wl,
            role,
            w: 0,
            h: 0,
            real: Default::default(),
            due: Due::Nothing,
            pace: Pace::default(),
            in_flight: vec![],
            falling: None,
            stage: Stage::standing(self.watch.up, Instant::now()),
            at: -1.0,
            pictures: Pictures::default(),
            hits: Default::default(),
        });
    }

    /// A screen went: its lock surface and everything kept for it go too, and the first one left is what screen readers see. With
    /// none left the session stays locked, and the lock waits for a screen.
    fn screen_went(&mut self, name: u32) {
        let Some(i) = self.surfaces.iter().position(|s| s.name == name) else { return };
        let gone = self.surfaces.remove(i);
        gone.role.destroy();
        gone.wl.destroy();
        for b in gone.in_flight {
            b.destroy();
        }
        if gone.output.version() >= 3 {
            gone.output.release();
        }
        self.opening = None;
        self.pointer_at = self.pointer_at.filter(|p| p.0 != gone.id);
        self.drop_old_walls();
        self.redraw_all();
    }

    /// The wallpaper is kept at the sizes of the screens that are there.
    fn drop_old_walls(&mut self) {
        let surfaces = &self.surfaces;
        self.walls.retain(|size, _| surfaces.iter().any(|s| s.wall_key() == *size));
    }

    /// The clock's tick: the wallpaper may look different by now. Whether anybody sees it is asked first (pace.rs).
    fn look_at_light(&mut self) {
        // (while a thread is at it there is nothing to ask)
        if self.light.is_none() {
            return;
        }
        self.past |= self.wallpaper.as_ref().is_some_and(|w| w.is_past(&mut self.looked));
        if self.past {
            self.surfaces.iter_mut().for_each(|s| s.due = s.due.max(Due::Light));
        }
    }

    /// Has the light of now made, when the one that is shown is past. For a screen that is lit, and never in the dark.
    fn renew_light(&mut self) {
        let Some(lit) = self.wallpaper.as_ref().filter(|_| self.past) else { return };
        let Some(tell) = self.light.take() else { return };
        self.past = false;
        let (path, keys, soft) = (lit.path.clone(), self.walls.keys().copied().collect(), self.design.softens());
        std::thread::spawn(move || drop(tell.send(daywall::renew(&path, keys, soft))));
    }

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
                // (Shift, an arrow: somebody is there all the same)
                None => {
                    self.somebody();
                    return;
                }
            },
        };
        self.press(k);
    }

    /// Somebody pressed a key, on the keyboard or on the on-screen one. At rest it brings the sign-in and is the first of the password.
    /// Escape with nothing to clear sends the sign-in away.
    fn press(&mut self, k: Key) {
        if k == Key::Escape && self.watch.may_go(&self.lock_state, self.checking.is_some(), Instant::now()) {
            self.go_to_rest();
            return;
        }
        self.somebody();
        self.apply_key(k);
    }

    /// Somebody is there. True: the sign-in was not up, and comes. Where its pictures are not there yet it is there at once.
    fn somebody(&mut self) -> bool {
        let now = Instant::now();
        if !self.locked || !self.watch.somebody(now) {
            return false;
        }
        for i in 0..self.surfaces.len() {
            let long = self.way_time(i);
            self.surfaces[i].stage.go(true, long, now);
        }
        self.redraw_all();
        true
    }

    /// How long this screen's sign-in takes to come or go: no time where nobody sees it or its pictures are not made.
    fn way_time(&self, idx: usize) -> Duration {
        let s = &self.surfaces[idx];
        match self.design {
            _ if !self.may_move || s.pace.is_dark(Instant::now()) || !s.pictures.ready(self.kb.shown) => Duration::ZERO,
            design::Design::Zen => rest::SHORT_WAY,
            _ => rest::WAY,
        }
    }

    /// The sign-in goes, and what it said last with it.
    fn go_to_rest(&mut self) {
        self.watch.up = false;
        self.lock_state.message.clear();
        for i in 0..self.surfaces.len() {
            if self.may_move && !self.surfaces[i].pace.is_dark(Instant::now()) {
                self.rest(i);
            }
        }
        let now = Instant::now();
        for i in 0..self.surfaces.len() {
            let long = self.way_time(i);
            self.surfaces[i].stage.go(false, long, now);
        }
        self.redraw_all();
    }

    /// What a key does once it is known. While a password is checked it is kept for the next try.
    fn apply_key(&mut self, k: Key) {
        match &mut self.checking {
            Some(c) => c.key(k),
            None => match self.lock_state.key(k, Instant::now()) {
                Action::Nothing => return,
                Action::Redraw => {}
                Action::Submit(password) => self.check(Zeroizing::new(password)),
            },
        }
        self.redraw_all();
    }

    /// Checks a password, off this thread: `checked` has the answer. One that takes long is told on the screen and to a screen
    /// reader.
    fn check(&mut self, password: Zeroizing<String>) {
        let since = Instant::now();
        self.checking = Some(Check::new(since));
        // (it fails only with the thread gone, which ends this program as it is told so)
        let _ = self.passwords.send(password);
        self.get_opening_ready();
        let _ = self.handle.insert_source(Timer::from_duration(check::SAID_AFTER), move |_, _, app| {
            if let Some(c) = app.checking.as_mut().filter(|c| c.since == since) {
                c.said = true;
                app.a11y.say(a11y::CHECKING, "dialog-information");
                app.redraw_all();
            }
            TimeoutAction::Drop
        });
    }

    /// The answer to the password checked. What was typed meanwhile is typed now: after a wrong one it is the next try.
    fn checked(&mut self, ok: bool) {
        // (a lock that has ended is not unlocked)
        let Some(c) = self.checking.take().filter(|_| self.done.is_none()) else { return };
        self.lock_state.result(ok, Instant::now());
        if ok {
            // the compositor must see the unlock before this program ends, and says so (`Dispatch<WlCallback>`). Until then
            // nothing is drawn, no key and no click counts
            self.open();
            self.lock.unlock_and_destroy();
            self.conn.display().sync(&self.qh, ());
            self.locked = false;
            self.surfaces.clear();
            return;
        }
        self.opening = None;
        self.somebody();
        self.a11y.say(a11y::WRONG, "dialog-warning");
        c.keys().for_each(|k| self.apply_key(k));
        self.redraw_all();
    }

    /// While a password is checked: what is shown as the lock screen opens, without the dots, since other programs can see it then.
    fn get_opening_ready(&mut self) {
        if !self.opens {
            return;
        }
        // (the keyboard is not a part of the doors: with it the whole picture fades)
        let apart = self.design == design::Design::Doors && !self.kb.shown;
        let words = Words { dots: 0, message: String::new(), waiting: false, ..self.words_now() };
        let (mut screens, mut pictures) = (vec![], vec![]);
        self.over.clear();
        for i in 0..self.surfaces.len() {
            let s = &self.surfaces[i];
            let (Some(name), size, key) = (s.called.clone(), (s.w, s.h), s.wall_key()) else { return };
            let parts = self.with_scene(key, words.clone(), true, |d, scene, kb| {
                if apart {
                    return design::doors_apart(scene, size.0, size.1);
                }
                let mut pix = Pixmap::new(size.0, size.1)?;
                design::paint_all(d, &mut pix, scene, kb);
                Some((pix, vec![]))
            });
            let Some((whole, leaves)) = parts else { return };
            let of = |((x, y), p): &((u32, u32), Pixmap)| Leaf { x: *x, y: *y, w: p.width(), h: p.height() };
            screens.push(Screen { name, size, leaves: leaves.iter().map(of).collect() });
            if self.moving {
                self.over.push(rain::Layer::new(whole));
            } else {
                pictures.push(std::iter::once(whole).chain(leaves.into_iter().map(|l| l.1)).collect::<Vec<_>>());
            }
        }
        let program = std::env::current_exe().map(|p| p.with_file_name("yggdrasil-splash"));
        let Some(o) = program.ok().and_then(|p| Opening::start(&p, screens)) else { return };
        let o = self.opening.insert(o);
        for (i, parts) in pictures.into_iter().enumerate() {
            for (k, p) in parts.into_iter().enumerate() {
                o.picture(i, k).copy_from_slice(rain::bgra(p).data());
            }
        }
    }

    /// The right password: the lock screen opens, over the desktop that is there with the unlock.
    fn open(&mut self) {
        let Some(mut o) = self.opening.take() else { return };
        if self.moving {
            // the characters where they are now
            let Some(atlas) = self.characters.as_ref().and_then(|c| c.atlas.as_ref()) else { return };
            for (i, (s, over)) in self.surfaces.iter().zip(&self.over).enumerate() {
                let Some(f) = &s.falling else { return };
                let to = o.picture(i, 0);
                rain::clear(to, rain::GROUND);
                f.rain.draw(atlas, to, (s.w, s.h), Some(over));
                over.draw(to);
            }
        }
        o.go();
    }

    /// A click or a tap at (x, y) on lock surface `id`: the keyboard's button shows or hides it, a key is pressed.
    fn click(&mut self, id: u64, x: f32, y: f32) {
        if !self.locked {
            return;
        }
        let Some(s) = self.surfaces.iter().find(|s| s.id == id) else { return };
        // (nobody presses what is not there yet, and a double tap wakes the lock screen like one)
        if s.at != 1.0 || !self.watch.takes_clicks(Instant::now()) {
            return;
        }
        let (bx, by, bw, bh) = s.hits.osk_button;
        if x >= bx && x < bx + bw && y >= by && y < by + bh {
            self.toggle_keyboard();
        } else if self.kb.shown {
            // the keys as the last press left them, painted yet or not
            if let Some(cap) = self.kb.hit(&self.kb.layout(s.w as f32, s.h as f32, self.look.text), x, y) {
                self.press_cap(cap);
            }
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
            Some(k) => self.press(k),
            // Shift or the symbols page: the keys change
            None => self.redraw_all(),
        }
    }

    /// The window's parts for a screen reader: the keyboard's button and, while it shows, its keys by name.
    fn shown(&self) -> a11y::Shown {
        let keys = self.surfaces.first().map(|s| s.hits.keys.iter().map(|p| self.kb.name(p.cap)).collect()).unwrap_or_default();
        a11y::Shown { osk: self.kb.shown && self.watch.up, keys, ..a11y::Shown::locked(&self.user) }
    }

    /// Something was pressed, or a message is there.
    fn redraw_all(&mut self) {
        self.surfaces.iter_mut().for_each(|s| s.due = Due::Pressed);
    }

    /// What the screens say may be another: the minute is over, or a wait.
    fn look_at_words(&mut self) {
        if self.words.as_ref() != Some(&self.words_now()) {
            self.surfaces.iter_mut().for_each(|s| s.due = s.due.max(Due::Words));
        }
    }

    /// Reads what the screens say, for painting them. Pictures that say something else are of no use any more.
    fn read_words(&mut self) {
        let words = self.words_now();
        if self.words.as_ref().map(Words::still) != Some(words.still()) {
            self.surfaces.iter_mut().for_each(|s| s.pictures.forget());
        }
        self.words = Some(words);
    }

    /// Paints the screens on which something changed or moves and that are ready for it (pace.rs), each handed over as it is ready.
    /// The newest first: it may show nothing of the lock yet. True: one was painted.
    fn draw_due(&mut self) -> bool {
        let (mut any, mut read) = (false, false);
        for i in (0..self.surfaces.len()).rev() {
            let now = Instant::now();
            let s = &mut self.surfaces[i];
            let moving = self.moving || s.stage.moves(now);
            if !s.stage.moves(now) && s.at != s.stage.at(now) {
                s.due = s.due.max(Due::Words); // (it has arrived)
            }
            let turn = s.pace.turn(now, s.due, moving);
            if turn == Turn::Paint && !read && (s.due != Due::Nothing || self.words.is_none()) {
                self.read_words();
                read = true;
            }
            let painted = match turn {
                Turn::Wait => continue,
                Turn::Ask => false,
                // (a picture that cannot be had now is tried again, `Pace::next`)
                Turn::Paint if !(if self.moving { self.draw_falling(i) } else { self.draw(i, now) }) => continue,
                Turn::Paint => true,
            };
            let s = &mut self.surfaces[i];
            if painted {
                (s.due, any) = (Due::Nothing, true);
            } else {
                // one pixel marked as changed: a refresh with nothing new may not be drawn at all, and then the answer is late
                s.wl.damage_buffer(0, 0, 1, 1);
            }
            let number = s.pace.ask(Instant::now(), painted);
            s.wl.frame(&self.qh, (s.id, number));
            s.wl.commit();
            // (an error stays with the connection: the loop's next flush has it too)
            let _ = self.conn.flush();
        }
        any
    }

    /// A screen at rest whose sign-in is not painted yet. It is, as soon as the rest is seen and there is nothing else to do, so that it
    /// can come at once.
    fn to_prepare(&self) -> Option<usize> {
        let wanted = |s: &LockSurf| s.at == 0.0 && s.due == Due::Nothing && s.pace.is_seen() && !s.pictures.ready(self.kb.shown);
        self.surfaces.iter().position(wanted).filter(|_| self.locked && !self.watch.up)
    }

    /// When the loop has to go on though nothing has happened: at rest never, but for the clock (tick.rs), which is not in here.
    fn next_wake(&self, now: Instant) -> Option<Instant> {
        let screens = self.surfaces.iter().filter_map(|s| s.pace.next(now, s.due, self.moving || s.stage.moves(now)));
        let waits = self.lock_state.wait_until().filter(|t| *t > now);
        let goes = self.watch.goes_at(&self.lock_state, self.checking.is_some()).filter(|_| self.locked);
        #[cfg(feature = "test-auth")]
        let goes = goes.into_iter().chain(self.test_keys.as_ref().filter(|_| self.locked).map(|(t, _)| *t));
        screens.chain(waits).chain(goes).min()
    }

    /// What is due by now of `next_wake`.
    fn look_at_time(&mut self) {
        let now = Instant::now();
        if self.words.as_ref().is_some_and(|w| w.waiting) && !self.lock_state.waiting(now) {
            self.look_at_words();
        }
        #[cfg(feature = "test-auth")]
        if self.locked && self.test_keys.as_ref().is_some_and(|(t, _)| *t <= now) {
            let keys = self.test_keys.take().map(|k| k.1).unwrap_or_default();
            keys.chars().for_each(|c| self.press(check::key_of(c)));
        }
        if self.locked && self.watch.goes_at(&self.lock_state, self.checking.is_some()).is_some_and(|t| t <= now) {
            self.go_to_rest();
        }
    }

    /// The design in the size of this screen, with where its keyboard button and keys are, and what a screen reader is told of it.
    fn picture(&mut self, idx: usize) -> Option<Pixmap> {
        let (key, words) = (self.surfaces[idx].wall_key(), self.words.clone()?);
        let (pix, hits) = if self.design.in_two_parts() {
            let g = self.ground(idx)?;
            let mut pix = (*g.picture).clone();
            let hits = self.with_scene(key, words, false, |_, scene, kb| design::over(&mut pix, scene, kb, &g.place));
            self.surfaces[idx].pictures.ground = Some(g);
            (pix, hits)
        } else {
            let mut pix = Pixmap::new(self.surfaces[idx].w, self.surfaces[idx].h)?;
            let hits = self.with_scene(key, words, true, |d, scene, kb| design::paint_all(d, &mut pix, scene, kb));
            (pix, hits)
        };
        self.surfaces[idx].hits = hits;
        self.tell(idx);
        Some(pix)
    }

    /// The sign-in without what is typed, taken out of the screen's pictures or painted: to be put back there.
    fn ground(&mut self, idx: usize) -> Option<Ground> {
        let (s, keyboard) = (&mut self.surfaces[idx], self.kb.shown);
        if let Some(g) = s.pictures.ground.take().filter(|g| g.keyboard == keyboard) {
            return Some(g);
        }
        s.pictures.shown = false;
        // (with the keyboard the way is one of the whole screen, without it of a part: the rest of it is painted anew)
        if let Some(w) = &mut s.pictures.way {
            w.filled = [false; 2];
        }
        let (key, (w, h)) = (s.wall_key(), (s.w, s.h));
        // (one picture for both, `design::place_on_rest`)
        let rest = if self.design == design::Design::Zen && !keyboard { self.rest(idx) } else { None };
        let words = self.words.clone()?;
        self.with_scene(key, words, true, |d, scene, kb| {
            if let Some((picture, place)) = rest.zip(design::place_on_rest(d, scene, kb, w, h)) {
                return Some(Ground { picture, place, keyboard });
            }
            let mut pix = Pixmap::new(w, h)?;
            let place = design::ground(d, &mut pix, scene, kb);
            Some(Ground { picture: Rc::new(pix), place, keyboard })
        })
    }

    fn rest(&mut self, idx: usize) -> Option<Rc<Pixmap>> {
        let s = &self.surfaces[idx];
        if s.pictures.rest.is_none() {
            let (key, words, mut pix) = (s.wall_key(), self.words.clone()?, Pixmap::new(s.w, s.h)?);
            self.with_scene(key, words, false, |d, scene, _| design::rest(d, &mut pix, scene));
            self.surfaces[idx].pictures.rest = Some(Rc::new(pix));
        }
        self.surfaces[idx].pictures.rest.clone()
    }

    /// `to_prepare`'s screen gets its sign-in's picture.
    fn prepare(&mut self) {
        let Some(i) = self.to_prepare() else { return };
        self.rest(i);
        let ground = self.ground(i);
        self.surfaces[i].pictures.ground = ground;
    }

    /// What a screen reader is told of the first screen.
    fn tell(&mut self, idx: usize) {
        if idx == 0 {
            // (sent on only when it changed)
            let shown = self.shown();
            self.a11y.show(shown);
            #[cfg(feature = "test-auth")]
            self.write_test_keymap();
        }
    }

    /// The next picture of the falling characters: false while the compositor still has both.
    fn draw_falling(&mut self, idx: usize) -> bool {
        let (now, size) = (Instant::now(), (self.surfaces[idx].w, self.surfaces[idx].h));
        if self.surfaces[idx].due != Due::Nothing || self.surfaces[idx].falling.is_none() {
            let Some(over) = self.picture(idx).map(rain::Layer::new) else { return false };
            let s = &mut self.surfaces[idx];
            s.due = Due::Nothing;
            if let Some(f) = &mut s.falling {
                f.over = over;
            } else {
                let Some(atlas) = self.characters.as_ref().and_then(|c| c.atlas.as_ref()) else { return false };
                let Some(frames) = Pair::new(&self.shm, &self.qh, size, |k| (s.id, k)) else { return false };
                s.falling = Some(Falling { frames, rain: Rain::new(atlas, size, rain::seed() ^ s.id), over, last: now });
            }
        }
        let s = &mut self.surfaces[idx];
        let (Some(f), Some(atlas)) = (&mut s.falling, self.characters.as_ref().and_then(|c| c.atlas.as_ref())) else { return false };
        let Some((buffer, bytes, _)) = f.frames.take() else { return false };
        // (after a dark screen they go on where they were)
        f.rain.fall(((now - f.last).as_secs_f32() / rain::FRAME.as_secs_f32()).round().clamp(1.0, 6.0));
        f.last = now;
        rain::clear(bytes, rain::GROUND);
        f.rain.draw(atlas, bytes, size, Some(&f.over));
        f.over.draw(bytes);
        s.wl.attach(Some(buffer), 0, 0);
        s.wl.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        s.at = 1.0;
        true
    }

    /// A design that stands still: its rest, the sign-in, or a frame on the way between them.
    fn draw(&mut self, idx: usize, now: Instant) -> bool {
        let s = &self.surfaces[idx];
        let ((w, h), at) = ((s.w, s.h), s.stage.at(now));
        if w == 0 || h == 0 {
            return false;
        }
        if at > 0.0 && at < 1.0 {
            return self.draw_between(idx, at);
        }
        if s.in_flight.len() >= MAX_IN_FLIGHT {
            return false;
        }
        let pix = if at == 0.0 {
            let Some(rest) = self.rest(idx) else { return false };
            self.surfaces[idx].hits = Default::default();
            self.tell(idx);
            rest
        } else {
            let Some(pix) = self.picture(idx) else { return false };
            Rc::new(pix)
        };
        let Some(buf) = self.buffer(idx, &pix) else { return false };
        let s = &mut self.surfaces[idx];
        s.wl.attach(Some(&buf), 0, 0);
        s.in_flight.push(buf);
        // what is typed changes a part of the picture that is there
        let place = s.pictures.ground.as_ref().filter(|_| s.pictures.shown && at == 1.0 && s.at == 1.0).map(|g| &g.place);
        let (x, y, dw, dh) = place.map_or((0.0, 0.0, w as f32, h as f32), |p| p.part(w as f32, h as f32));
        s.wl.damage_buffer(x as i32, y as i32, dw as i32, dh as i32);
        s.at = at;
        s.pictures.shown = at == 1.0;
        (s.pictures.full, s.pictures.way) = (None, None);
        // (Zen's is the sign-in's ground as well, and stays)
        if at == 1.0 && !matches!((&s.pictures.rest, &s.pictures.ground), (Some(r), Some(g)) if Rc::ptr_eq(r, &g.picture)) {
            s.pictures.rest = None;
        }
        true
    }

    /// A shared-memory buffer holding the picture, for the compositor.
    fn buffer(&self, idx: usize, pix: &Pixmap) -> Option<WlBuffer> {
        let (w, h) = (pix.width(), pix.height());
        let stride = w * 4;
        let size = (stride * h) as usize;
        let fd = rustix::fs::memfd_create(c"yggdrasil-lock", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        rustix::fs::ftruncate(&fd, size as u64).ok()?;
        let file = std::fs::File::from(fd);
        // SAFETY: nobody else writes into this file or makes it shorter: it has no name, and the compositor only reads it
        let mut map = unsafe { MmapMut::map_mut(&file) }.ok()?;
        rest::copy(&mut map, pix.data());
        let pool = self.shm.create_pool(file.as_fd(), size as i32, &self.qh, ());
        let buf = pool.create_buffer(0, w as i32, h as i32, stride as i32, wl_shm::Format::Argb8888, &self.qh, self.surfaces[idx].id);
        pool.destroy();
        Some(buf)
    }

    /// A frame of the sign-in's way, out of the finished pictures.
    fn draw_between(&mut self, idx: usize, at: f32) -> bool {
        let (size, id) = ((self.surfaces[idx].w, self.surfaces[idx].h), self.surfaces[idx].id);
        let Some(rest) = self.rest(idx) else { return false };
        if self.surfaces[idx].due != Due::Nothing || self.surfaces[idx].pictures.full.is_none() {
            let Some(full) = self.picture(idx) else { return false };
            self.surfaces[idx].pictures.full = Some(full);
        }
        let s = &mut self.surfaces[idx];
        let p = &mut s.pictures;
        if p.way.is_none() {
            p.way = Pair::new(&self.shm, &self.qh, size, |k| (id, k)).map(|frames| Way { frames, filled: [false; 2] });
        }
        let (Some(way), Some(full), Some(ground)) = (&mut p.way, &p.full, &p.ground) else { return false };
        let Some((buffer, bytes, k)) = way.frames.take() else { return false };
        let (w, h) = (size.0 as f32, size.1 as f32);
        // (above the keyboard the design is another picture altogether)
        let whole = (0.0, 0.0, w, h);
        let (area, how) = match (self.design, ground.keyboard) {
            (design::Design::Split, false) => (ground.place.pane(w, h).unwrap_or(whole), rest::Way::Slide),
            (design::Design::Zen, false) => (ground.place.part(w, h), rest::Way::Fade),
            _ => (whole, rest::Way::Fade),
        };
        let part = rest::Part { x: area.0 as usize..(area.0 + area.2) as usize, y: area.1 as usize..(area.1 + area.3) as usize };
        let filled = std::mem::replace(&mut way.filled[k], true);
        if !filled && area != whole {
            rest::copy(bytes, rest.data());
        }
        rest::frame(bytes, (rest.data(), full.data()), size.0 as usize, &part, how, at);
        s.wl.attach(Some(buffer), 0, 0);
        let (x, y, dw, dh) = if filled { area } else { whole };
        s.wl.damage_buffer(x as i32, y as i32, dw as i32, dh as i32);
        s.at = at;
        true
    }

    /// Tests only: `test_keymap`'s file, for what was just drawn.
    #[cfg(feature = "test-auth")]
    fn write_test_keymap(&self) {
        let (Some(path), Some(s)) = (&self.test_keymap, self.surfaces.first()) else { return };
        let mid = |r: (f32, f32, f32, f32)| (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        let (dots, message, _) = self.field();
        let mut text = format!("message\t{message}\ndots\t{dots}\n");
        if self.watch.up {
            let (x, y) = mid(s.hits.osk_button);
            text.push_str(&format!("button\t{x:.0}\t{y:.0}\n"));
        }
        for p in &s.hits.keys {
            let (x, y) = mid(p.rect);
            text.push_str(&format!("{}\t{x:.0}\t{y:.0}\n", self.kb.name(p.cap)));
        }
        let tmp = path.with_extension("new");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    /// What the password's field shows: how many characters, the words at it, and whether those are a hint and no problem.
    fn field(&self) -> (usize, &str, bool) {
        match &self.checking {
            Some(c) => (c.dots(), if c.said { a11y::CHECKING } else { "" }, true),
            None => (self.lock_state.dots(), &self.lock_state.message, false),
        }
    }

    fn words_now(&self) -> Words {
        let (time, date) = design::clock_text();
        let (dots, message, hint) = self.field();
        Words {
            time,
            date,
            greeting: design::greeting(design::current_hour()),
            dots,
            message: message.to_string(),
            hint,
            waiting: self.lock_state.waiting(Instant::now()),
            accent: design::accent(Some(self.design)),
            evening: yggdrasil_conf::appearance::load().dark,
        }
    }

    /// `soft`: with the wallpaper out of focus too, where the design shows it so.
    fn with_scene<T>(
        &mut self,
        key: [u32; 4],
        words: Words,
        soft: bool,
        paint: impl FnOnce(design::Design, &design::Scene, &osk::Keyboard) -> T,
    ) -> T {
        if !self.walls.contains_key(&key) {
            if let Some(made) = self.wallpaper.as_ref().and_then(|w| daywall::make(&w.wall, key, false)) {
                self.walls.insert(key, made);
            }
        }
        if let Some((picture, blurred)) = self.walls.get_mut(&key).filter(|_| soft && self.design.softens()) {
            if blurred.is_none() {
                *blurred = design::blur(picture);
            }
        }
        let scene = design::Scene {
            fonts: &self.fonts,
            user: &self.user,
            dots: words.dots,
            waiting: words.waiting,
            message: &words.message,
            hint: words.hint,
            time: words.time,
            date: words.date,
            greeting: words.greeting,
            wall: self.walls.get(&key).map(|w| &w.0),
            blurred: self.walls.get(&key).and_then(|w| w.1.as_ref()),
            avatar: self.avatar.as_ref(),
            initials: self.initials.as_deref(),
            accent: words.accent,
            power: &[],
            drops: (0.0, 0.0),
            field_focus: true,
            look: self.look,
            characters: self.characters.as_ref(),
            falling: self.moving,
            evening: words.evening,
        };
        paint(self.design, &scene, &self.kb)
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

/// How ACCOUNT is shown.
fn named(fonts: &draw::Fonts, account: &str) -> names::Named {
    names::own(fonts, &std::fs::read_to_string("/etc/passwd").unwrap_or_default(), account)
}

const USAGE: &str = "yggdrasil-lock: lock the screen now, until the right password is typed\n\
    yggdrasil-lock --preview DESIGN --out FILE [--size 1280x720] [--typed N] [--message TEXT] [--user NAME] [--wallpaper FILE] \
    [--keyboard] [--rest]: draw a design into a picture; nothing is locked";

/// `--preview`: a design as a picture (with the on-screen keyboard shown: `--keyboard`; at rest, for a design that rests: `--rest`).
/// Falling characters stand still in it.
fn preview(args: &[String]) -> ! {
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let Some(d) = get("--preview").and_then(|n| design::Design::parse(&n)) else {
        die(&format!("unknown design ({})", yggdrasil_conf::lock::DESIGNS.map(|d| d.id).join(", ")))
    };
    let out = get("--out").unwrap_or_else(|| die("--out FILE is needed"));
    let (w, h) = get("--size")
        .and_then(|s| s.split_once('x').map(|(a, b)| (a.parse().unwrap_or(1280), b.parse().unwrap_or(720))))
        .unwrap_or((1280u32, 720u32));
    let fonts = draw::Fonts::load().unwrap_or_else(|| die("no fonts found"));
    let wall = get("--wallpaper")
        .map(std::path::PathBuf::from)
        .or_else(design::wallpaper_path)
        .and_then(|p| wall::Wall::load(&p))
        .and_then(|p| p.cover(w, h, (w, h)));
    let blurred = wall.as_ref().and_then(design::blur);
    let avatar = design::avatar_path().and_then(|p| design::load_picture(&p));
    let (time, date) = design::clock_text();
    let who = named(&fonts, &get("--user").unwrap_or_else(user_name));
    let message = get("--message").unwrap_or_default();
    let characters = d.characters(design::accent(Some(d)));
    let scene = design::Scene {
        fonts: &fonts,
        user: &who.shown,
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
        initials: who.initials.as_deref(),
        accent: design::accent(Some(d)),
        power: &[],
        drops: (0.0, 0.0),
        field_focus: true,
        look: design::Look { tones: design::Tones::own(), ..Default::default() },
        characters: characters.as_ref(),
        falling: false,
        evening: yggdrasil_conf::appearance::load().dark,
    };
    let mut pix = Pixmap::new(w, h).unwrap_or_else(|| die("bad size"));
    let kb = osk::Keyboard { shown: args.iter().any(|a| a == "--keyboard"), ..Default::default() };
    if d.rests() && args.iter().any(|a| a == "--rest") {
        design::rest(d, &mut pix, &scene);
    } else {
        design::paint_all(d, &mut pix, &scene, &kb);
    }
    pix.save_png(&out).unwrap_or_else(|e| die(&format!("cannot write {out}: {e}")));
    std::process::exit(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--preview") {
        preview(&args);
    }
    // (any other word is not looked at: a lock screen that does not come up would be worse)
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return;
    }
    // (glibc keeps freed blocks as big as those it has seen freed, up to 32 MB: a picture's room would stay with the lock for the
    // night, 20 MB at 3440x1440. As in the panel, one of 1 MB or more is given back)
    // SAFETY: it only sets one of the allocator's settings, before any thread is started
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20);
    }
    let (picture, wallpaper) = mpsc::channel();
    std::thread::spawn(move || {
        // (the falling characters have none)
        let path = Some(design::chosen()).filter(|d| *d != design::Design::Characters).and_then(|_| design::wallpaper_path());
        drop(picture.send(path.and_then(daywall::Lit::load)));
    });
    let conn = match Connection::connect_to_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("yggdrasil-lock: no Wayland display: {e}");
            std::process::exit(2);
        }
    };
    let (globals, mut queue) = match registry_queue_init::<App>(&conn) {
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
    let fonts = draw::Fonts::load().unwrap_or_else(|| die("no fonts found (fc-match sans-serif)"));

    let mut event_loop: EventLoop<'static, App> = EventLoop::try_new().unwrap_or_else(|_| die("no event loop"));

    #[cfg(feature = "test-auth")]
    let authenticator: Box<dyn Authenticator + Send> = Box::new(auth::Fake);
    #[cfg(not(feature = "test-auth"))]
    let authenticator: Box<dyn Authenticator + Send> = Box::new(auth::WithDistress {
        inner: auth::Pam { service: std::env::var("YGGDRASIL_LOCK_PAM").unwrap_or_else(|_| "login".into()) },
    });
    let (answers_tx, answers) = channel::<bool>();
    let passwords =
        check::start(authenticator, user_name(), answers_tx).unwrap_or_else(|e| die(&format!("no thread to check passwords: {e}")));

    let events = events::read(conn.clone()).unwrap_or_else(|e| die(&format!("no thread to read the Wayland connection: {e}")));

    // Lock first, then cover every screen with a lock surface. The compositor shows nothing of the session from here on, and says
    // "locked" once every screen that is on has shown that (a second at most); no key is taken before.
    let lock = manager.lock(&qh, ());
    // (it hears that now, whatever happens to the files that are read next)
    let _ = conn.flush();
    let (design, look) = (design::chosen(), design::Look::own());
    let characters = design.characters(design::accent(Some(design)));
    let falls = characters.as_ref().is_some_and(|c| c.atlas.is_some());
    let may_move = !look.high_contrast && !yggdrasil_conf::PanelConf::load().still();
    let (click_tx, clicks) = channel::<a11y::Clicked>();
    let (light_tx, lights) = channel();
    // a wallpaper that is not there in time (a drive that does not answer) comes to the lock screen later, as another light does
    let early = wallpaper.recv_timeout(WALLPAPER);
    let light = (!matches!(early, Err(mpsc::RecvTimeoutError::Timeout))).then(|| light_tx.clone());
    if light.is_none() {
        let tell = light_tx.clone();
        std::thread::spawn(move || tell.send(wallpaper.recv().ok().flatten().map(|lit| Box::new((lit, vec![])))));
    }
    let who = named(&fonts, &user_name());
    let mut app = App {
        qh: qh.clone(),
        handle: event_loop.handle(),
        conn: conn.clone(),
        compositor,
        shm,
        lock,
        surfaces: vec![],
        next_id: 0,
        locked: false,
        lock_state: Lock::default(),
        xkb: None,
        keyboard: None,
        pointer: None,
        touch: None,
        pointer_at: None,
        kb: osk::Keyboard::default(),
        passwords,
        checking: None,
        a11y: a11y::A11y::new(a11y::Shown::locked(&who.shown), Some(click_tx)),
        initials: who.initials,
        user: who.shown,
        fonts,
        design,
        moving: falls && may_move,
        watch: Watch::new(design.rests(), Instant::now()),
        may_move,
        opens: design.opens() && may_move,
        opening: None,
        over: vec![],
        characters,
        words: None,
        look,
        wallpaper: early.ok().flatten(),
        looked: 0,
        past: false,
        light,
        avatar: design::avatar_path().and_then(|p| design::load_picture(&p)),
        walls: Default::default(),
        done: None,
        #[cfg(feature = "test-auth")]
        test_keys: std::env::var("YGGDRASIL_LOCK_TEST_KEYS").ok().map(|k| (Instant::now() + Duration::from_secs(1), k)),
        #[cfg(feature = "test-auth")]
        test_keymap: std::env::var_os("YGGDRASIL_LOCK_TEST_KEYMAP").map(std::path::PathBuf::from),
    };
    // the screens there now; the registry's events tell of the others (`Dispatch<WlRegistry>`)
    let screens = globals.contents().clone_list();
    for g in screens.iter().filter(|g| g.interface == WlOutput::interface().name) {
        app.screen_came(globals.registry(), g.name, g.version);
    }

    // the compositor's events; with the connection ended this lock is dead, shown nowhere: it ends, so that another can start
    event_loop
        .handle()
        .insert_source(events, move |e, _, app| {
            if queue.dispatch_pending(app).is_err() || matches!(e, ChanEvent::Closed) {
                app.done.get_or_insert(1);
            }
        })
        .unwrap_or_else(|_| die("no channel"));
    // the password checks' answers; closed, their thread is gone and nobody could unlock with this lock screen any more: it ends,
    // and yggdrasil-idle starts another
    event_loop
        .handle()
        .insert_source(answers, |e, _, app| match e {
            ChanEvent::Msg(ok) => app.checked(ok),
            ChanEvent::Closed => app.done = Some(1),
        })
        .unwrap_or_else(|_| die("no channel"));
    // a screen reader's click on the keyboard's button or a key
    event_loop
        .handle()
        .insert_source(clicks, |e, _, app| match e {
            // (at rest it brings the sign-in with the keyboard)
            ChanEvent::Msg(a11y::Clicked::Osk) if app.locked => {
                if !(app.somebody() && app.kb.shown) {
                    app.toggle_keyboard();
                }
            }
            ChanEvent::Msg(a11y::Clicked::Key(i)) if app.locked && app.kb.shown => {
                if let Some(cap) = app.surfaces.first().and_then(|s| s.hits.keys.get(i)).map(|p| p.cap) {
                    app.press_cap(cap);
                }
            }
            _ => {}
        })
        .unwrap_or_else(|_| die("no channel"));
    // the wallpaper in the light of now
    event_loop
        .handle()
        .insert_source(lights, move |e, _, app| {
            if let ChanEvent::Msg(renewed) = e {
                app.light = Some(light_tx.clone());
                let Some((lit, made)) = renewed.map(|r| *r) else { return };
                app.wallpaper = Some(lit);
                // (a screen of a new size makes its own from the picture)
                app.walls = made.into_iter().collect();
                app.drop_old_walls();
                for s in &mut app.surfaces {
                    s.pictures.forget();
                    s.due = s.due.max(Due::Words);
                }
            }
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
                // (at rest it comes with the sign-in)
                app.kb.shown = true;
                app.redraw_all();
            }
        })
        .unwrap_or_else(|_| die("no channel"));
    // the clock
    let minutes = tick::start().unwrap_or_else(|e| die(&format!("no timer for the clock: {e}")));
    event_loop
        .handle()
        .insert_source(Generic::new(minutes, Interest::READ, Mode::Level), |_, fd, app| {
            // (nothing that goes wrong with a clock may end the lock)
            if let Err(e) = tick::again(fd) {
                eprintln!("yggdrasil-lock: the clock's timer: {e}");
            }
            app.look_at_words();
            app.look_at_light();
            Ok(PostAction::Continue)
        })
        .unwrap_or_else(|_| die("no timer"));
    if let Ok(zone) = tick::zone() {
        let watched = event_loop.handle().insert_source(Generic::new(zone, Interest::READ, Mode::Level), |_, fd, app| {
            tick::zone_read(fd);
            app.look_at_words();
            Ok(PostAction::Continue)
        });
        drop(watched);
    }
    // The loop goes on when something comes (all that can is a source of it) and when something is due that nothing comes for.
    let mut full = conn.flush().is_err();
    let status = loop {
        let now = Instant::now();
        // the compositor is slow to read: the rest goes with the next turn
        let again = full.then(|| now + Duration::from_millis(50));
        let next = if app.to_prepare().is_some() { Some(now) } else { app.next_wake(now).into_iter().chain(again).min() };
        if event_loop.dispatch(next.map(|t| t.saturating_duration_since(now)), &mut app).is_err() {
            break 1;
        }
        if let Some(code) = app.done {
            break code;
        }
        app.look_at_time();
        if !app.draw_due() {
            app.prepare();
        }
        full = match conn.flush() {
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => true,
            Err(_) => break 1,
            Ok(()) => false,
        };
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
