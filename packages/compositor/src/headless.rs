//! The headless backend (the "hidden test mode"): virtual outputs of a chosen size and scale, drawn in memory with the software
//! renderer (pixman), no screen, no GPU and no input devices. It lets Yggdrasil's own programs (the panel first) be tested on this
//! compositor in a CI container.
//!
//!   yggdrasil-compositor --headless [--outputs N] [--size WxH] [--scale S] [--output WxH[@S[@HZ]]]... [--run COMMAND ...]
//!       --outputs N         N outputs side by side (default 1), each --size (default 1920x1080) at --scale (default 1)
//!       --output WxH@S@HZ   one output of its own size, scale and refresh rate (60 Hz unless given); repeat for more
//!                           (instead of --outputs/--size/--scale)
//!   (`--backend headless` is the same as `--headless`.)
//!
//! With YGGDRASIL_COMPOSITOR_RENDERER=gles the screens are drawn with OpenGL ES instead, on Mesa's software device (llvmpipe:
//! still no GPU) and read back into their pictures after each frame that changed something: the hardware backend's way of
//! drawing, the colour filter's shader pass (filter.rs) with it. A window drawn on its own (a copy of it, its top strip) stays
//! pixman's. While a filter is on, a screen's picture and the copies made from it are the screen as it shows, filter and
//! all (on the hardware a copy is drawn again without it), and a window closes without its animation (its last picture
//! would be filtered twice).
//!
//! It expects a private XDG_RUNTIME_DIR (a test's own folder) and refuses the shared /run/user/UID one unless
//! YGGDRASIL_COMPOSITOR_SHARED_RUNTIME=1; WAYLAND_DISPLAY, DISPLAY and the other compositors' variables are cleared before
//! anything starts, so nothing it starts can reach the running desktop. XWayland is left out unless YGGDRASIL_COMPOSITOR_XWAYLAND=1.
//!
//! A control socket in that runtime folder (printed as YGGDRASIL_COMPOSITOR_CTL=...; only this user can open it) takes one command
//! per connection, and `yggdrasil-compositor ctl COMMAND...` sends one:
//!   outputs                      one line per output: NAME WxH scale=S at=X,Y logical=WxH, then " power=off" for one that is
//!                                off (wlr-output-power) and " disabled" for one switched off (Settings, wlr-output-management);
//!                                the rest of it: control.rs
//!   resize NAME WxH              the output becomes a screen of that size: its own (preferred) mode, which it is set to
//!   scale NAME S                 change an output's scale
//!   add-output WxH[@S[@HZ]] [NAME]
//!                                a screen is plugged in (named HEADLESS-N, the next number, or NAME: eDP-1 is taken for a
//!                                laptop's own screen, as on the hardware), placed as Settings' file says or to the right of
//!                                the others (a laptop's own screen first)
//!   remove-output NAME           a screen is unplugged: its panels are closed, its windows move to the first screen
//!   refuse-mode NAME WxH[@HZ]    from now on the screen's (pretend) GPU refuses that mode (60 Hz unless HZ says; its @ is the
//!                                rate, where add-output's first @ is the scale), as the
//!                                hardware backend's test commit can: a program asking for it through wlr-output-management
//!                                is answered 'failed' (outputs.rs, `modes_taken`)
//!   refuse-frames NAME on|off    the screen's (pretend) GPU refuses every frame with a change, and to switch the screen off, as a
//!                                driver in trouble refuses the hardware backend's commits; then it takes them again
//!   flips NAME stop|one|run      hold the screen's (simulated) page flips back, let one through (now, or the next one), let them
//!                                come again: until its flip a frame drawn is not shown, and the screen is not drawn again
//!   announce NAME off|on         programs are told that the screen went, or that it is there (its wl_output); it stays as it is.
//!                                For a program that finds no screen at all: the compositor always keeps its last one
//!   unplug NAME                  a screen's link goes, as the hardware backend sees its connector lose it: the screen is kept for
//!                                2 s (outputs.rs, UNPLUG_GRACE) and removed then; the last one stays until another is there
//!   replug NAME [WxH[@S[@HZ]] [unreadable]]
//!                                its link comes back: with the monitor it had, or with another one of that size on the same
//!                                connector; `unreadable`: one whose EDID cannot be read, which counts as the one it had
//!   lid open|closed              a laptop's lid (laptop.rs): closed, its own screen (eDP-1) goes while another is connected and on
//!   away on|off                  another terminal has the screens, as when the session is switched away from on the hardware:
//!                                programs' frames are shown nowhere (`shown`, present.rs)
//!   screenshot NAME FILE.png [pointer]
//!                                draw what is pending and write the output's picture as a PNG; with "pointer", the pointer
//!                                painted over it, as the screen shows it (pointer.rs: drawn as a cursor plane, not in the picture)
//!   pointer-look                 what the pointer looks like: theme NAME SIZE SHAPE, surface WxH X,Y (a program's own picture and
//!                                its hotspot) or hidden (resting: the pointer timeout; program: the program hid it)
//!   windows                      one line per window: app id, title, place, size, workspace, states (tab separated; the
//!                                states are active, floating or tiled, maximized, fullscreen, left, right, minimized)
//!   layers                       one line per panel or background: output, namespace, layer, place, size and what it asks of
//!                                the keyboard: none, exclusive or on-demand (tab separated)
//!   free                         one line per output: the room the panels leave free for windows (output, place, size)
//!   focus                        what has the keyboard: window APP TITLE, layer NAMESPACE OUTPUT, lock OUTPUT, or none (also
//!                                on the hardware backend; YGGDRASIL_COMPOSITOR_DEBUG logs each change as "keyboard: to ...")
//!   workspace                    the workspace showing (1 to 9)
//!   lock                         "locked" or "unlocked", then one line per lock surface: output and size
//!   main                         the main screen's name (control.rs)
//!   switcher                     the window switcher's cards while it is open (control.rs)
//!   hint                         the hint's line while one shows (control.rs)
//!   frames                       how many frames were drawn since the start: "drawn N" (screens drawn with something changed
//!                                on them) and "passes N" (passes that drew a screen); for tests that nothing is drawn
//!                                while nothing changes. Then "game NAME N" for each output: the commits of the full screen
//!                                windows on it, the only ones that start a refresh under variable refresh on the hardware
//!                                (udev.rs, `vrr_flip`). Then "output NAME passes=N drawn=N flips=N" for each screen: the
//!                                passes that drew it, the frames with a change, and its (simulated) page flips
//!   key COMBO...                 press and let go of keys, one combination after another: super+ctrl+2, Return, a,
//!                                XF86AudioMute, ctrl and super (the left ones; rctrl and rsuper the right ones)
//!   key-down COMBO, key-up COMBO press keys and keep them down (a held key repeats its shortcut), let them go
//!   type TEXT                    type text (letters, digits, space and common punctuation, US layout)
//!   pointer X Y                  move the pointer to X,Y (logical, in the space of all outputs)
//!   click [left|right|middle]    press and let go of a button of the virtual mouse where the pointer is (left-handed in
//!                                input.conf: its left one is the right button)
//!   press [left|right|middle], release [left|right|middle]
//!                                hold a button of the virtual mouse down (for a drag or a move) until `release` lets it go
//!   pointer-move DX DY           move the virtual mouse: the pointer goes as far as its speed in input.conf says (and a game
//!                                hears it as relative motion; a pointer lock holds the pointer where it is)
//!   scroll DY [DX]               turn its wheel (input.conf's scroll factor and natural scrolling applied)
//!   wheel N                      turn it by N notches, down or (less than 0) up, with the steps a mouse's wheel tells: the panel
//!                                scrolls by those
//!   input                        the mouse and keyboard settings in force (input.rs: Settings > Peripherals' input.conf)
//!   leds                         the locks' lights as they were last told to the keyboards: num=on|off caps=on|off scroll=on|off
//!                                (Num Lock is on at the start unless input.conf's `numlock` says off, or remember and the
//!                                account's state folder keeps it off; the key `numlock` toggles it)
//!   touch-down ID X Y, touch-move ID X Y, touch-up ID
//!                                a finger (ID 0 to 15) on a touchscreen, at X,Y of the touchscreen's screen (touch.rs)
//!   touch-cancel                 the touchscreen cancels its fingers, as libinput's touch cancel does
//!   swipe FINGERS DX DY, pinch FINGERS SCALE, hold FINGERS
//!                                a whole gesture on a touchpad (gestures.rs)
//!   pen-in X Y [pen|eraser], pen-move X Y [PRESSURE [TILT_X TILT_Y]], pen-down [PRESSURE], pen-up, pen-button 1|2
//!   press|release, pen-out, pen-unplug
//!                                a pen (or its eraser end) on the touchscreen's screen, at X,Y of it as a finger is
//!                                (headless/pen.rs): it comes near, moves (pressure 0 to 1, tilt in degrees), touches the glass
//!                                and lifts, presses a side button, goes away; its tablet is unplugged, whatever the pen does
//!   protocol-error lock|NAME     the lock screen's program, or the one with the panel (its namespace) or window (its app id)
//!                                NAME, is told that it made a mistake in the protocol, which ends its connection, as one of its
//!                                own would: for tests that a program of ours ends then
//!   cut lock|NAME                the same without a word: all the program sees when it writes at that moment (a broken pipe)
//!   power NAME on|off|again      switch an output on or off (as wlr-output-power does), or off and on again (control.rs; only with
//!                                YGGDRASIL_COMPOSITOR_POWER_AGAIN=1, for the tests: there is no real screen)
//!   clock [stop|run|+MS]         the clock the animations run on: stop it, move a stopped one on, let it run again; without
//!                                a word: "running" or "stopped" and its time (ms). For tests: a frame in an animation
//!   watch                        the connection stays open and hears "desktops" whenever the desktops change (control.rs)
//!   frame-times NAME             the connection stays open and hears a line for each (simulated) flip of the screen NAME
//!                                (control.rs, frametimes.rs; seq counts the flips, direct=0 vrr=0)
//!   quit                         end the compositor
//! and the desktop commands Yggdrasil's own tools use through yggdrasil-wm (wmctl.rs: clients, active, workspaces, workspace N,
//! activate, close, minimize, maximize, send, place, cursor, screens, screens all, pointer-timeout, zoom, modifiers, layers,
//! binds, reload, paste, cursor-theme, keyboard, devices, pointer-held, locker, ctm, transform, exit).
//! The answer is the lines, then "ok" or "error: ...".
//!
//! The input is made here, inside the compositor, for the tests: no input device is opened, and nothing reaches the running
//! desktop. wlr-screencopy (screencopy.rs), ext-image-copy-capture (capture.rs: single windows, drawn on their own, and screens)
//! and wlr-output-power (outputpower.rs) are served from the pictures in memory, and
//! the screens are listed and changed through wlr-output-management (outputmgmt.rs) and Settings' monitors.lua (outputs.rs).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use smithay::backend::allocator::Fourcc;
use smithay::backend::input::TabletToolDescriptor;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::RenderElementStates;
use smithay::backend::renderer::gles::{GlesRenderbuffer, GlesRenderer};
use smithay::backend::renderer::pixman::PixmanRenderer;
use smithay::backend::renderer::{Bind, ExportMem, Offscreen};
use smithay::desktop::utils::OutputPresentationFeedback;
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{EventLoop, Interest, Mode as LoopMode, PostAction};
use smithay::reexports::pixman::Image;
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind as FeedbackKind;
use smithay::utils::{Logical, Point, Transform};

use crate::outputs::Monitor;
use crate::state::{self, App};

mod pen;

