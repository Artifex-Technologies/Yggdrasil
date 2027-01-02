//! yggdrasil-greeter: the login screen. greetd starts it inside a small compositor (cage, or Yggdrasil's own later) and it draws
//! the same designs as the lock screen; what is typed goes to greetd (greetd.rs), which runs PAM and starts the session.
//!
//! Settings: /etc/yggdrasil/greeter.conf (`numlock = on|off`, Num Lock on the login screen, on without it, off also as no, false or 0; `design = split`, `session = yggdrasil-compositor`, `wallpaper = /path/to/picture`). The session is the
//! name of a file in /usr/share/wayland-sessions (as other login screens list them), or a command; without one, the first session there.
//! Down and Up switch user while nothing is typed; Enter signs in; Escape clears what was typed. Tab and Shift+Tab move the
//! keyboard between the password field and the power buttons (power.rs: Sleep when the machine can, Restart, Shut down,
//! bottom right; each asks once before logind does it, and what stands in the way of the last two is said in a box, notice.rs).
//! An account without a picture gets its initials in the accent colour.
//! With several screens the sign-in is on the main display only and the others are black (screens.rs); which one is main comes
//! from the latest sign-in's choice, /var/lib/yggdrasil/greeter/display.conf (`YGGDRASIL_GREETER_DISPLAY` overrides the path,
//! for tests), read strictly and only when root owns it. The text size, high contrast and sticky, slow and bounce keys come from
//! /var/lib/yggdrasil/greeter/accessibility.conf (yggdrasil_conf::greeter: written by Settings > Accessibility's "Use these at
//! the login screen too"), read as strictly.
//! The on-screen keyboard (osk.rs, YGG-32): the button beside the field shows or hides a keyboard drawn here, whose keys a click
//! or a tap presses (the login screen cannot know whether a 2-in-1 is folded: the button only).
//! By touch (picker.rs, YGG-92): from the first touch on, drop-downs top left for the session (the list F2 goes through) and,
//! with several accounts, the account; a tap opens the list, a tap on a name picks it.
//! Exit status: 0 the session was started (greetd takes over), 1 the compositor ended the connection, 2 setup problem.

// shared with the lock screen, which also reads its own lock.conf, wallpaper and avatar
mod a11y;
#[cfg(test)]
mod apart;
#[allow(dead_code)] // shared with the lock screen: the signed-in account's own look is the lock's only
mod design;
mod draw;
mod greetd;
mod lights;
mod notice;
mod osk;
mod picker;
mod power;
#[allow(dead_code)] // there they stand still
mod rain;
mod readable;
mod screens;
mod state;
mod typing;
mod wall;

use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use calloop::channel::{channel, Event as ChanEvent, Sender};
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, LoopHandle};
use calloop_wayland_source::WaylandSource;
use memmap2::MmapMut;
use tiny_skia::Pixmap;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_compositor::WlCompositor,
    wl_keyboard::{self, WlKeyboard},
    wl_output::{self, WlOutput},
    wl_pointer::{self, WlPointer},
    wl_registry,
    wl_seat::{self, WlSeat},
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
    wl_subcompositor::WlSubcompositor,
    wl_subsurface::WlSubsurface,
    wl_surface::WlSurface,
    wl_touch::{self, WlTouch},
};
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use xkbcommon::xkb;
use yggdrasil_conf::hold::Answer;

use greetd::{Fail, Greetd};
use state::{Action, Key, Lock};

struct User {
    name: String,
    avatar: Option<Pixmap>,
    /// Drawn in place of a missing picture (yggdrasil_conf::people::initials).
    initials: Option<String>,
}

/// What the work done off the drawing thread answers.
enum Msg {
    /// greetd's answer to a sign-in.
    SignIn(Result<(), Fail>),
    /// Which power buttons logind offers.
    Offered(Vec<power::Act>),
    /// What stands in the way of a restart or a shutdown: the end of the look that a power button began.
    Found(Answer),
    /// logind's answer to a power button. When it refused: why, if that is known.
    Power(power::Act, Result<(), Option<String>>),
}

/// A key as the login screen understands it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    /// Tab and Shift+Tab: the keyboard to the next or previous of the field and the power buttons.
    Focus(i32),
    /// Down and Up: another account.
    User(i32),
    /// F2: another session.
    Session,
    Key(Key),
    /// A key that types nothing: Shift, Num Lock, the volume.
    Other,
}

/// A connected screen: what wl_output and xdg-output say about it.
struct Output {
    /// Its name in the registry (to drop it when it goes).
    global: u32,
    wl: WlOutput,
    xdg: Option<ZxdgOutputV1>,
    screen: screens::Screen,
}

/// How the window is made black: one black pixel stretched over it (wp_viewporter and wp_single_pixel_buffer, cage has both:
/// no memory at all), else a buffer of zeros the window's size (XRGB: zeros are black, nothing to paint).
enum Black {
    Pixel { buf: WlBuffer, viewport: WpViewport },
    Zeros(Option<WlBuffer>),
}

struct App {
    qh: QueueHandle<App>,
    /// The event loop: for the time a slow key is held.
    handle: LoopHandle<'static, App>,
    conn: Connection,
    shm: WlShm,
    /// The full-screen window, black; over all the screens with cage.
    surface: WlSurface,
    /// The sign-in, a subsurface of the window over the main display (screens.rs).
    ui: WlSurface,
    sub: WlSubsurface,
    black: Black,
    /// The window size the black was last set for.
    black_for: (u32, u32),
    xdg_outputs: Option<ZxdgOutputManagerV1>,
    outputs: Vec<Output>,
    /// The main display chosen at the latest sign-in (the system copy), if any.
    main_choice: Option<yggdrasil_conf::display::MainDisplay>,
    size: (u32, u32),
    configured: bool,
    typing: Option<typing::Typing>,
    /// Sticky, slow and bounce keys, from the same copy as `look`.
    keys: yggdrasil_wm::input::Keys,
    /// Num Lock at the login screen: on as greeter.conf's `numlock` says (on unless it says off), so the number pad types
    /// digits, until the compositor's agrees or the Num Lock key is pressed
    numlock: NumLock,
    lights: lights::Lights,
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    touch: Option<WlTouch>,
    /// The on-screen keyboard (osk.rs), and where its button and keys were last drawn (in the sign-in's pixels).
    kb: osk::Keyboard,
    hits: design::Hits,
    /// The pointer is over the sign-in (not the black around it), and where.
    pointer_on_ui: bool,
    pointer_at: (f64, f64),
    /// The power buttons logind offers (power::ALL's order), and whether it has answered yet.
    power: Vec<power::Act>,
    power_known: bool,
    /// Where they were last drawn (in the sign-in's pixels), for clicks.
    power_hits: Vec<(f32, f32, f32, f32)>,
    /// A finger has touched the screen: the session and account drop-downs show, for as long as this login screen is up
    /// (picker.rs: the greeter cannot tell a tablet from a laptop, a touch is what says no keys are at hand).
    touched: bool,
    /// The drop-down whose list is open, and where the drop-downs were last drawn.
    open: Option<picker::Pick>,
    picks: picker::Hits,
    /// The power button that has the keyboard (None: the password field).
    focus: Option<usize>,
    /// When the key, click or tap being handled was made (`made`); none for a screen reader's click.
    made: Option<u32>,
    /// What the power buttons have open, and where its box was last drawn, if it has one (notice.rs).
    confirm: power::Confirm,
    notice_at: Option<picker::Rect>,
    /// The login screen for screen readers (a11y.rs).
    a11y: a11y::A11y,
    /// Pictures handed to the compositor that it has not given back yet (see MAX_IN_FLIGHT).
    in_flight: u32,
    users: Vec<User>,
    sel: usize,
    lock_state: Lock,
    fonts: draw::Fonts,
    design: design::Design,
    /// Text size and high contrast from the login screen's copy of Settings > Accessibility (yggdrasil_conf::greeter).
    look: design::Look,
    characters: Option<design::Characters>,
    wallpaper: Option<wall::Wall>,
    walls: std::collections::HashMap<(u32, u32), (Pixmap, Pixmap)>,
    /// The sessions to choose from (F2), and the chosen one.
    sessions: Vec<Session>,
    sess_sel: usize,
    /// A sign-in is being checked: keys are ignored until it answers.
    busy: bool,
    tx: Sender<Msg>,
    done: Option<i32>,
    /// Tests only (feature `test-auth`): keys typed by themselves, one every half second, from YGGDRASIL_GREETER_TEST_KEYS
    /// (`\n` Enter, `\t` Tab, ESC Escape, Ctrl+O (U+000F) a click on the on-screen keyboard's button, Ctrl+T, Ctrl+P, Ctrl+U
    /// and Ctrl+N a finger's taps on the drop-downs, Ctrl+B one on the box and Ctrl+X one on the black (see the timer in
    /// `main`), Ctrl+W a wait for the test: until the file YGGDRASIL_GREETER_TEST_GATE names is there, which is taken away
    /// then; anything else as typed).
    #[cfg(feature = "test-auth")]
    test_keys: std::collections::VecDeque<char>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        app: &mut Self,
        reg: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        // screens plugged in or out (or switched off and on) while the login screen is up
        match e {
            wl_registry::Event::Global { name, interface, version } if interface == WlOutput::interface().name => {
                app.add_output(reg, name, version, qh)
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(i) = app.outputs.iter().position(|o| o.global == name) {
                    let o = app.outputs.remove(i);
                    if let Some(x) = o.xdg {
                        x.destroy();
                    }
                    if o.wl.version() >= 3 {
                        o.wl.release();
                    }
                    app.draw();
                }
            }
            _ => {}
        }
    }
}
delegate_noop!(App: WlCompositor);
delegate_noop!(App: ignore WlShm);
delegate_noop!(App: ignore WlShmPool);
delegate_noop!(App: ignore WlSurface);
delegate_noop!(App: WlSubcompositor);
delegate_noop!(App: WlSubsurface);
delegate_noop!(App: WpViewporter);
delegate_noop!(App: WpViewport);
delegate_noop!(App: WpSinglePixelBufferManagerV1);
delegate_noop!(App: ZxdgOutputManagerV1);