/// One virtual output: its size in pixels, its scale and its refresh rate (Hz).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputSpec {
    pub w: i32,
    pub h: i32,
    pub scale: f64,
    pub hz: f64,
}

/// The backend was asked for: `--headless`, `--backend headless` or `--backend=headless`.
pub fn wanted(opts: &[String]) -> bool {
    opts.iter().any(|a| a == "--headless" || a == "--backend=headless")
        || opts.windows(2).any(|w| w[0] == "--backend" && w[1] == "headless")
}

/// "1600x900" (both at least 1, at most 16384).
pub fn parse_size(s: &str) -> Option<(i32, i32)> {
    let (w, h) = s.split_once('x')?;
    let (w, h) = (w.trim().parse::<i32>().ok()?, h.trim().parse::<i32>().ok()?);
    ((1..=16384).contains(&w) && (1..=16384).contains(&h)).then_some((w, h))
}

/// A scale between 0.25 and 8.
pub fn parse_scale(s: &str) -> Option<f64> {
    let v = s.trim().parse::<f64>().ok()?;
    (v.is_finite() && (0.25..=8.0).contains(&v)).then_some(v)
}

/// A refresh rate from 1 to 1000 Hz.
pub fn parse_hz(s: &str) -> Option<f64> {
    let v = s.trim().parse::<f64>().ok()?;
    (v.is_finite() && (1.0..=1000.0).contains(&v)).then_some(v)
}

/// "1600x900", "1600x900@1.5" or "1600x900@1.5@144" (the scale, then the refresh rate: 60 Hz unless given).
pub fn parse_output(s: &str) -> Option<OutputSpec> {
    let mut parts = s.split('@');
    let (w, h) = parse_size(parts.next()?)?;
    let scale = parts.next().map_or(Some(1.0), parse_scale)?;
    let hz = parts.next().map_or(Some(60.0), parse_hz)?;
    parts.next().is_none().then_some(OutputSpec { w, h, scale, hz })
}

/// The outputs asked for on the command line.
pub fn outputs_from(opts: &[String]) -> Result<Vec<OutputSpec>, String> {
    let mut count = 1usize;
    let mut size = (1920, 1080);
    let mut scale = 1.0;
    let mut listed = vec![];
    let mut i = 0;
    let value = |i: usize, name: &str| opts.get(i + 1).cloned().ok_or_else(|| format!("{name} needs a value"));
    while i < opts.len() {
        match opts[i].as_str() {
            "--outputs" => {
                let v = value(i, "--outputs")?;
                count = v.parse().ok().filter(|n| (1..=16).contains(n)).ok_or_else(|| format!("--outputs {v}: give 1 to 16"))?;
                i += 1;
            }
            "--size" => {
                let v = value(i, "--size")?;
                size = parse_size(&v).ok_or_else(|| format!("--size {v}: give WIDTHxHEIGHT, like 1600x900"))?;
                i += 1;
            }
            "--scale" => {
                let v = value(i, "--scale")?;
                scale = parse_scale(&v).ok_or_else(|| format!("--scale {v}: give a number from 0.25 to 8, like 1.5"))?;
                i += 1;
            }
            "--output" => {
                let v = value(i, "--output")?;
                listed.push(
                    parse_output(&v)
                        .ok_or_else(|| format!("--output {v}: give WIDTHxHEIGHT, WIDTHxHEIGHT@SCALE or WIDTHxHEIGHT@SCALE@HZ"))?,
                );
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    if listed.is_empty() {
        listed = vec![OutputSpec { w: size.0, h: size.1, scale, hz: 60.0 }; count];
    }
    Ok(listed)
}

/// Refuse the shared runtime folder, and clear everything that leads to the running desktop (before any thread or child exists).
pub fn check_env() -> Result<PathBuf, String> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or("--headless needs XDG_RUNTIME_DIR: give it a private folder of its own (mode 0700)")?;
    use std::os::unix::fs::MetadataExt;
    let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(u32::MAX);
    runtime_ok(&dir, uid, std::env::var_os("YGGDRASIL_COMPOSITOR_SHARED_RUNTIME").is_some())?;
    if !dir.is_dir() {
        return Err(format!("XDG_RUNTIME_DIR {} is not a folder", dir.display()));
    }
    for v in ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "I3SOCK", "NIRI_SOCKET"] {
        std::env::remove_var(v);
    }
    // the desktop's session bus is not passed on either (a program started here would act on the running desktop's services);
    // a test gives a bus of its own
    if let Some(bus) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS") {
        if desktop_bus(&bus.to_string_lossy(), uid) && std::env::var_os("YGGDRASIL_COMPOSITOR_SHARED_RUNTIME").is_none() {
            std::env::remove_var("DBUS_SESSION_BUS_ADDRESS");
        }
    }
    // nor the system bus: Super+L runs the session's `loginctl lock-session`, which through logind would lock the running
    // desktop; here it finds no bus and does nothing
    if std::env::var_os("YGGDRASIL_COMPOSITOR_SHARED_RUNTIME").is_none() {
        std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", format!("unix:path={}", dir.join("no-system-bus").display()));
    }
    Ok(dir)
}

/// The running desktop's session bus: the one in /run/user/UID (unix:path=/run/user/1000/bus, the usual address).
fn desktop_bus(address: &str, uid: u32) -> bool {
    address.contains(&format!("/run/user/{uid}/")) || address.contains("abstract=") || address.starts_with("systemd:")
}

/// The desktop's own runtime folder (/run/user/UID, however it is spelled) is not for tests, unless asked for.
fn runtime_ok(dir: &Path, uid: u32, allow_shared: bool) -> Result<(), String> {
    let plain: PathBuf = dir.components().collect();
    let shared = plain == Path::new(&format!("/run/user/{uid}"))
        || std::fs::canonicalize(dir).is_ok_and(|d| d == Path::new(&format!("/run/user/{uid}")));
    if shared && !allow_shared {
        return Err(format!("--headless will not use the desktop's own runtime folder {}: give it a private XDG_RUNTIME_DIR (or set YGGDRASIL_COMPOSITOR_SHARED_RUNTIME=1)", dir.display()));
    }
    Ok(())
}

impl OutputSpec {
    fn mode(&self) -> Mode {
        Mode { size: (self.w, self.h).into(), refresh: (self.hz * 1000.0).round() as i32 }
    }
}

/// A pretend connector and the monitor on it, as the hardware backend finds its GPU's: `unplug`, `replug` and `lid` change them,
/// and `Headless::look` does what the hardware backend does then.
pub struct Connector {
    /// HEADLESS-N, or as the kernel names a real one: eDP-1, HDMI-A-1
    name: String,
    /// its monitor's size, scale and refresh rate
    spec: OutputSpec,
    /// which monitor it is; None: its EDID cannot be read
    monitor: Option<Monitor>,
    /// its link is there, and has settled (`Headless::look`)
    linked: bool,
    settled: bool,
    /// it has a CRTC, as a screen of the hardware backend's has: a picture is sent there
    lit: bool,
}

impl Connector {
    /// With a monitor of its own on it.
    pub fn new(name: String, spec: OutputSpec) -> Connector {
        static MONITORS: AtomicU32 = AtomicU32::new(1);
        let serial = (MONITORS.fetch_add(1, Ordering::Relaxed), String::new());
        let monitor = Some(Monitor { make: "Yggdrasil".into(), model: "headless".into(), serial });
        Connector { name, spec, monitor, linked: true, settled: false, lit: false }
    }

    /// A screen for its monitor (its wl_output global and its place come with `App::add_output`).
    pub fn output(&self) -> Output {
        let o = Output::new(
            self.name.clone(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Yggdrasil".into(),
                model: "headless".into(),
                serial_number: String::new(),
            },
        );
        let mode = self.spec.mode();
        o.change_current_state(Some(mode), Some(Transform::Normal), Some(Scale::Fractional(self.spec.scale)), None);
        o.set_preferred(mode);
        if let Some(m) = &self.monitor {
            o.user_data().insert_if_missing(|| m.clone());
        }
        o
    }
}

/// A name `add-output` may give a screen: letters, digits and dashes, as connectors are named (at most 32).
pub fn output_name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 32 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// One output's picture in memory and what is known to be on it.
struct Screen {
    output: Output,
    image: Image<'static, 'static>,
    damage: OutputDamageTracker,
    /// the picture holds the last frame (buffer age 1); false after it was made new
    drawn: bool,
    /// something on it changed since a copy that waits for a change (copy_with_damage) was last made
    changed: bool,
    /// drawn with OpenGL ES: the picture on the GPU it is drawn into, and the colour filter's pass
    gl: Option<GlScreen>,
    /// the other screen's picture while it is a copy of it (copies.rs)
    copied: Option<crate::copies::Kept>,
    /// something changed on it since it was last drawn, and a program's commit did (`commit_dirty`)
    dirty: bool,
    commit_dirty: bool,
    /// its vblank grid: from here on, a vblank every refresh (`pacing::period_of`), as a screen's own
    epoch: Instant,
    /// a frame with a change was drawn: it is shown (a simulated page flip) at this vblank, and the screen is not drawn again
    /// before then
    queued_until: Option<Instant>,
    /// the `flips` command holds its flips back: how many more come (None: all, as ever)
    flips_left: Option<u32>,
    /// the `refuse-frames` command: its GPU refuses its frames, and to switch it off
    refuses: bool,
    /// it is switched off and dark
    off: bool,
    /// what the queued frame is of the lock (`App::lock_frame`), for its flip
    queued_lock: Option<u64>,
    /// its last simulated flip
    last_flip: Option<Instant>,
    /// after a pass that drew nothing: not drawn again before this vblank, unless the change may go through (`pacing::held`)
    hold: Option<crate::pacing::Hold>,
    /// under a full screen window: what is not its own frame waits for it until shortly before the vblank, and until when it waits
    late: crate::pacing::Late,
    waits: Option<Instant>,
    /// its frame callbacks are owed when the hold ends: the pass drew nothing, so no flip sends them
    callbacks_due: bool,
    /// what its last frame's picture on top asked for tearing (tearing.rs; headless never flips asynchronously: the `frames`
    /// command shows it to the tests)
    tear_ask: crate::tearing::Ask,
    /// the full screen window's commits drawn so far (a hold its own empty commit armed: `pacing::Hold::by_game`)
    game_drawn: u64,
    /// for the frame-times stream (frametimes.rs): the full screen window's commits in the last frame queued, and those when
    /// the frame now queued was drawn with whether it has a new one of them; its last flip on CLOCK_MONOTONIC, and the last
    /// that showed a new frame of that window
    queued_game: u64,
    queued_meta: Option<(state::GameCommits, bool)>,
    last_flip_mono: Option<Duration>,
    last_game_flip: Option<Duration>,
    /// the `frames` command's `output` line: passes over it, frames drawn with a change, flips
    passes: u64,
    frames: u64,
    flips: u64,
    /// the presentation feedback the queued frame's flip answers, and that of passes that drew nothing (answered when their
    /// hold ends, or by the next flip): with the frame clock's time, no hardware flags (present.rs)
    queued_feedback: Vec<OutputPresentationFeedback>,
    empty_feedback: Vec<OutputPresentationFeedback>,
    /// the fifo updates passes that drew nothing showed (present.rs `showing_fifo`): latched at the vblank they would have
    /// gone out at, the hold's end, or the queued frame's flip when one drew nothing while a frame was queued (on the hardware
    /// backend a queued screen is not drawn again before its flip). An update made after such a pass waits for the frame
    /// that draws it (YGG-470)
    empty_fifo: state::ShownFifo,
}

impl Screen {
    /// One refresh of the screen's mode.
    fn period(&self) -> Duration {
        crate::pacing::period_of(self.output.current_mode().map_or(60_000, |m| m.refresh))
    }

    /// When its queued frame is shown (its simulated flip); None with none queued, or while its flips are held back.
    fn flip_at(&self) -> Option<Instant> {
        self.queued_until.filter(|_| self.flips_left != Some(0))
    }

    /// The vblank after `now` on its grid.
    fn next_vblank(&self, now: Instant) -> Instant {
        crate::pacing::next_vblank(Some(self.last_flip.unwrap_or(self.epoch)), self.period(), now, false)
    }
}

struct GlScreen {
    target: GlesRenderbuffer,
    filter: crate::filter::Screen,
}

pub struct Headless {
    renderer: PixmanRenderer,
    /// OpenGL ES on Mesa's software device (YGGDRASIL_COMPOSITOR_RENDERER=gles): the screens are drawn with it
    gl: Option<Box<GlesRenderer>>,
    /// a picture for each output in the space (screens that are switched off or gone have none)
    screens: Vec<Screen>,
    /// the number the next screen plugged in gets (HEADLESS-n; never one used before)
    next: usize,
    /// a pass is already asked for (the wake-ups before it are folded into it)
    pending: bool,
    /// the timer for the next simulated flip or the end of a hold (`arm`): when it fires, and its source
    timer: Option<(Instant, smithay::reexports::calloop::RegistrationToken)>,
    /// The control socket's watchers (control.rs).
    control: crate::control::Control,
    /// Frames drawn with a change on a screen, and passes that drew a screen (the `frames` command).
    drawn: u64,
    passes: u64,
    /// The modes `refuse-mode` named, which the App's mode_check refuses for their screen.
    refused: Rc<RefCell<Vec<(String, Mode)>>>,
    /// the connectors, and the laptop's lid (`lid`)
    connectors: Vec<Connector>,
    lid_closed: bool,
    /// the pen near the glass, and where it is (headless/pen.rs)
    pen: Option<(TabletToolDescriptor, Point<f64, Logical>)>,
}

/// The commands, for an unknown one's answer: this backend's own (`command`), the common ones (control.rs) and the tools'
/// (wmctl.rs).
const USAGE: &str = "outputs, resize NAME WxH, scale NAME S, power NAME on|off|again, shown NAME, virtual-output add NAME WxH[@S[@HZ]] [alone], \
                     virtual-output remove NAME, add-output WxH[@S[@HZ]] [NAME] (S the scale), \
                     remove-output NAME, refuse-mode NAME WxH[@HZ] (HZ the rate), refuse-frames NAME on|off, flips NAME stop|one|run, announce NAME off|on, unplug NAME, \
                     replug NAME [WxH[@S[@HZ]] [unreadable]], lid open|closed, away on|off, main, screenshot NAME FILE [pointer], pointer-look, windows, free, focus, workspace, \
                     lock, switcher, hint, frames, key COMBO..., key-down COMBO, key-up COMBO, type TEXT, pointer X Y, click [BUTTON], \
                     press [BUTTON], release [BUTTON], pointer-move DX DY, scroll DY [DX], wheel N, input, leds, touch-down ID X Y, \
                     touch-move ID X Y, touch-up ID, touch-cancel, swipe FINGERS DX DY, pinch FINGERS SCALE, hold FINGERS, pen-in X Y [pen|eraser], pen-move X Y [PRESSURE [TILT_X TILT_Y]], \
                     pen-down [PRESSURE], pen-up, pen-button 1|2 press|release, pen-out, pen-unplug, protocol-error lock|NAME, cut lock|NAME, \
                     clock [stop|run|+MS], watch, frame-times NAME, next-keys [plain], quit; for the tools: clients, \
                     active, workspaces, workspace N, activate ID, close ID, minimize ID, maximize ID on|off|toggle, send ID N, \
                     place ID X Y W H, finger-move ID, \
                     cursor, screens [all], layers, binds, shortcuts, key-names N..., reload, pointer-timeout [S], zoom [FACTOR], modifiers, held, \
                     paste ctrl|ctrl+shift, cursor-theme [NAME SIZE], keyboard [LAYOUT [VARIANT]], devices, pointer-held, locker, ctm, \
                     transform [NAME N], mounted, copies, varies, exit";

/// This backend's own commands (`own_command`; the touch ones are `touch_command`'s, the pen's headless/pen.rs's).
const OWN: [&str; 29] = [
    "resize",
    "add-output",
    "remove-output",
    "refuse-mode",
    "refuse-frames",
    "flips",
    "announce",
    "unplug",
    "replug",
    "lid",
    "away",
    "screenshot",
    "key",
    "key-down",
    "key-up",
    "type",
    "pointer",
    "click",
    "press",
    "release",
    "pointer-move",
    "scroll",
    "wheel",
    "input",
    "leds",
    "protocol-error",
    "cut",
    "clock",
    "frames",
];

fn new_image(renderer: &mut PixmanRenderer, o: &Output) -> Result<Image<'static, 'static>, String> {
    let size = o.current_mode().map(|m| m.size).unwrap_or((1, 1).into());
    renderer
        .create_buffer(Fourcc::Xrgb8888, (size.w, size.h).into())
        .map_err(|e| format!("cannot make a {}x{} picture: {e}", size.w, size.h))
}

/// OpenGL ES on Mesa's software device (llvmpipe, through its software EGL device): no GPU and no screen.
pub fn software_gles() -> Result<GlesRenderer, String> {
    use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
    let device = EGLDevice::enumerate().ok().and_then(|mut all| all.find(|d| d.is_software())).ok_or("no software EGL device (Mesa)")?;
    // SAFETY: the display is made once here and kept by the context, which the renderer keeps
    let display = unsafe { EGLDisplay::new(device) }.map_err(|e| format!("the software EGL device gave no display: {e}"))?;
    let context = EGLContext::new(&display).map_err(|e| format!("EGL context: {e}"))?;
    // SAFETY: the context is current only on this thread
    unsafe { GlesRenderer::new(context) }.map_err(|e| format!("OpenGL ES: {e}"))
}

impl Headless {
    fn new(connectors: Vec<Connector>) -> Result<Headless, String> {
        let renderer = PixmanRenderer::new().map_err(|e| format!("the software renderer did not start: {e}"))?;
        let gl = match std::env::var("YGGDRASIL_COMPOSITOR_RENDERER").as_deref() {
            Ok("gles" | "gl") => {
                let gl = software_gles().map_err(|e| format!("OpenGL ES was asked for and did not start: {e}"))?;
                eprintln!("yggdrasil-compositor: headless: the screens drawn with OpenGL ES (Mesa's software device)");
                Some(Box::new(gl))
            }
            _ => None,
        };
        Ok(Headless {
            renderer,
            gl,
            screens: vec![],
            next: connectors.len() + 1,
            pending: false,
            timer: None,
            control: Default::default(),
            drawn: 0,
            passes: 0,
            refused: Rc::default(),
            connectors: connectors.into_iter().map(|c| Connector { settled: true, lit: true, ..c }).collect(),
            lid_closed: false,
            pen: None,
        })
    }

    /// The connectors changed: what the hardware backend does with its GPU's then (udev.rs, `device_changed`), with these. A
    /// monitor just plugged in counts for the lid at once, and is set up after the rest, when its link has settled (SETTLE there,
    /// no wait here).
    fn look(&mut self, app: &mut App) {
        self.look_once(app);
        if self.connectors.iter().any(|c| !c.settled) {
            self.connectors.iter_mut().for_each(|c| c.settled = true);
            self.look_once(app);
        }
    }

    fn look_once(&mut self, app: &mut App) {
        let screens = self.connectors.iter().filter(|c| c.linked).map(|c| (c.name.clone(), app.on_once_set_up(&c.name)));
        let lid = crate::laptop::lid_takes_off(self.lid_closed, &screens.collect::<Vec<_>>());
        let kept = app.leaving_outputs();
        let (mut came, mut gone) = (vec![], vec![]);
        for c in &mut self.connectors {
            let there = c.linked && !lid.contains(&c.name);
            if c.lit && !there {
                c.lit = false;
                gone.extend(app.head(&c.name).map(|h| h.output.clone()));
            } else if there && !c.lit {
                let back = crate::outputs::kept_for(&kept, &c.name, c.monitor.as_ref()).cloned();
                if let Some(o) = back.or_else(|| c.settled.then(|| c.output())) {
                    c.lit = true;
                    came.push((o, c.spec.scale));
                }
            }
        }
        app.connectors_changed(came, &gone, &lid);
    }

    /// A picture for every output in the space, none for those that left it.
    fn sync(&mut self, app: &App) {
        let shown = || app.space.outputs().chain(app.copies().map(|(copy, _)| copy));
        self.screens.retain(|s| shown().any(|o| *o == s.output));
        for o in shown() {
            if self.screens.iter().any(|s| s.output == *o) {
                continue;
            }
            match new_image(&mut self.renderer, o) {
                Ok(image) => self.screens.push(Screen {
                    output: o.clone(),
                    image,
                    damage: OutputDamageTracker::from_output(o),
                    drawn: false,
                    changed: true,
                    gl: None,
                    copied: None,
                    dirty: true,
                    commit_dirty: false,
                    epoch: Instant::now(),
                    queued_until: None,
                    flips_left: None,
                    refuses: false,
                    off: false,
                    queued_lock: None,
                    last_flip: None,
                    hold: None,
                    late: Default::default(),
                    waits: None,
                    callbacks_due: false,
                    tear_ask: crate::tearing::Ask::NotFull,
                    game_drawn: 0,
                    queued_game: 0,
                    queued_meta: None,
                    last_flip_mono: None,
                    last_game_flip: None,
                    passes: 0,
                    frames: 0,
                    flips: 0,
                    queued_feedback: vec![],
                    empty_feedback: vec![],
                    empty_fifo: vec![],
                }),
                Err(e) => eprintln!("yggdrasil-compositor: {e}"),
            }
        }
    }

    /// The screens that changed (`App::take_dirty`) are to be drawn, and whether a program's commit changed them.
    fn mark(&mut self, changed: &state::Dirty) {
        for s in &mut self.screens {
            if changed.all {
                s.dirty = true;
                s.commit_dirty |= changed.all_by_commit;
            }
            if let Some((_, by_commit)) = changed.outputs.iter().find(|(o, _)| *o == s.output) {
                s.dirty = true;
                s.commit_dirty |= by_commit;
            }
        }
    }