impl Dispatch<WlOutput, u32> for App {
    fn event(app: &mut Self, _: &WlOutput, e: wl_output::Event, global: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let Some(o) = app.outputs.iter_mut().find(|o| o.global == *global) else { return };
        match e {
            wl_output::Event::Geometry { make, model, .. } => (o.screen.make, o.screen.model) = (make, model),
            wl_output::Event::Name { name } => o.screen.connector = name,
            wl_output::Event::Done => app.draw(),
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, u32> for App {
    fn event(app: &mut Self, _: &ZxdgOutputV1, e: zxdg_output_v1::Event, global: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let Some(o) = app.outputs.iter_mut().find(|o| o.global == *global) else { return };
        match e {
            zxdg_output_v1::Event::LogicalPosition { x, y } => (o.screen.rect.x, o.screen.rect.y) = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => (o.screen.rect.w, o.screen.rect.h) = (width, height),
            // wl_output's name (version 4) comes first where there is one
            zxdg_output_v1::Event::Name { name } if o.screen.connector.is_empty() => o.screen.connector = name,
            // before version 3 the place is complete here; from 3 on, at wl_output's done
            zxdg_output_v1::Event::Done => app.draw(),
            _ => {}
        }
    }
}

/// A new picture every second, each in a buffer of its own that is destroyed when the compositor gives it back. One that does not
/// give them back (a screen that is off) would gather a screenful a second; with this many still out, a frame is left out.
const MAX_IN_FLIGHT: u32 = 3;

/// A buffer's data: true for a picture of the sign-in (destroyed when given back), false for the black (kept while shown).
impl Dispatch<wl_buffer::WlBuffer, bool> for App {
    fn event(app: &mut Self, b: &WlBuffer, e: wl_buffer::Event, frame: &bool, _: &Connection, _: &QueueHandle<Self>) {
        if let (wl_buffer::Event::Release, true) = (e, frame) {
            b.destroy();
            app.in_flight = app.in_flight.saturating_sub(1);
        }
    }
}

impl Dispatch<XdgWmBase, ()> for App {
    fn event(_: &mut Self, base: &XdgWmBase, e: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = e {
            base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for App {
    fn event(app: &mut Self, s: &XdgSurface, e: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = e {
            s.ack_configure(serial);
            app.configured = true;
            app.draw();
        }
    }
}

impl Dispatch<XdgToplevel, ()> for App {
    fn event(app: &mut Self, _: &XdgToplevel, e: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match e {
            xdg_toplevel::Event::Configure { width, height, .. } if width > 0 && height > 0 => app.size = (width as u32, height as u32),
            // a login screen has no way to be closed
            xdg_toplevel::Event::Close => {}
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for App {
    fn event(app: &mut Self, seat: &WlSeat, e: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = e {
            // the touchscreen: taps on the on-screen keyboard and the power buttons
            if c.contains(wl_seat::Capability::Touch) {
                if app.touch.is_none() {
                    app.touch = Some(seat.get_touch(qh, ()));
                }
            } else if let Some(t) = app.touch.take() {
                if seat.version() >= 3 {
                    t.release();
                }
            }
            // the pointer: for the power buttons and the on-screen keyboard
            if c.contains(wl_seat::Capability::Pointer) {
                if app.pointer.is_none() {
                    app.pointer = Some(seat.get_pointer(qh, ()));
                }
            } else if let Some(p) = app.pointer.take() {
                app.pointer_on_ui = false;
                if seat.version() >= 3 {
                    p.release();
                }
            }
            // one keyboard at a time: the capabilities come again when any device comes or goes, and a second keyboard object
            // would get every key too (the password typed twice)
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
                app.pointer_on_ui = surface == app.ui;
                app.pointer_at = (surface_x, surface_y);
            }
            wl_pointer::Event::Leave { .. } => app.pointer_on_ui = false,
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => app.pointer_at = (surface_x, surface_y),
            // the left button
            wl_pointer::Event::Button { time, button: 0x110, state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. } => {
                app.made = Some(time);
                app.click(app.pointer_on_ui, app.pointer_at.0 as f32, app.pointer_at.1 as f32);
                app.made = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlTouch, ()> for App {
    fn event(app: &mut Self, _: &WlTouch, e: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // a tap on the sign-in: the finger down presses what is under it (moves and lifts do nothing)
        if let wl_touch::Event::Down { time, surface, x, y, .. } = e {
            app.made = Some(time);
            app.touch_down(surface == app.ui, x as f32, y as f32);
            app.made = None;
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
                    let mut typing = typing::Typing::new(&km, app.keys);
                    typing.told(0, 0, locked_with_numlock(&km, 0, &app.numlock), 0);
                    app.typing = Some(typing);
                }
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if let Some(t) = &mut app.typing {
                    let km = t.state().get_keymap();
                    app.numlock.host_says(num_bit(&km).is_some_and(|bit| mods_locked & bit != 0));
                    let locked = locked_with_numlock(&km, mods_locked, &app.numlock);
                    t.told(mods_depressed, mods_latched, locked, group);
                    let caps = km.mod_get_index(xkb::MOD_NAME_CAPS);
                    app.lights.show(app.numlock.on(), caps != xkb::MOD_INVALID && locked & (1 << caps) != 0, app.numlock.host);
                }
            }
            wl_keyboard::Event::Key { time, key, state: WEnum::Value(state), .. } => {
                let Some(t) = &mut app.typing else { return };
                let held = t.held();
                let came = t.key(key, state == wl_keyboard::KeyState::Pressed, Instant::now());
                app.made = Some(time);
                app.came(key, came, held);
                app.made = None;
            }
            _ => {}
        }
    }
}

impl App {
    fn add_output(&mut self, reg: &wl_registry::WlRegistry, global: u32, version: u32, qh: &QueueHandle<Self>) {
        let wl: WlOutput = reg.bind(global, version.min(4), qh, global);
        let xdg = self.xdg_outputs.as_ref().map(|m| m.get_xdg_output(&wl, qh, global));
        self.outputs.push(Output { global, wl, xdg, screen: Default::default() });
    }

    /// Makes the window black for its size (when that changed): the stretched pixel, or a new buffer of zeros. Returns the
    /// buffer it replaced, to be destroyed once the window is committed.
    fn set_black(&mut self) -> Option<WlBuffer> {
        let (w, h) = self.size;
        self.black_for = self.size;
        let old = match &mut self.black {
            Black::Pixel { buf, viewport } => {
                viewport.set_destination(w as i32, h as i32);
                self.surface.attach(Some(buf), 0, 0);
                None
            }
            Black::Zeros(cur) => {
                let size = w as usize * h as usize * 4;
                let fd = rustix::fs::memfd_create(c"yggdrasil-greeter-black", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
                rustix::fs::ftruncate(&fd, size as u64).ok()?;
                let pool = self.shm.create_pool(fd.as_fd(), size as i32, &self.qh, ());
                let buf = pool.create_buffer(0, w as i32, h as i32, (w * 4) as i32, wl_shm::Format::Xrgb8888, &self.qh, false);
                pool.destroy();
                self.surface.attach(Some(&buf), 0, 0);
                cur.replace(buf)
            }
        };
        self.surface.damage(0, 0, w as i32, h as i32);
        old
    }

    /// What came of a key (typing.rs); `held` is what was said of the modifiers held before it.
    fn came(&mut self, key: u32, came: typing::Came, held: Option<String>) {
        match came {
            typing::Came::Pressed(code) => self.key(code),
            typing::Came::Later(wait, n) => {
                let _ = self.handle.insert_source(Timer::from_duration(wait), move |_, _, app| {
                    if let Some(t) = &mut app.typing {
                        let held = t.held();
                        let came = t.waited(key, n);
                        app.came(key, came, held);
                    }
                    TimeoutAction::Drop
                });
            }
            typing::Came::Nothing => {}
        }
        if self.typing.as_ref().and_then(|t| t.held()) != held {
            self.draw();
        }
    }

    fn key(&mut self, kc: xkb::Keycode) {
        let Some(x) = self.typing.as_ref().map(|t| t.state()) else { return };
        let p = match x.key_get_one_sym(kc).raw() {
            0xff7f => {
                // Num_Lock: the compositor turns its own round and tells it in the modifiers that follow
                self.numlock.pressed();
                Press::Other
            }
            0xff09 => Press::Focus(1),  // Tab
            0xfe20 => Press::Focus(-1), // Shift+Tab (ISO_Left_Tab)
            0xff54 => Press::User(1),   // Down
            0xff52 => Press::User(-1),  // Up
            0xffbf => Press::Session,   // F2
            0xff0d | 0xff8d => Press::Key(Key::Enter),
            0xff08 => Press::Key(Key::Backspace),
            0xff1b => Press::Key(Key::Escape),
            _ => x.key_get_utf8(kc).chars().next().map_or(Press::Other, |c| Press::Key(Key::Char(c))),
        };
        self.press(p);
    }

    /// A key pressed; what it changes is drawn once.
    fn press(&mut self, p: Press) {
        if self.busy {
            return;
        }
        // Enter or Space on a power button presses it
        if let (Press::Key(Key::Enter | Key::Char(' ')), Some(i)) = (p, self.focus) {
            return self.activate(i);
        }
        // any other key is no answer: it takes back what the power buttons have open (one that types nothing only a box that
        // asks nothing)
        let gone = if p == Press::Other { self.confirm.touched() } else { self.confirm.cancel() };
        let changed = match p {
            Press::Focus(by) => self.move_focus(by),
            Press::User(by) => self.switch_user(by),
            Press::Session => self.switch_session(),
            // Escape closes an open drop-down's list
            Press::Key(Key::Escape) if self.open.is_some() => {
                self.open = None;
                true
            }
            // Escape takes a question back and the keyboard to the field first; only then does it clear what was typed
            Press::Key(Key::Escape) if gone || self.focus.is_some() => {
                self.focus = None;
                true
            }
            // typing goes to the field, wherever the keyboard was
            Press::Key(k) => self.focus.take().is_some() | self.apply_key(k),
            Press::Other => false,
        };
        if gone || changed {
            self.draw();
        }
    }

    /// Tab: the field, then each power button, then the field again (Shift+Tab the other way). True when there is a button.
    fn move_focus(&mut self, by: i32) -> bool {
        let n = self.power.len() as i32;
        if n == 0 {
            return false;
        }
        let at = self.focus.map_or(0, |i| i as i32 + 1);
        let next = (at + by).rem_euclid(n + 1);
        self.focus = (next > 0).then(|| next as usize - 1);
        true
    }

    /// A finger down at (x, y), on the sign-in (`on_ui`) or the black around it: it presses what is under it, and the first
    /// one shows the drop-downs (YGG-92), from then on.
    fn touch_down(&mut self, on_ui: bool, x: f32, y: f32) {
        self.click(on_ui, x, y);
        if !self.touched {
            self.touched = true;
            self.draw();
        }
    }

    /// A click or a tap at (x, y) on the sign-in (`on_ui`), or on the black around it, where nothing is: a drop-down's box opens
    /// its list (closes it, when open), a name in the open list picks it, anywhere else closes the list; else the keyboard's
    /// button shows or hides it, a key is pressed, a power button presses it. A question is taken back by a click anywhere but
    /// on its button and on its box, which lies over everything else.
    fn click(&mut self, on_ui: bool, x: f32, y: f32) {
        if self.busy {
            return;
        }
        let (x, y) = if on_ui { (x, y) } else { (-1.0, -1.0) };
        if self.notice_at.is_some_and(|r| picker::inside(r, x, y)) {
            if self.confirm.touched() {
                self.draw();
            }
            return;
        }
        if let Some(kind) = self.open {
            if let Some(i) = self.picks.row_at(x, y) {
                self.pick(kind, i);
                return;
            }
        }
        let on_box = self.picks.box_at(x, y);
        if self.open.is_some() || on_box.is_some() {
            self.open = if on_box == self.open { None } else { on_box };
            self.confirm.cancel();
            self.draw();
            return;
        }
        let (bx, by, bw, bh) = self.hits.osk_button;
        if x >= bx && x < bx + bw && y >= by && y < by + bh {
            self.toggle_keyboard();
            return;
        }
        if let Some(cap) = self.kb.hit(&self.hits.keys, x, y) {
            self.press_cap(cap);
            return;
        }
        match self.power_hits.iter().position(|&(bx, by, bw, bh)| x >= bx && x < bx + bw && y >= by && y < by + bh) {
            Some(i) => self.activate(i),
            None => {
                if self.confirm.cancel() | self.focus.take().is_some() {
                    self.draw();
                }
            }
        }
    }

    fn toggle_keyboard(&mut self) {
        if self.kb.shown {
            self.kb.hide();
        } else {
            self.kb.shown = true;
        }
        self.confirm.cancel();
        self.draw();
    }

    /// A key of the on-screen keyboard: what it types goes where a typed key goes (the field), as `press` sends it.
    fn press_cap(&mut self, cap: osk::Cap) {
        match self.kb.press(cap) {
            Some(k) => self.press(Press::Key(k)),
            None => {
                self.confirm.cancel();
                self.draw();
            }
        }
    }

    /// A power button pressed (pointer, Enter or a screen reader): the first press asks, the second does it (power.rs). What
    /// logind, polkit and busctl are asked for is waited for on a thread of its own, never on the one that draws.
    fn activate(&mut self, i: usize) {
        let Some(&a) = self.power.get(i).filter(|_| !self.busy) else { return };
        self.focus = Some(i);
        self.open = None;
        let step = self.confirm.press(a, made(self.made, monotonic(), Instant::now()));
        if step != power::Step::Nothing {
            self.lock_state.message.clear();
        }
        let tx = self.tx.clone();
        match step {
            power::Step::Ask => return self.opened(),
            power::Step::Look => drop(std::thread::spawn(move || tx.send(Msg::Found(power::look())))),
            power::Step::Go => drop(std::thread::spawn(move || {
                let done = power::run(a).map_err(|e| {
                    eprintln!("yggdrasil-greeter: {}: {e}", a.word());
                    power::why(a)
                });
                tx.send(Msg::Power(a, done))
            })),
            power::Step::Nothing => {}
        }
        self.draw();
    }

    /// Shows what the power buttons have open now, and has it read out.
    fn opened(&mut self) {
        // (first the box, then the words of it: a reader finds it where it is said to be)
        self.draw();
        let sound = if self.confirm.notice().is_some() { "dialog-warning" } else { "dialog-information" };
        self.a11y.say(&self.confirm.says(), sound);
    }

    fn found(&mut self, answer: Answer) {
        if self.confirm.answer(answer) {
            self.opened();
        }
    }

    fn powered(&mut self, a: power::Act, done: Result<(), Option<String>>) {
        let Err(why) = done else { return };
        self.lock_state.message = a.refused().into();
        // (while a sign-in is checked nothing would close a box)
        if why.is_some_and(|why| !self.busy && self.confirm.refused(a, why)) {
            self.opened();
        } else {
            self.draw();
            self.a11y.say(a.refused(), "dialog-warning");
        }
    }

    /// A drop-down's list opened, or closed when it was open (a reader's click on the combo box).
    fn toggle_list(&mut self, kind: picker::Pick) {
        if self.busy {
            return;
        }
        self.open = if self.open == Some(kind) { None } else { Some(kind) };
        self.confirm.cancel();
        self.draw();
    }

    /// A session or an account picked from a drop-down's list (a tap, or a reader's click on an option). Another account
    /// takes what was typed away: it was typed for the one before.
    fn pick(&mut self, kind: picker::Pick, i: usize) {
        if self.busy {
            return;
        }
        match kind {
            picker::Pick::Session if i < self.sessions.len() => self.sess_sel = i,
            picker::Pick::Account if i < self.users.len() && i != self.sel => {
                self.sel = i;
                self.lock_state.key(Key::Escape, Instant::now());
                self.lock_state.message.clear();
            }
            _ => {}
        }
        self.open = None;
        self.confirm.cancel();
        self.draw();
    }

    /// F2: the next session, when more than one is installed. True then.
    fn switch_session(&mut self) -> bool {
        if self.sessions.len() < 2 {
            return false;
        }
        self.sess_sel = (self.sess_sel + 1) % self.sessions.len();
        true
    }

    /// Down and Up: another account, when there is one and nothing is typed. True then.
    fn switch_user(&mut self, by: i32) -> bool {
        if self.lock_state.dots() > 0 || self.users.len() < 2 {
            return false;
        }
        let n = self.users.len() as i32;
        self.sel = ((self.sel as i32 + by).rem_euclid(n)) as usize;
        self.lock_state.message.clear();
        true
    }

    /// A key for the password field. True when there is something new to see.
    fn apply_key(&mut self, k: Key) -> bool {
        match self.lock_state.key(k, Instant::now()) {
            Action::Nothing => return false,
            Action::Redraw => {}
            Action::Submit(mut pw) => {
                let chosen = &self.sessions[self.sess_sel];
                let (user, cmd, env, tx) = (self.users[self.sel].name.clone(), chosen.cmd.clone(), chosen.env.clone(), self.tx.clone());
                self.busy = true;
                self.lock_state.message = "Signing in".into();
                // PAM can take a while (and waits on purpose after a wrong password): never on the thread that draws
                std::thread::spawn(move || {
                    let r = Greetd::connect().map_err(Fail::Other).and_then(|mut g| g.login(&user, &pw, &cmd, &env));
                    zeroize::Zeroize::zeroize(&mut pw);
                    let _ = tx.send(Msg::SignIn(r));
                });
            }
        }
        true
    }

    fn answered(&mut self, r: Result<(), Fail>) {
        self.busy = false;
        match r {
            Ok(()) => self.done = Some(0),
            Err(Fail::Auth(_)) => {
                self.lock_state.result(false, Instant::now());
                self.a11y.say(a11y::WRONG, "dialog-warning");
                self.draw();
            }
            Err(Fail::Other(e)) => {
                eprintln!("yggdrasil-greeter: {e}");
                self.lock_state.message = "Can't sign in right now".into();
                self.draw();
            }
        }
    }

    /// The drop-downs there can be: the sessions and the accounts, when there is more than one.
    fn pickers<'a>(&self, sessions: &'a [String], accounts: &'a [String]) -> Vec<picker::Picker<'a>> {
        let all = [(picker::Pick::Session, sessions, self.sess_sel), (picker::Pick::Account, accounts, self.sel)];
        all.into_iter()
            .filter(|(_, items, _)| items.len() > 1)
            .map(|(kind, items, chosen)| picker::Picker { kind, items, chosen })
            .collect()
    }

    fn draw(&mut self) {
        if !self.configured || self.size.0 == 0 || self.size.1 == 0 || self.in_flight >= MAX_IN_FLIGHT {
            return;
        }
        let screens: Vec<screens::Screen> = self.outputs.iter().map(|o| o.screen.clone()).collect();
        let area = screens::sign_in_area(&screens, self.size, self.main_choice.as_ref());
        let (w, h) = (area.w.max(1) as u32, area.h.max(1) as u32);
        let Some(mut pix) = Pixmap::new(w, h) else { return };
        let key = (w, h);
        if !self.walls.contains_key(&key) {
            if let Some(c) = self.wallpaper.as_ref().and_then(|p| p.cover(w, h, (w, h))) {
                if let Some(b) = design::blur(&c) {
                    self.walls.insert(key, (c, b));
                }
            }
        }
        let (time, date) = design::clock_text();
        let user = &self.users[self.sel];
        let asking = self.confirm.asking();
        // the question of a power button, else the modifiers held for the next key, else what went wrong, else (nothing typed) the session and the keys; none beside a box, which
        // says all of its own and may lie over the line
        let held = self.typing.as_ref().and_then(|t| t.held()).filter(|_| !self.busy);
        let (message, hint) = match asking {
            _ if self.confirm.notice().is_some() => (String::new(), false),
            Some(a) => (a.how_to_answer(), true),
            // (whoever pressed one has read what went wrong)
            None if held.is_some() => (held.unwrap_or_default(), true),
            None if !self.lock_state.message.is_empty() => (self.lock_state.message.clone(), false),
            None if self.lock_state.dots() == 0 => (hint_text(&self.sessions, self.sess_sel, self.users.len()), true),
            None => (String::new(), false),
        };
        let buttons: Vec<design::PowerButton> = self
            .power
            .iter()
            .enumerate()
            .map(|(i, &a)| design::PowerButton {
                label: a.label(),
                question: a.question(),
                focused: self.focus == Some(i),
                asking: asking == Some(a),
            })
            .collect();
        let labels: Vec<&str> = buttons.iter().map(design::PowerButton::says).collect();
        let sessions: Vec<String> = self.sessions.iter().map(|s| s.name.clone()).collect();
        let accounts: Vec<String> = self.users.iter().map(|u| u.name.clone()).collect();
        let scene = design::Scene {
            fonts: &self.fonts,
            user: &user.name,
            dots: self.lock_state.dots(),
            waiting: self.lock_state.waiting(Instant::now()),
            message: &message,
            hint: hint && !message.is_empty(),
            time,
            date,
            greeting: design::greeting(design::current_hour()),
            wall: self.walls.get(&key).map(|x| &x.0),
            blurred: self.walls.get(&key).map(|x| &x.1),
            avatar: user.avatar.as_ref(),
            initials: user.initials.as_deref(),
            accent: design::accent(None),
            power: &buttons,
            drops: picker::reach(&self.fonts, w as f32, &self.pickers(&sessions, &accounts), design::power_scale(&self.look)),
            field_focus: self.focus.is_none(),
            look: self.look,
            characters: self.characters.as_ref(),
            falling: false,
            // (the drop-downs in the top left corner are drawn for a dark ground)
            evening: true,
        };
        self.hits = design::paint_all(self.design, &mut pix, &scene, &self.kb);
        // the power buttons are drawn above the keyboard while it shows
        let k = design::power_scale(&self.look);
        self.power_hits = design::power_layout(&self.fonts, w as f32, self.hits.design_h, &labels, k);
        // the drop-downs, once a finger has touched the screen: the sessions and accounts when there is more than one
        let pickers = if self.touched { self.pickers(&sessions, &accounts) } else { vec![] };
        if !pickers.iter().any(|p| Some(p.kind) == self.open) {
            self.open = None;
        }
        self.picks = picker::layout(&self.fonts, w as f32, self.hits.design_h, &pickers, self.open, k);
        picker::ground(&mut pix, &self.picks, self.design, &self.look);
        picker::draw(&mut pix, &self.fonts, &pickers, &self.picks, self.open, &self.look, scene.accent);
        // over all of it what the power buttons have to say
        self.notice_at = self.confirm.notice().map(|n| {
            let placed = notice::layout(&self.fonts, n, w as f32, h as f32, self.hits.design_h, &self.look);
            notice::draw(&mut pix, &scene, n, &placed);
            placed.rect
        });
        self.a11y.show(a11y::Shown {
            window: "Sign in".into(),
            user: user.name.clone(),
            buttons: labels.iter().map(|l| l.to_string()).collect(),
            focus: self.focus,
            osk: self.kb.shown,
            keys: self.hits.keys.iter().map(|p| self.kb.name(p.cap)).collect(),
            session: self.sess_sel,
            sessions_open: self.open == Some(picker::Pick::Session),
            sessions,
            account: self.sel,
            accounts_open: self.open == Some(picker::Pick::Account),
            accounts,
            notice: self.confirm.notice().map_or(vec![], notice::Notice::words),
        });
        let stride = w * 4;
        let size = (stride * h) as usize;
        let Ok(fd) = rustix::fs::memfd_create(c"yggdrasil-greeter", rustix::fs::MemfdFlags::CLOEXEC) else { return };
        if rustix::fs::ftruncate(&fd, size as u64).is_err() {
            return;
        }
        let file = std::fs::File::from(fd);
        let Ok(mut map) = (unsafe { MmapMut::map_mut(&file) }) else { return };
        for (dst, src) in map.as_chunks_mut::<4>().0.iter_mut().zip(pix.data().as_chunks::<4>().0) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        let pool = self.shm.create_pool(file.as_fd(), size as i32, &self.qh, ());
        let buf = pool.create_buffer(0, w as i32, h as i32, stride as i32, wl_shm::Format::Argb8888, &self.qh, true);
        pool.destroy();
        self.in_flight += 1;
        self.ui.attach(Some(&buf), 0, 0);
        self.ui.damage_buffer(0, 0, w as i32, h as i32);
        self.ui.commit();
        // the sign-in is a synchronised subsurface: its picture, its place and the black under it all show with the window's
        // commit, in one frame
        self.sub.set_position(area.x, area.y);
        let old = if self.black_for != self.size { self.set_black() } else { None };
        self.surface.commit();
        if let Some(b) = old {
            b.destroy();
        }
        self.confirm.shown(Instant::now());
    }
}

/// When an input was made: a press that waited while pictures were drawn is an answer to what was on the screen then, not to what
/// is there now. Its own `time` is in milliseconds of the monotonic clock (libinput's, as cage and Yggdrasil's compositor hand it
/// on); one that is not of the last minute by that clock is of another, and then it counts from when it is handled.
fn made(time: Option<u32>, clock: u32, now: Instant) -> Instant {
    let ago = Duration::from_millis(time.map_or(0, |t| clock.wrapping_sub(t)).into());
    now.checked_sub(ago).filter(|_| ago < Duration::from_secs(60)).unwrap_or(now)
}

/// The monotonic clock as inputs have it.
fn monotonic() -> u32 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the clock is there on every Linux, and `t` is written before it is read
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    (t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000) as u32
}

/// Num Lock at the login screen. The compositor owns the keyboard and tells its own Num Lock: cage's is off, Yggdrasil's own
/// compositor's may already be on. The greeter's copy of the state has it on as greeter.conf asks (`forced`) until the
/// compositor's agrees, from when on the compositor's is followed. The Num Lock key turns the state the screen had round: kept
/// so (forced) while the compositor's says otherwise (cage, which turned its own from off to on), followed once it agrees. What the
/// compositor tells counts only when it is news: xkb turns Num Lock on when the key goes down and off when it comes up again, so
/// at the press the compositor may say once more what was so before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NumLock {
    forced: Option<bool>,
    host: bool,
}

impl NumLock {
    /// On at the start when `on` (greeter.conf), else as the compositor says.
    fn new(on: bool) -> NumLock {
        NumLock { forced: on.then_some(true), host: false }
    }

    /// The compositor told its Num Lock.
    fn host_says(&mut self, on: bool) {
        if std::mem::replace(&mut self.host, on) != on && self.forced == Some(on) {
            self.forced = None;
        }
    }

    /// The Num Lock key was pressed (before the compositor tells its new state).
    fn pressed(&mut self) {
        self.forced = Some(!self.on());
    }

    /// Whether the greeter's state has Num Lock on.
    fn on(&self) -> bool {
        self.forced.unwrap_or(self.host)
    }
}

/// Num Lock's bit in the keymap's modifiers, when it has one.
fn num_bit(keymap: &xkb::Keymap) -> Option<u32> {
    match keymap.mod_get_index(xkb::MOD_NAME_NUM) {
        xkb::MOD_INVALID => None,
        index => Some(1 << index),
    }
}

/// The locked modifiers with Num Lock set or cleared as the login screen has it (`NumLock`).
fn locked_with_numlock(keymap: &xkb::Keymap, locked: u32, num: &NumLock) -> u32 {
    match num_bit(keymap) {
        None => locked,
        Some(bit) if num.on() => locked | bit,
        Some(bit) => locked & !bit,
    }
}

/// Num Lock when the login screen starts: as the latest account chose it in Settings (`handed`), else as greeter.conf says, else on.
fn numlock_at_start(handed: Option<bool>, conf: Option<String>) -> bool {
    handed.unwrap_or_else(|| conf.is_none_or(|v| !says_off(&v)))
}

/// What Settings handed over (`GREETER_NUMLOCK` overrides the path and takes this account's own file, for tests).
fn handed_numlock() -> Option<bool> {
    use yggdrasil_conf::greeter::{load_numlock, NUMLOCK_PATH};
    match std::env::var_os("GREETER_NUMLOCK") {
        // SAFETY: it only asks for this process's user id
        Some(path) => load_numlock(path.as_ref(), unsafe { libc::geteuid() }),
        None => load_numlock(NUMLOCK_PATH.as_ref(), 0),
    }
}

/// Whether a greeter.conf value says off (as panel.conf's switches: off, no, false or 0, in any case).
fn says_off(v: &str) -> bool {
    ["off", "no", "false", "0"].iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// `key = value` lines of /etc/yggdrasil/greeter.conf (`GREETER_CONF` overrides the path, for tests).
fn conf(key: &str) -> Option<String> {
    let path = std::env::var("GREETER_CONF").unwrap_or_else(|_| "/etc/yggdrasil/greeter.conf".into());
    std::fs::read_to_string(path)
        .ok()?
        .lines()
        .filter_map(|l| l.split('#').next()?.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string())
}

/// Normal accounts a person can sign in to, with their full names: user ids from 1000, with a real shell.
/// `YGGDRASIL_GREETER_USERS=a,b:Full Name` names them for tests.
fn list_users() -> Vec<(String, String)> {
    if let Ok(v) = std::env::var("YGGDRASIL_GREETER_USERS") {
        return users_named(&v);
    }
    let mut out = vec![];
    for l in std::fs::read_to_string("/etc/passwd").unwrap_or_default().lines() {
        let p: Vec<&str> = l.split(':').collect();
        if p.len() > 6
            && p[2].parse::<u32>().map(|u| (1000..60000).contains(&u)).unwrap_or(false)
            && !p[6].ends_with("nologin")
            && !p[6].ends_with("false")
        {
            out.push((p[0].to_string(), p[4].split(',').next().unwrap_or("").trim().to_string()));
        }
    }
    out
}

/// `a,b:Full Name`: accounts named for a test, each with its full name after a colon or none.
fn users_named(v: &str) -> Vec<(String, String)> {
    v.split(',')
        .map(|s| s.split_once(':').map_or((s.trim(), ""), |(a, f)| (a.trim(), f.trim())))
        .filter(|(a, _)| !a.is_empty())
        .map(|(a, f)| (a.to_string(), f.to_string()))
        .collect()
}

/// The account picture the desktop keeps where every program can read it (AccountsService), else none.
fn avatar_of(user: &str) -> Option<Pixmap> {
    ["/var/lib/AccountsService/icons/", "/usr/share/yggdrasil/avatars/"]
        .iter()
        .map(|d| std::path::PathBuf::from(d).join(user))
        .find(|p| p.is_file())
        .and_then(|p| design::load_picture(&p))
}

/// The login screen's copy of Settings > Accessibility, when there is one root wrote (else the usual look and keys). The test build
/// reads `YGGDRASIL_GREETER_ACCESSIBILITY` instead, when set, owned by whoever runs it.
fn accessibility() -> yggdrasil_conf::greeter::Access {
    use yggdrasil_conf::greeter::{load, SYSTEM_PATH};
    #[cfg(feature = "test-auth")]
    if let Some(p) = std::env::var_os("YGGDRASIL_GREETER_ACCESSIBILITY") {
        return load(std::path::Path::new(&p), unsafe { libc::geteuid() }).unwrap_or_default();
    }
    load(std::path::Path::new(SYSTEM_PATH), 0).unwrap_or_default()
}

fn die(msg: &str) -> ! {
    eprintln!("yggdrasil-greeter: {msg}");
    std::process::exit(2);
}

/// Where Wayland sessions describe themselves (`NAME.desktop`: Exec, DesktopNames).
const SESSIONS: &str = "/usr/share/wayland-sessions";

/// A session description file: its command (field codes such as %U removed) and the environment greetd should give it.
pub fn parse_session(text: &str) -> Option<(Vec<String>, Vec<String>)> {
    let mut exec = None;
    let mut names = String::new();
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(v) = line.strip_prefix("Exec=") {
            exec = Some(v.split_whitespace().filter(|w| !(w.starts_with('%') && w.len() == 2)).map(String::from).collect::<Vec<_>>());
        } else if let Some(v) = line.strip_prefix("DesktopNames=") {
            names = v.trim_end_matches(';').to_string();
        }
    }
    let cmd = exec.filter(|c| !c.is_empty())?;
    let mut env = vec!["XDG_SESSION_TYPE=wayland".to_string()];
    if !names.is_empty() {
        env.push(format!("XDG_CURRENT_DESKTOP={}", names.replace(';', ":")));
        env.push(format!("XDG_SESSION_DESKTOP={}", names.split(';').next().unwrap_or("")));
    }
    Some((cmd, env))
}

/// A session to sign in to: its name as shown, and what greetd starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub name: String,
    pub cmd: Vec<String>,
    pub env: Vec<String>,
}

/// The line under the password box while nothing is typed: which session, and the keys that change things.
pub fn hint_text(sessions: &[Session], sel: usize, users: usize) -> String {
    let mut parts: Vec<String> = vec![];
    if let Some(s) = sessions.get(sel) {
        parts.push(if sessions.len() > 1 { format!("{} session \u{b7} F2 to change", s.name) } else { format!("{} session", s.name) });
    }
    if users > 1 {
        parts.push("Up/Down: switch user".into());
    }
    parts.join(" \u{b7} ")
}

/// A session file's shown name (Name=).
fn session_name(text: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry {
            if let Some(v) = line.strip_prefix("Name=") {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// Yggdrasil's own session file: it stands in for a setting that names nothing there is.
const OWN_SESSION: &str = "yggdrasil-compositor";

/// Whether there is a program behind a session's command: the path it names, or the name in this program's PATH.
fn startable(cmd: &[String]) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &std::path::Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    match cmd.first() {
        Some(p) if p.contains('/') => runs(std::path::Path::new(p)),
        Some(p) => std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|d| runs(&d.join(p)))),
        None => false,
    }
}

/// The sessions to offer: every file in `dir`, the configured one first. A configured command that is not a file is offered as
/// itself when there is such a program. A setting that names neither (a desktop removed since, or `yggdrasil`, the session's name
/// until 2026-11-29) is left out: it started nothing and each sign-in came back to this screen.
pub fn sessions_in(dir: &std::path::Path, chosen: Option<&str>) -> Vec<Session> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "desktop")).collect())
        .unwrap_or_default();
    files.sort();
    let mut out: Vec<(String, Session)> = vec![];
    for p in files {
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        if let Some((cmd, env)) = parse_session(&text) {
            out.push((stem.clone(), Session { name: session_name(&text).unwrap_or(stem), cmd, env }));
        }
    }
    let chosen = chosen.map(str::trim).filter(|c| !c.is_empty());
    if let Some(c) = chosen {
        let at = |name: &str| out.iter().position(|(stem, _)| stem == name);
        let (cmd, env) = session_for(Some(c), dir);
        let first = match at(c.trim_end_matches(".desktop")) {
            None if startable(&cmd) => Some((String::new(), Session { name: c.to_string(), cmd, env })),
            i => i.or_else(|| at(OWN_SESSION)).map(|i| out.remove(i)),
        };
        if let Some(s) = first {
            out.insert(0, s);
        }
    }
    let mut list: Vec<Session> = out.into_iter().map(|(_, s)| s).collect();
    if list.is_empty() {
        let (cmd, env) = session_for(None, dir);
        list.push(Session { name: "Yggdrasil".into(), cmd, env });
    }
    list
}

/// The session to start: `chosen` names a file in `dir` (with or without .desktop) or is a command; without it, the first file there.
pub fn session_for(chosen: Option<&str>, dir: &std::path::Path) -> (Vec<String>, Vec<String>) {
    let from_file = |p: std::path::PathBuf| std::fs::read_to_string(p).ok().and_then(|t| parse_session(&t));
    if let Some(c) = chosen.map(str::trim).filter(|c| !c.is_empty()) {
        let name = c.trim_end_matches(".desktop");
        if !name.contains('/') && !name.contains(' ') {
            if let Some(s) = from_file(dir.join(format!("{name}.desktop"))) {
                return s;
            }
        }
        return (c.split_whitespace().map(String::from).collect(), vec!["XDG_SESSION_TYPE=wayland".to_string()]);
    }
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "desktop")).collect())
        .unwrap_or_default();
    files.sort();
    // no session files at all: Yggdrasil's own session
    files.into_iter().find_map(from_file).unwrap_or_else(|| {
        (
            vec!["yggdrasil-compositor-session".to_string()],
            vec![
                "XDG_SESSION_TYPE=wayland".to_string(),
                "XDG_CURRENT_DESKTOP=Yggdrasil-Compositor:Yggdrasil".to_string(),
                "XDG_SESSION_DESKTOP=yggdrasil".to_string(),
            ],
        )
    })
}

fn main() {
    let conn = Connection::connect_to_env().unwrap_or_else(|e| die(&format!("no Wayland display: {e}")));
    let (globals, queue) = registry_queue_init::<App>(&conn).unwrap_or_else(|e| die(&e.to_string()));
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 1..=6, ()).unwrap_or_else(|_| die("no wl_compositor"));
    let subcompositor: WlSubcompositor = globals.bind(&qh, 1..=1, ()).unwrap_or_else(|_| die("no wl_subcompositor"));
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).unwrap_or_else(|_| die("no wl_shm"));
    let _seat: WlSeat = globals.bind(&qh, 1..=7, ()).unwrap_or_else(|_| die("no wl_seat"));
    let wm: XdgWmBase = globals.bind(&qh, 1..=6, ()).unwrap_or_else(|_| die("no xdg_wm_base"));
    let fonts = draw::Fonts::load().unwrap_or_else(|| die("no fonts found (fc-match sans-serif)"));

    let users: Vec<User> = list_users()
        .into_iter()
        .map(|(name, full)| User { avatar: avatar_of(&name), initials: yggdrasil_conf::people::initials(&full, &name), name })
        .collect();
    if users.is_empty() {
        die("no accounts to sign in to");
    }
    let wallpaper = conf("wallpaper")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(yggdrasil_conf::integrations::default_wallpaper)
        .and_then(|p| wall::Wall::load(&p));
    // the test build may name a folder of made-up sessions (YGGDRASIL_GREETER_SESSIONS); the real one reads only the system's
    #[cfg(feature = "test-auth")]
    let sessions_dir = std::env::var_os("YGGDRASIL_GREETER_SESSIONS").map_or_else(|| std::path::PathBuf::from(SESSIONS), Into::into);
    #[cfg(not(feature = "test-auth"))]
    let sessions_dir = std::path::PathBuf::from(SESSIONS);
    let sessions = sessions_in(&sessions_dir, conf("session").as_deref());

    let surface = compositor.create_surface(&qh, ());
    let ui = compositor.create_surface(&qh, ());
    let sub = subcompositor.get_subsurface(&ui, &surface, &qh, ());
    let black =
        match (globals.bind::<WpViewporter, _, _>(&qh, 1..=1, ()), globals.bind::<WpSinglePixelBufferManagerV1, _, _>(&qh, 1..=1, ())) {
            (Ok(vp), Ok(px)) => {
                Black::Pixel { buf: px.create_u32_rgba_buffer(0, 0, 0, u32::MAX, &qh, false), viewport: vp.get_viewport(&surface, &qh, ()) }
            }
            _ => Black::Zeros(None),
        };
    let main_choice = match std::env::var_os("YGGDRASIL_GREETER_DISPLAY") {
        Some(p) => yggdrasil_conf::display::load_system(std::path::Path::new(&p), unsafe { libc::geteuid() }),
        None => yggdrasil_conf::display::load_system(std::path::Path::new(yggdrasil_conf::display::SYSTEM_PATH), 0),
    };

    let (tx, rx) = channel::<Msg>();
    // which power buttons to show: logind answers over D-Bus, off the drawing thread
    let offer = tx.clone();
    std::thread::spawn(move || {
        let _ = offer.send(Msg::Offered(power::available()));
    });
    let (click_tx, clicks) = channel::<a11y::Clicked>();
    let a11y = a11y::A11y::new(a11y::Shown { window: "Sign in".into(), user: users[0].name.clone(), ..Default::default() }, Some(click_tx));
    let design = conf("design").and_then(|d| design::Design::parse(&d)).unwrap_or(design::Design::Split);
    let mut event_loop: EventLoop<App> = EventLoop::try_new().unwrap_or_else(|_| die("no event loop"));
    let access = accessibility();
    let mut app = App {
        handle: event_loop.handle(),
        qh: qh.clone(),
        conn: conn.clone(),
        shm,
        surface,
        ui,
        sub,
        black,
        black_for: (0, 0),
        xdg_outputs: globals.bind(&qh, 1..=3, ()).ok(),
        outputs: vec![],
        main_choice,
        size: (1280, 720),
        configured: false,
        typing: None,
        keys: yggdrasil_wm::input::Keys {
            sticky: access.sticky_keys,
            slow: access.slow_keys.map(u32::from),
            bounce: access.bounce_keys.map(u32::from),
            mouse: false,
        },
        numlock: NumLock::new(numlock_at_start(handed_numlock(), conf("numlock"))),
        lights: Default::default(),
        keyboard: None,
        pointer: None,
        touch: None,
        kb: osk::Keyboard::default(),
        hits: design::Hits::default(),
        pointer_on_ui: false,
        pointer_at: (0.0, 0.0),
        power: vec![],
        power_known: false,
        power_hits: vec![],
        touched: false,
        open: None,
        picks: picker::Hits::default(),
        focus: None,
        made: None,
        confirm: power::Confirm::default(),
        notice_at: None,
        a11y,
        in_flight: 0,
        users,
        sel: 0,
        lock_state: Lock::default(),
        fonts,
        design,
        characters: design.characters(design::accent(None)),
        look: design::Look::of(&access),
        wallpaper,
        walls: Default::default(),
        sessions,
        sess_sel: 0,
        busy: false,
        tx,
        done: None,
        #[cfg(feature = "test-auth")]
        test_keys: std::env::var("YGGDRASIL_GREETER_TEST_KEYS").unwrap_or_default().chars().collect(),
    };
    let _ = &app.conn;
    // the screens and their places, known before the window's first configure
    let mut queue = queue;
    for (name, version) in globals
        .contents()
        .with_list(|l| l.iter().filter(|g| g.interface == WlOutput::interface().name).map(|g| (g.name, g.version)).collect::<Vec<_>>())
    {
        app.add_output(globals.registry(), name, version, &qh);
    }
    queue.roundtrip(&mut app).unwrap_or_else(|e| die(&e.to_string()));
    let xs = wm.get_xdg_surface(&app.surface, &qh, ());
    let top = xs.get_toplevel(&qh, ());
    top.set_title("Sign in".into());
    top.set_app_id("yggdrasil-greeter".into());
    top.set_fullscreen(None);
    app.surface.commit();
    WaylandSource::new(conn.clone(), queue).insert(event_loop.handle()).unwrap_or_else(|_| die("cannot watch the Wayland connection"));
    event_loop
        .handle()
        .insert_source(rx, |e, _, app| match e {
            ChanEvent::Msg(Msg::SignIn(r)) => app.answered(r),
            ChanEvent::Msg(Msg::Offered(acts)) => {
                (app.power, app.power_known) = (acts, true);
                app.draw();
            }
            ChanEvent::Msg(Msg::Found(answer)) => app.found(answer),
            ChanEvent::Msg(Msg::Power(a, done)) => app.powered(a, done),
            ChanEvent::Closed => {}
        })
        .unwrap_or_else(|_| die("no channel"));
    // a screen reader's click on a power button, the keyboard's button or a key
    event_loop
        .handle()
        .insert_source(clicks, |e, _, app| match e {
            ChanEvent::Msg(a11y::Clicked::Button(i)) => app.activate(i),
            ChanEvent::Msg(a11y::Clicked::Osk) if !app.busy => app.toggle_keyboard(),
            ChanEvent::Msg(a11y::Clicked::Sessions) => app.toggle_list(picker::Pick::Session),
            ChanEvent::Msg(a11y::Clicked::Accounts) => app.toggle_list(picker::Pick::Account),
            ChanEvent::Msg(a11y::Clicked::Session(i)) => app.pick(picker::Pick::Session, i),
            ChanEvent::Msg(a11y::Clicked::Account(i)) => app.pick(picker::Pick::Account, i),
            ChanEvent::Msg(a11y::Clicked::Key(i)) if !app.busy => {
                if let Some(cap) = app.hits.keys.get(i).map(|p| p.cap) {
                    app.press_cap(cap);
                }
            }
            _ => {}
        })
        .unwrap_or_else(|_| die("no channel"));
    event_loop
        .handle()
        .insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, app| {
            if app.confirm.tick(Instant::now()) {
                app.opened();
            } else {
                app.draw(); // the clock, and a question or a box that goes after a while
            }
            TimeoutAction::ToDuration(Duration::from_secs(1))
        })
        .unwrap_or_else(|_| die("no timer"));
    #[cfg(feature = "test-auth")]
    event_loop
        .handle()
        .insert_source(Timer::from_duration(Duration::from_millis(500)), |_, _, app| {
            if app.configured && app.power_known && !app.busy {
                match app.test_keys.pop_front() {
                    // a click in the middle of the keyboard's button, where it was drawn
                    Some('\u{f}') => {
                        let (x, y, w, h) = app.hits.osk_button;
                        app.click(true, x + w / 2.0, y + h / 2.0);
                    }
                    // a finger (YGG-92): Ctrl+T on the sign-in's top left corner, where nothing is; Ctrl+P on the session
                    // drop-down and Ctrl+U on the account one, where they were drawn; Ctrl+N on the first name in the open
                    // list that is not the chosen one; Ctrl+B on the middle of the power buttons' box; Ctrl+X on the black of
                    // another screen. One not drawn yet is tried again at the next tick.
                    Some('\u{14}') => app.touch_down(true, 2.0, 2.0),
                    Some('\u{18}') => app.touch_down(false, 2.0, 2.0),
                    Some(c @ ('\u{10}' | '\u{15}' | '\u{e}' | '\u{2}')) => {
                        let target = match c {
                            '\u{2}' => app.notice_at,
                            '\u{e}' => {
                                let chosen = if app.open == Some(picker::Pick::Account) { app.sel } else { app.sess_sel };
                                app.picks.rows.iter().find(|r| r.0 != chosen).map(|r| r.1)
                            }
                            _ => {
                                let kind = if c == '\u{10}' { picker::Pick::Session } else { picker::Pick::Account };
                                app.picks.boxes.iter().find(|b| b.0 == kind && app.open != Some(kind)).map(|b| b.1)
                            }
                        };
                        match target {
                            Some((x, y, w, h)) => app.touch_down(true, x + w / 2.0, y + h / 2.0),
                            None => app.test_keys.push_front(c),
                        }
                    }
                    Some('\u{17}') => {
                        if !std::env::var_os("YGGDRASIL_GREETER_TEST_GATE").is_some_and(|f| std::fs::remove_file(f).is_ok()) {
                            app.test_keys.push_front('\u{17}');
                        }
                    }
                    Some(c) => app.press(match c {
                        '\n' => Press::Key(Key::Enter),
                        '\t' => Press::Focus(1),
                        '\u{1b}' => Press::Key(Key::Escape),
                        c => Press::Key(Key::Char(c)),
                    }),
                    None => {}
                }
            }
            TimeoutAction::ToDuration(Duration::from_millis(500))
        })
        .unwrap_or_else(|_| die("no timer"));
    let status = loop {
        if event_loop.dispatch(Some(Duration::from_millis(200)), &mut app).is_err() {
            break 1;
        }
        // ended by the compositor for a mistake in the protocol (the Wayland source tells the loop only of the socket's errors)
        if conn.protocol_error().is_some() {
            break 1;
        }
        if let Some(code) = app.done {
            break code;
        }
    };
    app.lights.leave();
    std::process::exit(status);
}