    /// One pass, as the hardware backend's vblanks and draws go: each screen whose queued frame's vblank has come flips (its
    /// frame callbacks go out, timed at that vblank), a screen whose hold ended sends the callbacks it owes, and each screen
    /// that changed and is neither queued nor held is drawn. A frame with a change is queued for the next vblank on the
    /// screen's grid; one with none holds the screen until then. With `all` (a screenshot shows what is pending) every screen
    /// is drawn now, held, queued or not.
    fn pass(&mut self, app: &mut App, all: bool) {
        self.sync(app);
        app.clock.begin_pass();
        let now = Instant::now();
        let mono = app.mono_now();
        for s in &mut self.screens {
            if let Some(vblank) = s.flip_at().filter(|v| *v <= now) {
                (s.queued_until, s.last_flip, s.callbacks_due) = (None, Some(vblank), false);
                s.late.flipped(vblank, s.period());
                s.flips += 1;
                s.flips_left = s.flips_left.map(|n| n - 1);
                app.lock_frame_shown(&s.output, s.queued_lock.take());
                let t = mono.saturating_sub(now - vblank);
                // the vblank grid for timed commits, and the feedback this frame answers
                crate::timing::flipped(&s.output, t, s.flips, false);
                let refresh = crate::timing::refresh_kind(false, s.period());
                let mut feedback = std::mem::take(&mut s.queued_feedback);
                feedback.append(&mut s.empty_feedback);
                crate::timing::present(feedback, t, refresh, s.flips, FeedbackKind::empty());
                app.latch(std::mem::take(&mut s.empty_fifo));
                app.send_frames_on(&s.output, t);
                let (game, game_frame) = s.queued_meta.take().unwrap_or_default();
                let name = s.output.name();
                if app.frame_times.watching(&name) {
                    let record = crate::frametimes::Record {
                        seq: s.flips as u32,
                        t,
                        since: s.last_flip_mono.map(|l| t.saturating_sub(l)),
                        game: game_frame,
                        game_since: s.last_game_flip.map(|l| t.saturating_sub(l)),
                        commit_to_flip: game.last.map(|c| vblank.saturating_duration_since(c)),
                        direct: false,
                        vrr: false,
                    };
                    app.frame_times.push(&name, &record);
                }
                s.last_flip_mono = Some(t);
                if game_frame {
                    s.last_game_flip = Some(t);
                }
            }
            if s.callbacks_due && s.hold.is_none_or(|h| h.until <= now) {
                // the vblank a pass that drew nothing would have gone out at: its feedback, its fifo updates latched
                let at = mono.saturating_sub(now.saturating_duration_since(s.hold.map_or(now, |h| h.until)));
                (s.callbacks_due, s.hold) = (false, None);
                crate::timing::present_held(&s.output, std::mem::take(&mut s.empty_feedback), at, FeedbackKind::empty());
                app.latch(std::mem::take(&mut s.empty_fifo));
                app.send_frames_on(&s.output, mono);
            }
        }
        // a window that has just closed: its last picture, from the screen, for its closing animation (not while the screens are
        // drawn through a colour filter: the picture would be filtered twice)
        let filtered = self.gl.is_some() && app.filter_matrix().is_some();
        for c in app.closing.iter_mut().filter(|c| c.picture.is_none() && !filtered) {
            if let Some((rect, picture)) = self.picture_of(c.rect, app.look.border) {
                c.rect = rect;
                c.picture = Some(picture);
            }
        }
        app.closing.retain(|c| c.picture.is_some());
        // (a pass that only flips or sends the callbacks a hold owed looks at no screen: it is not counted)
        let mut looked = false;
        for s in &mut self.screens {
            let game = app.game_commits(&s.output).count;
            let held = crate::pacing::held(s.hold, now, s.commit_dirty, game != s.game_drawn);
            // a copy of the screen asked for gets what it shows now (the hardware draws a copy anew): a screen that changed
            // is drawn for it, queued or held
            let copied = s.dirty && copy_asked(app, &s.output);
            if !all && !copied && !(s.dirty && s.queued_until.is_none() && held.is_none()) {
                continue;
            }
            let full = app.fullscreen_on(&s.output) && app.is_lit(&s.output) && !app.locked && !all && !copied;
            s.waits = s.late.wait(full, game != s.game_drawn, s.last_flip, s.period(), now);
            if s.waits.is_some() {
                continue;
            }
            let (by_commit, by_game) = (std::mem::take(&mut s.commit_dirty), game != s.game_drawn);
            (s.dirty, s.game_drawn) = (false, game);
            s.passes += 1;
            looked = true;
            // the timed commits due by the time this frame goes out are released first, so it has them
            let target = crate::timing::frame_target(crate::timing::vblanks(&s.output), s.period(), app.mono_now());
            app.release_timers(&s.output, target);
            let dark = !app.is_lit(&s.output);
            // lit again, it is drawn whole, as the hardware backend does it
            s.drawn &= dark || !s.off;
            let began = Instant::now();
            let done = draw_screen(&mut self.renderer, self.gl.as_deref_mut(), s, app);
            s.late.drew(began.elapsed());
            let refused = s.refuses && if dark { !s.off } else { done == Some(true) };
            let done = done.filter(|_| !refused);
            self.drawn += done.unwrap_or(false) as u64;
            let now = Instant::now();
            if done.is_some() && dark {
                // dark at once, with no frame and no flip, but not before the frame on its way was shown
                s.off = s.queued_until.is_none();
                s.dirty = !s.off;
                if s.off {
                    s.queued_feedback.clear();
                    app.lock_frame_shown(&s.output, app.lock_frame());
                    app.is_dark_now(&s.output);
                }
            } else if dark {
                app.not_dark_yet(&s.output, false);
            } else if done.is_some() {
                s.off = false;
                // a frame of the lock is shown at its flip; one that changed nothing is what the screen shows already, or
                // will at the flip on its way
                match s.queued_until.is_some() || done == Some(true) {
                    true => s.queued_lock = app.lock_frame(),
                    false => app.lock_frame_shown(&s.output, app.lock_frame()),
                }
            }
            match done.map(|changed| changed && !dark) {
                Some(true) => {
                    s.frames += 1;
                    s.queued_until = s.queued_until.or(Some(s.next_vblank(now)));
                    // on its way: the fifo updates it shows are latched (those passes that drew nothing showed among them)
                    app.latched(&s.output);
                    (s.hold, s.callbacks_due) = (None, false);
                    s.empty_fifo.clear();
                    // what the flip shows of the full screen window (a frame drawn again before its flip keeps a new one)
                    let g = app.game_commits(&s.output);
                    let fresh = s.queued_meta.is_some_and(|(_, f)| f) || g.count != s.queued_game;
                    (s.queued_meta, s.queued_game) = (Some((g, fresh)), g.count);
                }
                // a frame on its way sends the callbacks at its flip, and latches what this pass showed
                Some(false) if s.queued_until.is_some() => s.empty_fifo.extend(app.showing_fifo(&s.output)),
                Some(false) => {
                    s.hold = Some(crate::pacing::Hold { until: s.next_vblank(now), strict: by_commit, by_game });
                    s.callbacks_due = true;
                    s.empty_fifo.extend(app.showing_fifo(&s.output));
                }
                None => {
                    // it shows an older picture: drawn again a refresh later, whole, whether anything changes until then or not
                    (s.drawn, s.dirty, s.commit_dirty) = (false, true, by_commit);
                    s.queued_feedback.clear();
                    s.hold = Some(crate::pacing::Hold { until: now + s.period(), strict: true, by_game: false });
                    s.callbacks_due = true;
                    s.empty_fifo.extend(app.showing_fifo(&s.output));
                }
            }
        }
        self.passes += u64::from(looked);
        self.serve_copies(app);
        self.serve_captures(app);
        self.look_at_corners(app);
        // what follows a pass that drew, as on the hardware backend (an animation's next frame is at each screen's own rate: after a
        // pass that looked at no screen they all wait for a vblank, and asking again would turn the loop round until it comes)
        if looked {
            app.keep_moving();
            app.refresh_space();
            app.foreign_refresh(None);
            app.workspaces_refresh();
            app.popups.cleanup();
        }
        let _ = app.display_handle.flush_clients();
    }

    /// When the next pass is due without a wake-up: the earliest queued frame's vblank, the end of a hold on a screen that
    /// is to be drawn or owes its callbacks, or the late moment one waits for. None while nothing waits.
    fn due(&self) -> Option<Instant> {
        self.screens
            .iter()
            .flat_map(|s| {
                s.flip_at()
                    .into_iter()
                    .chain(s.hold.filter(|_| s.dirty || s.callbacks_due).map(|h| h.until))
                    .chain(s.waits.filter(|_| s.dirty))
            })
            .min()
    }

    /// The screen copies asked for (wlr-screencopy), made from the pictures just drawn. A copy that waits for a change waits on.
    fn serve_copies(&mut self, app: &mut App) {
        if app.screencopy.pending.is_empty() {
            return;
        }
        let when: Duration = smithay::utils::Clock::<smithay::utils::Monotonic>::new().now().into();
        let mut served: Vec<String> = vec![];
        for c in std::mem::take(&mut app.screencopy.pending) {
            let Some(s) = self.screens.iter().find(|s| s.output == c.output) else {
                c.frame.failed();
                continue;
            };
            let key = smithay::reexports::wayland_server::Resource::client(&c.frame).map(|cl| (cl.id(), s.output.name()));
            let first = key.as_ref().is_some_and(|k| !app.screencopy.seen.contains(k));
            if c.with_damage && !first && !s.changed {
                app.screencopy.pending.push(c);
                continue;
            }
            if let Some(k) = key {
                app.screencopy.saw(&app.display_handle, k);
            }
            if c.with_damage {
                served.push(s.output.name());
            }
            let pointer = if c.cursor { app.pointer_picture(&s.output) } else { None };
            let (bytes, stride) = pixels(&s.image);
            crate::screencopy::fill(&c, bytes, stride, pointer.as_ref().map(|(p, at)| (&**p, *at)), when);
        }
        for s in &mut self.screens {
            if served.contains(&s.output.name()) {
                s.changed = false;
            }
        }
    }

    /// The window and screen copies asked for (ext-image-copy-capture), made after the frame is drawn. A copy after the first in a
    /// session waits until its source changed; one whose source changed size fails, with the new size told (the program asks
    /// again with a buffer of that size).
    fn serve_captures(&mut self, app: &mut App) {
        use crate::capture::Source;
        use smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_frame_v1::FailureReason;
        if app.capture.pending.is_empty() {
            return;
        }
        let when: Duration = smithay::utils::Clock::<smithay::utils::Monotonic>::new().now().into();
        for p in std::mem::take(&mut app.capture.pending) {
            let Some(i) = app.capture.sessions.iter().position(|s| s.resource == p.session) else {
                p.frame.failed(FailureReason::Stopped);
                continue;
            };
            let source = app.capture.sessions[i].source.clone();
            let size = app.capture_size(&source);
            let s = &mut app.capture.sessions[i];
            let Some(size) = size else {
                if !s.stopped {
                    s.stopped = true;
                    s.resource.stopped();
                }
                p.frame.failed(FailureReason::Stopped);
                continue;
            };
            if size != s.told {
                s.told = size;
                crate::capture::constraints(&s.resource, size);
                p.frame.failed(FailureReason::BufferConstraints);
                continue;
            }
            if !s.fresh && !s.dirty {
                app.capture.pending.push(p);
                continue;
            }
            s.fresh = false;
            s.dirty = false;
            let cursors = s.cursors;
            match source {
                Source::Window(surface) => {
                    // nothing of the session is copied while it is locked
                    let w = app.window_for(&surface).filter(|_| !app.locked);
                    let Some(w) = w else {
                        p.frame.failed(FailureReason::Unknown);
                        continue;
                    };
                    let scale = app.window_output(&w).current_scale().fractional_scale();
                    match self.window_picture(&w, size, scale) {
                        Some(image) => {
                            let (bytes, stride) = pixels(&image);
                            crate::capture::fill(&p, bytes, stride, size, None, when);
                        }
                        None => p.frame.failed(FailureReason::Unknown),
                    }
                }
                Source::Output(o) => {
                    let Some(scr) = self.screens.iter().find(|x| x.output == o) else {
                        p.frame.failed(FailureReason::Stopped);
                        continue;
                    };
                    let pointer = if cursors { app.pointer_picture(&o) } else { None };
                    let (bytes, stride) = pixels(&scr.image);
                    crate::capture::fill(&p, bytes, stride, size, pointer.as_ref().map(|(p, at)| (&**p, *at)), when);
                }
                Source::Gone => p.frame.failed(FailureReason::Stopped),
            }
        }
    }