#[cfg(test)]
mod session_tests {
    #[test]
    fn sessions_offered_configured_first() {
        let d = std::env::temp_dir().join(format!("ygg-session-list-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("plasma.desktop"), "[Desktop Entry]\nName=Plasma (Wayland)\nExec=startplasma-wayland\nDesktopNames=KDE\n")
            .unwrap();
        std::fs::write(
            d.join("yggdrasil.desktop"),
            "[Desktop Entry]\nName=Yggdrasil\nExec=/usr/bin/yggdrasil-compositor-session\nDesktopNames=Yggdrasil\n",
        )
        .unwrap();
        std::fs::write(d.join("hyprland.desktop"), "[Desktop Entry]\nName=Hyprland\nExec=Hyprland\n").unwrap();
        let l = super::sessions_in(&d, Some("yggdrasil"));
        // another desktop somebody installed is offered like any other
        assert_eq!(l.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["Yggdrasil", "Hyprland", "Plasma (Wayland)"]);
        assert_eq!(super::hint_text(&l, 0, 1), "Yggdrasil session \u{b7} F2 to change");
        assert_eq!(super::hint_text(&l, 2, 2), "Plasma (Wayland) session \u{b7} F2 to change \u{b7} Up/Down: switch user");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_setting_that_names_nothing_there_is_gives_yggdrasils_own_session() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("ygg-session-gone-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let file = |stem: &str, name: &str, exec: &str| {
            std::fs::write(d.join(stem).with_extension("desktop"), format!("[Desktop Entry]\nName={name}\nExec={exec}\n")).unwrap()
        };
        let names = |chosen: &str| sessions_in(&d, Some(chosen)).into_iter().map(|s| s.name).collect::<Vec<_>>();
        file("hyprland", "Hyprland", "Hyprland");
        // the name from before 2026-11-29, on a system that lacks the new session still: what there is
        assert_eq!(names("yggdrasil"), ["Hyprland"]);
        file("yggdrasil-compositor", "Yggdrasil", "/usr/bin/yggdrasil-compositor-session");
        file("yggdrasil-safe", "Yggdrasil Safe Mode", "yggdrasil-safe");
        for gone in ["yggdrasil", "plasma.desktop", "/opt/desktop/start --now", "../etc/x"] {
            assert_eq!(names(gone), ["Yggdrasil", "Hyprland", "Yggdrasil Safe Mode"], "{gone}");
        }
        // a program, by its path or found in PATH, is offered as it is written
        let own = d.join("my-session");
        std::fs::write(&own, "#!/bin/sh\n").unwrap();
        let own = own.to_string_lossy().into_owned();
        assert_eq!(names(&own)[0], "Yggdrasil", "a file that cannot be run is no program");
        std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(names(&format!("{own} --flag"))[0], format!("{own} --flag"));
        assert_eq!(names("sh -l")[0], "sh -l");
        let _ = std::fs::remove_dir_all(&d);
    }

    use super::*;

    #[test]
    fn a_press_counts_from_when_it_was_made() {
        let now = Instant::now();
        let ago = |time, clock| now - made(time, clock, now);
        assert_eq!(ago(Some(10_000), 10_700), Duration::from_millis(700));
        assert_eq!(ago(Some(u32::MAX - 99), 200), Duration::from_millis(300), "the clock begins anew every seven weeks");
        // a reader's click has no time, and a compositor may have a clock of its own
        for (time, clock) in [(None, 5), (Some(5), 5), (Some(90_000), 10_000), (Some(0), 60_000)] {
            assert_eq!(ago(time, clock), Duration::ZERO, "{time:?} by {clock}");
        }
        // what waited while the question was drawn is no answer to it
        let mut c = power::Confirm::default();
        c.press(power::Act::Suspend, now);
        c.shown(now);
        let later = now + Duration::from_secs(2);
        assert_eq!(c.press(power::Act::Suspend, made(Some(8_000), 10_100, later)), power::Step::Nothing);
        assert_eq!(c.press(power::Act::Suspend, made(Some(9_000), 10_100, later)), power::Step::Go);
    }

    #[test]
    fn the_number_pad_types_digits_with_num_lock_set_and_the_key_turns_it_round() {
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let km = xkb::Keymap::new_from_names(&ctx, "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).expect("the keymap");
        let bit = num_bit(&km).expect("us has Num Lock");
        // what the pad's 1 (evdev KEY_KP1, 79) types with the greeter's state for the compositor's locked modifiers
        let typed = |host: u32, num: &NumLock| {
            let mut state = xkb::State::new(&km);
            state.update_mask(0, 0, locked_with_numlock(&km, host, num), 0, 0, 0);
            state.key_get_utf8(xkb::Keycode::new(79 + 8))
        };
        // the key: pressed, then the compositor tells its new state
        let press = |num: &mut NumLock, host_after: u32| {
            num.pressed();
            num.host_says(host_after & bit != 0);
        };

        // cage: its own Num Lock off; the greeter's on, and the key turns it off and on again
        let mut num = NumLock::new(true);
        num.host_says(false);
        assert_eq!(typed(0, &num), "1", "set for the login screen: a digit");
        press(&mut num, bit);
        assert_eq!(typed(bit, &num), "", "cage turned its own on; the screen's goes off");
        press(&mut num, 0);
        assert_eq!(typed(0, &num), "1", "and on again");

        // Yggdrasil's compositor, Num Lock already on: on (not turned round to off), and the key follows it
        let mut num = NumLock::new(true);
        num.host_says(true);
        assert_eq!(typed(bit, &num), "1", "on as both say");
        press(&mut num, 0);
        assert_eq!(typed(0, &num), "", "off with the compositor's");
        press(&mut num, bit);
        assert_eq!(typed(bit, &num), "1");
        // its Num Lock changed some other way: followed
        num.host_says(false);
        assert_eq!(typed(0, &num), "");

        // the key as a compositor has it, down and up (evdev KEY_NUMLOCK, 69), its own Num Lock on or off at the start
        for (host_on, start) in [(false, true), (true, true), (false, false)] {
            let mut host = xkb::State::new(&km);
            host.update_mask(0, 0, if host_on { bit } else { 0 }, 0, 0, 0);
            let told = |host: &xkb::State| host.serialize_mods(xkb::STATE_MODS_LOCKED) & bit != 0;
            let mut num = NumLock::new(start);
            num.host_says(told(&host));
            assert_eq!(num.on(), start, "{host_on}");
            for n in 1..=6 {
                num.pressed();
                for way in [xkb::KeyDirection::Down, xkb::KeyDirection::Up] {
                    host.update_key(xkb::Keycode::new(69 + 8), way);
                    num.host_says(told(&host));
                }
                assert_eq!(num.on(), start != (n % 2 == 1), "the compositor's {host_on}, press {n}");
            }
        }

        // off in greeter.conf: as the compositor says, whatever it is
        let mut num = NumLock::new(false);
        num.host_says(false);
        assert_eq!(typed(0, &num), "");
        num.host_says(true);
        assert_eq!(typed(bit, &num), "1");
    }

    #[test]
    fn num_lock_starts_as_settings_handed_it_else_as_greeter_conf_says() {
        let conf = |v: &str| Some(v.to_string());
        for (handed, conf, want) in [
            (None, None, true),
            (None, conf("off"), false),
            (None, conf("on"), true),
            (Some(false), None, false),
            (Some(false), conf("on"), false),
            (Some(true), conf("off"), true),
        ] {
            assert_eq!(numlock_at_start(handed, conf.clone()), want, "{handed:?} {conf:?}");
        }
    }

    #[test]
    fn greeter_conf_says_off_as_panel_conf_does() {
        for v in ["off", "Off", "NO", "false", "False", "0"] {
            assert!(says_off(v), "{v}");
        }
        for v in ["on", "yes", "true", "1", "", "offish"] {
            assert!(!says_off(v), "{v}");
        }
    }

    #[test]
    fn a_session_file_gives_command_and_environment() {
        let t = "[Desktop Entry]\nName=Plasma\nExec=/usr/lib/plasma-dbus-run-session-if-needed /usr/bin/startplasma-wayland %U\nDesktopNames=KDE;Plasma\n";
        let (cmd, env) = parse_session(t).unwrap();
        assert_eq!(cmd, vec!["/usr/lib/plasma-dbus-run-session-if-needed", "/usr/bin/startplasma-wayland"]);
        assert_eq!(env, vec!["XDG_SESSION_TYPE=wayland", "XDG_CURRENT_DESKTOP=KDE:Plasma", "XDG_SESSION_DESKTOP=KDE"]);
        assert!(parse_session("[Desktop Entry]\nName=x\n").is_none(), "no Exec");
    }

    #[test]
    fn the_session_is_chosen_by_name_or_command_or_the_first_one() {
        let d = std::env::temp_dir().join(format!("ygg-sessions-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("b.desktop"), "[Desktop Entry]\nExec=start-b\nDesktopNames=B\n").unwrap();
        std::fs::write(d.join("a.desktop"), "[Desktop Entry]\nExec=start-a\nDesktopNames=A\n").unwrap();
        assert_eq!(session_for(Some("b"), &d).0, vec!["start-b"]);
        assert_eq!(session_for(Some("b.desktop"), &d).1[1], "XDG_CURRENT_DESKTOP=B");
        assert_eq!(session_for(Some("my-session --flag"), &d).0, vec!["my-session", "--flag"], "a command");
        assert_eq!(session_for(None, &d).0, vec!["start-a"], "the first, in name order");
        assert_eq!(session_for(Some("../etc/x"), &d).0, vec!["../etc/x"], "never a path out of the folder");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn test_accounts_may_carry_a_full_name_for_their_initials() {
        assert_eq!(
            users_named("example, second:Example User ,,"),
            vec![("example".to_string(), String::new()), ("second".to_string(), "Example User".to_string())]
        );
        assert_eq!(yggdrasil_conf::people::initials("Example User", "second").as_deref(), Some("EU"));
    }
}