    /// The decorated windows' top strips due to be looked at (corners.rs), each drawn on its own from the program's picture.
    fn look_at_corners(&mut self, app: &mut App) {
        let now = Instant::now();
        for w in app.corner_jobs(now) {
            let scale = app.window_output(&w).current_scale().fractional_scale();
            let g = state::picture_geometry(&w);
            let (width, height) = crate::readback::strip_size(g.size, scale);
            if let Some(image) = self.picture_from(&w, g, (width as u32, height as u32), scale) {
                let (bytes, stride) = pixels(&image);
                app.corner_found(&w, bytes, stride, (width, height), scale, now);
            }
        }
    }

    /// A window drawn on its own, `size` pixels at `scale` (its own picture and its menus, without the compositor's border and
    /// shadow; transparent where it draws nothing): its copy, whether it is covered, on another desktop or minimized. (Drawn into
    /// a picture of its own and then copied: Smithay cannot draw into a program's shared memory while it reads the window's.)
    fn window_picture(&mut self, w: &smithay::desktop::Window, size: (u32, u32), scale: f64) -> Option<Image<'static, 'static>> {
        self.picture_from(w, state::window_geometry(w), size, scale)
    }

    /// A window drawn on its own with `geo` (from its surface's origin) at the picture's top left corner.
    fn picture_from(
        &mut self,
        w: &smithay::desktop::Window,
        geo: smithay::utils::Rectangle<i32, smithay::utils::Logical>,
        size: (u32, u32),
        scale: f64,
    ) -> Option<Image<'static, 'static>> {
        use smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement;
        use smithay::backend::renderer::element::AsRenderElements;
        let mut image = self.renderer.create_buffer(Fourcc::Argb8888, (size.0 as i32, size.1 as i32).into()).ok()?;
        let at = smithay::utils::Point::<i32, smithay::utils::Physical>::from((
            -(geo.loc.x as f64 * scale).round() as i32,
            -(geo.loc.y as f64 * scale).round() as i32,
        ));
        let elements: Vec<WaylandSurfaceRenderElement<PixmanRenderer>> =
            w.render_elements(&mut self.renderer, at, smithay::utils::Scale::from(scale), 1.0);
        let mut damage = OutputDamageTracker::new((size.0 as i32, size.1 as i32), scale, Transform::Normal);
        let mut target = self.renderer.bind(&mut image).ok()?;
        damage.render_output(&mut self.renderer, &mut target, 0, &elements, [0.0f32, 0.0, 0.0, 0.0]).ok()?;
        drop(target);
        Some(image)
    }

    /// The pixels of the screen under `rect` (logical, with `border` around it): what a window looked like as it closed. The
    /// rectangle they cover (cut to the screen) and the picture with the screen's name.
    fn picture_of(
        &self,
        rect: crate::look::RectF,
        border: i32,
    ) -> Option<(crate::look::RectF, (smithay::backend::renderer::element::memory::MemoryRenderBuffer, String))> {
        let mid = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        let s = self.screens.iter().find(|s| state::output_rect(&s.output).to_f64().contains(mid))?;
        if !s.drawn {
            return None;
        }
        let (scale, origin) = (s.output.current_scale().fractional_scale(), s.output.current_location());
        let b = border as f64;
        let outer = crate::look::RectF { x: rect.x - b, y: rect.y - b, w: rect.w + 2.0 * b, h: rect.h + 2.0 * b };
        let p = outer.physical(origin, scale);
        let screen =
            smithay::utils::Rectangle::<i32, smithay::utils::Physical>::from_size((s.image.width() as i32, s.image.height() as i32).into());
        let p = p.intersection(screen).filter(|p| p.size.w > 0 && p.size.h > 0)?;
        let (bytes, stride) = pixels(&s.image);
        let mut data = Vec::with_capacity((p.size.w * p.size.h * 4) as usize);
        for y in p.loc.y..p.loc.y + p.size.h {
            let row = y as usize * stride;
            data.extend_from_slice(&bytes[row + p.loc.x as usize * 4..row + (p.loc.x + p.size.w) as usize * 4]);
        }
        let buffer = smithay::backend::renderer::element::memory::MemoryRenderBuffer::from_slice(
            &data,
            Fourcc::Xrgb8888,
            (p.size.w, p.size.h),
            1,
            Transform::Normal,
            None,
        );
        let covered = crate::look::RectF {
            x: origin.x as f64 + p.loc.x as f64 / scale,
            y: origin.y as f64 + p.loc.y as f64 / scale,
            w: p.size.w as f64 / scale,
            h: p.size.h as f64 / scale,
        };
        Some((covered, (buffer, s.output.name())))
    }

    fn screen(&self, name: &str) -> Option<&Screen> {
        self.screens.iter().find(|s| s.output.name() == name)
    }
}

/// One screen drawn with OpenGL ES: its elements (through the colour filter's shader while one is on: filter.rs) into its
/// picture on the GPU, read back into its picture in memory when something changed. Some(something changed, the elements'
/// states), or None when it could not be drawn.
fn draw_gl(gl: &mut GlesRenderer, s: &mut Screen, app: &mut App, age: usize) -> Option<(bool, RenderElementStates)> {
    let size = s.output.current_mode()?.size;
    if s.gl.is_none() {
        match gl.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into()) {
            Ok(target) => s.gl = Some(GlScreen { target, filter: Default::default() }),
            Err(e) => {
                eprintln!("yggdrasil-compositor: {}: no picture for it on the GPU: {e}", s.output.name());
                return None;
            }
        }
    }
    let g = s.gl.as_mut()?;
    let (elements, clear): (Vec<state::Elem>, [f32; 4]) = if !app.is_lit(&s.output) {
        (vec![], [0.0, 0.0, 0.0, 1.0])
    } else if let Some(of) = app.copied_by(&s.output).cloned() {
        (state::Draw::copied(app, gl, s.copied.get_or_insert_default(), &s.output, &of), [0.0, 0.0, 0.0, 1.0])
    } else if app.locked {
        (app.lock_elements(gl, &s.output), [0.0, 0.0, 0.0, 1.0])
    } else {
        (app.scene(gl, &s.output), [0.05, 0.05, 0.08, 1.0])
    };
    s.tear_ask = crate::tearing::asked(&elements, &s.output, app.fullscreen_on(&s.output), |e| e.kind());
    let elements = g.filter.through(gl, &s.output, app.filter_matrix(), elements, clear);
    let mut fb = gl.bind(&mut g.target).ok()?;
    let r = s.damage.render_output(gl, &mut fb, age, &elements, clear).ok()?;
    let changed = r.damage.is_some_and(|d| !d.is_empty());
    let mut states = r.states;
    // the windows drawn in the colour filter's pass: their states are the pass's
    g.filter.add_states_to(&mut states);
    if changed {
        // XRGB8888's own order where the GPU reads it, else GL's RGBA, swapped (readback.rs)
        let region = smithay::utils::Rectangle::from_size((size.w, size.h).into());
        let (mapping, rgba) = match gl.copy_framebuffer(&fb, region, Fourcc::Argb8888) {
            Ok(m) => (m, false),
            Err(_) => (gl.copy_framebuffer(&fb, region, Fourcc::Abgr8888).ok()?, true),
        };
        let (w, h) = (size.w as usize, size.h as usize);
        let data = crate::readback::to_xrgb(gl.map_texture(&mapping).ok()?, w, h, rgba);
        let stride = s.image.stride();
        // SAFETY: the picture is `h` rows `stride` bytes apart (made at this size), and nothing else reads or writes it now
        let into = unsafe { std::slice::from_raw_parts_mut(s.image.data() as *mut u8, stride * s.image.height()) };
        for (y, row) in data.chunks(w * 4).enumerate().take(h) {
            into[y * stride..y * stride + w * 4].copy_from_slice(row);
        }
    }
    Some((changed, states))
}

/// An output's picture: XRGB8888, rows `stride` bytes apart.
fn pixels<'a>(image: &'a Image<'static, 'static>) -> (&'a [u8], usize) {
    let (h, stride) = (image.height(), image.stride());
    // SAFETY: the picture is h rows `stride` bytes apart, alive (and not drawn to) while `image` is borrowed here
    (unsafe { std::slice::from_raw_parts(image.data() as *const u8, stride * h) }, stride)
}

/// Write an output's picture as an 8-bit RGB PNG, the pointer painted over it when given.
fn write_png(image: &Image<'static, 'static>, path: &Path, pointer: Option<(&crate::pointer::Picture, (i32, i32))>) -> Result<(), String> {
    let (w, h) = (image.width(), image.height());
    let (bytes, stride) = pixels(image);
    let mut with_pointer;
    let bytes = match pointer {
        Some((pic, at)) => {
            with_pointer = bytes.to_vec();
            crate::pointer::blend(&mut with_pointer, stride, (w as u32, h as u32), pic, at);
            &with_pointer[..]
        }
        None => bytes,
    };
    let mut rgb = Vec::with_capacity(w * h * 3);
    for row in bytes.chunks(stride).take(h) {
        for px in row[..w * 4].as_chunks::<4>().0 {
            let v = u32::from_ne_bytes([px[0], px[1], px[2], px[3]]);
            rgb.extend_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8]);
        }
    }
    let file = std::fs::File::create(path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgb).map_err(|e| e.to_string())?;
    Ok(())
}

/// Run the headless backend until `quit` (or the loop is stopped). The outputs are already mapped in the space.
/// Whether a copy of the screen `o` waits to be made from its picture: wlr-screencopy's, or a screen's ext-image-copy-capture.
fn copy_asked(app: &App, o: &Output) -> bool {
    app.screencopy.pending.iter().any(|c| c.output == *o)
        || app.capture.pending.iter().any(|p| {
            app.capture.sessions.iter().any(|s| s.resource == p.session && matches!(&s.source, crate::capture::Source::Output(x) if x == o))
        })
}

/// Draw one screen (only what changed): Some(something changed), or None when it could not be drawn. Which screen times each
/// surface follows from what was drawn (a screen switched off has nothing drawn: its surfaces lose it).
fn draw_screen(renderer: &mut PixmanRenderer, gl: Option<&mut GlesRenderer>, s: &mut Screen, app: &mut App) -> Option<bool> {
    let size = s.output.current_mode().map(|m| m.size).unwrap_or_default();
    if s.image.width() as i32 != size.w || s.image.height() as i32 != size.h {
        match new_image(renderer, &s.output) {
            Ok(img) => {
                s.image = img;
                s.damage = OutputDamageTracker::from_output(&s.output);
                s.drawn = false;
                s.gl = None;
            }
            Err(e) => {
                eprintln!("yggdrasil-compositor: {e}");
                return None;
            }
        }
    }
    let age = if s.drawn { 1 } else { 0 };
    if app.copied_by(&s.output).is_none() {
        s.copied = None;
    }
    let done = match gl {
        Some(gl) => draw_gl(gl, s, app, age),
        None => {
            let mut target = renderer.bind(&mut s.image).ok()?;
            let changed = |r: Result<smithay::backend::renderer::damage::RenderOutputResult<'_>, _>| match r {
                Ok(r) => Some((r.damage.is_some_and(|d| !d.is_empty()), r.states)),
                Err(_) => None,
            };
            s.tear_ask = crate::tearing::Ask::NotFull;
            if !app.is_lit(&s.output) {
                // switched off (wlr-output-power): black, as a screen that is off
                let none: Vec<state::PixElem> = vec![];
                changed(s.damage.render_output(renderer, &mut target, age, &none, [0.0f32, 0.0, 0.0, 1.0]))
            } else if let Some(of) = app.copied_by(&s.output).cloned() {
                drop(target);
                let elements = state::Draw::copied(app, renderer, s.copied.get_or_insert_default(), &s.output, &of);
                let mut target = renderer.bind(&mut s.image).ok()?;
                changed(s.damage.render_output(renderer, &mut target, age, &elements, [0.0f32, 0.0, 0.0, 1.0]))
            } else if app.locked {
                let elements = app.lock_elements(renderer, &s.output);
                changed(s.damage.render_output(renderer, &mut target, age, &elements, [0.0f32, 0.0, 0.0, 1.0]))
            } else {
                let elements = app.scene(renderer, &s.output);
                s.tear_ask = crate::tearing::asked(&elements, &s.output, app.fullscreen_on(&s.output), |e| e.kind());
                changed(s.damage.render_output(renderer, &mut target, age, &elements, [0.05f32, 0.05, 0.08, 1.0]))
            }
        }
    };
    if let Some((changed, states)) = &done {
        // which screen times each surface, then the presentation feedback that goes by it
        app.update_primary_scanout(&s.output, states);
        let feedback = app.take_feedback(&s.output, states);
        match changed {
            true => {
                s.queued_feedback.append(&mut s.empty_feedback);
                s.queued_feedback.push(feedback);
            }
            false => s.empty_feedback.push(feedback),
        }
    }
    let done = done.map(|(changed, _)| changed);
    s.drawn = done.is_some();
    s.changed |= done.unwrap_or(false) || age == 0;
    if done == Some(true) && !app.capture.sessions.is_empty() {
        app.capture_output_changed(&s.output, false);
    }
    done
}

/// The timer for the next pass no wake-up asks for (`Headless::due`): set for it, moved when it changes, taken away when
/// nothing waits, so a compositor at rest has none.
fn arm(h: &Rc<RefCell<Headless>>, app: &App) {
    let mut b = h.borrow_mut();
    let at = b.due();
    if b.timer.map(|(t, _)| t) == at {
        return;
    }
    if let Some((_, token)) = b.timer.take() {
        app.loop_handle.remove(token);
    }
    let Some(at) = at else { return };
    let h2 = h.clone();
    let armed = app.loop_handle.insert_source(Timer::from_deadline(at), move |_, _, app| {
        {
            let mut b = h2.borrow_mut();
            b.timer = None;
            b.pass(app, false);
        }
        arm(&h2, app);
        TimeoutAction::Drop
    });
    b.timer = armed.ok().map(|token| (at, token));
}

pub fn run(
    mut event_loop: EventLoop<'static, App>,
    mut app: App,
    ping_source: smithay::reexports::calloop::ping::PingSource,
    runtime: PathBuf,
    connectors: Vec<Connector>,
) -> Result<(), Box<dyn std::error::Error>> {
    let h = Rc::new(RefCell::new(Headless::new(connectors)?));
    // any mode goes, but those `refuse-mode` named, as a GPU's test commit can refuse one on the hardware backend
    let refused = h.borrow().refused.clone();
    app.mode_check = Some(Box::new(move |name, mode| match refused.borrow().iter().any(|(n, m)| n == name && *m == mode) {
        true => Err("its GPU refused it (refuse-mode)".into()),
        false => Ok(()),
    }));
    let handle = event_loop.handle();
    // a closing window's last picture can be taken from the screens in memory
    app.pictures_of_closing = true;
    app.power.again_works = std::env::var_os("YGGDRASIL_COMPOSITOR_POWER_AGAIN").is_some();
    // no logind is reached but one of a test's own (`check_env`), so it may be asked for a lock screen
    app.lock.asks_logind = std::env::var_os("YGGDRASIL_COMPOSITOR_SHARED_RUNTIME").is_none();

    // a wake-up (a commit, a setting, a command): the screens it changed are drawn in a pass once this turn of the loop is
    // done, each when it is neither queued nor held (`pass`)
    let (h2, handle2) = (h.clone(), handle.clone());
    handle.insert_source(ping_source, move |_, _, app| {
        let changed = app.take_dirty();
        let mut b = h2.borrow_mut();
        b.mark(&changed);
        if b.pending {
            return;
        }
        b.pending = true;
        let h3 = h2.clone();
        handle2.insert_idle(move |app| {
            {
                let mut b = h3.borrow_mut();
                b.pending = false;
                b.pass(app, false);
            }
            arm(&h3, app);
        });
    })?;
    app.wake();

    let (listener, ctl) = crate::control::listen(&runtime, &app.socket)?;
    let h4 = h.clone();
    handle.insert_source(Generic::new(listener, Interest::READ, LoopMode::Level), move |_, l, app| {
        while let Ok((stream, _)) = l.accept() {
            {
                let mut b = h4.borrow_mut();
                let mut control = std::mem::take(&mut b.control);
                control.serve(stream, app, &mut |words, app| command(words, app, &mut b), USAGE);
                b.control = control;
            }
            // a screenshot draws what is pending: a frame it drew waits for its vblank
            arm(&h4, app);
        }
        Ok(PostAction::Continue)
    })?;

    event_loop.run(None, &mut app, |app| {
        app.turn_done();
        h.borrow_mut().control.tell_watchers(app);
    })?;
    // the loop's sources hold handles to the loop itself, so they are never dropped and the Wayland socket would stay behind
    // (and the X11 display's files)
    crate::xwayland::remove_display_files(&app);
    app.kept.finish(std::time::Duration::from_secs(1));
    let _ = std::fs::remove_file(&ctl);
    let _ = std::fs::remove_file(runtime.join(&app.socket));
    let _ = std::fs::remove_file(runtime.join(format!("{}.lock", app.socket)));
    Ok(())
}

/// The headless backend's own commands (the rest are control.rs's): None for a command that is not one of them.
fn command(words: &[&str], app: &mut App, h: &mut Headless) -> Option<Result<Vec<String>, String>> {
    if let Some(r) = touch_command(words, app).or_else(|| gesture_command(words, app)).or_else(|| pen::command(words, app, h)) {
        return Some(r);
    }
    if !words.first().is_some_and(|w| OWN.contains(w)) {
        return None;
    }
    Some(own_command(words, app, h))
}

/// A number that is one.
fn number(v: &str) -> Option<f64> {
    v.parse().ok().filter(|v: &f64| v.is_finite())
}

/// Where a point given in the touchscreen's own logical size is, in the space of all screens (kept on that screen).
fn on_touchscreen(app: &App, x: &str, y: &str) -> Option<Point<f64, Logical>> {
    let r = state::output_rect(&app.touch_output());
    let (x, y) = (number(x)?.clamp(0.0, r.size.w as f64), number(y)?.clamp(0.0, r.size.h as f64));
    Some((r.loc.x as f64 + x, r.loc.y as f64 + y).into())
}

/// A finger on a touchscreen, made here (touch.rs): `touch-down ID X Y`, `touch-move ID X Y` (X, Y in the touchscreen's own
/// logical size, as libinput gives a touch: the laptop's screen, else the main one) and `touch-up ID`, each a frame of its own;
/// `touch-cancel` ends every finger without a lift.
fn touch_command(words: &[&str], app: &mut App) -> Option<Result<Vec<String>, String>> {
    let slot = |id: &str| id.parse::<u32>().ok().filter(|n| *n < 16).map(|n| smithay::backend::input::TouchSlot::from(Some(n)));
    let usage = || Err("touch-down ID X Y, touch-move ID X Y, touch-up ID (ID 0 to 15), touch-cancel".to_string());
    let r = match words {
        [w @ ("touch-down" | "touch-move"), id, x, y] => match (slot(id), on_touchscreen(app, x, y)) {
            (Some(s), Some(p)) => {
                if *w == "touch-down" {
                    app.touch_down(s, p, smithay::backend::input::InputTime::now());
                } else {
                    app.touch_motion(s, p, smithay::backend::input::InputTime::now());
                }
                app.touch_frame();
                Ok(vec![])
            }
            _ => usage(),
        },
        ["touch-up", id] => match slot(id) {
            Some(s) => {
                app.touch_up(s, smithay::backend::input::InputTime::now());
                app.touch_frame();
                Ok(vec![])
            }
            None => usage(),
        },
        ["touch-cancel"] => {
            app.touch_cancel();
            Ok(vec![])
        }
        [w, ..] if w.starts_with("touch-") => usage(),
        _ => return None,
    };
    Some(r)
}

/// Fingers on a made-up touchpad (gestures.rs), each command a whole gesture: `swipe FINGERS DX DY` in ten steps, `pinch FINGERS
/// SCALE`, `hold FINGERS`.
fn gesture_command(words: &[&str], app: &mut App) -> Option<Result<Vec<String>, String>> {
    use smithay::backend::input::InputTime;
    const STEPS: u32 = 10;
    let fingers = |n: &str| n.parse::<u32>().ok().filter(|n| (2..=5).contains(n));
    let number = |v: &str| v.parse::<f64>().ok().filter(|v| v.is_finite());
    let now = InputTime::now;
    match *words {
        ["swipe", n, dx, dy] => {
            if let (Some(n), Some(dx), Some(dy)) = (fingers(n), number(dx), number(dy)) {
                app.swipe_begin(n, now());
                for _ in 0..STEPS {
                    app.swipe_update((dx / STEPS as f64, dy / STEPS as f64).into(), now());
                }
                app.swipe_end(false, now());
                return Some(Ok(vec![]));
            }
        }
        ["pinch", n, scale] => {
            if let (Some(n), Some(scale)) = (fingers(n), number(scale)) {
                app.pinch_begin(n, now());
                app.pinch_update((0.0, 0.0).into(), scale, 0.0, now());
                app.pinch_end(false, now());
                return Some(Ok(vec![]));
            }
        }
        ["hold", n] => {
            if let Some(n) = fingers(n) {
                app.hold_begin(n, now());
                app.hold_end(false, now());
                return Some(Ok(vec![]));
            }
        }
        ["swipe" | "pinch" | "hold", ..] => {}
        _ => return None,
    }
    Some(Err("swipe FINGERS DX DY, pinch FINGERS SCALE, hold FINGERS (FINGERS 2 to 5)".into()))
}

fn own_command(words: &[&str], app: &mut App, h: &mut Headless) -> Result<Vec<String>, String> {
    let output = |name: &str, app: &App| app.head(name).map(|hd| hd.output.clone()).ok_or_else(|| format!("no output {name}"));
    match words {
        ["resize", name, size] => {
            let o = output(name, app)?;
            let (w, hh) = parse_size(size).ok_or_else(|| format!("{size}: give WIDTHxHEIGHT"))?;
            // at the refresh it has
            let mode = Mode { size: (w, hh).into(), refresh: o.current_mode().map_or(60_000, |m| m.refresh) };
            // another screen of this size: its own mode is that one, and the old one is gone (once the windows have seen where
            // the screen was: with its mode deleted first it had no size)
            let olds: Vec<Mode> = [o.current_mode(), o.preferred_mode()].into_iter().flatten().filter(|m| *m != mode).collect();
            o.set_preferred(mode);
            let mut want = app.head(name).ok_or("the output went away")?.now();
            want.mode = mode;
            app.configure_outputs(vec![(name.to_string(), want)], false)?;
            for old in olds {
                o.delete_mode(old);
            }
            if let Some(c) = h.connectors.iter_mut().find(|c| c.name == *name) {
                (c.spec.w, c.spec.h) = (w, hh);
            }
            Ok(vec![])
        }
        ["add-output", spec, named @ ..] if named.len() <= 1 => {
            let spec =
                parse_output(spec).ok_or_else(|| format!("{spec}: give WIDTHxHEIGHT, WIDTHxHEIGHT@SCALE or WIDTHxHEIGHT@SCALE@HZ"))?;
            if app.heads.list.len() >= 16 {
                return Err("16 outputs at most".into());
            }
            let name = match named.first() {
                Some(n) if !output_name_ok(n) => return Err(format!("{n}: a connector's name, like eDP-1 or HDMI-A-1")),
                Some(n) if app.head(n).is_some() => return Err(format!("{n} is already there")),
                Some(n) => n.to_string(),
                None => {
                    h.next += 1;
                    format!("HEADLESS-{}", h.next - 1)
                }
            };
            h.connectors.retain(|c| c.name != name);
            h.connectors.push(Connector::new(name.clone(), spec));
            h.look(app);
            Ok(vec![name])
        }
        ["remove-output", name] => {
            app.remove_output(&output(name, app)?)?;
            h.connectors.retain(|c| c.name != *name);
            Ok(vec![])
        }
        ["refuse-mode", name, spec] => {
            output(name, app)?;
            let (size, hz) = spec.split_once('@').unwrap_or((spec, "60"));
            let (w, hh) = parse_size(size).ok_or_else(|| format!("{spec}: give WIDTHxHEIGHT or WIDTHxHEIGHT@HZ"))?;
            let hz: f64 = hz.parse().ok().filter(|r: &f64| *r > 0.0 && *r < 1000.0).ok_or_else(|| format!("{spec}: a rate in Hz"))?;
            h.refused.borrow_mut().push((name.to_string(), Mode { size: (w, hh).into(), refresh: (hz * 1000.0).round() as i32 }));
            Ok(vec![])
        }
        ["flips", name, how] => {
            // (one just plugged in, or on again since the last pass, too)
            h.sync(app);
            let s = h.screens.iter_mut().find(|s| s.output.name() == *name).ok_or_else(|| format!("no output {name} that is on"))?;
            s.flips_left = match *how {
                "stop" => Some(0),
                "one" => Some(1),
                "run" => None,
                _ => return Err(format!("{how}: stop, one or run")),
            };
            // a queued frame's vblank has passed meanwhile: the pass this asks for shows it
            app.wake();
            Ok(vec![])
        }
        ["refuse-frames", name, how @ ("on" | "off")] => {
            h.sync(app);
            let s = h.screens.iter_mut().find(|s| s.output.name() == *name).ok_or_else(|| format!("no output {name} that is on"))?;
            s.refuses = *how == "on";
            Ok(vec![])
        }
        ["announce", name, how @ ("off" | "on")] => {
            app.announce_output(&output(name, app)?, *how == "on");
            Ok(vec![])
        }
        ["unplug", name] => {
            let c = h.connectors.iter_mut().find(|c| c.name == *name && c.linked);
            c.ok_or_else(|| format!("no {name} that is plugged in"))?.linked = false;
            h.look(app);
            Ok(vec![])
        }
        ["replug", name, rest @ ..] if rest.is_empty() || rest.len() == 1 || rest[1..] == ["unreadable"] => {
            let spec =
                |s: &&str| parse_output(s).ok_or_else(|| format!("{s}: give WIDTHxHEIGHT, WIDTHxHEIGHT@SCALE or WIDTHxHEIGHT@SCALE@HZ"));
            let another = rest.first().map(spec).transpose()?;
            let c = h.connectors.iter_mut().find(|c| c.name == *name && !c.linked);
            let c = c.ok_or_else(|| format!("no {name} that was unplugged (add-output plugs in a new screen)"))?;
            (c.linked, c.settled) = (true, false);
            if let Some(spec) = another {
                *c = Connector::new(name.to_string(), spec);
            }
            let (mode, unreadable) = (c.spec.mode(), rest.len() == 2);
            if unreadable {
                c.monitor = None;
            }
            h.look(app);
            if unreadable {
                // a monitor taken for the one it had is put at a mode it has, as by the hardware backend's first frame on it
                // (`follow_mode`)
                app.mode_kept(name, mode);
            }
            Ok(vec![])
        }
        ["lid", how @ ("open" | "closed")] => {
            h.lid_closed = *how == "closed";
            h.look(app);
            Ok(vec![])
        }
        ["away", how @ ("on" | "off")] => {
            app.session_paused = *how == "on";
            app.wake();
            Ok(vec![])
        }
        ["screenshot", name, path, rest @ ..] if rest.is_empty() || rest == ["pointer"] => {
            // (a copy is lit too, and has a picture)
            if app.head(name).is_none_or(|hd| !hd.is_used()) {
                return Err(format!("no output {name} that is on"));
            }
            h.pass(app, true);
            let o = output(name, app)?;
            let pointer = if rest.is_empty() { None } else { app.pointer_picture(&o) };
            let s = h.screen(name).ok_or("the output went away")?;
            write_png(&s.image, Path::new(path), pointer.as_ref().map(|(p, at)| (&**p, *at)))?;
            Ok(vec![])
        }
        ["frames"] => {
            let mut lines = vec![format!("drawn {}", h.drawn), format!("passes {}", h.passes)];
            lines.extend(app.space.outputs().map(|o| format!("game {} {}", o.name(), app.game_commits(o).count)));
            lines.extend(
                h.screens.iter().map(|s| format!("output {} passes={} drawn={} flips={}", s.output.name(), s.passes, s.frames, s.flips)),
            );
            lines.extend(h.screens.iter().map(|s| {
                let ask = match s.tear_ask {
                    crate::tearing::Ask::Asked => "asked",
                    crate::tearing::Ask::Over(_) => "over",
                    _ => "-",
                };
                format!("tearing {} {ask}", s.output.name())
            }));
            Ok(lines)
        }
        ["key", combos @ ..] if !combos.is_empty() => {
            let mut all = vec![];
            for c in combos {
                all.push(combo(c).ok_or_else(|| {
                    format!("{c}: unknown key (names: super, ctrl, alt, shift, Return, Escape, Tab, Left ..., a-z, 0-9, F1-F12)")
                })?);
            }
            for keys in all {
                for k in &keys {
                    press(app, *k, true);
                }
                for k in keys.iter().rev() {
                    press(app, *k, false);
                }
            }
            Ok(vec![])
        }
        ["key-down" | "key-up", c] => {
            let keys = combo(c).ok_or_else(|| format!("{c}: unknown key"))?;
            let down = words[0] == "key-down";
            if down {
                for k in &keys {
                    press(app, *k, true);
                }
            } else {
                for k in keys.iter().rev() {
                    press(app, *k, false);
                }
            }
            Ok(vec![])
        }
        ["type", text @ ..] if !text.is_empty() => {
            let text = text.join(" ");
            let mut all = vec![];
            for c in text.chars() {
                all.push(char_key(c).ok_or_else(|| format!("{c:?} cannot be typed here"))?);
            }
            for (code, shift) in all {
                if shift {
                    press(app, KEY_LEFTSHIFT, true);
                }
                press(app, code, true);
                press(app, code, false);
                if shift {
                    press(app, KEY_LEFTSHIFT, false);
                }
            }
            Ok(vec![])
        }
        ["pointer", x, y] => {
            let (x, y) = (x.parse::<f64>().map_err(|_| "pointer X Y: numbers")?, y.parse::<f64>().map_err(|_| "pointer X Y: numbers")?);
            let t = smithay::backend::input::InputTime::now();
            app.pointer_to((x, y).into(), t);
            Ok(vec![])
        }
        [which @ ("press" | "release"), rest @ ..] if rest.len() <= 1 => {
            // a button held (a drag), or let go
            let button = match rest.first().copied().unwrap_or("left") {
                "left" => 0x110,
                "right" => 0x111,
                "middle" => 0x112,
                b => return Err(format!("{b}: left, right or middle")),
            };
            let button = crate::input::button(&crate::input::mouse(&app.input, crate::input::HEADLESS_MOUSE), button);
            let state = if *which == "press" {
                smithay::backend::input::ButtonState::Pressed
            } else {
                smithay::backend::input::ButtonState::Released
            };
            app.button(button, state, smithay::backend::input::InputTime::now());
            Ok(vec![])
        }
        ["click", rest @ ..] if rest.len() <= 1 => {
            let button = match rest.first().copied().unwrap_or("left") {
                "left" => 0x110,
                "right" => 0x111,
                "middle" => 0x112,
                b => return Err(format!("{b}: left, right or middle")),
            };
            // a press of the virtual mouse's button: left-handed, its left one is the right button
            let button = crate::input::button(&crate::input::mouse(&app.input, crate::input::HEADLESS_MOUSE), button);
            let t = smithay::backend::input::InputTime::now();
            app.button(button, smithay::backend::input::ButtonState::Pressed, t);
            app.button(
                button,
                smithay::backend::input::ButtonState::Released,
                smithay::backend::input::InputTime::from_micros(t.micros() + 1000),
            );
            Ok(vec![])
        }
        ["pointer-move", dx, dy] => {
            let num = |v: &str| v.parse::<f64>().ok().filter(|v| v.is_finite() && v.abs() <= 65536.0).ok_or("pointer-move DX DY: numbers");
            let m = crate::input::mouse(&app.input, crate::input::HEADLESS_MOUSE);
            let raw = (num(dx)?, num(dy)?);
            let (mx, my) = crate::input::motion(&m, raw);
            // as a mouse's motion: told to a game as relative motion, held by its pointer lock (constraints.rs)
            let t = smithay::backend::input::InputTime::now();
            app.pointer_moved_by((mx, my).into(), raw.into(), t);
            Ok(vec![])
        }
        ["scroll", dy, rest @ ..] if rest.len() <= 1 => {
            use smithay::backend::input::{Axis, AxisSource};
            let num = |v: &str| v.parse::<f64>().ok().filter(|v| v.is_finite() && v.abs() <= 10_000.0).ok_or("scroll DY [DX]: numbers");
            let m = crate::input::mouse(&app.input, crate::input::HEADLESS_MOUSE);
            let (vy, vx) =
                (crate::input::scroll(&m, num(dy)?), crate::input::scroll(&m, rest.first().map(|v| num(v)).transpose()?.unwrap_or(0.0)));
            let t = smithay::backend::input::InputTime::now();
            let mut frame = smithay::input::pointer::AxisFrame::new(t).source(AxisSource::Wheel);
            for (axis, v) in [(Axis::Vertical, vy), (Axis::Horizontal, vx)] {
                if v != 0.0 {
                    frame = frame.value(axis, v);
                }
            }
            app.wheel(frame);
            Ok(vec![])
        }
        ["wheel", n] => {
            use smithay::backend::input::{AxisSource, InputTime};
            let n = n.parse::<i16>().map_err(|_| "wheel N: notches, down or (less than 0) up")?;
            let m = crate::input::mouse(&app.input, crate::input::HEADLESS_MOUSE);
            // as libinput tells it: 15 and 120 steps a notch, the other way round with natural scrolling
            let n = f64::from(n) * if m.natural { -1.0 } else { 1.0 };
            let turn = (Some(15.0 * n), Some(120.0 * n));
            if let Some(frame) = crate::input::axis_frame(InputTime::now(), AxisSource::Wheel, m.scroll, (None, None), turn) {
                app.wheel(frame);
            }
            Ok(vec![])
        }
        ["input"] => {
            let (rate, delay) = crate::input::repeat(&app.input);
            let m = crate::input::mouse(&app.input, crate::input::HEADLESS_MOUSE);
            Ok(vec![
                format!("{}	repeat_rate={rate}	repeat_delay={delay}", crate::input::HEADLESS_KEYBOARD),
                crate::input::describe(crate::input::HEADLESS_MOUSE, &m),
            ])
        }
        ["leds"] => {
            let on = |l: Option<bool>| if l == Some(true) { "on" } else { "off" };
            Ok(vec![format!("num={} caps={} scroll={}", on(app.leds.num), on(app.leds.caps), on(app.leds.scroll))])
        }
        [how @ ("protocol-error" | "cut"), name] => {
            use smithay::reexports::wayland_server::{backend::protocol::ProtocolError, Client, Resource};
            let message = "a mistake in the protocol, for a test";
            let told = *how == "protocol-error";
            // a mistake in a request ends its program at once. Without that libwayland would still take one more request from
            // it, and a bind among them ends the compositor (wayland-server's "Dead client in bind")
            let end = |app: &mut App, c: Option<Client>, object: String| {
                let _ = app.display_handle.flush_clients();
                let e = ProtocolError { code: 0, object_id: 0, object_interface: object, message: message.into() };
                c.ok_or("it is gone")?.kill(&app.display_handle, e);
                Ok(vec![])
            };
            if *name == "lock" {
                let lock = app.locker().ok_or("no lock screen")?;
                let c = lock.client();
                if told {
                    lock.post_error(0u32, message);
                }
                return end(app, c, "lock".into());
            }
            let panel = app.space.outputs().find_map(|o| {
                let map = smithay::desktop::layer_map_for_output(o);
                let l = map.layers().find(|l| l.namespace() == *name)?;
                Some(l.wl_surface().clone())
            });
            let window = || app.all_windows().iter().find(|(w, _)| state::title_app(w).1 == *name).and_then(|(w, _)| state::surface_of(w));
            let s = panel.or_else(window).ok_or_else(|| format!("no panel or window {name}"))?;
            let c = s.client();
            if told {
                s.post_error(0u32, message);
            }
            end(app, c, (*name).into())
        }
        ["clock"] => Ok(vec![format!("{} {}", if app.clock.running() { "running" } else { "stopped" }, app.clock.now().as_millis())]),
        ["clock", "stop"] => {
            app.clock.stop();
            Ok(vec![])
        }
        ["clock", "run"] => {
            app.clock.run();
            app.wake();
            Ok(vec![])
        }
        ["clock", step] if step.starts_with('+') => {
            let ms: u64 = step[1..].parse().map_err(|_| format!("{step}: +MILLISECONDS"))?;
            if app.clock.running() {
                return Err("the clock runs: clock stop first".into());
            }
            app.clock.advance(Duration::from_millis(ms.min(60_000)));
            app.wake();
            Ok(vec![])
        }
        _ => Err(format!("{}: wrong words (the commands: {USAGE})", words.join(" "))),
    }
}

const KEY_LEFTSHIFT: u32 = 42;

/// A key's kernel code (evdev) by name: modifiers, the named keys, letters, digits and F1 to F12 (US layout).
fn key_code(name: &str) -> Option<u32> {
    let n = name.to_ascii_lowercase();
    let named = match n.as_str() {
        "super" | "meta" | "logo" | "win" => 125,
        "ctrl" | "control" => 29,
        "rctrl" => 97,
        "rsuper" => 126,
        "alt" => 56,
        "shift" => KEY_LEFTSHIFT,
        "altgr" => 100,
        "return" | "enter" => 28,
        "escape" | "esc" => 1,
        "capslock" => 58,
        "tab" => 15,
        "space" => 57,
        "backspace" => 14,
        "delete" => 111,
        "up" => 103,
        "down" => 108,
        "left" => 105,
        "right" => 106,
        "home" => 102,
        "end" => 107,
        "pageup" => 104,
        "pagedown" => 109,
        "print" => 99,
        "numlock" => 69,
        "kp0" => 82,
        "kp5" => 76,
        "kp6" => 77,
        "kp8" => 72,
        "kpdot" => 83,
        "kpminus" => 74,
        "kpplus" => 78,
        "equal" => 13,
        "minus" => 12,
        "slash" => 53,
        "xf86audiopause" => 201,
        "f11" => 87,
        "f12" => 88,
        "xf86audiomute" | "mute" => 113,
        "xf86audiolowervolume" | "volumedown" => 114,
        "xf86audioraisevolume" | "volumeup" => 115,
        "xf86poweroff" => 116,
        "xf86audionext" => 163,
        "xf86audioplay" => 164,
        "xf86audioprev" => 165,
        "xf86audiostop" => 166,
        "xf86monbrightnessdown" => 224,
        "xf86monbrightnessup" => 225,
        "xf86audiomicmute" => 248,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    if let Some(f) = n.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()).filter(|d| (1..=10).contains(d)) {
        return Some(58 + f);
    }
    let mut chars = n.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => char_key(c).filter(|(_, shift)| !shift).map(|(code, _)| code),
        _ => None,
    }
}

/// The key that types a character (US layout), and whether Shift is held for it.
fn char_key(c: char) -> Option<(u32, bool)> {
    const ROWS: [(&str, u32); 4] = [("1234567890-=", 2), ("qwertyuiop[]", 16), ("asdfghjkl;'`", 30), ("zxcvbnm,./", 44)];
    const SHIFTED: [(&str, u32); 4] = [("!@#$%^&*()_+", 2), ("QWERTYUIOP{}", 16), ("ASDFGHJKL:\"~", 30), ("ZXCVBNM<>?", 44)];
    match c {
        ' ' => return Some((57, false)),
        '\n' => return Some((28, false)),
        '\\' => return Some((43, false)),
        '|' => return Some((43, true)),
        _ => {}
    }
    for (table, shift) in [(ROWS, false), (SHIFTED, true)] {
        for (row, first) in table {
            if let Some(i) = row.chars().position(|x| x == c) {
                return Some((first + i as u32, shift));
            }
        }
    }
    None
}

/// "super+ctrl+2": the keys of a combination, in the order they are pressed.
fn combo(s: &str) -> Option<Vec<u32>> {
    s.split('+').map(key_code).collect()
}

/// One key down or up, as if from a keyboard.
fn press(app: &mut App, code: u32, down: bool) {
    use smithay::backend::input::KeyState;
    let state = if down { KeyState::Pressed } else { KeyState::Released };
    app.key((code + 8).into(), state, smithay::backend::input::InputTime::now());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn sizes_and_scales_are_read() {
        assert_eq!(parse_size("1600x900"), Some((1600, 900)));
        assert_eq!(parse_size("0x900"), None);
        assert_eq!(parse_size("1600"), None);
        assert_eq!(parse_output("1280x720@1.5"), Some(OutputSpec { w: 1280, h: 720, scale: 1.5, hz: 60.0 }));
        assert_eq!(parse_output("1280x720@0"), None);
        assert_eq!(parse_scale("nan"), None);
        // the refresh rate after the scale: 1 to 1000 Hz, 60 unless given
        assert_eq!(parse_output("640x480"), Some(OutputSpec { w: 640, h: 480, scale: 1.0, hz: 60.0 }));
        assert_eq!(parse_output("640x480@1@30"), Some(OutputSpec { w: 640, h: 480, scale: 1.0, hz: 30.0 }));
        assert_eq!(parse_output("2560x1440@1.25@143.97"), Some(OutputSpec { w: 2560, h: 1440, scale: 1.25, hz: 143.97 }));
        for bad in ["640x480@1@0", "640x480@1@1001", "640x480@1@nan", "640x480@1@", "640x480@1@60@2", "640x480@@60"] {
            assert_eq!(parse_output(bad), None, "{bad}");
        }
        // a screen made at 143.97 Hz has that rate, in mHz as a mode has it
        let o = Connector::new("HEADLESS-1".into(), OutputSpec { w: 800, h: 600, scale: 1.0, hz: 143.97 }).output();
        assert_eq!(o.current_mode().map(|m| m.refresh), Some(143_970));
    }

    #[test]
    fn outputs_on_the_command_line() {
        assert_eq!(outputs_from(&v(&["--headless"])).unwrap(), vec![OutputSpec { w: 1920, h: 1080, scale: 1.0, hz: 60.0 }]);
        let two = outputs_from(&v(&["--headless", "--outputs", "2", "--size", "800x600", "--scale", "2"])).unwrap();
        assert_eq!(two, vec![OutputSpec { w: 800, h: 600, scale: 2.0, hz: 60.0 }; 2]);
        let listed = outputs_from(&v(&["--output", "1600x900", "--output", "1280x720@1.25", "--output", "640x480@1@30"])).unwrap();
        assert_eq!(
            listed,
            vec![
                OutputSpec { w: 1600, h: 900, scale: 1.0, hz: 60.0 },
                OutputSpec { w: 1280, h: 720, scale: 1.25, hz: 60.0 },
                OutputSpec { w: 640, h: 480, scale: 1.0, hz: 30.0 }
            ]
        );
        assert!(outputs_from(&v(&["--output", "640x480@1@2000"])).is_err());
        assert!(outputs_from(&v(&["--size", "big"])).is_err());
        assert!(outputs_from(&v(&["--outputs"])).is_err());
    }

    #[test]
    fn the_desktops_own_runtime_folder_is_refused() {
        assert!(runtime_ok(Path::new("/run/user/1000"), 1000, false).is_err());
        assert!(runtime_ok(Path::new("/run/user/1000/"), 1000, false).is_err());
        assert!(runtime_ok(Path::new("/run/user/1000"), 1000, true).is_ok(), "unless asked for");
        assert!(runtime_ok(Path::new("/tmp/ygg-test/run"), 1000, false).is_ok());
        assert!(runtime_ok(Path::new("/run/user/1001"), 1000, false).is_ok(), "another user's is not ours (and is not readable anyway)");
    }

    #[test]
    fn the_desktops_session_bus_is_not_passed_on() {
        assert!(desktop_bus("unix:path=/run/user/1000/bus", 1000));
        assert!(desktop_bus("unix:abstract=/tmp/dbus-x", 1000));
        assert!(!desktop_bus("unix:path=/tmp/ygg-hl-1/bus", 1000), "a test's own bus is");
    }

    #[test]
    fn the_backend_is_chosen() {
        assert!(wanted(&v(&["--headless"])));
        assert!(wanted(&v(&["--backend", "headless"])));
        assert!(wanted(&v(&["--backend=headless"])));
        assert!(!wanted(&v(&["--backend", "winit"])));
    }

    /// An unknown command is answered with every command: each word the control socket takes here is named in USAGE. This
    /// backend's own are OWN, the touch ones and the pen's, `watch` is served before any command, and the tools' (wmctl.rs) and the
    /// common ones (control.rs) are the first words of the arms of their `command`, read from the source.
    #[test]
    fn the_usage_names_every_command() {
        let named: Vec<&str> = USAGE.split([',', ';', ':']).filter_map(|c| c.split_whitespace().next()).collect();
        // an arm as rustfmt writes it, on a line of its own: `["word", ...] =>`
        let arms = |src: &'static str| -> Vec<&'static str> {
            let body = src.split_once("fn command(").expect("a command function").1;
            let body = body.split_once("\n}\n").expect("its end").0;
            body.lines().filter_map(|l| l.trim_start().strip_prefix("[\"")?.split('"').next()).collect()
        };
        let (tools, common) = (arms(include_str!("wmctl.rs")), arms(include_str!("control.rs")));
        assert!(tools.contains(&"clients") && common.contains(&"quit"), "the arms were read: {tools:?} {common:?}");
        let pen = ["pen-in", "pen-move", "pen-down", "pen-up", "pen-button", "pen-out", "pen-unplug"];
        let own = OWN
            .iter()
            .chain(&["touch-down", "touch-move", "touch-up", "touch-cancel", "swipe", "pinch", "hold", "watch", "frame-times", "next-keys"])
            .chain(&pen);
        for c in own.chain(&tools).chain(&common) {
            assert!(named.contains(c), "{c} is not in USAGE");
        }
    }
}
