//! The hardware backend (DRM/KMS): the compositor drives the screens itself, on a virtual terminal, instead of running in a window
//! or headless. The desktop's session runs this way (yggdrasil-compositor-session, packages/session).
//!
//!   yggdrasil-compositor --drm [--run COMMAND ...]        (`--backend drm` and `--backend udev` are the same)
//!
//! Started from a text console (a virtual terminal), as the user logged in there:
//! - **Seat**: libseat (logind or seatd) opens the GPUs and the input devices without root and takes them away on a switch to
//!   another virtual terminal (Ctrl+Alt+F1..F12, `App::vt_switch`): the screens stop being drawn and libinput is suspended while
//!   another terminal shows; coming back takes them again and draws every screen whole.
//! - **GPUs and screens**: udev lists the GPUs (the boot one first) and tells when one comes or goes, or when a screen is plugged
//!   in or out (a "change" of the GPU: its connectors are looked at again). Every connected connector (not a VR headset's,
//!   "non-desktop") gets a CRTC, the laptop's own (eDP, LVDS, DSI) first, and becomes an `Output` named as the kernel names it
//!   (DP-1, HDMI-A-1, eDP-1, Virtual-1) with all its modes, its size in millimetres and the make and model from its EDID;
//!   Settings > Displays' monitors.lua then sets its mode, scale and place (outputs.rs, the same code as headless; a screen it
//!   does not name runs at its own size at the fastest rate it has for it, and one it gives no scale gets one from its size,
//!   laptop.rs). A laptop's panel mounted turned in its case (a handheld's, a tablet's: the connector's "panel orientation")
//!   starts turned upright unless monitors.lua turns it. A mode changed later (wlr-output-management) is first test-committed
//!   on the CRTC (`test_mode`: a mode its GPU refuses, or one it does not have, is answered 'failed' and nothing changes), then
//!   set on the CRTC at the next frame (a mode within half a hertz of the one asked: 60 for a panel's 60.003 Hz); one the
//!   screen cannot have then (its GPU refuses it, at the first modeset or later, or it is not one of its modes) leaves the CRTC
//!   as it is, and the screen is put back at that mode, so programs and Settings never see a mode it does not run. A screen unplugged gives its CRTC
//!   back (its DrmCompositor goes, which switches the CRTC off) but stays a screen for 2 s (outputs.rs, UNPLUG_GRACE), the last
//!   one until it is back or another screen is on: a monitor whose link bounces, or that drops it for as long as it sleeps,
//!   comes back with its windows and panels, only its CRTC set up again. Another monitor on that connector (`monitor_on`: its
//!   EDID names another make, model or serial number) is another screen. One plugged in is set up once its link has stayed for
//!   0.7 s (SETTLE). A connector
//!   that appears later (a DisplayPort hub or dock, MST, makes new connectors) has the device reset first: Smithay learns a
//!   connector's properties only then (every screen is drawn whole again).
//! - **The lid** (laptop.rs): closed while another screen is on, the laptop's screen leaves its CRTC as if unplugged; opened, it
//!   comes back as monitors.lua says. Closed with no other screen: it stays, dark and switched off, for logind to suspend.
//!   The tablet-mode switch is recorded (`switches`); both are known from the start (open and off until libinput says otherwise).
//! - **Screens off**: one switched off by wlr-output-power (yggdrasil-idle) or in Settings has its CRTC switched off (the
//!   DrmCompositor's `clear`: no picture, the panel's backlight off); on again, the mode is set again with a whole frame.
//! - **Suspend and resume** (laptop.rs' SleepWatch: the kernel's word that the system woke): every DrmCompositor's state is read
//!   again, every screen drawn whole, the input devices set up again and the connectors looked at again (a screen unplugged
//!   while it slept). A switch to another terminal and back is the seat's pause and activate, as before.
//! - **Screen copies** (readback.rs): wlr-screencopy and ext-image-copy-capture, drawn again on the GPU into shared memory or
//!   the program's GPU buffer: grim, yggdrasil-shot and the panel's previews.
//! - **Drawing**: on a GPU with hardware EGL, GBM buffers drawn with OpenGL ES (GlesRenderer); otherwise (no 3D: a plain
//!   virtual GPU, a simple framebuffer, YGGDRASIL_COMPOSITOR_RENDERER=pixman) dumb buffers drawn in software (pixman), so a
//!   machine with no working GPU driver still gets a picture. The GL context is asked for at high priority (the default one
//!   when the driver refuses it); each GPU's line at the start says what EGL granted. Each screen has its own Smithay
//!   `DrmCompositor`, which puts the pointer on the cursor plane when it can (YGGDRASIL_COMPOSITOR_CURSOR_PLANE=0: never, the
//!   pointer drawn into each frame).
//! - **Frames**: a screen is drawn only when something changed on it (`App::wake` for every screen, `App::wake_outputs` for
//!   the screens a commit or the pointer touched), then not again before that frame was shown (the page flip's vblank event).
//!   The flip sends the frame callbacks of the surfaces that screen times (frames.rs), so each program draws at the rate of
//!   the screen it is on. A frame with no change is not sent: the screen then waits for the vblank it would have flipped at,
//!   where its callbacks go out (`pacing::held`); a program's commit after a change made by input, or a new frame of the full
//!   screen window, is drawn at once all the same.
//!   Under variable refresh with a full screen window (a game) only its frames start a refresh: the pointer, the panels and
//!   the rest go out with its next frame, at most 1/24 s after its last one (`vrr_flip`). At a fixed refresh they wait for it until
//!   shortly before the vblank they would go out at anyway (`pacing::Late`).
//!   Nothing is drawn and no timer runs while nothing changes; only a game that stands still under variable refresh has its frame
//!   sent again, so the screen does not sink to its lowest rate (`repeat_at`).
//! - **Input**: libinput (keyboards, mice, touchpads, TrackPoints, the touchscreen and pen, a virtual machine's tablet), named
//!   by input.rs's `device_name`; Settings > Peripherals' input.conf sets libinput's speed, profile, natural scrolling,
//!   left-handed buttons and a touchpad's taps, click method, scrolling and the rest per device and per kind (input.rs), and
//!   its scroll factor is applied here. The touchscreen and the pen are the laptop screen's (touch.rs).
//! - **The control socket** (control.rs) is there too, for Yggdrasil's own tools (yggdrasil-wm); it makes no input.
//! - **Colours** (`colours`): Night Light's tint (ctm.rs) and the colour filter (filter.rs). A screen drawn with OpenGL ES whose
//!   CRTC has a colour matrix (the `CTM` property; `YGGDRASIL_COMPOSITOR_CTM=0` leaves it alone) gets both as one matrix there,
//!   its gamma table straight; otherwise the tint goes into the gamma table and a filter is drawn through a shader pass
//!   (no direct scanout while it is on). Software drawing (pixman, Safe Mode) shows no filter.
//! - **Ending**: `ctl quit`, SIGTERM, SIGINT or SIGHUP end it cleanly: the CRTCs it tinted (Night Light, a colour filter) get a
//!   straight gamma table and no colour matrix back so the next session is not tinted, the session is closed and the console
//!   comes back. The same tint comes off before Ctrl+Alt+Fn switches to another terminal (the console or another session there
//!   is not tinted) and goes back on when this one shows again; a switch made from elsewhere (chvt) is noticed only once the seat is gone, too late for the GPU.
//!
//! - **Waiting for programs' GPUs** (sync.rs): a commit with a GPU buffer is applied once the buffer is drawn, through
//!   explicit sync (linux-drm-syncobj-v1, which NVIDIA needs) where the GPU can, the buffer's own fences otherwise.
//!
//! - **Direct scanout**: a full screen window drawn exactly as the program made it offers its buffer (look::Clipped,
//!   xwayland::OpaqueElement), and Smithay's DrmCompositor puts it on the primary plane when it covers the screen, nothing is
//!   drawn over it and the GPU takes it; while a full screen window covers a screen, a buffer of any format is tried there
//!   (`frame_flags`; `YGGDRASIL_COMPOSITOR_SCANOUT=0` keeps every picture composited). The log says when a screen's picture
//!   starts going out directly and why it is composited again (`why_composited`), and, while a full screen window is copied
//!   instead, why (`why_held`: each new reason, a few for each full screen spell).
//!
//! - **Tearing** (tearing.rs, wp_tearing_control_v1): a full screen game that asks, on top with nothing drawn over it, the
//!   pointer hidden, and its buffer sent to the screen directly in the frame before, is flipped asynchronously when the GPU's
//!   driver can (DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP, read once a device; the start line says it). Variable refresh stays on with
//!   it. A buffer the GPU refuses for it (its format: IN_FORMATS_ASYNC, or the test) is not asked again in that full screen
//!   spell, and programs get a third dmabuf feedback with the formats the planes flip asynchronously. display.conf's
//!   `tearing = off` switches it off, read again live. The log says when tearing goes on and off and why, why a game that
//!   asks is held back (a few times a spell), and 5 s in how many flips a second went out and how many asynchronously; a
//!   frame that flipped asynchronously is not told vsync in wp_presentation. Kairos forces FIFO, so a game under it never
//!   asks.
//!
//! Known limitations (docs/COMPOSITOR.md): each GPU draws only its own screens (none draws for another, as a laptop's NVIDIA
//! GPU behind the Intel one would need); only the primary plane takes a window, the overlay planes only the pointer; tearing
//! is not seen on a real GPU yet.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::tearing::{Ask, Hold};
use smithay::backend::allocator::dumb::DumbAllocator;
use smithay::backend::allocator::format::FormatSet;
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::allocator::{Format, Fourcc, Modifier};
use smithay::backend::drm::compositor::FrameError;
use smithay::backend::drm::compositor::FrameFlags;
use smithay::backend::drm::compositor::PrimaryPlaneElement;
use smithay::backend::drm::exporter::gbm::GbmFramebufferExporter;
use smithay::backend::drm::output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements};
use smithay::backend::drm::VrrSupport;
use smithay::backend::drm::{DrmDevice, DrmDeviceFd, DrmError, DrmEvent, DrmEventMetadata, DrmNode, NodeType};
use smithay::backend::egl::context::ContextPriority;
use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
use smithay::backend::input::InputEvent;
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::{
    Element, Id, Kind, RenderElementPresentationState, RenderElementState, RenderElementStates, RenderingReason,
};
use smithay::backend::renderer::gles::{GlesRenderbuffer, GlesRenderer};
use smithay::backend::renderer::pixman::PixmanRenderer;
use smithay::backend::renderer::{ImportDma, ImportEgl, ImportMemWl, PresentationMode};
use smithay::backend::session::libseat::LibSeatSession;
use smithay::backend::session::{Event as SessionEvent, Session};
use smithay::backend::udev::{self, UdevBackend, UdevEvent};
use smithay::desktop::utils::OutputPresentationFeedback;
use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{EventLoop, Interest, LoopHandle, Mode as LoopMode, PostAction, RegistrationToken};
use smithay::reexports::drm::control::atomic::AtomicModeReq;
use smithay::reexports::drm::control::{connector, crtc, plane, property, AtomicCommitFlags, Device as _, ModeTypeFlags, ResourceHandle};
use smithay::reexports::drm::{Device as _, DriverCapability};
use smithay::reexports::input::{AccelProfile, DeviceCapability, Libinput};
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind as FeedbackKind;
use smithay::wayland::dmabuf::DmabufFeedback;

use crate::input::{DeviceInfo, Kind as InputKind};
use crate::laptop::Switches;
use crate::outputs::Monitor;
use smithay::reexports::rustix::fs::OFlags;
use smithay::utils::{DeviceFd, Logical, Physical, Rectangle, Size, Transform};
use smithay::wayland::dmabuf::DmabufFeedbackBuilder;

use crate::state::{App, Elem, GameCommits, PixElem};

/// The backend was asked for: `--drm`, `--backend drm` or `--backend udev` (`=` forms too).
pub fn wanted(opts: &[String]) -> bool {
    opts.iter().any(|a| a == "--drm" || a == "--backend=drm" || a == "--backend=udev")
        || opts.windows(2).any(|w| w[0] == "--backend" && (w[1] == "drm" || w[1] == "udev"))
}

/// Refuse to start inside a running desktop (it would fight that desktop for the GPU's screens; libseat would refuse anyway, as
/// the desktop's session already holds them), and clear what leads to another compositor before anything starts.
pub fn check_env() -> Result<(), String> {
    let inside = ["WAYLAND_DISPLAY", "DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "NIRI_SOCKET"]
        .into_iter()
        .find(|v| std::env::var_os(v).is_some_and(|x| !x.is_empty()));
    if let Some(v) = inside {
        if std::env::var_os("YGGDRASIL_COMPOSITOR_DRM_FORCE").is_none() {
            return Err(format!(
                "--drm drives the screens itself: start it from a text console (a virtual terminal), not inside a desktop ({v} is set; YGGDRASIL_COMPOSITOR_DRM_FORCE=1 starts it anyway)"
            ));
        }
    }
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        return Err("--drm needs XDG_RUNTIME_DIR (a login session's /run/user/UID)".into());
    }
    for v in ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY", "HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "I3SOCK", "NIRI_SOCKET"] {
        std::env::remove_var(v);
    }
    Ok(())
}

/// The renderer a GPU draws with: OpenGL ES on hardware EGL, else software (pixman) into dumb buffers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Renderer {
    Gles,
    Pixman,
}

/// YGGDRASIL_COMPOSITOR_RENDERER: `pixman` forces software drawing, `gles` refuses to fall back to it.
fn renderer_wanted() -> Option<Renderer> {
    match std::env::var("YGGDRASIL_COMPOSITOR_RENDERER").ok()?.as_str() {
        "pixman" | "software" => Some(Renderer::Pixman),
        "gles" | "gl" => Some(Renderer::Gles),
        _ => None,
    }
}

type GbmManager = DrmOutputManager<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, FrameMeta, DrmDeviceFd>;
type GbmOut = DrmOutput<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, FrameMeta, DrmDeviceFd>;
type DumbManager = DrmOutputManager<Rc<RefCell<DumbAllocator>>, DrmDeviceFd, FrameMeta, DrmDeviceFd>;
type DumbOut = DrmOutput<Rc<RefCell<DumbAllocator>>, DrmDeviceFd, FrameMeta, DrmDeviceFd>;

/// What a queued frame carries to its page flip (`frame_submitted`), for the frame-times stream (frametimes.rs): the full
/// screen window's commits when it was queued (`game.last`, its last commit, gives commit_us), whether the frame has a new
/// one of them, whether a window went to the screen directly, and whether variable refresh was on; the presentation
/// feedback the flip answers (present.rs; a frame that is never shown drops it, and each is told it was discarded); and what the
/// frame is of the session lock (`App::lock_frame`), whose locker is told `locked` once every screen has shown one of it.
#[derive(Debug)]
struct FrameMeta {
    game: GameCommits,
    game_frame: bool,
    direct: bool,
    vrr: bool,
    feedback: Vec<OutputPresentationFeedback>,
    lock: Option<u64>,
}

/// A GPU's way of drawing and its screens' manager.
enum Gpu {
    Gles { renderer: Box<GlesRenderer>, manager: GbmManager },
    Pixman { renderer: Box<PixmanRenderer>, manager: DumbManager },
}

enum Out {
    Gles(GbmOut),
    Pixman(DumbOut),
}

/// One screen: its output, the CRTC driving it and that CRTC's compositor, and where its frames are.
struct Screen {
    output: Output,
    connector: connector::Handle,
    /// the laptop's own (eDP, LVDS, DSI)
    internal: bool,
    /// its CRTC is switched off (the screen is off, switched off in Settings, or dark behind the closed lid)
    off: bool,
    drm: Out,
    /// the connector's modes (a mode chosen in Settings is looked up here)
    modes: Vec<smithay::reexports::drm::control::Mode>,
    /// the mode the CRTC is set to
    mode: Mode,
    /// the mode its GPU refused when it was set up (`scan`), which its first frame does not ask again (`follow_mode`)
    refused: Option<Mode>,
    /// a frame was queued and its page flip has not happened yet
    queued: bool,
    /// when that frame was queued, and when a flip that stayed was last told about (`flip_overdue`)
    queued_at: Option<Instant>,
    stuck_told: Option<Instant>,
    /// when it was handed over (CLOCK_MONOTONIC, as flips are timed), and the flips of frames given up (`give_up`)
    sent: Duration,
    owed: crate::ladder::Owed,
    /// frames that could not be drawn or handed to the GPU, and page flips that finished with an error, told sparingly
    frame_errors: Repeats,
    flip_errors: Repeats,
    /// what its failing frames lead to: tried again, its state read again, its mode set again (ladder.rs)
    ladder: crate::ladder::Ladder,
    /// left alone after a try that failed slowly
    rest: Option<crate::ladder::Rest>,
    /// something changed since it was last drawn, and a program's commit did (`commit_dirty`), which a hold armed by input
    /// or a setting never keeps back
    dirty: bool,
    commit_dirty: bool,
    /// after a pass that drew nothing: the vblank the screen waits for before it is drawn again (`pacing::held`), so a program
    /// that commits without changing anything does not spin the compositor
    hold: Option<crate::pacing::Hold>,
    /// its frame callbacks are owed when the hold ends: the pass drew nothing, so no flip sends them
    callbacks_due: bool,
    /// the presentation feedback of passes that drew nothing: answered at the vblank the hold ends at, or by the next frame's
    /// flip (present.rs)
    empty_feedback: Vec<OutputPresentationFeedback>,
    /// the fifo updates passes that drew nothing showed (present.rs `showing_fifo`): latched at the vblank the hold ends at, or
    /// when the next frame is queued. An update made after such a pass waits for the frame that draws it (YGG-470)
    empty_fifo: crate::state::ShownFifo,
    /// when its last page flip happened (the kernel's time for it); the vblank grid starts there
    last_flip: Option<Instant>,
    /// the same on CLOCK_MONOTONIC, and the last flip that showed a new frame of the full screen window (frame-times'
    /// since_us and game_since_us)
    last_flip_mono: Option<Duration>,
    last_game_flip: Option<Duration>,
    /// the full screen window's commits in the last frame queued (a frame with more has a new one: `FrameMeta::game_frame`)
    queued_game: u64,
    /// the tint its CRTC's gamma table has (red, green, blue scale; ctm.rs); None: not set yet, or to be set again (after a
    /// terminal had the screen, which may have reset it)
    gamma: Option<[f64; 3]>,
    /// its CRTC's colour matrix property (CTM), when it has one and the screen is drawn with OpenGL ES: Night Light and the
    /// colour filter go there as one matrix (`colours`); None: the tint goes into the gamma table, a filter through a shader
    ctm: Option<property::Handle>,
    /// the matrix its CTM has; None: not set yet, or to be set again (a terminal had the screen; the kernel's legacy gamma
    /// call clears the CTM on an atomic driver)
    matrix: Option<[f64; 9]>,
    /// the colour filter's shader pass, while a filter is on and the CRTC has no CTM
    filter: crate::filter::Screen,
    /// variable refresh can be switched on this screen without a modeset (the monitor and the GPU say so)
    vrr_capable: bool,
    /// the other screen's picture while it is a copy of it (copies.rs)
    copied: Option<crate::copies::Kept>,
    /// what programs on this screen are told to allocate their GPU buffers as (linux-dmabuf feedback): the renderer's
    /// formats, and for a window the screen tried to show directly the formats its planes scan out first
    /// (`App::send_dmabuf_feedback`)
    feedback: Option<Feedback>,
    /// the element whose buffer went to the screen as it is in the last frame, on the primary plane (direct scanout)
    direct: Option<Id>,
    /// while a full screen window covers the screen and is copied: the last reason logged (`why_held`), and how many were
    held: Option<String>,
    held_told: u32,
    /// its frames paced by its full screen window's: under variable refresh (`vrr_flip`), and at a fixed one
    pacer: Pacer,
    late: crate::pacing::Late,
    /// its frame sent again while a game stands still under variable refresh (`repeat_frame`): its primary plane with that plane's
    /// FB_ID property, None where that cannot be done; the lowest rate its EDID gives; and whether the queued flip is such a one
    repeats: Option<(plane::Handle, property::Handle)>,
    lowest_hz: Option<u32>,
    repeated: bool,
    /// tearing (tearing.rs): whether its last frame flipped asynchronously; while a full screen game asks, the hold last told
    /// and how many were; the picture the GPU refused for an asynchronous flip in this full screen spell; and the spell's
    /// start, flips, asynchronous flips and whether their count was told (`tear_log`)
    tearing: bool,
    tear_hold: Option<Hold>,
    tear_told: u32,
    async_refused: Option<Id>,
    spell: Option<(Instant, u32, u32, bool)>,
}

/// A frame's tearing (tearing.rs): what its picture on top asks, the decision, whether it went out asynchronously, and the
/// picture the GPU refused for an asynchronous flip in it.
struct Tear {
    ask: Ask,
    tear: Result<bool, Hold>,
    sent: bool,
    refused: Option<Id>,
}

/// A screen's three dmabuf feedbacks: the renderer's (the default), the one with the planes' scanout formats first, and the one
/// with the formats they flip asynchronously first (for a game that tears, or whose buffer was refused for it).
struct Feedback {
    render: DmabufFeedback,
    scanout: DmabufFeedback,
    asynchronous: DmabufFeedback,
}

/// The feedbacks for a screen drawn by a GBM compositor: its primary and overlay planes' formats that the renderer can also
/// read (so a buffer that cannot be scanned out can still be drawn), as a scanout tranche on the screen's device, then the
/// renderer's formats on the render node.
fn screen_feedback(out: &GbmOut, render_node: DrmNode, render_formats: &FormatSet) -> Option<Feedback> {
    use smithay::reexports::wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags;
    out.with_compositor(|c| {
        let surface = c.surface();
        let planes = surface.planes();
        let scanout: FormatSet = std::iter::once(surface.plane_info())
            .chain(planes.overlay.iter())
            .flat_map(|p| p.formats.iter().copied())
            .filter(|f| render_formats.contains(f))
            .collect();
        // the formats a plane flips asynchronously (IN_FORMATS_ASYNC), or all of its formats when its driver does not say
        let asynchronous: FormatSet = std::iter::once(surface.plane_info())
            .chain(planes.overlay.iter())
            .flat_map(|p| p.formats_async.as_ref().unwrap_or(&p.formats).iter().copied())
            .filter(|f| render_formats.contains(f))
            .collect();
        let device = surface.device_fd().dev_id().ok()?;
        let builder = DmabufFeedbackBuilder::new(render_node.dev_id(), render_formats.iter().copied());
        let render = builder.clone().build().ok()?;
        let scanout = builder.clone().add_preference_tranche(device, TrancheFlags::Scanout, scanout, 4u32..=6).build().ok()?;
        let asynchronous = builder.add_preference_tranche(device, TrancheFlags::Scanout, asynchronous, 4u32..=6).build().ok()?;
        Some(Feedback { render, scanout, asynchronous })
    })
}

struct Device {
    node: DrmNode,
    gpu: Gpu,
    screens: HashMap<crtc::Handle, Screen>,
    token: RegistrationToken,
    /// the connectors the device had when it was opened or last reset (Smithay knows the properties of these only)
    known: Vec<connector::Handle>,
    /// the connectors connected at the last look (a screen kept off by the lid too)
    was_connected: Vec<connector::Handle>,
    /// connectors plugged in a moment ago, set up once their link has stayed for SETTLE
    settling: Vec<(connector::Handle, Instant)>,
    /// a look at the connectors is due (a timer runs for the settling ones)
    rescan_pending: bool,
    /// the CRTCs whose gamma table this session tinted (Night Light) and has not set straight since: straightened before the
    /// session lets the GPU go (`untint`), a CRTC whose screen was unplugged too
    tinted: HashSet<crtc::Handle>,
    /// the errors the device reports itself (`DrmEvent::Error`), told sparingly
    errors: Repeats,
    /// its driver flips asynchronously (DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP, or the legacy one without atomic modesetting)
    async_flips: bool,
}

/// A failure that may come again every frame is told the first time and then at most once every REPEAT_TOLD_EVERY, with how
/// many came since; once things work again (`clear`), the next failure is told at once.
#[derive(Default)]
struct Repeats {
    told: Option<Instant>,
    since: u32,
}

/// How often a failure that keeps coming is told again.
const REPEAT_TOLD_EVERY: Duration = Duration::from_secs(10);

impl Repeats {
    /// A failure at `now`: Some(how many came, untold, since the last one told) when this one is to be told.
    fn failed(&mut self, now: Instant) -> Option<u32> {
        match self.told {
            Some(t) if now.saturating_duration_since(t) < REPEAT_TOLD_EVERY => {
                self.since += 1;
                None
            }
            _ => {
                self.told = Some(now);
                Some(std::mem::take(&mut self.since))
            }
        }
    }

    fn clear(&mut self) {
        *self = Repeats::default();
    }
}

/// The words after a failure told by `Repeats`: how many more came since the last one told.
fn more_since(n: u32) -> String {
    match n {
        0 => String::new(),
        1 => " (1 more since the last told)".into(),
        n => format!(" ({n} more since the last told)"),
    }
}

/// A screen that could not be switched off is tried again this often (a frame that failed: at the next refresh). Soon enough for
/// a lock that waits for it (`ANSWER` in state/lock.rs), and no work to speak of for a GPU that never does it.
const DARK_AGAIN: Duration = Duration::from_millis(100);

/// How long a screen just plugged in waits before its first modeset: a monitor that is hunting between its inputs (or a cable
/// pushed in) drops its link again within this, and is then never set up and torn down for nothing.
const SETTLE: Duration = Duration::from_millis(700);

pub struct Udev {
    session: LibSeatSession,
    /// the GPU that renders for programs (dmabuf): the boot one
    primary: DrmNode,
    devices: HashMap<DrmNode, Device>,
    libinput: Libinput,
    /// keyboards, mice, touchpads and the rest, set up as input.conf says (again when it changes or a device comes)
    inputs: Vec<(smithay::reexports::input::Device, DeviceInfo)>,
    /// the lid and the tablet-mode switch
    switches: Switches,
    /// the screens whose frame had damage since their last copy that waited for one (readback.rs)
    copy_changed: HashSet<String>,
    input_seen: Option<yggdrasil_wm::input::InputConf>,
    /// a draw is already asked for (the wake-ups of one pass are folded into it)
    idle_pending: bool,
    /// the screens that queued a frame in this pass: their fifo updates are latched once the backend is let go (present.rs)
    latched: Vec<Output>,
    /// the timer for screens held after a pass that drew nothing (`pacing::held`): when it fires, and its source
    hold_timer: Option<(Instant, RegistrationToken)>,
    /// the watchdog for page flips that do not come (`watch_flips`) runs
    flip_watch: bool,
    /// the note that names the stuck screens (`note_stuck`)
    stuck: crate::ladder::StuckNote,
    /// the timer for screens whose frame waits for their full screen game's next one (`vrr_flip`, `pacing::Late`): when it fires, and
    /// its source
    wait_timer: Option<(Instant, RegistrationToken)>,
    /// the timer for screens whose frame is sent again (`repeat_at`): when it fires, and its source
    repeat_timer: Option<(Instant, RegistrationToken)>,
    /// the virtual screens (virtuals.rs), and the timer for their next vblank: when it fires, and its source
    virtuals: Vec<crate::virtuals::Screen>,
    virtual_timer: Option<(Instant, RegistrationToken)>,
    /// the pointer's last picture and its buffer (uploaded again only when the picture changes)
    pointer: Option<(Arc<crate::pointer::Picture>, MemoryRenderBuffer)>,
    start: Instant,
}

pub const BACKGROUND: [f32; 4] = [0.05, 0.05, 0.08, 1.0];
pub const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// Run the hardware backend until `quit`, a signal, or the loop is stopped.
pub fn run(run: Vec<Vec<String>>) -> Result<(), Box<dyn std::error::Error>> {
    check_env()?;
    // the signals that end it are taken through a signalfd (blocked here, before any thread or child exists; the programs it
    // starts get them unblocked again: main.rs plain_signals. XWayland, which Smithay starts, keeps them blocked; it ends with
    // the compositor)
    let signals = crate::end_signals()?;
    let mut event_loop: EventLoop<App> = EventLoop::try_new()?;
    let display = crate::new_display()?;
    let dh = display.handle();
    let handle = event_loop.handle();
    let (ping, ping_source) = smithay::reexports::calloop::ping::make_ping()?;

    let (session, notifier) = LibSeatSession::new().map_err(|e| format!("no seat (logind or seatd): {e}"))?;
    let seat = session.seat();
    eprintln!("yggdrasil-compositor: seat {seat}");
    let boot = udev::primary_gpu(&seat).ok().flatten();
    let all = udev::all_gpus(&seat).unwrap_or_default();
    let wanted = std::env::var("YGGDRASIL_COMPOSITOR_GPU").ok();
    let (chosen, why) =
        render_gpu(boot.as_deref(), &all, wanted.as_deref(), |p| has_screen(p, Path::new("/sys/class/drm"))).ok_or("no GPU found")?;
    eprintln!("yggdrasil-compositor: drawing on {} ({why})", chosen.display());
    if !cursor_plane() {
        eprintln!(
            "yggdrasil-compositor: the pointer is drawn into each frame, never on a cursor plane (YGGDRASIL_COMPOSITOR_CURSOR_PLANE)"
        );
    }
    let primary = DrmNode::from_path(&chosen).map_err(|e| format!("{}: {e}", chosen.display()))?;
    let udev_backend = UdevBackend::new(&seat)?;

    let mut libinput = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput.udev_assign_seat(&seat).map_err(|_| "libinput could not take the seat's input devices")?;

    let udev = Rc::new(RefCell::new(Udev {
        session: session.clone(),
        primary,
        devices: HashMap::new(),
        libinput: libinput.clone(),
        inputs: vec![],
        switches: Switches::default(),
        copy_changed: HashSet::new(),
        input_seen: None,
        idle_pending: false,
        latched: vec![],
        hold_timer: None,
        flip_watch: false,
        stuck: crate::ladder::StuckNote::new(),
        wait_timer: None,
        repeat_timer: None,
        virtuals: vec![],
        virtual_timer: None,
        pointer: None,
        start: Instant::now(),
    }));

    // the GPUs: the boot one first, so it is the one programs render on
    let mut found: Vec<(DrmNode, std::path::PathBuf)> =
        udev_backend.device_list().filter_map(|(id, p)| Some((DrmNode::from_dev_id(id).ok()?, p.to_path_buf()))).collect();
    found.sort_by_key(|(n, _)| !same_gpu(*n, primary));
    let mut outputs = vec![];
    for (node, path) in &found {
        match device_added(&udev, &handle, *node, path, &[]) {
            Ok(mut o) => outputs.append(&mut o),
            Err(e) => eprintln!("yggdrasil-compositor: {}: {e}", path.display()),
        }
    }
    let first = outputs.first().cloned().ok_or("no screen is connected")?;

    crate::toplevels::create_global(&dh);
    // the workspaces for other programs (ext-workspace: a bar, a pager)
    crate::workspaces::create_global(&dh);
    // a screen's colour matrix (hyprsunset: Settings' Night Light), put into its CRTC's gamma table (`draw`)
    crate::ctm::create_global(&dh);
    // screens off and on (yggdrasil-idle): the CRTC switched off
    crate::outputpower::create_global(&dh);
    // screenshots and the panel's previews, drawn again on the GPU (readback.rs)
    crate::screencopy::create_global(&dh);
    crate::capture::create_globals(&dh);
    let mut app = App::new(&dh, first, handle.clone(), event_loop.get_signal(), ping);
    app.power.again_works = true;
    // the session is ours: logind hears when it locks and unlocks, and is asked for a lock screen when a locker died
    app.tell_logind = true;
    app.lock.asks_logind = true;
    for o in outputs {
        let scale = default_scale_of(&o);
        app.add_output(o, scale);
    }
    app.reload_monitors();
    crate::outputmgmt::create_global(&dh);
    gpu_buffers(&udev, &mut app, &dh);

    // Ctrl+Alt+Fn: another virtual terminal. The screens' tint (Night Light) is taken off first, while the session still has
    // the GPUs: the kernel keeps a CRTC's gamma table for whoever shows next (the console, another compositor). Each screen's
    // `gamma` stays as it was, so no frame before the switch puts the tint back; coming back sets it again (ActivateSession)
    let mut vt_session = session.clone();
    let u = udev.clone();
    app.vt_switch = Some(Box::new(move |n| {
        if let Ok(mut b) = u.try_borrow_mut() {
            if b.session.is_active() {
                for d in b.devices.values_mut() {
                    untint(d);
                }
            }
        }
        if let Err(e) = vt_session.change_vt(n) {
            eprintln!("yggdrasil-compositor: cannot switch to terminal {n}: {e}");
            // still here: the tint again with the next frame
            if let Ok(mut b) = u.try_borrow_mut() {
                for s in b.devices.values_mut().flat_map(|d| d.screens.values_mut()) {
                    s.gamma = None;
                    s.matrix = None;
                    s.dirty = true;
                }
            }
        }
    }));

    // a program's mode change (wlr-output-management) is answered only once the screen's GPU has taken the mode in a test
    // commit (`test_mode`)
    let u = udev.clone();
    app.mode_check = Some(Box::new(move |name, mode| test_mode(&u, name, mode)));

    // the locks' lights follow Num Lock, Caps Lock and Scroll Lock on every keyboard (a new one is told in `input_added`)
    let u = udev.clone();
    app.led_sink = Some(Box::new(move |leds| {
        for (d, _) in u.borrow().inputs.iter() {
            tell_lights(&mut d.clone(), leds);
        }
    }));

    // a wake-up (a commit, input, a setting): draw the screens that changed, once per pass of the loop
    let u = udev.clone();
    handle.insert_source(ping_source, move |_, _, app| {
        let changed = app.take_dirty();
        let mut matched = 0;
        for s in &mut u.borrow_mut().virtuals {
            let here = changed.outputs.iter().any(|(o, _)| *o == s.output);
            s.dirty |= changed.all || here;
            matched += usize::from(here);
        }
        for d in u.borrow_mut().devices.values_mut() {
            for s in d.screens.values_mut() {
                if changed.all {
                    s.dirty = true;
                    s.commit_dirty |= changed.all_by_commit;
                }
                if let Some((_, by_commit)) = changed.outputs.iter().find(|(o, _)| *o == s.output) {
                    s.dirty = true;
                    s.commit_dirty |= by_commit;
                    matched += 1;
                }
            }
        }
        // a change on a screen unplugged a moment ago (its output stays for UNPLUG_GRACE, its CRTC is gone): nothing draws
        // there, so the programs on it get their frames from the fallback until their windows move
        if matched < changed.outputs.len() {
            app.arm_frame_fallback();
        }
        schedule(&u, &app.loop_handle);
    })?;
    app.wake();

    // switching away to another terminal and back
    let u = udev.clone();
    handle.insert_source(notifier, move |event, _, app| match event {
        SessionEvent::PauseSession => {
            let mut b = u.borrow_mut();
            // a switch not made with Ctrl+Alt+Fn (chvt, another session started): the tint comes off here. Under seatd the seat
            // is still ours (our Smithay fork runs this before it lets the seat go, as wlroots does); under logind, which takes
            // the GPU away itself, the GPU may refuse (said once per switch; ActivateSession sets it again)
            if b.devices.values().any(|d| !d.tinted.is_empty()) {
                for d in b.devices.values_mut() {
                    untint(d);
                }
            }
            b.libinput.suspend();
            for d in b.devices.values_mut() {
                match &mut d.gpu {
                    Gpu::Gles { manager, .. } => manager.pause(),
                    Gpu::Pixman { manager, .. } => manager.pause(),
                }
            }
            drop(b);
            // nothing is shown now: a game's fifo updates and the feedback asked for go by the slow pass (present.rs)
            app.session_paused = true;
            app.arm_frame_fallback();
            // nor is a frame of the lock waited for
            app.settle_lock();
        }
        SessionEvent::ActivateSession => {
            {
                let mut b = u.borrow_mut();
                if b.libinput.resume().is_err() {
                    eprintln!("yggdrasil-compositor: libinput did not resume");
                }
                for d in b.devices.values_mut() {
                    let active = match &mut d.gpu {
                        Gpu::Gles { manager, .. } => manager.lock().activate(false),
                        Gpu::Pixman { manager, .. } => manager.lock().activate(false),
                    };
                    if let Err(e) = active {
                        eprintln!("yggdrasil-compositor: the GPU did not come back: {e}");
                    }
                    for s in d.screens.values_mut() {
                        // the terminal drew over the screen: all of it again (and a screen that is off is switched off
                        // again: the terminal may have lit it)
                        give_up(s);
                        s.dirty = true;
                        s.off = false;
                        s.last_flip = None;
                        s.hold = None;
                        s.rest = None;
                        s.ladder = Default::default();
                        // what passes that drew nothing owed is not shown now: discarded (their fifo updates are released
                        // by the slow pass, as everything out of sight is)
                        s.empty_feedback.clear();
                        s.empty_fifo.clear();
                        s.gamma = None;
                        s.matrix = None;
                        match &s.drm {
                            Out::Gles(o) => o.reset_buffers(),
                            Out::Pixman(o) => o.reset_buffers(),
                        }
                    }
                }
            }
            // devices may have come and gone meanwhile
            let nodes: Vec<DrmNode> = u.borrow().devices.keys().copied().collect();
            for n in nodes {
                device_changed(&u, app, n);
            }
            app.session_paused = false;
            // the flip watchdog stopped with the switch: it looks again if a frame is on its way already
            watch_flips(&u, app);
            app.wake();
        }
    })?;

    // GPUs and screens coming and going
    let u = udev.clone();
    handle.insert_source(udev_backend, move |event, _, app| match event {
        UdevEvent::Added { device_id, path } => {
            let Ok(node) = DrmNode::from_dev_id(device_id) else { return };
            let h = app.loop_handle.clone();
            match device_added(&u, &h, node, &path, &app.leaving_outputs()) {
                Ok(outputs) => {
                    app.connectors_changed(with_scale(outputs), &[], &[]);
                    // the lid may want the laptop's screen off now
                    device_changed(&u, app, node);
                }
                Err(e) => eprintln!("yggdrasil-compositor: {}: {e}", path.display()),
            }
        }
        UdevEvent::Changed { device_id } => {
            if let Ok(node) = DrmNode::from_dev_id(device_id) {
                device_changed(&u, app, node);
            }
        }
        UdevEvent::Removed { device_id } => {
            if let Ok(node) = DrmNode::from_dev_id(device_id) {
                device_removed(&u, app, node);
            }
        }
    })?;

    // keyboards, mice, touchpads, the touchscreen and pen, the lid and the tablet-mode switch
    let u = udev.clone();
    handle.insert_source(LibinputInputBackend::new(libinput), move |event, _, app| {
        match &event {
            InputEvent::DeviceAdded { device } => input_added(&u, app, device.clone()),
            InputEvent::DeviceRemoved { device } => {
                u.borrow_mut().inputs.retain(|(d, _)| d != device);
                app.input_devices = u.borrow().inputs.iter().map(|(_, i)| i.clone()).collect();
            }
            InputEvent::SwitchToggle { event } => {
                use smithay::backend::input::{Switch, SwitchState, SwitchToggleEvent};
                // (smithay's view of the event: libinput's own has methods of the same names)
                let on = SwitchToggleEvent::<LibinputInputBackend>::state(event) == SwitchState::On;
                match SwitchToggleEvent::<LibinputInputBackend>::switch(event) {
                    Some(Switch::Lid) => lid(&u, app, on),
                    Some(Switch::TabletMode) => {
                        u.borrow_mut().switches.tablet_mode = Some(on);
                        eprintln!("yggdrasil-compositor: tablet mode {}", if on { "on" } else { "off" });
                        app.tablet_mode(on);
                    }
                    _ => {}
                }
                return;
            }
            // a key on a keyboard of this computer while a virtual screen keeps its monitors off: someone is here (a streaming
            // program makes its own keyboards; a stream that broke off never asks for the monitors back)
            InputEvent::Keyboard { event } => {
                use smithay::backend::input::{Device, Event, KeyState, KeyboardKeyEvent};
                if event.state() == KeyState::Pressed && !streamed(&Device::name(&event.device())) {
                    app.end_alone();
                }
            }
            _ => {}
        }
        app.on_input(event, true);
    })?;

    // waking from a suspend (laptop.rs): the kernel says so through a timer it cancels
    match crate::laptop::SleepWatch::new() {
        Ok(watch) => {
            let u = udev.clone();
            handle.insert_source(Generic::new(watch, Interest::READ, LoopMode::Level), move |_, w, app| {
                // SAFETY: the watch is not dropped while it is registered here
                if let Some(slept) = unsafe { w.get_mut() }.woke() {
                    eprintln!("yggdrasil-compositor: woke after {} s asleep", slept.as_secs());
                    resumed(&u, app);
                }
                Ok(PostAction::Continue)
            })?;
        }
        Err(e) => {
            eprintln!("yggdrasil-compositor: no watch for waking from a suspend ({e}); after one, `ctl resumed` draws the screens again")
        }
    }

    // SIGTERM, SIGINT, SIGHUP: end cleanly
    handle.insert_source(Generic::new(signals, Interest::READ, LoopMode::Level), |_, fd, app| {
        let mut buf = [0u8; 128];
        // SAFETY: reading into a buffer of our own from the signalfd (one siginfo is 128 bytes)
        let _ = unsafe { libc::read(std::os::fd::AsRawFd::as_raw_fd(&**fd), buf.as_mut_ptr().cast(), buf.len()) };
        app.quit();
        Ok(PostAction::Continue)
    })?;

    crate::serve(&event_loop, display, &mut app, run, true)?;

    // the control socket, for Yggdrasil's own tools
    let runtime = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default());
    let (listener, ctl) = crate::control::listen(&runtime, &app.socket)?;
    let control = Rc::new(RefCell::new(crate::control::Control::default()));
    let c = control.clone();
    let u = udev.clone();
    handle.insert_source(Generic::new(listener, Interest::READ, LoopMode::Level), move |_, l, app| {
        while let Ok((stream, _)) = l.accept() {
            c.borrow_mut().serve(stream, app, &mut |words, app| command(&u, words, app), USAGE);
        }
        Ok(PostAction::Continue)
    })?;

    let u = udev.clone();
    event_loop.run(None, &mut app, |app| {
        app.turn_done();
        control.borrow_mut().tell_watchers(app);
        // input.conf changed (read again when the config files' watch saw it change, or on Settings' `reload`): the devices are
        // set up again
        let mut b = u.borrow_mut();
        if b.input_seen.as_ref() != Some(&app.input) {
            b.input_seen = Some(app.input.clone());
            for (d, info) in b.inputs.iter_mut() {
                set_up_input(d, info, &app.input);
            }
        }
    })?;

    // the screens are let go before the session is closed, and the session before the console is given back
    crate::xwayland::remove_display_files(&app);
    app.kept.finish(std::time::Duration::from_secs(1));
    let _ = std::fs::remove_file(&ctl);
    let _ = std::fs::remove_file(runtime.join(&app.socket));
    let _ = std::fs::remove_file(runtime.join(format!("{}.lock", app.socket)));
    let mut b = udev.borrow_mut();
    // before the GPUs are let go: no tint of ours stays for the session after this one
    if b.session.is_active() {
        for d in b.devices.values_mut() {
            untint(d);
        }
    } else if b.devices.values().any(|d| !d.tinted.is_empty()) {
        eprintln!("yggdrasil-compositor: another terminal has the screens: their tint stays until the next session sets its own");
    }
    for (_, d) in b.devices.drain() {
        event_loop.handle().remove(d.token);
    }
    // only now: letting a GPU go waits for a screen that is stuck, and until then the note is true
    b.stuck.keep(&[], false);
    eprintln!("yggdrasil-compositor: ended");
    Ok(())
}

/// Before the session lets a GPU go: every CRTC it tinted (Night Light, a colour filter) gets a straight gamma table and no
/// colour matrix (CTM) back, and one of its CRTCs without a gamma table has a colour matrix or degamma table someone left on it
/// cleared, so the session after this one (another compositor, the console) is not tinted: the kernel keeps a CRTC's colour
/// tables for whoever takes the GPU next. Gamescope clears them on exit the same way. (On an atomic driver the kernel's legacy
/// gamma call also clears the CTM and degamma table; the CTM is cleared by itself too, for a driver whose gamma call does not.)
/// Also before a switch to another virtual terminal (`App::vt_switch`). A CRTC set straight is no longer counted as tinted.
fn untint(dev: &mut Device) {
    let drm = gpu_drm(&dev.gpu);
    let crtcs: HashSet<crtc::Handle> = dev.screens.keys().chain(&dev.tinted).copied().collect();
    for crtc in crtcs {
        let what = dev.screens.get(&crtc).map(|s| s.output.name()).unwrap_or_else(|| format!("{crtc:?}"));
        let len = drm.get_crtc(crtc).map(|c| c.gamma_length() as usize).unwrap_or(0);
        let tinted = dev.tinted.contains(&crtc);
        let mut straight = true;
        if len >= 2 && tinted {
            let table = crate::ctm::ramp(1.0, len);
            match drm.set_gamma(crtc, &table, &table, &table) {
                Ok(()) => eprintln!("yggdrasil-compositor: {what}: tint taken off"),
                Err(e) => {
                    eprintln!("yggdrasil-compositor: {what}: the tint was not taken off: {e}");
                    straight = false;
                }
            }
        }
        for name in ["CTM", "DEGAMMA_LUT"] {
            if len >= 2 && !(tinted && name == "CTM") {
                continue;
            }
            if let Some((p, _)) = property(drm, crtc, name).filter(|(_, v)| *v != 0) {
                match drm.set_property(crtc, p.handle(), 0) {
                    Ok(()) => eprintln!("yggdrasil-compositor: {what}: {name} cleared"),
                    Err(e) => {
                        eprintln!("yggdrasil-compositor: {what}: {name} not cleared: {e}");
                        straight = false;
                    }
                }
            }
        }
        if straight {
            dev.tinted.remove(&crtc);
        }
    }
}

/// Where a screen's colours go, from Night Light's tint (ctm.rs) and the colour filter's matrix (filter.rs; None without one,
/// and always in software drawing): the gamma table's scale for red, green and blue; the CRTC's colour matrix (CTM) when it has
/// one; and the matrix for the shader pass. With a CTM both go there as one matrix, the filter first and then the tint (a warm
/// grey at night), the gamma table straight: the GPU applies it as it scans out, so nothing more is drawn and direct scanout
/// stays. Without one the tint goes into the gamma table and the filter is drawn, which comes to the same: the gamma table
/// scales what the shader made.
fn colour_plan(tint: &[f64; 9], filter: Option<[f64; 9]>, ctm: bool) -> ([f64; 3], Option<[f64; 9]>, Option<[f64; 9]>) {
    match ctm {
        true => ([1.0; 3], Some(crate::ctm::times(tint, &filter.unwrap_or(crate::ctm::IDENTITY))), None),
        false => (crate::ctm::channels(tint), None, filter),
    }
}

/// A screen's colours on its CRTC (`colour_plan`), set when they changed; the filter's matrix is given back for the shader
/// pass. A CTM the driver refuses is not tried again: the screen goes without one from then on.
fn colours(dev: &mut Device, crtc: crtc::Handle, app: &App) -> Option<[f64; 9]> {
    let gles = matches!(dev.gpu, Gpu::Gles { .. });
    let drm = gpu_drm(&dev.gpu);
    let s = dev.screens.get_mut(&crtc)?;
    let name = s.output.name();
    let tint = app.ctm_of(&name);
    let filter = app.filter_matrix().filter(|_| gles);
    loop {
        let (want, matrix, shader) = colour_plan(&tint, filter, s.ctm.is_some());
        if s.gamma != Some(want) {
            let len = drm.get_crtc(crtc).map(|c| c.gamma_length() as usize).unwrap_or(0);
            let r = if len < 2 {
                Err("the screen has no gamma table".to_string())
            } else {
                let [r, g, bl] = want.map(|f| crate::ctm::ramp(f, len));
                drm.set_gamma(crtc, &r, &g, &bl).map_err(|e| e.to_string())
            };
            match r {
                Ok(()) => {
                    // (the legacy gamma call cleared the CTM on an atomic driver: set again below)
                    s.matrix = None;
                    if want != [1.0; 3] {
                        dev.tinted.insert(crtc);
                    }
                }
                // said once: tried again only when the tint changes or the screen comes back from a terminal
                Err(e) => eprintln!("yggdrasil-compositor: {name}: no tint: {e}"),
            }
            s.gamma = Some(want);
        }
        let (Some(prop), Some(m)) = (s.ctm, matrix) else {
            if s.gamma == Some([1.0; 3]) && s.matrix.is_none_or(|m| m == crate::ctm::IDENTITY) {
                dev.tinted.remove(&crtc);
            }
            return shader;
        };
        if s.matrix == Some(m) {
            return None;
        }
        match set_ctm(drm, crtc, prop, &m) {
            Ok(()) => {
                s.matrix = Some(m);
                if m == crate::ctm::IDENTITY {
                    dev.tinted.remove(&crtc);
                } else {
                    dev.tinted.insert(crtc);
                }
                return None;
            }
            Err(e) => {
                eprintln!(
                    "yggdrasil-compositor: {name}: its color matrix (CTM) was refused ({e}): Night Light in the gamma table and a \
                     color filter through a shader from now on"
                );
                let _ = drm.set_property(crtc, prop, 0);
                s.ctm = None;
                s.matrix = None;
            }
        }
    }
}

/// Put a matrix (row by row) on a CRTC's colour matrix (CTM): a blob of nine S31.32 numbers (ctm.rs `kms_ctm`); none at all
/// for identity. The CRTC keeps its own reference to the blob once it is set, so ours goes at once (none is left behind for
/// each change).
fn set_ctm(drm: &DrmDevice, crtc: crtc::Handle, prop: property::Handle, m: &[f64; 9]) -> Result<(), String> {
    if *m == crate::ctm::IDENTITY {
        return drm.set_property(crtc, prop, 0).map_err(|e| e.to_string());
    }
    let property::Value::Blob(blob) = drm.create_property_blob(&crate::ctm::kms_ctm(m)).map_err(|e| format!("its blob: {e}"))? else {
        return Err("the kernel gave no blob".into());
    };
    let set = drm.set_property(crtc, prop, blob).map_err(|e| e.to_string());
    let _ = drm.destroy_property_blob(blob);
    set
}

/// What the log says of a screen's colours when it is set up (`colours`).
fn colour_way(ctm: bool, gles: bool) -> &'static str {
    match (ctm, gles) {
        (true, _) => "Night Light and a color filter through its CRTC's color matrix (CTM)",
        (false, true) => "no color matrix (CTM) on its CRTC: Night Light in its gamma table, a color filter drawn through a shader",
        (false, false) => "drawn in software: Night Light in its gamma table, no color filter",
    }
}

/// Whether a CRTC's own colour matrix (CTM) is used: `YGGDRASIL_COMPOSITOR_CTM` 0 (no, off, false) leaves it alone, so Night
/// Light goes into the gamma table and a colour filter through the shader, for a driver that shows the CTM badly and to
/// compare the two ways with one restart.
fn ctm_allowed() -> bool {
    thread_local!(static A: bool = crate::switched_on(std::env::var("YGGDRASIL_COMPOSITOR_CTM").ok().as_deref()));
    A.with(|a| *a)
}

/// The commands, for an unknown one's answer: this backend's own (`command`), the common ones (control.rs) and the tools'
/// (wmctl.rs). `the_usage_names_every_command` holds it complete.
const USAGE: &str = "outputs, scale NAME S, power NAME on|off|again, shown NAME, virtual-output add NAME WxH[@S[@HZ]] [alone], \
                     virtual-output remove NAME, switches, lid open|closed, tablet-mode on|off, resumed, input, \
                     main, pointer-look, windows, focus, free, workspace, lock, switcher, hint, watch, frame-times NAME, next-keys [plain], quit; for the \
                     tools: clients, \
                     active, workspaces, workspace N, activate ID, close ID, minimize ID, maximize ID on|off|toggle, send ID N, \
                     place ID X Y W H, finger-move ID, \
                     cursor, screens [all], layers, binds, shortcuts, key-names N..., reload, pointer-timeout [S], zoom [FACTOR], modifiers, held, \
                     paste ctrl|ctrl+shift, cursor-theme [NAME SIZE], keyboard [LAYOUT [VARIANT]], devices, pointer-held, locker, ctm, \
                     transform [NAME N], mounted, copies, varies, exit";

/// Two nodes of the same GPU (its card and its render node).
fn same_gpu(a: DrmNode, b: DrmNode) -> bool {
    a.dev_id() == b.dev_id()
        || a.node_with_type(NodeType::Render).and_then(|n| n.ok()) == b.node_with_type(NodeType::Render).and_then(|n| n.ok())
}

/// When variable refresh (VRR) is on: 0 (never), 1 (always) or 2 (while a full screen window covers the screen: the default), as
/// monitors.lua's `vrr` says for one screen and YGGDRASIL_COMPOSITOR_VRR for those it says nothing of. A desktop at a varying rate makes its animations
/// uneven and some monitors flicker in their brightness; a game in full screen is what it is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VrrPolicy {
    Never,
    Always,
    FullScreen,
}

impl VrrPolicy {
    /// monitors.lua's `vrr`: 0, 1 or 2; anything else says nothing.
    pub fn from_number(v: &str) -> Option<VrrPolicy> {
        Some(match v.trim() {
            "0" => VrrPolicy::Never,
            "1" => VrrPolicy::Always,
            "2" => VrrPolicy::FullScreen,
            _ => return None,
        })
    }

    pub fn word(self) -> &'static str {
        match self {
            VrrPolicy::Never => "never",
            VrrPolicy::Always => "always",
            VrrPolicy::FullScreen => "fullscreen",
        }
    }
}

fn parse_vrr(v: Option<&str>) -> VrrPolicy {
    match v.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "no" | "never") => VrrPolicy::Never,
        Some("1" | "on" | "yes" | "always") => VrrPolicy::Always,
        _ => VrrPolicy::FullScreen,
    }
}

fn vrr_policy() -> VrrPolicy {
    thread_local!(static P: VrrPolicy = parse_vrr(std::env::var("YGGDRASIL_COMPOSITOR_VRR").ok().as_deref()));
    P.with(|p| *p)
}

/// What the pointer's element is to Smithay's DrmCompositor: a cursor, which it puts on the GPU's cursor plane (or an overlay
/// plane) when it can; or, when YGGDRASIL_COMPOSITOR_CURSOR_PLANE says 0 (no, off, false), an element like any other, which no
/// plane takes, so the pointer is drawn into each frame with the rest. One restart with it tells a driver's cursor-plane bug
/// from ours (a pointer that flickers, lags, shows twice or leaves a trail): gamescope keeps the cursor plane off on AMD by
/// default for known driver issues. A screen with a visible pointer then never shows a full screen picture directly (scanout
/// needs the pointer on a plane of its own).
fn pointer_kind(cursor_plane: bool) -> Kind {
    match cursor_plane {
        true => Kind::Cursor,
        false => Kind::Unspecified,
    }
}

fn cursor_plane() -> bool {
    thread_local!(static C: bool = crate::switched_on(std::env::var("YGGDRASIL_COMPOSITOR_CURSOR_PLANE").ok().as_deref()));
    C.with(|c| *c)
}

fn vrr_wanted(policy: VrrPolicy, fullscreen: bool) -> bool {
    match policy {
        VrrPolicy::Never => false,
        VrrPolicy::Always => true,
        VrrPolicy::FullScreen => fullscreen,
    }
}

/// How long a change that is not the game's own frame waits for that frame under variable refresh: 1/24 s, a fixed bound
/// rather than one from the screen's lowest rate (`lowest_rate`), which is not what this bound is for: with no flip
/// the screen shows its last frame again at that rate by itself (some drivers double frames below it: low framerate
/// compensation). The bound is how long the pointer and the panels may lag behind a game that slows or stops: a game at 24
/// frames a second or more carries them with its own frames, a slower or paused one (a menu that does not redraw) lets them
/// refresh the screen themselves. It is a frame at 30 a second (33.3 ms) and a quarter more, so that a game capped at 30, the
/// most common cap below 60, stays paced: its frames come a millisecond or more late now and then, and with the bound at
/// exactly 1/30 s (Valve's gamescope, its adaptive_sync_cursor_min_fps) such a frame would come just after the pointer's own
/// flip and wait for the refresh that flip started (up to 7 ms at 144 Hz), the judder this is for. A bound from the lowest rate
/// (48 Hz on many monitors) would let the pointer break the pace of every game running between 30 and 48 frames a second.
const GAME_WAIT: Duration = Duration::from_nanos(1_000_000_000 / 24);

/// Whether a screen's frame goes out now or waits for its game's next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flip {
    Now,
    /// until then at the latest: the screen's frame is drawn then if the game has not drawn one
    Wait(Instant),
}

/// Under variable refresh a screen refreshes when a frame is flipped, so every flip that is not the game's starts a refresh
/// early: the game's frames judder, and some monitors flicker in their brightness. So while it is `paced` (variable refresh is on and a full screen window, the game, covers the screen and shows) only
/// the game's commits flip at once: the pointer moving or changing its picture, a notification, the panels, a window over the
/// game and the compositor's own animations wait for the game's next frame and go out with it, and at the latest
/// `GAME_WAIT` after the game's last commit (`game_last`). A game that has not committed for that long (paused, or under 24
/// frames a second) paces nothing: every change flips at once, so the pointer moves at the screen's own rate over its menu.
/// `game_committed`: the game committed since the screen was last drawn. Off this path (no variable refresh, nothing full
/// screen, the lock on) every change flips at once, as it always has.
/// Smithay's own flag for this (FrameFlags::SKIP_CURSOR_ONLY_UPDATES) is not used: it skips only a pointer moved on the
/// cursor plane (not one drawn into the picture, nor a notification or a panel), and the frame is still worked out first.
fn vrr_flip(paced: bool, game_committed: bool, game_last: Option<Instant>, now: Instant) -> Flip {
    if !paced || game_committed {
        return Flip::Now;
    }
    match game_last.map(|t| t + GAME_WAIT) {
        Some(at) if at > now => Flip::Wait(at),
        _ => Flip::Now,
    }
}

/// Whether a screen's frames are paced by its game (`vrr_flip`): variable refresh was on before this frame and stays on (not
/// being switched either way: the frame that switches it goes out at once), a full screen window covers the screen (variable
/// refresh always on, with no game, paces nothing), and the lock is off (its field and pointer show at once).
fn vrr_paced(vrr_on: bool, vrr_wanted: bool, fullscreen: bool, locked: bool) -> bool {
    vrr_on && vrr_wanted && fullscreen && !locked
}

/// A screen's pacing by its game under variable refresh: how many of the game's commits its last frame had
/// (`App::game_commits`). draw keeps one for each screen and asks it about every frame.
#[derive(Debug, Default)]
struct Pacer {
    game_drawn: u64,
}

impl Pacer {
    /// `vrr_flip` for the screen's frame `now`; a frame that goes out has all of the game's commits so far.
    fn flip(&mut self, paced: bool, game: GameCommits, now: Instant) -> Flip {
        let flip = vrr_flip(paced, game.count != self.game_drawn, game.last, now);
        if flip == Flip::Now {
            self.game_drawn = game.count;
        }
        flip
    }
}

/// The rate a screen is kept at while a game stands still under variable refresh, when its EDID gives no lowest rate: a quarter over
/// 48 Hz, the lowest rate of most monitors that are not lower still.
const KEPT_HZ: u32 = 60;

/// How far apart the flips are at the lowest when a game stands still under variable refresh. Left alone the screen sinks to the
/// lowest rate it can, where some panels flicker in their brightness. Its frame is sent again a quarter faster than that rate
/// (`lowest_hz`, from the EDID): right at it a flip and the screen's own repeat would come at the same moment and push each other
/// about. Never faster than the mode.
fn kept_period(lowest_hz: Option<u32>, mode_mhz: i32) -> Duration {
    let mhz = lowest_hz.map_or(KEPT_HZ * 1000, |hz| hz.saturating_mul(1250));
    crate::pacing::period_of(i32::try_from(mhz).unwrap_or(i32::MAX).min(mode_mhz))
}

/// When the frame on a screen is sent again: `kept` after its last flip, once the game on it has not committed for `GAME_WAIT`
/// (until then its next frame is waited for, and a repeat would be in its way), and not before `held`: the end of the hold of a pass
/// that drew nothing, whose programs are answered then (the repeat's flip would take that from them). None, and no timer, unless
/// the screen is `paced` (`vrr_paced`), or with no flip to count from. A program that drew one picture as it opened in full screen (a
/// photo) has no frame counted (`game_commits`): its screen is kept from the flip on.
fn repeat_at(
    paced: bool,
    last_flip: Option<Instant>,
    game_last: Option<Instant>,
    kept: Duration,
    held: Option<Instant>,
) -> Option<Instant> {
    let at = last_flip.filter(|_| paced)? + kept;
    Some(at.max(game_last.map_or(at, |g| g + GAME_WAIT)).max(held.unwrap_or(at)))
}

/// `repeat_at` for a screen as it is now. Not while it is dark or the session does not show on it: the lock, a screensaver or a black
/// screen over the game leaves it to sink. With a frame on its way it is counted from `now`.
fn screen_repeats_at(app: &App, s: &Screen, now: Instant) -> Option<Instant> {
    s.repeats.filter(|_| s.vrr_capable && !s.off && s.stuck_told.is_none() && s.rest.is_none())?;
    let vrr = match &s.drm {
        Out::Gles(o) => o.with_compositor(|c| c.vrr_enabled()),
        Out::Pixman(o) => o.with_compositor(|c| c.vrr_enabled()),
    };
    let shows = || app.heads.list.iter().any(|h| h.output == s.output && h.shown_since.is_some());
    let paced = vrr_paced(vrr, true, app.fullscreen_on(&s.output), app.locked) && shows();
    let from = if s.queued || s.dirty { Some(now) } else { s.last_flip };
    let held = s.hold.filter(|_| s.callbacks_due).map(|h| h.until);
    repeat_at(paced, from, app.game_commits(&s.output).last, kept_period(s.lowest_hz, s.mode.refresh), held)
}

/// Flip a screen to the picture it shows already: an atomic commit of its primary plane with the framebuffer it has. Smithay sends no
/// frame in which nothing changed. Nothing is drawn, and its flip comes as any other (`frame_shown`).
fn repeat_frame(drm: &DrmDevice, (plane, fb_id): (plane::Handle, property::Handle)) -> std::io::Result<()> {
    let props = drm.get_properties(plane)?;
    let fb = props.iter().find(|(id, _)| **id == fb_id).map(|(_, v)| *v).filter(|v| *v != 0);
    let mut req = AtomicModeReq::new();
    req.add_raw_property(plane.into(), fb_id, fb.ok_or(std::io::ErrorKind::NotFound)?);
    drm.atomic_commit(AtomicCommitFlags::PAGE_FLIP_EVENT | AtomicCommitFlags::NONBLOCK, req)
}

/// The GPU that draws, and that programs render on: the one YGGDRASIL_COMPOSITOR_GPU names (`/dev/dri/card1`, or `card1`);
/// otherwise the boot GPU when a screen is connected to it, else the first GPU with a screen, else the boot GPU (else the
/// first). A desktop with two cards may boot from the one with no screen (the firmware goes by slot); drawing there would
/// need every frame copied to the other card, which this compositor does not do yet. Gives the path and why it was chosen.
fn render_gpu(
    boot: Option<&Path>,
    all: &[std::path::PathBuf],
    wanted: Option<&str>,
    has_screen: impl Fn(&Path) -> bool,
) -> Option<(std::path::PathBuf, &'static str)> {
    let same = |a: &Path, b: &Path| a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y);
    if let Some(w) = wanted.map(str::trim).filter(|w| !w.is_empty()) {
        let w = if w.contains('/') { std::path::PathBuf::from(w) } else { Path::new("/dev/dri").join(w) };
        if let Some(p) = all.iter().find(|p| same(p, &w)) {
            return Some((p.clone(), "YGGDRASIL_COMPOSITOR_GPU"));
        }
        eprintln!("yggdrasil-compositor: YGGDRASIL_COMPOSITOR_GPU={} is not one of the GPUs; choosing as usual", w.display());
    }
    let mut gpus: Vec<std::path::PathBuf> = Vec::new();
    if let Some(b) = boot {
        gpus.push(b.to_path_buf());
    }
    gpus.extend(all.iter().filter(|p| !boot.is_some_and(|b| same(p, b))).cloned());
    if let Some(b) = boot.filter(|b| has_screen(b)) {
        return Some((b.to_path_buf(), if gpus.len() > 1 { "the boot GPU, which has the screens" } else { "the only GPU" }));
    }
    if let Some(p) = gpus.iter().find(|p| has_screen(p)) {
        return Some((p.clone(), "the GPU the screens are connected to (not the boot one)"));
    }
    gpus.into_iter().next().map(|p| (p, if boot.is_some() { "the boot GPU (no screen connected yet)" } else { "the first GPU" }))
}

/// Whether a screen is connected to the GPU `/dev/dri/cardN`: one of its connectors in sysfs (`cardN-DP-1/status`) says
/// "connected".
fn has_screen(gpu: &Path, sysfs: &Path) -> bool {
    let Some(name) = gpu.file_name().map(|n| n.to_string_lossy().into_owned()) else { return false };
    let prefix = format!("{name}-");
    std::fs::read_dir(sysfs).into_iter().flatten().flatten().any(|e| {
        e.file_name().to_string_lossy().starts_with(&prefix)
            && std::fs::read_to_string(e.path().join("status")).is_ok_and(|s| s.trim() == "connected")
    })
}

/// A GPU appeared (at start, or plugged in): open it through the seat, choose how it draws, and set up its connected screens.
/// Their outputs are returned (the caller hands them to the App); `kept` as in `scan`.
fn device_added(
    udev: &Rc<RefCell<Udev>>,
    handle: &LoopHandle<'static, App>,
    node: DrmNode,
    path: &Path,
    kept: &[Output],
) -> Result<Vec<Output>, String> {
    let mut b = udev.borrow_mut();
    if b.devices.contains_key(&node) {
        return Ok(vec![]);
    }
    let fd = b
        .session
        .open(path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)
        .map_err(|e| format!("the seat would not open it: {e}"))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (drm, notifier) = DrmDevice::new(fd.clone(), true).map_err(|e| format!("not a display device: {e}"))?;
    // whether its driver flips asynchronously (tearing for games, tearing.rs), as Smithay itself asks it
    let async_flips = drm
        .get_driver_capability(if drm.is_atomic() { DriverCapability::AtomicASyncPageFlip } else { DriverCapability::ASyncPageFlip })
        .unwrap_or(0)
        == 1;
    let gpu = make_gpu(node, drm, fd)?;
    let u = udev.clone();
    let token = handle
        .insert_source(notifier, move |event, meta, app| match event {
            DrmEvent::VBlank(crtc) => frame_shown(&u, app, node, crtc, meta.take()),
            DrmEvent::Error(e) => {
                if let Some(more) = u.borrow_mut().devices.get_mut(&node).and_then(|d| d.errors.failed(Instant::now())) {
                    eprintln!("yggdrasil-compositor: the display device {node} reported an error: {e}{}", more_since(more));
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let kind = match &gpu {
        Gpu::Gles { renderer, .. } => format!("OpenGL ES ({})", priority_words(renderer.egl_context().get_context_priority())),
        Gpu::Pixman { .. } => "software (pixman)".into(),
    };
    eprintln!(
        "yggdrasil-compositor: {} draws with {kind}, asynchronous page flips: {}",
        path.display(),
        if async_flips { "yes" } else { "no" }
    );
    let known = gpu_drm(&gpu).resource_handles().map(|r| r.connectors().to_vec()).unwrap_or_default();
    let device = Device {
        node,
        gpu,
        screens: HashMap::new(),
        token,
        known,
        was_connected: vec![],
        settling: vec![],
        rescan_pending: false,
        tinted: HashSet::new(),
        errors: Repeats::default(),
        async_flips,
    };
    b.devices.insert(node, device);
    drop(b);
    Ok(scan(udev, node, &[], kept, false).0)
}

/// A GPU's DRM device.
fn gpu_drm(gpu: &Gpu) -> &DrmDevice {
    match gpu {
        Gpu::Gles { manager, .. } => manager.device(),
        Gpu::Pixman { manager, .. } => manager.device(),
    }
}

/// How a GPU draws: hardware EGL on its GBM device (GLES), else dumb buffers drawn with pixman.
fn make_gpu(node: DrmNode, drm: DrmDevice, fd: DrmDeviceFd) -> Result<Gpu, String> {
    let want = renderer_wanted();
    if want != Some(Renderer::Pixman) {
        match gles(&fd) {
            Ok((renderer, gbm)) => {
                let render_node = EGLDevice::device_for_display(renderer.egl_context().display())
                    .ok()
                    .and_then(|d| d.try_get_render_node().ok().flatten())
                    .unwrap_or(node);
                let allocator = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
                let exporter = GbmFramebufferExporter::new(gbm.clone(), render_node.into());
                let formats: FormatSet = renderer.egl_context().dmabuf_render_formats().iter().copied().collect();
                let manager = DrmOutputManager::new(drm, allocator, exporter, Some(gbm), COLOR_FORMATS.iter().copied(), formats);
                return Ok(Gpu::Gles { renderer: Box::new(renderer), manager });
            }
            Err(e) if want == Some(Renderer::Gles) => return Err(format!("OpenGL ES was asked for and did not start: {e}")),
            Err(e) => eprintln!("yggdrasil-compositor: no hardware OpenGL ES ({e}): drawing in software"),
        }
    }
    let renderer = PixmanRenderer::new().map_err(|e| format!("the software renderer did not start: {e}"))?;
    let allocator = Rc::new(RefCell::new(DumbAllocator::new(fd.clone())));
    let formats = [Fourcc::Xrgb8888, Fourcc::Argb8888].map(|code| Format { code, modifier: Modifier::Linear });
    let manager = DrmOutputManager::new(drm, allocator, fd, None, [Fourcc::Xrgb8888, Fourcc::Argb8888], formats);
    Ok(Gpu::Pixman { renderer: Box::new(renderer), manager })
}

/// 8 bits a colour (10-bit screens later, with colour management).
const COLOR_FORMATS: [Fourcc; 2] = [Fourcc::Xrgb8888, Fourcc::Argb8888];

/// OpenGL ES on the GPU's GBM device, if its EGL is hardware (llvmpipe is left out: pixman is lighter for a picture in software).
fn gles(fd: &DrmDeviceFd) -> Result<(GlesRenderer, GbmDevice<DrmDeviceFd>), String> {
    let gbm = GbmDevice::new(fd.clone()).map_err(|e| format!("GBM: {e}"))?;
    // SAFETY: the GBM device lives as long as the display made from it (both are kept with the GPU)
    let display = unsafe { EGLDisplay::new(gbm.clone()) }.map_err(|e| format!("EGL: {e}"))?;
    let device = EGLDevice::device_for_display(&display).map_err(|e| format!("EGL device: {e}"))?;
    if device.is_software() {
        return Err("EGL is software only".into());
    }
    let context = with_fallback(|| EGLContext::new_with_priority(&display, ContextPriority::High), || EGLContext::new(&display))
        .map_err(|e| format!("EGL context: {e}"))?;
    // SAFETY: the context is current only on this thread
    let renderer = unsafe { GlesRenderer::new(context) }.map_err(|e| format!("OpenGL ES: {e}"))?;
    Ok((renderer, gbm))
}

/// The compositor's GL context at high priority, so the GPU runs its frames ahead of a game's that keeps it busy (gamescope
/// asks for the same): `high` first, and `plain` (the default priority) when the driver refuses it (amdgpu lets only the DRM
/// master or a process with CAP_SYS_NICE have it; Mesa then fails to make the context). EGL may also grant less than asked
/// without failing: `priority_words` says what it reports.
fn with_fallback<C, E: std::fmt::Display>(high: impl FnOnce() -> Result<C, E>, plain: impl FnOnce() -> Result<C, E>) -> Result<C, E> {
    high().or_else(|e| {
        eprintln!("yggdrasil-compositor: a high-priority GL context was refused ({e}): the default priority");
        plain()
    })
}

/// A GL context's priority as EGL reports it, for the line each GPU prints at the start.
fn priority_words(p: Option<ContextPriority>) -> &'static str {
    match p {
        Some(ContextPriority::RealTime) => "GPU priority realtime",
        Some(ContextPriority::High) => "GPU priority high",
        Some(ContextPriority::Medium) => "GPU priority default: high not granted",
        Some(ContextPriority::Low) => "GPU priority low",
        None => "GPU priority not reported: the driver has no EGL_IMG_context_priority",
    }
}

/// Programs' GPU buffers (linux-dmabuf) through the boot GPU's renderer, its render node named in the default feedback; the
/// shared-memory formats it reads; wl_drm for older Mesa programs. Software drawing takes shared memory only.
fn gpu_buffers(udev: &Rc<RefCell<Udev>>, app: &mut App, dh: &smithay::reexports::wayland_server::DisplayHandle) {
    let mut b = udev.borrow_mut();
    let primary = b.primary;
    let Some(dev) = b.devices.values_mut().find(|d| same_gpu(d.node, primary)) else { return };
    let node = dev.node;
    match &mut dev.gpu {
        Gpu::Gles { renderer, .. } => {
            app.shm_state.update_formats(renderer.shm_formats());
            let formats: Vec<_> = renderer.dmabuf_formats().into_iter().collect();
            let render = node.node_with_type(NodeType::Render).and_then(|n| n.ok()).unwrap_or(node);
            match DmabufFeedbackBuilder::new(render.dev_id(), formats.iter().copied()).build() {
                Ok(f) => {
                    app.dmabuf_state.create_global_with_default_feedback::<App>(dh, &f);
                }
                Err(_) => {
                    app.dmabuf_state.create_global::<App>(dh, formats.iter().copied());
                }
            }
            let _ = renderer.bind_wl_display(dh);
            // explicit sync (NVIDIA needs it): on the node programs render on
            if let Some(path) = render.dev_path() {
                crate::sync::offer(app, dh, &path);
            }
            // copies may go straight into programs' GPU buffers (readback.rs): the formats the GPU draws into
            let render_formats = renderer.egl_context().dmabuf_render_formats().clone();
            let copy_formats: Vec<(Fourcc, Vec<u64>)> = COLOR_FORMATS
                .iter()
                .map(|f| (*f, render_formats.iter().filter(|x| x.code == *f).map(|x| u64::from(x.modifier)).collect::<Vec<u64>>()))
                .filter(|(_, m)| !m.is_empty())
                .collect();
            app.screencopy.dmabuf = copy_formats.iter().map(|(f, _)| *f).collect();
            app.capture.dmabuf = Some(crate::capture::DmabufOffer { device: render.dev_id(), formats: copy_formats });
            let u = udev.clone();
            app.dmabuf_import = Some(Box::new(move |d| {
                let mut b = u.borrow_mut();
                let primary = b.primary;
                b.devices.values_mut().find(|x| same_gpu(x.node, primary)).is_some_and(|x| match &mut x.gpu {
                    Gpu::Gles { renderer, .. } => renderer.import_dmabuf(d, None).is_ok(),
                    Gpu::Pixman { .. } => false,
                })
            }));
        }
        Gpu::Pixman { renderer, .. } => app.shm_state.update_formats(renderer.shm_formats()),
    }
}

/// The connected connectors of a GPU now, the laptop's own first (so it always finds a CRTC).
fn connected(dev: &Device) -> Vec<connector::Info> {
    let drm = gpu_drm(&dev.gpu);
    let Ok(res) = drm.resource_handles() else { return vec![] };
    let mut v: Vec<connector::Info> = res
        .connectors()
        .iter()
        .filter_map(|c| drm.get_connector(*c, true).ok())
        .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
        .filter(|c| !non_desktop(drm, c.handle()))
        .collect();
    v.sort_by_key(|c| !is_internal(c));
    v
}

/// A laptop's own panel, by its connector's kind.
fn is_internal(c: &connector::Info) -> bool {
    matches!(c.interface(), connector::Interface::EmbeddedDisplayPort | connector::Interface::LVDS | connector::Interface::DSI)
}

/// A DRM object's property by its name (a connector's "EDID", a CRTC's "CTM"): what the property is, and its value now.
fn property<T: ResourceHandle>(drm: &DrmDevice, handle: T, name: &str) -> Option<(property::Info, property::RawValue)> {
    let props = drm.get_properties(handle).ok()?;
    let (ids, values) = props.as_props_and_values();
    ids.iter().zip(values).find_map(|(id, v)| drm.get_property(*id).ok().filter(|p| p.name().to_str() == Ok(name)).map(|p| (p, *v)))
}

/// A VR headset says it is not a desktop screen (it is leased to the program that drives it; leasing comes later).
fn non_desktop(drm: &DrmDevice, conn: connector::Handle) -> bool {
    property(drm, conn, "non-desktop").is_some_and(|(_, v)| v != 0)
}

/// How an internal panel sits in its case, from its connector's "panel orientation" (the kernel's, from the firmware or its
/// quirks table for tablets and handhelds whose panel is mounted turned), as the turn that shows the picture upright. None when
/// the connector has no such property or says something unknown.
fn panel_orientation(drm: &DrmDevice, conn: connector::Handle) -> Option<(String, Transform)> {
    let (info, v) = property(drm, conn, "panel orientation")?;
    let property::ValueType::Enum(values) = info.value_type() else { return None };
    let word = values.get_value_from_raw_value(v)?.name().to_str().ok()?.to_string();
    panel_turn(&word).map(|t| (word, t))
}

/// The kernel's words for a panel's orientation as a turn (wl_output's, as monitors.lua's `transform`): a panel whose left side
/// is up shows the picture upright turned 90° (1), one whose right side is up turned 270° (3); KWin and Mutter turn them
/// the same way.
fn panel_turn(word: &str) -> Option<Transform> {
    match word {
        "Normal" => Some(Transform::Normal),
        "Upside Down" => Some(Transform::_180),
        "Left Side Up" => Some(Transform::_90),
        "Right Side Up" => Some(Transform::_270),
        _ => None,
    }
}

/// A free CRTC for a connector (one its encoders can drive, not used by another screen of this GPU).
fn free_crtc(drm: &DrmDevice, conn: &connector::Info, used: &[crtc::Handle]) -> Option<crtc::Handle> {
    let res = drm.resource_handles().ok()?;
    conn.encoders()
        .iter()
        .filter_map(|e| drm.get_encoder(*e).ok())
        .find_map(|enc| res.filter_crtcs(enc.possible_crtcs()).into_iter().find(|c| !used.contains(c)))
}

/// The kernel's name for a connector: DP-1, HDMI-A-1, eDP-1, Virtual-1.
fn connector_name(c: &connector::Info) -> String {
    format!("{}-{}", c.interface().as_str(), c.interface_id())
}

/// Look at a GPU's connectors: new connected ones become screens (their outputs are returned), screens whose connector went
/// are given up, and so are the ones named in `off` (the lid's), their CRTC switched off (they are returned). A screen in `kept`
/// (its link went, `App::leaving_outputs`) whose monitor is connected again gets its CRTC with the same Output.
/// With `settle`, a connector just plugged in is set up only once its link stayed for SETTLE; the third value is then when to
/// look again.
fn scan(
    udev: &Rc<RefCell<Udev>>,
    node: DrmNode,
    off: &[String],
    kept: &[Output],
    settle: bool,
) -> (Vec<Output>, Vec<Output>, Option<Duration>) {
    let mut b = udev.borrow_mut();
    let Some(dev) = b.devices.get_mut(&node) else { return (vec![], vec![], None) };
    // a connector the device did not have (a DisplayPort hub or dock: MST): Smithay maps a connector's properties only when the
    // device is reset, so it is reset (every screen goes dark for a moment and is drawn whole again)
    let handles = gpu_drm(&dev.gpu).resource_handles().map(|r| r.connectors().to_vec()).unwrap_or_default();
    if handles.iter().any(|h| !dev.known.contains(h)) {
        eprintln!("yggdrasil-compositor: new connectors (a hub or dock): the GPU's screens are set up again");
        // (not while another terminal shows: again when it comes back)
        if reset_device(dev) {
            dev.known = handles;
        }
    } else {
        dev.known = handles;
    }
    let all = connected(dev);
    let handles: Vec<connector::Handle> = all.iter().map(|c| c.handle()).collect();
    let was = std::mem::replace(&mut dev.was_connected, handles.clone());
    dev.settling.retain(|(h, _)| handles.contains(h));
    let mut again: Option<Duration> = None;
    let now: Vec<connector::Info> = all.into_iter().filter(|c| !off.contains(&connector_name(c))).collect();
    let mut gone = vec![];
    let lost: Vec<crtc::Handle> =
        dev.screens.iter().filter(|(_, s)| !now.iter().any(|c| c.handle() == s.connector)).map(|(c, _)| *c).collect();
    for c in lost {
        if let Some(s) = dev.screens.remove(&c) {
            eprintln!("yggdrasil-compositor: {} unplugged", s.output.name());
            gone.push(s.output);
        }
    }
    let mut added = vec![];
    for conn in now {
        if dev.screens.values().any(|s| s.connector == conn.handle()) {
            continue;
        }
        let name = connector_name(&conn);
        let monitor = monitor_on(gpu_drm(&dev.gpu), conn.handle());
        let back = crate::outputs::kept_for(kept, &name, monitor.as_ref()).cloned();
        let is_back = back.is_some();
        if settle && !is_back {
            let since = match dev.settling.iter().find(|(h, _)| *h == conn.handle()) {
                Some((_, t)) => Some(*t),
                None if !was.contains(&conn.handle()) => {
                    eprintln!("yggdrasil-compositor: {name} plugged in: set up once its link has settled");
                    dev.settling.push((conn.handle(), Instant::now()));
                    Some(Instant::now())
                }
                None => None,
            };
            if let Some(t) = since {
                let left = SETTLE.saturating_sub(t.elapsed());
                if !left.is_zero() {
                    again = Some(again.map_or(left, |a| a.min(left)));
                    continue;
                }
                dev.settling.retain(|(h, _)| *h != conn.handle());
            }
        }
        let used: Vec<crtc::Handle> = dev.screens.keys().copied().collect();
        let drm = gpu_drm(&dev.gpu);
        let Some(crtc) = free_crtc(drm, &conn, &used) else {
            eprintln!("yggdrasil-compositor: {name}: no free CRTC for it");
            continue;
        };
        let modes = conn.modes().to_vec();
        let preferred = modes.iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED)).copied().unwrap_or(modes[0]);
        let output = match back {
            // back: the same output (its windows, panels and wl_output), at the mode it had where it still can
            Some(o) => {
                for m in &modes {
                    if !o.modes().contains(&Mode::from(*m)) {
                        o.add_mode(Mode::from(*m));
                    }
                }
                o
            }
            None => {
                let unknown = || "Unknown".to_string();
                let (make, model) = monitor.as_ref().map_or_else(|| (unknown(), unknown()), |m| (m.make.clone(), m.model.clone()));
                let (w, h) = conn.size().unwrap_or((0, 0));
                let o = Output::new(
                    name.clone(),
                    // no serial number: programs would get one more way to tell this machine apart
                    PhysicalProperties {
                        size: (w as i32, h as i32).into(),
                        subpixel: Subpixel::Unknown,
                        make,
                        model,
                        serial_number: String::new(),
                    },
                );
                for m in &modes {
                    o.add_mode(Mode::from(*m));
                }
                o.set_preferred(Mode::from(preferred));
                // a panel mounted turned in its case (a handheld's, a tablet's) starts upright: its turn until monitors.lua
                // gives one (outputs.rs keeps a screen's turn while nothing sets another; the tablet watcher's still wins)
                if is_internal(&conn) {
                    if let Some((word, t)) = panel_orientation(drm, conn.handle()).filter(|(_, t)| *t != Transform::Normal) {
                        eprintln!(
                            "yggdrasil-compositor: {name}: its panel sits turned ('panel orientation' {word}): turned {} unless monitors.lua turns it",
                            crate::outputs::transform_number(t)
                        );
                        o.change_current_state(None, Some(t), None, None);
                        o.user_data().insert_if_missing(|| crate::outputs::Mounted(t));
                    }
                }
                o
            }
        };
        if let Some(m) = monitor {
            output.user_data().insert_if_missing(|| m);
        }
        let offered: Vec<Mode> = modes.iter().map(|m| Mode::from(*m)).collect();
        let had = output.current_mode().and_then(|m| crate::outputs::closest_mode(&offered, m));
        // a new screen starts in the mode Settings' file gives it, so it is not set twice (its own preferred first, then
        // the file's as soon as the rules are read)
        let ruled = || {
            let rules =
                std::fs::read_to_string(crate::outputs::monitors_path()).map(|t| crate::outputs::parse_rules(&t)).unwrap_or_default();
            let want = crate::outputs::want_from_rules(&rules, &name, Mode::from(preferred), &offered, 1.0);
            want.enabled.then(|| crate::outputs::closest_mode(&offered, want.mode)).flatten()
        };
        let start = had.or_else(ruled).and_then(|m| modes.iter().find(|x| Mode::from(**x) == m).copied()).unwrap_or(preferred);
        // (one that is back and finds none like its own stays at it until its first frame, which puts it at this one with its
        // panels and windows: `follow_mode`, `App::mode_kept`)
        if output.current_mode() != Some(Mode::from(start)) && (had.is_some() || !is_back) {
            // the mode only: a screen keeps its turn (outputs.rs)
            output.change_current_state(Some(Mode::from(start)), None, None, None);
        }
        let planes = drm.planes(&crtc).ok();
        let render_formats = match &dev.gpu {
            Gpu::Gles { renderer, .. } => Some(renderer.dmabuf_formats()),
            Gpu::Pixman { .. } => None,
        };
        // the CRTC's own colour matrix, for Night Light and the colour filter (not in software drawing)
        let ctm = property(drm, crtc, "CTM").map(|(p, _)| p.handle()).filter(|_| render_formats.is_some() && ctm_allowed());
        let mut made = set_up(&mut dev.gpu, crtc, start, conn.handle(), &output, planes.clone());
        // a fast mode the GPU refuses at this first modeset (two fast monitors can need more than it has together): the
        // screen's own mode on the CRTC, so it still gets a picture. The output keeps asking the refused one until its first
        // frame, which puts the screen back at the CRTC's mode through the App (follow_mode, App::mode_kept: programs,
        // Settings and the layout told) without asking the GPU for it again; add_output's rules would ask it again otherwise
        let mut mode = Mode::from(start);
        let mut refused = None;
        if let (Err(e), true) = (&made, start != preferred) {
            eprintln!(
                "yggdrasil-compositor: {name}: {}x{} at {} Hz did not set ({e}): its own mode instead",
                mode.size.w,
                mode.size.h,
                mode.refresh as f64 / 1000.0
            );
            refused = Some(mode);
            mode = Mode::from(preferred);
            made = set_up(&mut dev.gpu, crtc, preferred, conn.handle(), &output, planes);
        }
        match made {
            Ok(drm) => {
                let vrr = match &drm {
                    Out::Gles(o) => o.with_compositor(|c| c.vrr_supported(conn.handle()).ok()),
                    Out::Pixman(o) => o.with_compositor(|c| c.vrr_supported(conn.handle()).ok()),
                };
                let vrr_capable = matches!(vrr, Some(VrrSupport::Supported));
                let (legacy, plane) = match &drm {
                    Out::Gles(o) => o.with_compositor(|c| (c.surface().is_legacy(), c.plane())),
                    Out::Pixman(o) => o.with_compositor(|c| (c.surface().is_legacy(), c.plane())),
                };
                let gpu = gpu_drm(&dev.gpu);
                let repeats = (vrr_capable && !legacy).then(|| property(gpu, plane, "FB_ID")).flatten().map(|(p, _)| (plane, p.handle()));
                let lowest_hz = edid_on(gpu, conn.handle()).and_then(|e| lowest_rate(&e));
                if vrr_capable {
                    output.user_data().insert_if_missing(|| crate::outputs::VariesRate);
                }
                let render_node = dev.node.node_with_type(NodeType::Render).and_then(|n| n.ok()).unwrap_or(dev.node);
                let feedback = match (&drm, &render_formats) {
                    (Out::Gles(o), Some(f)) => screen_feedback(o, render_node, f),
                    _ => None,
                };
                match vrr {
                    Some(VrrSupport::Supported) => eprintln!(
                        "yggdrasil-compositor: {name} can use variable refresh ({}; kept at {:.1} Hz while a game stands still)",
                        lowest_hz.map_or("its EDID gives no lowest rate".into(), |hz| format!("from {hz} Hz")),
                        1.0 / kept_period(lowest_hz, mode.refresh).as_secs_f64()
                    ),
                    Some(VrrSupport::RequiresModeset) => {
                        eprintln!(
                            "yggdrasil-compositor: {name}: variable refresh needs a modeset here: not used (the screen would go dark)"
                        )
                    }
                    _ => {}
                }
                eprintln!(
                    "yggdrasil-compositor: {name} ({}x{} at {} Hz) on CRTC {crtc:?}",
                    mode.size.w,
                    mode.size.h,
                    mode.refresh as f64 / 1000.0
                );
                eprintln!("yggdrasil-compositor: {name}: {}", colour_way(ctm.is_some(), render_formats.is_some()));
                dev.screens.insert(
                    crtc,
                    Screen {
                        output: output.clone(),
                        connector: conn.handle(),
                        internal: is_internal(&conn),
                        off: false,
                        drm,
                        modes,
                        mode,
                        refused,
                        queued: false,
                        queued_at: None,
                        sent: Duration::ZERO,
                        owed: Default::default(),
                        stuck_told: None,
                        rest: None,
                        frame_errors: Repeats::default(),
                        flip_errors: Repeats::default(),
                        ladder: Default::default(),
                        dirty: true,
                        commit_dirty: false,
                        hold: None,
                        callbacks_due: false,
                        empty_feedback: vec![],
                        empty_fifo: vec![],
                        last_flip: None,
                        last_flip_mono: None,
                        last_game_flip: None,
                        queued_game: 0,
                        gamma: None,
                        ctm,
                        matrix: None,
                        filter: Default::default(),
                        copied: None,
                        vrr_capable,
                        feedback,
                        direct: None,
                        held: None,
                        held_told: 0,
                        pacer: Pacer::default(),
                        late: Default::default(),
                        repeats,
                        lowest_hz,
                        repeated: false,
                        tearing: false,
                        tear_hold: None,
                        tear_told: 0,
                        async_refused: None,
                        spell: None,
                    },
                );
                added.push(output);
            }
            Err(e) => eprintln!("yggdrasil-compositor: {name}: {e}"),
        }
    }
    (added, gone, again)
}

/// A screen's DrmCompositor on its CRTC at `mode` (Smithay's test commits find whether the GPU takes it).
fn set_up(
    gpu: &mut Gpu,
    crtc: crtc::Handle,
    mode: smithay::reexports::drm::control::Mode,
    conn: connector::Handle,
    output: &Output,
    planes: Option<smithay::backend::drm::Planes>,
) -> Result<Out, String> {
    match gpu {
        Gpu::Gles { renderer, manager } => manager
            .lock()
            .initialize_output::<_, Elem>(crtc, mode, &[conn], output, planes, &mut **renderer, &DrmOutputRenderElements::default())
            .map(Out::Gles)
            .map_err(|e| e.to_string()),
        Gpu::Pixman { renderer, manager } => manager
            .lock()
            .initialize_output::<_, PixElem>(crtc, mode, &[conn], output, planes, &mut **renderer, &DrmOutputRenderElements::default())
            .map(Out::Pixman)
            .map_err(|e| e.to_string()),
    }
}

/// A GPU's connectors changed (a screen plugged in or out, the lid): its screens are set up or given up to match (`scan`), and
/// what that comes to for the session is outputs.rs' (`connectors_changed`): a screen whose link went is kept and, back, gets a
/// CRTC again with nothing else rebuilt; one the lid takes off goes at once.
fn device_changed(udev: &Rc<RefCell<Udev>>, app: &mut App, node: DrmNode) {
    let off = lid_plan(udev, app);
    let (came, gone, again) = scan(udev, node, &off, &app.leaving_outputs(), true);
    app.connectors_changed(with_scale(came), &gone, &off);
    // (also after waking and after another terminal: the screens were reset, and those unplugged are gone)
    note_stuck(&mut udev.borrow_mut(), Instant::now(), false);
    // a screen settling: looked at again when it has (one timer at a time)
    let pending = udev.borrow().devices.get(&node).is_none_or(|d| d.rescan_pending);
    if let (Some(d), false) = (again, pending) {
        if let Some(dev) = udev.borrow_mut().devices.get_mut(&node) {
            dev.rescan_pending = true;
        }
        let u = udev.clone();
        let _ = app.loop_handle.insert_source(Timer::from_duration(d), move |_, _, app| {
            if let Some(dev) = u.borrow_mut().devices.get_mut(&node) {
                dev.rescan_pending = false;
            }
            device_changed(&u, app, node);
            TimeoutAction::Drop
        });
    }
    app.wake();
}

/// The internal screens the lid keeps off their CRTC now (laptop.rs): with the lid closed, while another screen of any GPU is
/// connected and on (as Settings has it, or would have it when it is not set up yet).
fn lid_plan(udev: &Rc<RefCell<Udev>>, app: &App) -> Vec<String> {
    let b = udev.borrow();
    if !b.switches.lid_closed() {
        return vec![];
    }
    let screens: Vec<(String, bool)> =
        b.devices.values().flat_map(connected).map(|c| connector_name(&c)).map(|name| (name.clone(), app.on_once_set_up(&name))).collect();
    crate::laptop::lid_takes_off(true, &screens)
}

/// Screens that `scan` found, each with its `default_scale_of`.
fn with_scale(outputs: Vec<Output>) -> Vec<(Output, f64)> {
    outputs.into_iter().map(|o| (o.clone(), default_scale_of(&o))).collect()
}

/// The scale a screen gets when Settings' monitors.lua gives it none: from its size and its own mode (laptop.rs).
fn default_scale_of(o: &Output) -> f64 {
    let size = o.physical_properties().size;
    let mode = o.preferred_mode().or_else(|| o.current_mode()).map(|m| (m.size.w, m.size.h)).unwrap_or((0, 0));
    crate::laptop::default_scale((size.w, size.h), mode)
}

/// The lid was closed or opened (libinput's lid switch, or `ctl lid`): the laptop's screen leaves or comes back, or (closed
/// with no other screen) goes dark.
fn lid(udev: &Rc<RefCell<Udev>>, app: &mut App, closed: bool) {
    let was = udev.borrow().switches.lid_closed;
    udev.borrow_mut().switches.lid_closed = Some(closed);
    if was == Some(closed) {
        return;
    }
    eprintln!("yggdrasil-compositor: the lid is {}", if closed { "closed" } else { "open" });
    if !closed {
        // opening it is the person back: the screens come on (yggdrasil-idle) as at the first input
        app.idle_state.notify_activity(&app.seat);
    }
    let nodes: Vec<DrmNode> = udev.borrow().devices.keys().copied().collect();
    for n in nodes {
        device_changed(udev, app, n);
    }
    mark_all_dirty(udev);
    app.wake();
}

/// Every screen is to be drawn again (all of it when `whole`).
fn mark_all_dirty(udev: &Rc<RefCell<Udev>>) {
    for d in udev.borrow_mut().devices.values_mut() {
        for s in d.screens.values_mut() {
            s.dirty = true;
        }
    }
}

/// Reset a device and each of its screens' state (as after a switch back): its connectors are learnt again, every CRTC is set
/// as the DrmCompositor wants it at its next frame, which is drawn whole.
fn reset_device(dev: &mut Device) -> bool {
    let r = match &mut dev.gpu {
        Gpu::Gles { manager, .. } => manager.device_mut().reset_state(),
        Gpu::Pixman { manager, .. } => manager.device_mut().reset_state(),
    };
    if let Err(e) = r {
        eprintln!("yggdrasil-compositor: the GPU could not be reset: {e}");
        return false;
    }
    reset_screens(dev);
    true
}

/// Each screen's DrmCompositor reads the CRTC's state again and its next frame is whole (after a resume or a reset).
fn reset_screens(dev: &mut Device) {
    for s in dev.screens.values_mut() {
        reset_screen(s);
    }
}

/// One screen's DrmCompositor reads its CRTC's state again, and its next frame is sent with every plane, also when nothing
/// changed (no modeset).
fn read_state(s: &Screen) {
    let r = match &s.drm {
        Out::Gles(o) => o.with_compositor(|c| c.reset_state()),
        Out::Pixman(o) => o.with_compositor(|c| c.reset_state()),
    };
    if let Err(e) = r {
        eprintln!("yggdrasil-compositor: {}: its state was not read again: {e}", s.output.name());
    }
}

/// One screen's DrmCompositor starts anew: its state is read again and its next frame is whole (no modeset).
fn reset_screen(s: &mut Screen) {
    read_state(s);
    match &s.drm {
        Out::Gles(o) => o.reset_buffers(),
        Out::Pixman(o) => o.reset_buffers(),
    }
    give_up(s);
    s.dirty = true;
    s.off = false;
    s.last_flip = None;
    s.hold = None;
    s.rest = None;
}

/// A try to draw a screen, or to switch it off (`dark`), has failed: when it waited long for the driver, the screen is left
/// alone for a while (`Rest`), so that the others can be used meanwhile. `set_up`: it was set up anew since, which went well.
fn rest_screen(app: &App, s: &mut Screen, before: Option<crate::ladder::Rest>, began: Instant, dark: bool, set_up: bool) {
    let now = Instant::now();
    s.rest = crate::ladder::Rest::after(before, began, now, dark, set_up);
    if let Some(r) = s.rest.filter(|r| r.holds(now, dark)) {
        eprintln!(
            "yggdrasil-compositor: {}: the driver let that try wait for {:.1} s; the next one is in {:.0} s, or when the screen is switched {}",
            s.output.name(),
            now.saturating_duration_since(began).as_secs_f64(),
            r.until.saturating_duration_since(now).as_secs_f64(),
            if dark { "on" } else { "off" }
        );
        // its programs go on as on a dark screen: it times no surface, and what they are owed is the slow pass's
        app.update_primary_scanout(&s.output, &RenderElementStates::default());
        s.callbacks_due = false;
        s.empty_feedback.clear();
        s.empty_fifo.clear();
    }
}

/// The frame on its way is waited for no longer: the screen is set up again. Smithay keeps a frame until its flip comes, and
/// hands over no other before that, also after a reset: with a flip the driver lost the screen stayed dead for good (YGG-789).
/// What the frame carried is dropped with it: nobody is told that it was shown. Smithay takes it for the one on the screen from
/// then on, so the next one must be drawn whole. False: no frame was on its way.
fn give_up(s: &mut Screen) -> bool {
    let waits = std::mem::take(&mut s.repeated)
        || match &s.drm {
            Out::Gles(o) => o.with_pending_frame(|f| f.is_some()),
            Out::Pixman(o) => o.with_pending_frame(|f| f.is_some()),
        };
    if waits {
        s.owed.give_up();
        // (nothing is queued behind it: a screen that waits is not drawn)
        let _ = match &s.drm {
            Out::Gles(o) => o.frame_submitted().map_err(flip_error),
            Out::Pixman(o) => o.frame_submitted().map_err(flip_error),
        };
        if let (Some(at), Some(_)) = (s.queued_at, s.stuck_told) {
            eprintln!(
                "yggdrasil-compositor: {}: the frame that never came back is given up after {:.1} s; the screen is set up again",
                s.output.name(),
                at.elapsed().as_secs_f64()
            );
        }
    }
    s.queued = false;
    s.queued_at = None;
    s.stuck_told = None;
    waits
}

/// The GPU did not take a frame: the screen shows an older one, but Smithay counts what this one changed as shown and would
/// find nothing to draw in the next pass, which the session lock would take for its answer. So the screen is to be drawn again
/// whether anything changes or not, and whole: only that frame says what is on it.
fn not_taken(s: &mut Screen) {
    match &s.drm {
        Out::Gles(o) => o.with_compositor(|c| c.reset_buffer_ages()),
        Out::Pixman(o) => o.with_compositor(|c| c.reset_buffer_ages()),
    }
    s.dirty = true;
}

/// One screen set up anew: its CRTC cleared, and its next frame sets the mode again and is drawn whole (the way a screen
/// switched off and on again goes). The screen goes dark for a moment. False: its CRTC was not cleared.
fn modeset_screen(s: &mut Screen) -> bool {
    let r = match &s.drm {
        Out::Gles(o) => o.with_compositor(|c| c.clear()),
        Out::Pixman(o) => o.with_compositor(|c| c.clear()),
    };
    if let Err(e) = &r {
        eprintln!("yggdrasil-compositor: {}: its CRTC was not cleared ({e}); its mode is set again all the same", s.output.name());
    }
    reset_screen(s);
    r.is_ok()
}

/// The system woke from a suspend (or `ctl resumed`): every screen's state is read again and drawn whole, the input devices are
/// set up again, and the connectors are looked at again (a screen unplugged while it slept, or plugged in).
fn resumed(udev: &Rc<RefCell<Udev>>, app: &mut App) {
    {
        let mut b = udev.borrow_mut();
        for d in b.devices.values_mut() {
            reset_screens(d);
        }
        // the input devices are set up again after the loop's pass
        b.input_seen = None;
    }
    let nodes: Vec<DrmNode> = udev.borrow().devices.keys().copied().collect();
    for n in nodes {
        device_changed(udev, app, n);
    }
    app.wake();
}

/// An input device appeared: its name (input.rs's `device_name`) and kind, set up as input.conf says. Every pointer is set up
/// again, as a touchpad that comes after its companion "-mouse" device makes that one a TrackPoint's buttons.
fn input_added(udev: &Rc<RefCell<Udev>>, app: &mut App, device: smithay::reexports::input::Device) {
    let mut b = udev.borrow_mut();
    let taken: Vec<String> = b.inputs.iter().map(|(_, i)| i.name.clone()).collect();
    let name = crate::input::device_name(&device.name(), &taken);
    b.inputs.push((device.clone(), DeviceInfo { raw: device.name().to_string(), name, kind: InputKind::Other }));
    let caps = |d: &smithay::reexports::input::Device| crate::input::Caps {
        pointer: d.has_capability(DeviceCapability::Pointer),
        keyboard: d.has_capability(DeviceCapability::Keyboard),
        touch: d.has_capability(DeviceCapability::Touch),
        tablet_tool: d.has_capability(DeviceCapability::TabletTool),
        switch: d.has_capability(DeviceCapability::Switch),
        tap_fingers: d.config_tap_finger_count(),
    };
    let touchpads: Vec<String> =
        b.inputs.iter().filter(|(d, _)| caps(d).pointer && caps(d).tap_fingers > 0).map(|(_, i)| i.name.clone()).collect();
    for (d, info) in b.inputs.iter_mut() {
        let kind = crate::input::kind_of(&info.name, caps(d), &touchpads);
        if kind != info.kind || d == &device {
            info.kind = kind;
            set_up_input(d, info, &app.input);
        }
    }
    // the lid and tablet-mode switches are known from the start (open and off until libinput's toggle says otherwise)
    if device.has_capability(DeviceCapability::Switch) {
        use smithay::reexports::input::event::switch::Switch;
        let has = |s| device.switch_has_switch(s) == Ok(true);
        b.switches.device_added(has(Switch::Lid), has(Switch::TabletMode));
    }
    // a keyboard just plugged in shows the locks as they are
    tell_lights(&mut device.clone(), app.leds);
    let info = b.inputs.last().map(|(_, i)| i.clone());
    app.input_devices = b.inputs.iter().map(|(_, i)| i.clone()).collect();
    if let Some(i) = info {
        eprintln!("yggdrasil-compositor: input {} ({})", i.name, i.kind.word());
        // a touchscreen: programs are told the seat has touch from the start
        if i.kind == InputKind::Touch && app.seat.get_touch().is_none() {
            app.seat.add_touch();
        }
    }
}

/// A keyboard's lights for the locks (a device that is no keyboard is left alone).
fn tell_lights(d: &mut smithay::reexports::input::Device, leds: smithay::input::keyboard::LedState) {
    if d.has_capability(DeviceCapability::Keyboard) {
        d.led_update(crate::input::lights(leds));
    }
}

/// The hardware backend's own commands (the rest are control.rs's).
fn command(udev: &Rc<RefCell<Udev>>, words: &[&str], app: &mut App) -> Option<Result<Vec<String>, String>> {
    Some(match words {
        ["switches"] => Ok(udev.borrow().switches.describe()),
        // what the lid switch would say, for trying it with the lid open (the screen goes or comes as it would)
        ["lid", "open"] => {
            lid(udev, app, false);
            Ok(vec![])
        }
        ["lid", "closed"] => {
            lid(udev, app, true);
            Ok(vec![])
        }
        ["tablet-mode", v @ ("on" | "off")] => {
            udev.borrow_mut().switches.tablet_mode = Some(*v == "on");
            Ok(vec![])
        }
        // as after waking from a suspend
        ["resumed"] => {
            resumed(udev, app);
            Ok(vec![])
        }
        // every input device: its name, kind and the settings in force for it
        ["input"] => Ok(app.input_devices.iter().map(|d| crate::input::describe_device(d, &app.input)).collect()),
        _ => return None,
    })
}

/// A GPU went: its screens go with it, at once.
fn device_removed(udev: &Rc<RefCell<Udev>>, app: &mut App, node: DrmNode) {
    let Some(dev) = udev.borrow_mut().devices.remove(&node) else { return };
    note_stuck(&mut udev.borrow_mut(), Instant::now(), false);
    app.loop_handle.remove(dev.token);
    let gone: Vec<Output> = dev.screens.values().map(|s| s.output.clone()).collect();
    app.connectors_changed(vec![], &gone, &gone.iter().map(Output::name).collect::<Vec<_>>());
    app.wake();
}

/// The monitor on a connector, from its EDID; None when it cannot be read.
fn monitor_on(drm: &DrmDevice, conn: connector::Handle) -> Option<Monitor> {
    parse_edid(&edid_on(drm, conn)?)
}

fn edid_on(drm: &DrmDevice, conn: connector::Handle) -> Option<Vec<u8>> {
    let blob = property(drm, conn, "EDID").map(|(_, v)| v).filter(|v| *v != 0)?;
    drm.get_property_blob(blob).ok()
}

/// The lowest refresh rate an EDID gives, in hertz: its range descriptor (tag 0xFD, among the four from byte 54), whose bytes 5 and 6
/// are the lowest and the highest vertical rate, each 255 more when byte 4 says so (bits 0 and 1). None without one, or with a
/// range that is none.
fn lowest_rate(e: &[u8]) -> Option<u32> {
    parse_edid(e)?;
    let d = (0..4).map(|i| &e[54 + i * 18..72 + i * 18]).find(|d| d[..3] == [0, 0, 0] && d[3] == 0xfd)?;
    let more = |said: bool| if said { 255 } else { 0 };
    let (low, high) = (u32::from(d[5]) + more(d[4] & 3 == 3), u32::from(d[6]) + more(d[4] & 2 != 0));
    (low > 0 && low < high).then_some(low)
}

/// The monitor of an EDID block: bytes 8-9 are the manufacturer (three letters of 5 bits), 10-11 the product code, 12-15 the
/// serial number; the four 18-byte descriptors from byte 54 may have the monitor's name (tag 0xFC, else the product code stands
/// for it) and its serial number in words (0xFF).
fn parse_edid(e: &[u8]) -> Option<Monitor> {
    if e.len() < 128 || e[..8] != [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0] {
        return None;
    }
    let m = u16::from_be_bytes([e[8], e[9]]);
    let letter = |v: u16| char::from(b'A' + ((v & 0x1f) as u8).saturating_sub(1));
    let make: String = [letter(m >> 10), letter(m >> 5), letter(m)].iter().collect();
    let words = |tag: u8| {
        let said = (0..4).find_map(|i| {
            let d = &e[54 + i * 18..54 + (i + 1) * 18];
            (d[0] == 0 && d[1] == 0 && d[3] == tag)
                .then(|| String::from_utf8_lossy(&d[5..]).split('\n').next().unwrap_or("").trim().to_string())
        });
        said.unwrap_or_default()
    };
    let model = Some(words(0xfc)).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("0x{:04X}", u16::from_le_bytes([e[10], e[11]])));
    Some(Monitor { make, model, serial: (u32::from_le_bytes([e[12], e[13], e[14], e[15]]), words(0xff)) })
}

/// A mouse, touchpad or TrackPoint: input.conf's settings for it (input.rs) as libinput's own; what is not set goes back to
/// libinput's default for the device. (A device without a setting refuses it.)
fn set_up_input(device: &mut smithay::reexports::input::Device, info: &DeviceInfo, conf: &yggdrasil_wm::input::InputConf) {
    use smithay::reexports::input::{ClickMethod, ScrollMethod};
    use yggdrasil_wm::input::{ClickMethod as Click, ScrollMethod as Scroll};
    if !info.kind.points() {
        return;
    }
    let p = crate::input::settings(conf, &info.name, info.kind);
    let m = crate::input::mouse_of(&p);
    let _ = device.config_accel_set_speed(m.speed.clamp(-1.0, 1.0));
    let profile = match m.accel {
        Some(yggdrasil_wm::input::Accel::Flat) => Some(AccelProfile::Flat),
        Some(yggdrasil_wm::input::Accel::Adaptive) => Some(AccelProfile::Adaptive),
        None => device.config_accel_default_profile(),
    };
    if let Some(a) = profile {
        let _ = device.config_accel_set_profile(a);
    }
    let _ = device.config_scroll_set_natural_scroll_enabled(m.natural);
    let _ = device.config_left_handed_set(m.left_handed);
    if device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(p.tap_to_click.unwrap_or_else(|| device.config_tap_default_enabled()));
        let _ = device.config_tap_set_drag_enabled(p.tap_and_drag.unwrap_or_else(|| device.config_tap_default_drag_enabled()));
        let _ = device.config_tap_set_drag_lock_enabled(
            p.drag_lock
                .map(|on| {
                    if on {
                        smithay::reexports::input::DragLockState::EnabledTimeout
                    } else {
                        smithay::reexports::input::DragLockState::Disabled
                    }
                })
                .unwrap_or_else(|| device.config_tap_default_drag_lock_enabled()),
        );
    }
    if device.config_dwt_is_available() {
        let _ = device.config_dwt_set_enabled(p.disable_while_typing.unwrap_or_else(|| device.config_dwt_default_enabled()));
    }
    let click = match p.click_method {
        Some(Click::ButtonAreas) => Some(ClickMethod::ButtonAreas),
        Some(Click::Clickfinger) => Some(ClickMethod::Clickfinger),
        None => device.config_click_default_method(),
    };
    if let Some(c) = click.filter(|c| device.config_click_methods().contains(c)) {
        let _ = device.config_click_set_method(c);
    }
    if device.config_middle_emulation_is_available() {
        let on = p.middle_button_emulation.unwrap_or_else(|| device.config_middle_emulation_default_enabled());
        let _ = device.config_middle_emulation_set_enabled(on);
    }
    let scroll = match p.scroll_method {
        Some(Scroll::TwoFinger) => Some(ScrollMethod::TwoFinger),
        Some(Scroll::Edge) => Some(ScrollMethod::Edge),
        Some(Scroll::OnButtonDown) => Some(ScrollMethod::OnButtonDown),
        Some(Scroll::NoScroll) => Some(ScrollMethod::NoScroll),
        None => device.config_scroll_default_method(),
    };
    if let Some(sm) = scroll.filter(|sm| *sm == ScrollMethod::NoScroll || device.config_scroll_methods().contains(sm)) {
        let _ = device.config_scroll_set_method(sm);
    }
    let button = p.scroll_button.unwrap_or_else(|| device.config_scroll_default_button());
    let _ = device.config_scroll_set_button(button);
}

/// A screen that no frame gets to: left alone after a slow failure, or failing at every refresh.
fn gets_none(b: &Udev) -> bool {
    b.devices.values().any(|d| d.screens.values().any(|s| s.rest.is_some() || s.ladder.since().is_some()))
}

/// Draw the screens that changed, once this pass of the loop is done (the wake-ups of one pass are one draw).
fn schedule(udev: &Rc<RefCell<Udev>>, handle: &LoopHandle<'static, App>) {
    let mut b = udev.borrow_mut();
    if b.idle_pending {
        return;
    }
    b.idle_pending = true;
    let u = udev.clone();
    handle.insert_idle(move |app| {
        u.borrow_mut().idle_pending = false;
        draw_all(&u, app);
    });
}

/// Draw every screen that changed and is not waiting for its page flip, nor held after a pass that drew nothing
/// (`pacing::held`). A screen whose hold ended first sends the frame callbacks it owes.
fn draw_all(udev: &Rc<RefCell<Udev>>, app: &mut App) {
    app.clock.begin_pass();
    if !udev.borrow().session.is_active() {
        // another terminal shows: nothing is drawn on the screens, but copies are still made (grim from another session)
        serve_copies(udev, app);
        return;
    }
    let now = Instant::now();
    let due: Vec<(Output, Vec<OutputPresentationFeedback>, crate::state::ShownFifo, Instant)> = {
        let mut b = udev.borrow_mut();
        b.devices
            .values_mut()
            .flat_map(|d| d.screens.values_mut())
            .filter(|s| s.callbacks_due && s.hold.is_none_or(|h| h.until <= now))
            .map(|s| {
                let at = s.hold.map_or(now, |h| h.until);
                (s.callbacks_due, s.hold) = (false, None);
                (s.output.clone(), std::mem::take(&mut s.empty_feedback), std::mem::take(&mut s.empty_fifo), at)
            })
            .collect()
    };
    if !due.is_empty() {
        let t = app.mono_now();
        for (o, feedback, fifo, at) in due {
            // the vblank the pass that drew nothing would have gone out at: its feedback is answered with that time, and the
            // fifo updates it showed are latched
            let at = t.saturating_sub(now.saturating_duration_since(at));
            crate::timing::present_held(&o, feedback, at, FeedbackKind::Vsync);
            app.latch(fifo);
            app.send_frames_on(&o, t);
        }
    }
    let todo: Vec<(DrmNode, crtc::Handle)> = {
        let b = udev.borrow();
        let lid_closed = b.switches.lid_closed();
        b.devices
            .iter()
            .flat_map(|(n, d)| d.screens.iter().map(move |(c, s)| (*n, *c, s)))
            .filter(|(_, _, s)| {
                // the full screen window committed since the screen was last drawn
                let game = app.game_commits(&s.output).count != s.pacer.game_drawn;
                // one whose flip does not come is not drawn, but it can be switched off
                let dark = dark(app, &s.output, lid_closed && s.internal);
                let rests = s.rest.is_some_and(|r| r.holds(now, dark)) && !app.power.comes_back(&s.output.name());
                let free = (!s.queued || s.stuck_told.is_some() && dark) && !rests;
                s.dirty && free && crate::pacing::held(s.hold, now, s.commit_dirty, game).is_none()
            })
            .map(|(n, c, _)| (n, c))
            .collect()
    };
    // a screen whose frame waits for its game (`vrr_flip`, `pacing::Late`) is not drawn: nothing follows a frame for it
    let mut drew = false;
    let mut waits: Option<Instant> = None;
    for (n, c) in todo {
        // the timed commits due by the time this screen's frame goes out are released first, so it has them (with the
        // backend let go: each runs its commit)
        let output = udev.borrow().devices.get(&n).and_then(|d| d.screens.get(&c)).map(|s| s.output.clone());
        if let Some(o) = output {
            let target = crate::timing::frame_target(crate::timing::vblanks(&o), crate::timing::period(&o), app.mono_now());
            app.release_timers(&o, target);
        }
        match draw(udev, app, n, c) {
            Some(at) => waits = Some(waits.map_or(at, |w| w.min(at))),
            None => drew = true,
        }
    }
    // the screens that queued a frame: their fifo updates are latched
    let latched = std::mem::take(&mut udev.borrow_mut().latched);
    for o in &latched {
        app.latched(o);
    }
    {
        // a stuck screen that was switched off is stuck no longer; one at rest stands still, and one that goes on failing
        let mut b = udev.borrow_mut();
        let rests = b.devices.values().any(|d| d.screens.values().any(|s| s.rest.is_some()));
        if !b.stuck.is_empty() || gets_none(&b) {
            note_stuck(&mut b, Instant::now(), false);
        }
        if rests {
            // the programs on it get their frame callbacks from the fallback, as on a dark one
            app.arm_frame_fallback();
        }
    }
    let vblank = draw_virtuals(udev, app, &mut drew);
    serve_copies(udev, app);
    look_at_corners(udev, app);
    draw_timer(udev, app, |b| &mut b.virtual_timer, vblank);
    if drew {
        after_frame(app);
    }
    draw_timer(udev, app, |b| &mut b.wait_timer, waits);
    repeat_frames(udev, app);
    // the earliest hold still ahead of a screen that is to be drawn or owes its callbacks (one that ended let its screen be
    // drawn in this pass, or waits for its game: `wait_timer` has that one)
    let held = {
        let b = udev.borrow();
        b.devices
            .values()
            .flat_map(|d| d.screens.values())
            .filter(|s| s.dirty || s.callbacks_due)
            .flat_map(|s| [s.hold.map(|h| h.until), s.rest.map(|r| r.until)])
            .flatten()
            .filter(|until| *until > now)
            .min()
    };
    draw_timer(udev, app, |b| &mut b.hold_timer, held);
    watch_flips(udev, app);
}

/// The frames that are due are sent again (`repeat_at`), and the timer set for the next. It is not moved with every flip of a game
/// that runs: it looks again when it fires.
fn repeat_frames(udev: &Rc<RefCell<Udev>>, app: &App) {
    let (now, sent) = (Instant::now(), app.mono_now());
    let mut next: Option<Instant> = None;
    {
        let mut b = udev.borrow_mut();
        for dev in b.devices.values_mut() {
            for s in dev.screens.values_mut() {
                let Some(mut at) = screen_repeats_at(app, s, now) else { continue };
                // (one that owes its callbacks still pays them first, in the pass this timer makes at once)
                if at <= now && !s.callbacks_due {
                    if let Some(Err(e)) = s.repeats.map(|r| repeat_frame(gpu_drm(&dev.gpu), r)) {
                        // the seat was taken away before its pause reached us: nothing wrong with the screen, which is drawn when it
                        // comes back
                        if e.kind() == std::io::ErrorKind::PermissionDenied {
                            continue;
                        }
                        // told once: not tried again on this screen
                        eprintln!(
                            "yggdrasil-compositor: {}: its frame cannot be sent again while a game stands still: {e}",
                            s.output.name()
                        );
                        s.repeats = None;
                        continue;
                    }
                    (s.queued, s.queued_at, s.sent, s.repeated) = (true, Some(now), sent, true);
                    at = now + kept_period(s.lowest_hz, s.mode.refresh);
                }
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        if let (Some((set, _)), Some(at)) = (b.repeat_timer, next) {
            next = Some(at.min(set).max(now));
        }
    }
    draw_timer(udev, app, |b| &mut b.repeat_timer, next);
}

/// Where one of draw_all's timers is kept in the backend.
type TimerSlot = fn(&mut Udev) -> &mut Option<(Instant, RegistrationToken)>;

/// One of the timers that run draw_all: the one for screens whose frames wait for their game (`wait_timer`), the one for frames sent
/// again (`repeat_timer`) or the one for screens held after a pass that drew nothing (`hold_timer`). Set for the earliest of them
/// (`at`), moved when that changes, and taken away when none waits: nothing is armed while nothing waits.
fn draw_timer(udev: &Rc<RefCell<Udev>>, app: &App, slot: TimerSlot, at: Option<Instant>) {
    let mut b = udev.borrow_mut();
    let kept = slot(&mut b);
    if kept.map(|(t, _)| t) == at {
        return;
    }
    if let Some((_, token)) = kept.take() {
        app.loop_handle.remove(token);
    }
    let Some(at) = at else { return };
    let u = udev.clone();
    let armed = app.loop_handle.insert_source(Timer::from_deadline(at), move |_, _, app| {
        *slot(&mut u.borrow_mut()) = None;
        draw_all(&u, app);
        TimeoutAction::Drop
    });
    *slot(&mut b) = armed.ok().map(|token| (at, token));
}

/// A queued frame's page flip should come within a refresh or two. When it has not after this, the GPU or its driver is stuck
/// (the 2026-12-07 freeze: a failed atomic commit and a flip timeout the kernel logged and this compositor did not).
const FLIP_STUCK_AFTER: Duration = crate::ladder::STUCK_AFTER;
/// A flip that stays is told again this often, not more.
const FLIP_STUCK_AGAIN: Duration = Duration::from_secs(10);
/// How long a flip that may be one of a frame given up is kept aside for the waiting frame's own to come (`Owed`).
const FLIP_ASIDE: Duration = Duration::from_millis(500);
/// How often the watchdog looks while a flip is on its way, a screen rests (`Rest`) or its frames fail.
const FLIP_WATCH_EVERY: Duration = Duration::from_secs(1);

/// How long a flip queued at `queued` has been overdue at `now`, when that is to be told: it has waited FLIP_STUCK_AFTER, and
/// it was not told within FLIP_STUCK_AGAIN (`told`: when it was last). None: nothing to say yet, or not again yet.
fn flip_overdue(queued: Instant, told: Option<Instant>, now: Instant) -> Option<Duration> {
    let waited = now.saturating_duration_since(queued);
    if waited < FLIP_STUCK_AFTER {
        return None;
    }
    match told {
        Some(t) if now.saturating_duration_since(t) < FLIP_STUCK_AGAIN => None,
        _ => Some(waited),
    }
}

/// The watchdog for screens that stand still: while a frame is on its way, a screen rests (`Rest`) or its frames fail, a timer looks
/// once a second. It says in the journal which screen has had no page flip for how long, and writes the note anew every 10 s
/// (`note_stuck`). It only tells: nothing is reset or set again from here. It stops when none of these is left, and while another
/// terminal has the screens (no flip comes then; ActivateSession arms it again).
fn watch_flips(udev: &Rc<RefCell<Udev>>, app: &App) {
    {
        let mut b = udev.borrow_mut();
        if b.flip_watch || !(gets_none(&b) || b.devices.values().any(|d| d.screens.values().any(|s| s.queued))) {
            return;
        }
        b.flip_watch = true;
    }
    let u = udev.clone();
    let armed = app.loop_handle.insert_source(Timer::from_duration(FLIP_WATCH_EVERY), move |_, _, app| {
        let mut b = u.borrow_mut();
        let now = Instant::now();
        let mut told = false;
        // another terminal has the screens: no flip comes, and the timer stops (ActivateSession arms it again)
        if !b.session.is_active() {
            b.flip_watch = false;
            return TimeoutAction::Drop;
        }
        for dev in b.devices.values_mut() {
            for s in dev.screens.values_mut().filter(|s| s.queued) {
                let Some(at) = s.queued_at else { continue };
                if let Some(waited) = flip_overdue(at, s.stuck_told, now) {
                    s.stuck_told = Some(now);
                    eprintln!(
                        "yggdrasil-compositor: {}: no page flip for {:.1} s after a frame was queued; the screen may be frozen (the GPU or its driver is not answering; noted for a watchdog in $XDG_RUNTIME_DIR/yggdrasil-compositor-stuck)",
                        s.output.name(),
                        waited.as_secs_f64()
                    );
                    told = true;
                }
            }
        }
        // the note for a watchdog process (ladder.rs, StuckNote): nothing is retried here, a commit could block on a hung kernel
        if told {
            note_stuck(&mut b, now, true);
            // (one that is to be off is switched off now)
            drop(b);
            schedule(&u, &app.loop_handle.clone());
            b = u.borrow_mut();
        }
        let none = gets_none(&b);
        if none && !b.stuck.is_empty() && b.stuck.age(now) >= FLIP_STUCK_AGAIN {
            note_stuck(&mut b, now, true);
        }
        if none || b.devices.values().any(|d| d.screens.values().any(|s| s.queued)) {
            TimeoutAction::ToDuration(FLIP_WATCH_EVERY)
        } else {
            b.flip_watch = false;
            TimeoutAction::Drop
        }
    });
    if armed.is_err() {
        udev.borrow_mut().flip_watch = false;
    }
}

/// Keep the note for a watchdog process (ladder.rs, `StuckNote`): every screen that stands still, by an overdue page flip once that
/// was told. `again`: written anew though they are the same.
fn note_stuck(b: &mut Udev, now: Instant, again: bool) {
    let mut stuck: Vec<(String, Duration)> = b
        .devices
        .values()
        .flat_map(|d| d.screens.values())
        .filter_map(|s| {
            let flip = s.queued_at.filter(|_| s.queued && s.stuck_told.is_some());
            let since = crate::ladder::stands_still(flip, s.rest.map(|r| r.since), s.ladder.since(), now)?;
            Some((s.output.name(), now.saturating_duration_since(since)))
        })
        .collect();
    stuck.sort_by(|a, b| a.0.cmp(&b.0));
    b.stuck.keep(&stuck, again);
}

/// What follows a pass that drew: the window list and the menus are brought up to date, an animation asks for its next frame.
/// The programs hear that their frame was shown from its page flip (`frame_shown`), not from here.
fn after_frame(app: &mut App) {
    app.keep_moving();
    app.refresh_space();
    app.foreign_refresh(None);
    app.workspaces_refresh();
    app.popups.cleanup();
    let _ = app.display_handle.flush_clients();
}

/// The pointer picture's source rectangle (all of it, in its pixels) and the logical size that the screen's scale turns back
/// into those pixels (rounded: at most a pixel off at a fractional scale).
pub fn pointer_rect(pic: &crate::pointer::Picture, scale: f64) -> (Rectangle<f64, Logical>, Size<i32, Logical>) {
    let logical = |px: u32| ((px as f64 / scale).round() as i32).max(1);
    (Rectangle::from_size((pic.w as f64, pic.h as f64).into()), (logical(pic.w), logical(pic.h)).into())
}

/// The pointer for this screen, as an element on top (the DrmCompositor puts it on the cursor plane when it can, unless
/// YGGDRASIL_COMPOSITOR_CURSOR_PLANE=0: `pointer_kind`).
macro_rules! pointer_element {
    ($cache:expr, $app:expr, $renderer:expr, $output:expr) => {{
        match $app.pointer_picture($output) {
            Some((pic, (x, y))) => {
                // the same picture keeps its buffer (a program's own pointer is read anew each frame: compared by its pixels),
                // so a pointer that did not change is no damage
                let fresh = $cache.as_ref().is_none_or(|(p, _)| !Arc::ptr_eq(p, &pic) && **p != *pic);
                if fresh {
                    let buf = MemoryRenderBuffer::from_slice(
                        &pic.data,
                        Fourcc::Argb8888,
                        (pic.w as i32, pic.h as i32),
                        1,
                        Transform::Normal,
                        None,
                    );
                    $cache = Some((pic.clone(), buf));
                }
                let buf = &$cache.as_ref().expect("just set").1;
                // the picture is already in the screen's pixels (pointer_picture multiplies by the scale), so it is placed at
                // its own size: Smithay multiplies an element's logical size by the scale once more, which drew the pointer
                // 1.25 x 1.25 too big on a 1.25 screen (YGG-94). The whole picture is the source.
                let (src, size) = pointer_rect(&pic, $output.current_scale().fractional_scale());
                MemoryRenderBufferRenderElement::from_buffer(
                    &mut **$renderer,
                    (x as f64, y as f64),
                    buf,
                    None,
                    Some(src),
                    Some(size),
                    pointer_kind(cursor_plane()),
                )
                .ok()
            }
            None => None,
        }
    }};
}

/// One screen's frame: its mode as Settings set it, its elements, drawn and queued for the page flip with what `$meta` makes
/// of whether a window went to the screen directly (`FrameMeta`). Gives whether a frame was
/// queued, the elements' states, the element that went to the screen directly, when the one that did in the last frame
/// no longer does, why, and, while a full screen window (`$full`) is copied rather than sent directly, why (`why_held`).
macro_rules! frame {
    ($cache:expr, $app:expr, $renderer:expr, $out:expr, $screen:expr, $elem:ty, $flags:expr, $full:expr, $filter:expr, $meta:expr, $gles:expr, $gpu_async:expr) => {{
        let output = $screen.output.clone();
        let mut elements: Vec<$elem> = vec![];
        // a copy of another screen has its pointer in the picture (copies.rs)
        let source = $app.copied_by(&output).cloned();
        if let Some(p) = source.is_none().then(|| pointer_element!($cache, $app, $renderer, &output)).flatten() {
            elements.push(p.into());
        }
        // the pointer is the first element when there is one
        let pointers = elements.len();
        let (shown, clear): (Vec<$elem>, _) = if let Some(of) = &source {
            let kept = $screen.copied.get_or_insert_default();
            (crate::state::Draw::copied($app, &mut **$renderer, kept, &output, of), BLACK)
        } else if $app.locked {
            ($app.lock_elements(&mut **$renderer, &output), BLACK)
        } else {
            ($app.scene(&mut **$renderer, &output), BACKGROUND)
        };
        if source.is_none() {
            $screen.copied = None;
        }
        // through the colour filter's shader while one is on and the CRTC has no colour matrix (the pointer stays outside)
        elements.extend(crate::state::Draw::filtered(&mut $screen.filter, &mut **$renderer, &output, $filter, shown, clear));
        // tearing (tearing.rs): whether the full screen game on top asks, and whether this frame flips asynchronously
        let ask = crate::tearing::asked(&elements[pointers..], &output, $full, |e| e.kind());
        let top = elements.get(pointers).map(|e| e.id().clone());
        let (refused, direct_before) = (top.is_some() && $screen.async_refused == top, top.is_some() && $screen.direct == top);
        let tear = crate::tearing::decide($app.tearing, $gles, $gpu_async, ask, refused, pointers > 0, direct_before);
        match $out.render_frame(&mut **$renderer, &elements, clear, $flags, crate::tearing::mode(tear)) {
            Ok(r) => {
                // the GPU refused the game's buffer for an asynchronous flip (its format, or the test): Smithay copied it
                let refused = top.filter(|id| {
                    tear == Ok(true)
                        && matches!(
                            r.states.element_render_state(id.clone()).map(|s| s.presentation_state),
                            Some(RenderElementPresentationState::Rendering {
                                reason: Some(RenderingReason::AsyncFormatUnsupported | RenderingReason::AsyncScanoutFailed)
                            })
                        )
                });
                let direct = match &r.primary_element {
                    PrimaryPlaneElement::Element(e) => Some(e.id().clone()),
                    PrimaryPlaneElement::Swapchain(_) => None,
                };
                let why = match (&direct, &$screen.direct) {
                    (None, Some(was)) => {
                        let el = elements.iter().find(|e| e.id() == was);
                        let scale = output.current_scale().fractional_scale();
                        // a window in the colour filter's pass is not among the elements: the filter is why
                        let filtered = elements.iter().find_map(|e| e.change().filter(|c| *c == crate::look::Change::Filtered));
                        Some(why_composited(
                            el.and_then(|e| e.change()).or(filtered),
                            el.is_some_and(|e| covers(e.geometry(scale.into()), &output)),
                            r.states.element_render_state(was.clone()),
                        ))
                    }
                    _ => None,
                };
                let held = ($full && direct.is_none()).then(|| {
                    let scale = output.current_scale().fractional_scale();
                    // the elements come front to back: the first that covers the screen is the one that could go out directly
                    match elements.iter().position(|e| covers(e.geometry(scale.into()), &output)) {
                        None => why_held(None, &[]),
                        Some(i) => {
                            let drawn = |e: &$elem| {
                                !matches!(
                                    r.states.element_render_state(e.id().clone()).map(|s| s.presentation_state),
                                    Some(
                                        RenderElementPresentationState::ZeroCopy
                                            | RenderElementPresentationState::Async
                                            | RenderElementPresentationState::Skipped
                                    )
                                )
                            };
                            let over: Vec<&str> = elements[..i]
                                .iter()
                                .enumerate()
                                .filter(|(_, e)| drawn(e))
                                .map(|(n, e)| if n < pointers { "the pointer (not on its own plane)" } else { e.kind() })
                                .collect();
                            let e = &elements[i];
                            let verdict = why_composited(e.change(), true, r.states.element_render_state(e.id().clone()));
                            why_held(Some((e.kind(), verdict)), &over)
                        }
                    }
                });
                let (empty, mut states) = (r.is_empty, r.states);
                // the windows drawn in the colour filter's pass are not among the frame's elements: their states are the pass's
                $screen.filter.add_states_to(&mut states);
                // which screen times each surface, then the presentation feedback that goes by it (a surface that has just come
                // would lose its first feedback the other way round)
                $app.update_primary_scanout(&output, &states);
                let feedback = $app.take_feedback(&output, &states);
                if empty {
                    // answered at the vblank this frame would have gone out at (`draw_all`), or by the next frame's flip
                    $screen.empty_feedback.push(feedback);
                    Ok((false, states, direct, why, held, Tear { ask, tear, sent: false, refused }))
                } else {
                    let mut all = std::mem::take(&mut $screen.empty_feedback);
                    all.push(feedback);
                    $screen.sent = $app.mono_now();
                    match $out.queue_frame($meta(direct.is_some(), all)) {
                        Ok(_) => {
                            // how Smithay flips it: asynchronously only when it asked and nothing but the primary plane changed
                            let sent = $out.with_pending_frame(|f| f.map(|f| f.presentation_mode)) == Some(PresentationMode::Async);
                            Ok((true, states, direct, why, held, Tear { ask, tear, sent, refused }))
                        }
                        Err(e) => Err(e.to_string()),
                    }
                }
            }
            Err(e) => Err(e.to_string()),
        }
    }};
}

/// The mode a screen's output asks (`asked`: Settings', monitors.lua's) against the one its CRTC has (`now`): None when they
/// are the same, else the mode asked and either where its connector's mode within half a hertz of it is in `offered` (the
/// connector's modes, as Smithay's; outputs.rs matched it so already) or why the screen cannot have it. `refused` is the mode its
/// GPU did not take when the screen was set up (`scan`): not asked of it again.
fn mode_to_set(asked: Option<Mode>, now: Mode, refused: Option<Mode>, offered: &[Mode]) -> Option<(Mode, Result<usize, &'static str>)> {
    let want = asked.filter(|w| *w != now)?;
    if refused == Some(want) {
        return Some((want, Err("its GPU did not take it when the screen was set up")));
    }
    let at = crate::outputs::closest_mode(offered, want).and_then(|c| offered.iter().position(|m| *m == c));
    Some((want, at.ok_or("not one of its modes")))
}

/// Set the mode Settings chose (when it changed) on the CRTC. True when the screen cannot have it (its GPU refuses it, or it is
/// not one of its modes): the CRTC stays at the mode it has, which the screen is to be put back at (`App::mode_kept`), so a
/// refused mode is neither shown to programs nor tried again on every frame. The mode refused at the set-up counts only at the
/// first frame (asked again by add_output's rules); asked later, it is tried as any other.
macro_rules! follow_mode {
    ($renderer:expr, $out:expr, $screen:expr, $elem:ty) => {{
        let offered: Vec<Mode> = $screen.modes.iter().map(|m| Mode::from(*m)).collect();
        match mode_to_set($screen.output.current_mode(), $screen.mode, $screen.refused.take(), &offered) {
            None => false,
            Some((want, at)) => {
                let set = at.map_err(String::from).and_then(|i| {
                    $out.use_mode::<_, $elem>($screen.modes[i], &mut **$renderer, &DrmOutputRenderElements::default())
                        .map_err(|e| e.to_string())
                });
                match set {
                    Ok(()) => {
                        $screen.mode = want;
                        // a new refresh: a new vblank grid
                        ($screen.last_flip, $screen.hold) = (None, None);
                        false
                    }
                    Err(e) => {
                        let now = $screen.mode;
                        eprintln!(
                            "yggdrasil-compositor: {}: {}x{} at {} Hz not set ({e}): it stays at {}x{} at {} Hz",
                            $screen.output.name(),
                            want.size.w,
                            want.size.h,
                            want.refresh as f64 / 1000.0,
                            now.size.w,
                            now.size.h,
                            now.refresh as f64 / 1000.0
                        );
                        true
                    }
                }
            }
        }
    }};
}

/// A keyboard a streaming program made for the far end's keys (Sunshine's libvirtualhid, and inputtino before it), by its name.
fn streamed(device: &str) -> bool {
    let name = device.to_ascii_lowercase();
    ["libvirtualhid", "sunshine", "passthrough"].iter().any(|s| name.contains(s))
}

/// The virtual screens' part of a pass (virtuals.rs): the vblanks that have come, then the screens that changed. The answer is
/// the next vblank one of them waits for.
fn draw_virtuals(udev: &Rc<RefCell<Udev>>, app: &mut App, drew: &mut bool) -> Option<Instant> {
    crate::virtuals::sync(&mut udev.borrow_mut().virtuals, app);
    if udev.borrow().virtuals.is_empty() {
        return None;
    }
    let due = crate::virtuals::due(&mut udev.borrow_mut().virtuals, Instant::now());
    for d in due {
        crate::virtuals::tell(app, d);
    }
    let ready = |s: &crate::virtuals::Screen| s.dirty && s.next.is_none();
    let todo: Vec<Output> = udev.borrow().virtuals.iter().filter(|s| ready(s)).map(|s| s.output.clone()).collect();
    for o in todo {
        // the timed commits due by its next vblank first (with the backend let go: each runs its commit)
        let target = crate::timing::frame_target(crate::timing::vblanks(&o), crate::timing::period(&o), app.mono_now());
        app.release_timers(&o, target);
        let mut guard = udev.borrow_mut();
        let b = &mut *guard;
        let primary = b.primary;
        let Some(key) = b.devices.keys().find(|n| same_gpu(**n, primary)).or_else(|| b.devices.keys().next()).copied() else { break };
        let (Some(dev), Some(i)) = (b.devices.get_mut(&key), b.virtuals.iter().position(|s| s.output == o)) else { continue };
        let is_dark = dark(app, &o, false);
        let changed = match &mut dev.gpu {
            Gpu::Gles { renderer, .. } => b.virtuals[i].look_at(&mut **renderer, app, is_dark),
            Gpu::Pixman { renderer, .. } => b.virtuals[i].look_at(&mut **renderer, app, is_dark),
        };
        if changed {
            b.copy_changed.insert(o.name());
            if !app.capture.sessions.is_empty() {
                app.capture_output_changed(&o, false);
            }
        }
        // (taken out while it is settled: that may let a program commit, which wakes the backend)
        let mut s = b.virtuals.swap_remove(i);
        drop(guard);
        crate::virtuals::settle(&mut s, app);
        udev.borrow_mut().virtuals.push(s);
        *drew = true;
    }
    udev.borrow().virtuals.iter().filter_map(|s| s.next).min()
}

/// Whether a screen is not lit: switched off (wlr-output-power: yggdrasil-idle), switched off in Settings (out of the space), or
/// the laptop's own behind the closed lid (`lid_dark`).
fn dark(app: &App, o: &Output, lid_dark: bool) -> bool {
    lid_dark || !app.is_lit(o)
}

/// The decorated windows' top strips due to be looked at (readback.rs `corners`), drawn with the boot GPU's renderer.
fn look_at_corners(udev: &Rc<RefCell<Udev>>, app: &mut App) {
    let mut guard = udev.borrow_mut();
    let b = &mut *guard;
    let primary = b.primary;
    let Some(key) = b.devices.keys().find(|n| same_gpu(**n, primary)).or_else(|| b.devices.keys().next()).copied() else { return };
    let Some(dev) = b.devices.get_mut(&key) else { return };
    match &mut dev.gpu {
        Gpu::Gles { renderer, .. } => crate::readback::corners::<GlesRenderer, GlesRenderbuffer>(&mut **renderer, Fourcc::Abgr8888, app),
        Gpu::Pixman { renderer, .. } => crate::readback::corners::<PixmanRenderer, smithay::reexports::pixman::Image<'static, 'static>>(
            &mut **renderer,
            Fourcc::Argb8888,
            app,
        ),
    }
}

/// The screen copies asked for (readback.rs), drawn with the boot GPU's renderer.
fn serve_copies(udev: &Rc<RefCell<Udev>>, app: &mut App) {
    if app.screencopy.pending.is_empty() && app.capture.pending.is_empty() {
        return;
    }
    let mut guard = udev.borrow_mut();
    let b = &mut *guard;
    let lid_closed = b.switches.lid_closed();
    let primary = b.primary;
    let Some(key) = b.devices.keys().find(|n| same_gpu(**n, primary)).or_else(|| b.devices.keys().next()).copied() else { return };
    let Some(dev) = b.devices.get_mut(&key) else { return };
    let is_dark = move |app: &App, o: &Output| dark(app, o, lid_closed && crate::laptop::is_internal(&o.name()));
    match &mut dev.gpu {
        Gpu::Gles { renderer, .. } => {
            crate::readback::serve::<GlesRenderer, GlesRenderbuffer>(&mut **renderer, Fourcc::Abgr8888, app, &mut b.copy_changed, &is_dark)
        }
        Gpu::Pixman { renderer, .. } => crate::readback::serve::<PixmanRenderer, smithay::reexports::pixman::Image<'static, 'static>>(
            &mut **renderer,
            Fourcc::Argb8888,
            app,
            &mut b.copy_changed,
            &is_dark,
        ),
    }
}

/// Draw one screen; one that is not lit has its CRTC switched off instead (once), and is lit again with a whole frame. Under
/// a full screen window a frame may wait for that game's next one instead (`vrr_flip`, `pacing::Late`): then the screen stays to be
/// drawn, and the time it waits until at the latest is given back.
fn draw(udev: &Rc<RefCell<Udev>>, app: &mut App, node: DrmNode, crtc: crtc::Handle) -> Option<Instant> {
    let mut guard = udev.borrow_mut();
    let b = &mut *guard;
    let lid_closed = b.switches.lid_closed();
    let began = Instant::now();
    let dev = b.devices.get_mut(&node)?;
    // the screen's tint and colour filter on its CRTC, when they changed; the filter's matrix for a shader pass
    let shader = colours(dev, crtc, app);
    let screen = dev.screens.get_mut(&crtc)?;
    screen.dirty = false;
    let rest = screen.rest.take();
    // whether a program's commit is among the changes: a hold this pass arms keeps commits back only then
    let by_commit = std::mem::take(&mut screen.commit_dirty);
    if dark(app, &screen.output, lid_closed && screen.internal) {
        if !screen.off {
            let gave_up = give_up(screen);
            let r = match &screen.drm {
                Out::Gles(o) => o.with_compositor(|c| c.clear()),
                Out::Pixman(o) => o.with_compositor(|c| c.clear()),
            };
            match r {
                Ok(()) => {
                    screen.off = true;
                    (screen.last_flip, screen.hold, screen.callbacks_due) = (None, None, false);
                    eprintln!("yggdrasil-compositor: {} switched off", screen.output.name());
                    b.copy_changed.insert(screen.output.name());
                    // the surfaces it timed are timed by no screen now: about one frame a second each, while they ask
                    app.update_primary_scanout(&screen.output, &RenderElementStates::default());
                    // and what passes that drew nothing owed is never shown (their fifo updates: the slow pass's, now)
                    screen.empty_feedback.clear();
                    screen.empty_fifo.clear();
                    screen.frame_errors.clear();
                    // dark it stands still for nobody; lit again its mode is set anew, and failures count from there
                    screen.ladder = Default::default();
                }
                Err(e) => {
                    // tried again until it is dark: it goes on showing what it showed
                    let now = Instant::now();
                    if gave_up {
                        // (which is not the frame given up, should it be lit again before that)
                        reset_screen(screen);
                    }
                    (screen.dirty, screen.commit_dirty) = (true, by_commit);
                    screen.hold = Some(crate::pacing::Hold { until: now + DARK_AGAIN, strict: true, by_game: false });
                    if let Some(more) = b.session.is_active().then(|| screen.frame_errors.failed(now)).flatten() {
                        eprintln!("yggdrasil-compositor: {}: not switched off, tried again: {e}{}", screen.output.name(), more_since(more));
                    }
                    rest_screen(app, screen, rest, began, true, false);
                    app.not_dark_yet(&screen.output, screen.rest.is_some());
                }
            }
        }
        // a program on it that asks for its next frame (a video under a screen saver) gets it from the fallback: this screen
        // never flips, and the last fallback tick stopped once nothing asked
        app.arm_frame_fallback();
        // dark, it shows nothing of the session: that answers a lock
        if screen.off {
            app.lock_frame_shown(&screen.output, app.lock_frame());
            app.is_dark_now(&screen.output);
        }
        return None;
    }
    if screen.off {
        // lit again: the next frame sets the mode again and is drawn whole
        screen.off = false;
        (screen.last_flip, screen.hold) = (None, None);
        match &screen.drm {
            Out::Gles(o) => o.reset_buffers(),
            Out::Pixman(o) => o.reset_buffers(),
        }
        eprintln!("yggdrasil-compositor: {} switched on", screen.output.name());
    }
    let full = app.fullscreen_on(&screen.output);
    // variable refresh: on while a full screen window covers the screen (or always, or never: monitors.lua's `vrr` for this
    // screen, YGGDRASIL_COMPOSITOR_VRR for the others)
    let policy = app.vrr_of(&screen.output).unwrap_or_else(vrr_policy);
    let want_vrr = screen.vrr_capable && vrr_wanted(policy, full);
    let (now_vrr, set) = match &mut screen.drm {
        Out::Gles(o) => {
            o.with_compositor(|c| (c.vrr_enabled(), (c.vrr_enabled() != want_vrr).then(|| c.use_vrr(want_vrr).map_err(|e| e.to_string()))))
        }
        Out::Pixman(o) => {
            o.with_compositor(|c| (c.vrr_enabled(), (c.vrr_enabled() != want_vrr).then(|| c.use_vrr(want_vrr).map_err(|e| e.to_string()))))
        }
    };
    match set {
        Some(Ok(())) => {
            eprintln!("yggdrasil-compositor: {}: variable refresh {}", screen.output.name(), if want_vrr { "on" } else { "off" })
        }
        Some(Err(e)) => {
            // told once: not tried again on this screen
            eprintln!(
                "yggdrasil-compositor: {}: variable refresh not switched {} (was {now_vrr}): {e}",
                screen.output.name(),
                if want_vrr { "on" } else { "off" }
            );
            screen.vrr_capable = false;
        }
        None => {}
    }
    // under variable refresh (on already, not just switched) the game's frames pace the screen: anything else waits for its
    // next one (no hold either, so the game's frame is drawn the moment it comes)
    let paced = vrr_paced(now_vrr, want_vrr, full, app.locked);
    let game = app.game_commits(&screen.output);
    // this pass takes the full screen window's new commits: if it draws nothing, its hold is the game's own (`Hold::by_game`)
    let by_game = game.count != screen.pacer.game_drawn;
    // at a fixed refresh anything else waits until shortly before the vblank; not for a frame that switches variable refresh, nor
    // while the game tears (its flips are not at the vblanks)
    let fixed = full && !app.locked && !now_vrr && !want_vrr && !screen.tearing;
    let now = Instant::now();
    let flip = match screen.pacer.flip(paced, game, now) {
        Flip::Now => {
            let period = crate::pacing::period_of(screen.mode.refresh);
            screen.late.wait(fixed, by_game, screen.last_flip, period, now).map_or(Flip::Now, Flip::Wait)
        }
        wait => wait,
    };
    if let Flip::Wait(at) = flip {
        (screen.dirty, screen.commit_dirty) = (true, by_commit);
        // told once for each wait, not at every mouse event during it
        if b.wait_timer.is_none_or(|(t, _)| t != at) && std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
            eprintln!(
                "frame {} at {:?}: waits for the full screen window's next frame, until {:?} at the latest",
                screen.output.name(),
                b.start.elapsed(),
                at.saturating_duration_since(b.start)
            );
        }
        return Some(at);
    }
    let refused = match (&mut dev.gpu, &mut screen.drm) {
        (Gpu::Gles { renderer, .. }, Out::Gles(out)) => follow_mode!(renderer, out, screen, Elem),
        (Gpu::Pixman { renderer, .. }, Out::Pixman(out)) => follow_mode!(renderer, out, screen, PixElem),
        _ => false,
    };
    if refused {
        // the screen goes back to the mode its CRTC kept, its layout, windows and Settings with it; that wakes it, and it is
        // drawn at that mode on the next pass (the App is told with the backend let go)
        let (name, kept) = (screen.output.name(), screen.mode);
        screen.commit_dirty |= by_commit;
        drop(guard);
        app.mode_kept(&name, kept);
        return None;
    }
    let game_frame = game.count != screen.queued_game;
    let lock = app.lock_frame();
    let meta = move |direct, feedback| FrameMeta { game, game_frame, direct, vrr: now_vrr, feedback, lock };
    let gpu_async = dev.async_flips;
    let result = match (&mut dev.gpu, &mut screen.drm) {
        (Gpu::Gles { renderer, .. }, Out::Gles(out)) => {
            frame!(b.pointer, app, renderer, out, screen, Elem, frame_flags(scanout_allowed(), full), full, shader, meta, true, gpu_async)
        }
        (Gpu::Pixman { renderer, .. }, Out::Pixman(out)) => {
            frame!(b.pointer, app, renderer, out, screen, PixElem, frame_flags(scanout_allowed(), full), full, None, meta, false, false)
        }
        _ => Err("the screen and its GPU do not match".into()),
    };
    let dev = b.devices.get_mut(&node)?;
    let screen = dev.screens.get_mut(&crtc)?;
    screen.late.drew(began.elapsed());
    if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
        eprintln!(
            "frame {} at {:?}: {:?}",
            screen.output.name(),
            b.start.elapsed(),
            result.as_ref().map(|(q, _, d, _, _, t)| (q, d.is_some(), if t.sent { "asynchronous" } else { "vsync" }))
        );
    }
    let result = match result {
        Ok((queued, states, direct, why, held, tear)) => {
            // (which screen times each surface was settled in `frame!`, before the feedback that goes by it)
            if let Some(f) = &screen.feedback {
                app.send_dmabuf_feedback(&screen.output, &f.render, &f.scanout, &f.asynchronous, &states);
            }
            tear_log(screen, full, queued, &tear);
            if direct.is_some() != screen.direct.is_some() {
                let name = screen.output.name();
                match &why {
                    None => eprintln!("yggdrasil-compositor: {name}: a full screen picture goes to the screen directly (scanout, no copy)"),
                    Some(why) => eprintln!("yggdrasil-compositor: {name}: composited again: {why}"),
                }
            }
            // while a full screen window is copied: why, each time the reason changes, a few times for each full screen spell
            if !full {
                screen.held = None;
                screen.held_told = 0;
            } else if let Some(h) = held.filter(|h| screen.held.as_ref() != Some(h)) {
                if screen.held_told < HELD_TOLD {
                    eprintln!("yggdrasil-compositor: {}: a full screen window is copied, not sent directly: {h}", screen.output.name());
                    screen.held_told += 1;
                }
                screen.held = Some(h);
            }
            screen.direct = direct;
            Ok(queued)
        }
        Err(e) => Err(e),
    };
    match result {
        Ok(true) => {
            screen.queued = true;
            screen.queued_at = Some(Instant::now());
            // its fifo updates are latched once the backend is let go (`draw_all`)
            b.latched.push(screen.output.clone());
            // its flip sends the frame callbacks (and the latch takes what passes that drew nothing showed too)
            (screen.hold, screen.callbacks_due) = (None, false);
            screen.empty_fifo.clear();
            screen.queued_game = game.count;
            screen.frame_errors.clear();
            let modesets = screen.ladder.modesets();
            if screen.ladder.shown() {
                eprintln!(
                    "yggdrasil-compositor: {}: frames are shown again (after {})",
                    screen.output.name(),
                    match modesets {
                        0 => "its state was read again".to_string(),
                        1 => "its mode was set again".to_string(),
                        n => format!("its mode was set again {n} times"),
                    }
                );
            }
            let o = screen.output.clone();
            b.copy_changed.insert(o.name());
            if !app.capture.sessions.is_empty() {
                app.capture_output_changed(&o, false);
            }
        }
        Ok(false) => {
            // nothing changed on it: no frame is sent; the next waits for the vblank this one would have flipped at, where the
            // frame callbacks go out
            let now = Instant::now();
            let until = crate::pacing::next_vblank(screen.last_flip, crate::pacing::period_of(screen.mode.refresh), now, now_vrr);
            screen.hold = Some(crate::pacing::Hold { until, strict: by_commit, by_game });
            screen.callbacks_due = true;
            screen.empty_fifo.extend(app.showing_fifo(&screen.output));
            // the screen shows already what this frame would (so one that was refused before it is not missing any more)
            screen.ladder = Default::default();
            app.lock_frame_shown(&screen.output, lock);
        }
        // the seat was taken away (a switch to another terminal) before its pause reached us: drawn when it comes back
        Err(e) if e.contains("Permission denied") => {
            not_taken(screen);
            screen.commit_dirty = by_commit;
        }
        Err(e) => {
            not_taken(screen);
            screen.commit_dirty = by_commit;
            let mut set_up = false;
            if b.session.is_active() {
                let now = Instant::now();
                if let Some(more) = screen.frame_errors.failed(now) {
                    eprintln!(
                        "yggdrasil-compositor: {}: the next frame could not be drawn or handed to the GPU (the screen keeps its last picture and is drawn again at the next refresh): {e}{}",
                        screen.output.name(),
                        more_since(more)
                    );
                }
                // frames that keep failing climb the screen's ladder (ladder.rs)
                match screen.ladder.failed(now) {
                    crate::ladder::Act::Retry => {}
                    crate::ladder::Act::Reset => {
                        eprintln!(
                            "yggdrasil-compositor: {}: frames keep failing: its state is read again and the next frame drawn whole",
                            screen.output.name()
                        );
                        reset_screen(screen);
                    }
                    crate::ladder::Act::Modeset => {
                        eprintln!(
                            "yggdrasil-compositor: {}: frames still fail: the screen is set up anew (its mode set again, dark for a moment; try {})",
                            screen.output.name(),
                            screen.ladder.modesets()
                        );
                        set_up = modeset_screen(screen);
                    }
                }
            }
            // the next try waits a refresh, and the programs get their frame callbacks then, so they do not stall while the
            // ladder works
            let until = Instant::now() + crate::pacing::period_of(screen.mode.refresh);
            screen.hold = Some(crate::pacing::Hold { until, strict: true, by_game: false });
            screen.callbacks_due = true;
            screen.empty_fifo.extend(app.showing_fifo(&screen.output));
            rest_screen(app, screen, rest, began, false, set_up);
        }
    }
    None
}

/// Whether the screen `name` can have `mode` now, asked before a program is told its change succeeded (`App::modes_taken`): a
/// mode it does not have is refused, and one it has is test-committed on its CRTC (Smithay's `use_mode` makes an atomic
/// TEST_ONLY commit with a modeset), after which the CRTC's pending mode is put back as it was: the change itself is set at the
/// next frame (`follow_mode`), which still puts the screen back if the GPU refuses it then. Ok when nothing can be asked now
/// (another terminal has the screens, the backend is busy, a legacy-only GPU, which cannot test without setting): the frame
/// decides then, as before.
fn test_mode(udev: &Rc<RefCell<Udev>>, name: &str, mode: Mode) -> Result<(), String> {
    let Ok(b) = udev.try_borrow() else { return Ok(()) };
    if !b.session.is_active() {
        return Ok(());
    }
    let Some(screen) = b.devices.values().flat_map(|d| d.screens.values()).find(|s| s.output.name() == name) else {
        return Ok(());
    };
    let offered: Vec<Mode> = screen.modes.iter().map(|m| Mode::from(*m)).collect();
    let i = match mode_to_set(Some(mode), screen.mode, None, &offered) {
        None => return Ok(()),
        Some((_, Err(e))) => return Err(e.into()),
        Some((_, Ok(i))) => i,
    };
    let drm_mode = screen.modes[i];
    let try_it = |surface: &smithay::backend::drm::DrmSurface| {
        let before = surface.pending_mode();
        let tried = surface.use_mode(drm_mode).map_err(|e| format!("its GPU refused it ({e})"));
        if tried.is_ok() && before != drm_mode {
            // put back: the frame sets the mode (follow_mode), with its own buffers
            if let Err(e) = surface.use_mode(before) {
                eprintln!("yggdrasil-compositor: {name}: its pending mode not put back after a test: {e}");
            }
        }
        tried
    };
    match &screen.drm {
        Out::Gles(o) => o.with_compositor(|c| try_it(c.surface())),
        Out::Pixman(o) => o.with_compositor(|c| try_it(c.surface())),
    }
}

/// Whether a program's buffer may go to the screen directly: `YGGDRASIL_COMPOSITOR_SCANOUT` 0 (no, off, false) keeps every
/// picture composited, for a driver that shows the switch badly and to measure the difference with one restart.
fn scanout_allowed() -> bool {
    thread_local!(static A: bool = crate::switched_on(std::env::var("YGGDRASIL_COMPOSITOR_SCANOUT").ok().as_deref()));
    A.with(|a| *a)
}

/// A page flip's error for the log; None for a flip with no frame pending (Smithay's EmptyFrame), which is not one.
fn flip_error<A, B, F>(e: FrameError<A, B, F>) -> Option<String>
where
    A: std::error::Error + Send + Sync + 'static,
    B: std::error::Error + Send + Sync + 'static,
    F: std::error::Error + Send + Sync + 'static,
{
    match e {
        FrameError::EmptyFrame => None,
        e => Some(e.to_string()),
    }
}

/// What a frame may do with the planes: Smithay's default (the primary plane takes a program's buffer of the screen's own
/// format, the overlay planes scanout candidates, the cursor plane the pointer); while a full screen window covers the
/// screen, the primary plane takes a buffer of any format the plane lists (a game's 10-bit or ABGR one): the GPU's test decides.
/// Without direct scanout only the pointer keeps a plane of its own.
fn frame_flags(scanout: bool, full: bool) -> FrameFlags {
    match (scanout, full) {
        (false, _) => FrameFlags::ALLOW_OVERLAY_PLANE_SCANOUT | FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT,
        (true, true) => FrameFlags::DEFAULT | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY,
        (true, false) => FrameFlags::DEFAULT,
    }
}

/// Whether a picture at `geo` covers all of `output`'s mode, as the one Smithay puts on the primary plane must (with nothing
/// below it showing).
fn covers(geo: Rectangle<i32, Physical>, output: &Output) -> bool {
    output.current_mode().is_some_and(|m| geo.contains_rect(Rectangle::from_size(output.current_transform().transform_size(m.size))))
}

/// Why the picture that went to the screen directly is composited again, from the compositor's change to it (look::Change),
/// whether it still covers the screen, and Smithay's state for it in this frame.
fn why_composited(change: Option<crate::look::Change>, covers: bool, state: Option<RenderElementState>) -> String {
    if let Some(c) = change {
        return c.to_string();
    }
    match state.map(|s| s.presentation_state) {
        None => "it is no longer drawn".into(),
        Some(RenderElementPresentationState::Skipped) => "it is hidden".into(),
        Some(RenderElementPresentationState::ZeroCopy | RenderElementPresentationState::Async) => "it went to another plane".into(),
        Some(RenderElementPresentationState::Rendering { reason: Some(RenderingReason::FormatUnsupported) }) => {
            "the primary plane does not take its buffer's format".into()
        }
        Some(RenderElementPresentationState::Rendering { reason: Some(RenderingReason::ScanoutFailed) }) => {
            "the GPU refused its buffer on the primary plane".into()
        }
        Some(RenderElementPresentationState::Rendering { reason: Some(RenderingReason::AsyncFormatUnsupported) }) => {
            "the primary plane does not flip its buffer's format asynchronously (it asked for tearing)".into()
        }
        Some(RenderElementPresentationState::Rendering { reason: Some(RenderingReason::AsyncScanoutFailed) }) => {
            "the GPU refused its buffer for an asynchronous flip (it asked for tearing)".into()
        }
        Some(RenderElementPresentationState::Rendering { reason: None }) if !covers => {
            "it no longer covers the whole screen (moved or drawn smaller)".into()
        }
        Some(RenderElementPresentationState::Rendering { reason: None }) => {
            "something is drawn over it (the pointer without a cursor plane, a menu, a notification), or its new buffer cannot go \
             to a plane (shared memory, another size)"
                .into()
        }
    }
}

/// The most reasons logged for one full screen spell on a screen (a reason that flips every frame must not fill the log).
const HELD_TOLD: u32 = 8;

/// Why a full screen window is copied rather than sent to the screen directly: the first picture from the top that covers the
/// whole screen (what it is and the planes' verdict on it, `why_composited`) and what else is drawn over it; none when no one
/// picture covers the screen.
fn why_held(top: Option<(&str, String)>, over: &[&str]) -> String {
    let Some((what, verdict)) = top else {
        return "no one picture covers the whole screen (the game's window is smaller than the screen, or not at its corner)".into();
    };
    if over.is_empty() {
        format!("{what}: {verdict}")
    } else {
        format!("{what}: {verdict}; drawn over it: {}", over.join(", "))
    }
}

/// Tearing's lines in the log (tearing.rs): when it goes on or off and why; while a full screen game that asks is held back,
/// why, each time the reason changes and a few times a spell (HELD_TOLD); and once a spell, 5 s in, how many flips a second went
/// out and how many of them asynchronously.
fn tear_log(screen: &mut Screen, full: bool, queued: bool, t: &Tear) {
    let name = screen.output.name();
    if !full {
        (screen.tear_hold, screen.tear_told, screen.async_refused, screen.spell) = (None, 0, None, None);
    }
    if t.refused.is_some() {
        screen.async_refused.clone_from(&t.refused);
    }
    if queued {
        let refused_flip = t.tear == Ok(true) && !t.sent;
        if let Some(line) = crate::tearing::change_told(screen.tearing, t.sent, t.tear, t.ask, refused_flip) {
            eprintln!("yggdrasil-compositor: {name}: {line}");
        }
        screen.tearing = t.sent;
        if t.ask == Ask::Asked {
            let s = screen.spell.get_or_insert((Instant::now(), 0, 0, false));
            s.1 += 1;
            s.2 += u32::from(t.sent);
            let secs = s.0.elapsed().as_secs_f64();
            if !s.3 && secs >= 5.0 {
                eprintln!("yggdrasil-compositor: {name}: {:.0} flips a second, {}% asynchronous", f64::from(s.1) / secs, s.2 * 100 / s.1);
                s.3 = true;
            }
        }
    }
    match t.tear {
        Err(h) if screen.tear_hold != Some(h) => {
            if screen.tear_told < HELD_TOLD {
                eprintln!("yggdrasil-compositor: {name}: the full screen game asks for tearing; held: {h}");
                screen.tear_told += 1;
            }
            screen.tear_hold = Some(h);
        }
        Err(_) => {}
        Ok(_) => screen.tear_hold = None,
    }
}

/// A page flip happened on a CRTC: its frame is on screen, the programs it times get their frame callbacks, and the next frame
/// may be drawn (at once if something changed meanwhile).
fn frame_shown(udev: &Rc<RefCell<Udev>>, app: &mut App, node: DrmNode, crtc: crtc::Handle, meta: Option<DrmEventMetadata>) {
    // when the flip happened: the kernel's time for it on CLOCK_MONOTONIC (frame_clock's), else now when a driver gives none
    let now_mono = app.mono_now();
    let (flip_mono, how) = crate::timing::flip_time(meta.as_ref(), now_mono);
    let flipped = Instant::now().checked_sub(now_mono - flip_mono).unwrap_or_else(Instant::now);
    let (again, repeats, output, record, lock) = {
        let mut b = udev.borrow_mut();
        let Some(dev) = b.devices.get_mut(&node) else { return };
        let Some(screen) = dev.screens.get_mut(&crtc) else { return };
        if !screen.owed.counts(flip_mono, screen.queued.then_some(screen.sent)) {
            if !screen.owed.set_aside() {
                eprintln!(
                    "yggdrasil-compositor: {}: a page flip came for a frame that was given up; it counts for no other",
                    screen.output.name()
                );
                return;
            }
            // it is this frame's own after all when no other comes
            let (u, sent) = (udev.clone(), screen.sent);
            let _ = app.loop_handle.insert_source(Timer::from_duration(FLIP_ASIDE), move |_, _, app| {
                let own = {
                    let mut b = u.borrow_mut();
                    let screen = b.devices.get_mut(&node).and_then(|d| d.screens.get_mut(&crtc));
                    screen.filter(|s| s.queued && s.sent == sent && s.owed.set_aside()).map(|s| s.owed.own()).is_some()
                };
                if own {
                    frame_shown(&u, app, node, crtc, None);
                }
                TimeoutAction::Drop
            });
            return;
        }
        // a frame that flipped asynchronously is not told it was in step with the vblank (wp_presentation)
        let flipped_async = match &screen.drm {
            Out::Gles(o) => o.with_pending_frame(|f| f.map(|f| f.presentation_mode)),
            Out::Pixman(o) => o.with_pending_frame(|f| f.map(|f| f.presentation_mode)),
        } == Some(PresentationMode::Async);
        let done = match &mut screen.drm {
            Out::Gles(o) => o.frame_submitted().map_err(flip_error),
            Out::Pixman(o) => o.frame_submitted().map_err(flip_error),
        };
        match &done {
            // nothing was pending: a flip this screen did not ask for (none is expected; not a failure)
            Err(None) => {}
            // the frame queued behind the one that flipped was not taken
            Err(Some(e)) => {
                not_taken(screen);
                let told = !e.contains(&DrmError::DeviceInactive.to_string());
                if let Some(more) = told.then(|| screen.flip_errors.failed(Instant::now())).flatten() {
                    eprintln!(
                        "yggdrasil-compositor: {}: the page flip finished with an error: {e}{}",
                        screen.output.name(),
                        more_since(more)
                    );
                }
            }
            Ok(_) => {
                screen.flip_errors.clear();
                dev.errors.clear();
            }
        }
        let frame = done.ok();
        // (a frame sent again is none of Smithay's)
        let repeated = std::mem::take(&mut screen.repeated);
        let game_frame = frame.as_ref().is_some_and(|f| f.game_frame);
        let mut lock = frame.as_ref().and_then(|f| f.lock);
        if lock.is_some_and(|l| !screen.owed.answers(l)) {
            // drawn once more, whole (also a picture scanned out directly, where nothing changed): that frame answers the lock
            lock = None;
            read_state(screen);
            not_taken(screen);
        }
        // the frame-times line, only for a screen someone watches (frametimes.rs)
        let record = app.frame_times.watching(&screen.output.name()).then(|| crate::frametimes::Record {
            seq: meta.map_or(0, |m| m.sequence),
            t: flip_mono,
            since: screen.last_flip_mono.map(|l| flip_mono.saturating_sub(l)),
            game: game_frame,
            game_since: screen.last_game_flip.map(|l| flip_mono.saturating_sub(l)),
            commit_to_flip: frame.as_ref().and_then(|f| f.game.last).map(|c| flipped.saturating_duration_since(c)),
            direct: frame.as_ref().is_some_and(|f| f.direct),
            vrr: frame.as_ref().map_or(repeated, |f| f.vrr),
        });
        screen.last_flip_mono = Some(flip_mono);
        if game_frame {
            screen.last_game_flip = Some(flip_mono);
        }
        // the programs that asked how their picture was shown are told (present.rs), and the vblank grid is kept with the
        // output for timed commits
        let vrr = frame.as_ref().map_or(repeated, |f| f.vrr);
        let seq = meta.map(|m| u64::from(m.sequence)).unwrap_or_else(|| crate::timing::vblanks(&screen.output).seq + 1);
        crate::timing::flipped(&screen.output, flip_mono, seq, vrr);
        if let Some(f) = frame {
            let refresh = crate::timing::refresh_kind(vrr, crate::pacing::period_of(screen.mode.refresh));
            let mut how = how;
            if flipped_async {
                how.remove(FeedbackKind::Vsync);
            }
            crate::timing::present(f.feedback, flip_mono, refresh, seq, how);
        }
        if let (Some(at), Some(_)) = (screen.queued_at, screen.stuck_told) {
            eprintln!(
                "yggdrasil-compositor: {}: the page flip came after {:.1} s; frames are shown again",
                screen.output.name(),
                at.elapsed().as_secs_f64()
            );
        }
        screen.queued = false;
        screen.queued_at = None;
        screen.stuck_told = None;
        screen.last_flip = Some(flipped);
        screen.late.flipped(flipped, crate::pacing::period_of(screen.mode.refresh));
        screen.callbacks_due = false;
        let shown = (screen.dirty, vrr && screen.repeats.is_some(), screen.output.clone(), record, lock);
        // a screen in the watchdog's note is taken out of it once its flip came (or it was reset meanwhile)
        if !b.stuck.is_empty() {
            note_stuck(&mut b, Instant::now(), false);
        }
        shown
    };
    // with the backend let go: a program's answer may come back into it
    app.send_frames_on(&output, flip_mono);
    app.lock_frame_shown(&output, lock);
    if let Some(r) = record {
        app.frame_times.push(&output.name(), &r);
    }
    // (the pass that drew it may have been before the session showed on the screen again)
    if repeats && udev.borrow().repeat_timer.is_none() {
        repeat_frames(udev, app);
    }
    if again {
        schedule(udev, &app.loop_handle.clone());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn night_light_and_a_colour_filter_go_into_the_ctm_as_one_matrix_or_into_the_gamma_table_and_a_shader() {
        use super::colour_plan;
        use crate::ctm::{times, IDENTITY};
        let warm = [1.0, 0.0, 0.0, 0.0, 0.8, 0.0, 0.0, 0.0, 0.5];
        let grey = crate::filter::matrix(yggdrasil_conf::ColorFilter::Greyscale).unwrap();
        // with a CTM: one matrix, the filter first and then the tint (a warm grey: each grey row scaled by its colour's
        // warmth), the gamma table straight, no shader
        let (gamma, ctm, shader) = colour_plan(&warm, Some(grey), true);
        assert_eq!((gamma, shader), ([1.0; 3], None));
        let m = ctm.unwrap();
        assert_eq!(m, times(&warm, &grey));
        assert!((0..3).all(|c| (m[3 + c] - 0.8 * grey[3 + c]).abs() < 1e-12 && (m[6 + c] - 0.5 * grey[6 + c]).abs() < 1e-12));
        assert_ne!(m, times(&grey, &warm), "not a grey of the warm picture: that would lose the tint");
        // neither: the identity there (no blob), nothing else
        assert_eq!(colour_plan(&IDENTITY, None, true), ([1.0; 3], Some(IDENTITY), None));
        // without one: the tint in the gamma table, the filter drawn; the two together are the same matrix as above
        let (gamma, ctm, shader) = colour_plan(&warm, Some(grey), false);
        assert_eq!((gamma, ctm, shader), ([1.0, 0.8, 0.5], None, Some(grey)));
        assert_eq!(colour_plan(&warm, None, false), ([1.0, 0.8, 0.5], None, None));
    }

    #[test]
    fn variable_refresh_follows_full_screen_unless_told_otherwise() {
        use super::{parse_vrr, vrr_wanted, VrrPolicy};
        assert_eq!(parse_vrr(None), VrrPolicy::FullScreen);
        assert_eq!(parse_vrr(Some("2")), VrrPolicy::FullScreen);
        assert_eq!(parse_vrr(Some("0")), VrrPolicy::Never);
        assert_eq!(parse_vrr(Some(" ON ")), VrrPolicy::Always);
        assert!(vrr_wanted(VrrPolicy::FullScreen, true) && !vrr_wanted(VrrPolicy::FullScreen, false));
        assert!(vrr_wanted(VrrPolicy::Always, false) && !vrr_wanted(VrrPolicy::Never, true));
    }

    #[test]
    fn the_log_says_why_a_full_screen_window_is_copied() {
        use super::why_held;
        assert!(why_held(None, &[]).starts_with("no one picture covers the whole screen"));
        let verdict = || "the primary plane does not take its buffer's format".to_string();
        assert_eq!(why_held(Some(("a full screen X11 window", verdict())), &[]), format!("a full screen X11 window: {}", verdict()));
        assert_eq!(
            why_held(Some(("a window", verdict())), &["the pointer (not on its own plane)", "a program's surface"]),
            format!("a window: {}; drawn over it: the pointer (not on its own plane), a program's surface", verdict())
        );
    }

    #[test]
    fn a_full_screen_window_may_go_out_in_any_format_and_the_log_says_why_it_stops() {
        use super::{covers, frame_flags, why_composited};
        use crate::look::Change;
        use smithay::backend::drm::compositor::FrameFlags;
        use smithay::backend::renderer::element::{RenderElementPresentationState as P, RenderElementState, RenderingReason};
        use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
        use smithay::utils::{Physical, Rectangle, Transform};
        // the primary plane takes a program's buffer in its own format always, in any format while a window is full screen
        assert_eq!(frame_flags(true, false), FrameFlags::DEFAULT);
        assert!(frame_flags(true, true).contains(FrameFlags::DEFAULT | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY));
        assert!(!frame_flags(true, true).contains(FrameFlags::SKIP_CURSOR_ONLY_UPDATES));
        // YGGDRASIL_COMPOSITOR_SCANOUT=0 (read with crate::switched_on): no primary plane for any picture, the pointer still on
        // its plane
        for full in [false, true] {
            let f = frame_flags(false, full);
            assert!(!f.intersects(FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT | FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY));
            assert!(f.contains(FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT));
        }
        let state = |presentation_state| Some(RenderElementState { visible_area: 1, presentation_state, needs_capture: false });
        // the compositor's own reason first, then the frame's
        let drawn = || state(P::Rendering { reason: None });
        assert_eq!(why_composited(Some(Change::Stretched), false, drawn()), Change::Stretched.to_string());
        assert_eq!(why_composited(None, false, None), "it is no longer drawn");
        assert_eq!(why_composited(None, true, state(P::Skipped)), "it is hidden");
        assert!(why_composited(None, true, state(P::Rendering { reason: Some(RenderingReason::FormatUnsupported) })).contains("format"));
        assert!(why_composited(None, true, state(P::Rendering { reason: Some(RenderingReason::ScanoutFailed) })).contains("GPU refused"));
        assert!(why_composited(None, true, drawn()).starts_with("something is drawn over it"));
        assert!(why_composited(None, false, drawn()).starts_with("it no longer covers the whole screen"));
        // covering the screen: all of its mode, turned as the screen is
        let o = Output::new(
            "DP-1".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "test".into(),
                model: "test".into(),
                serial_number: String::new(),
            },
        );
        o.change_current_state(Some(Mode { size: (1920, 1080).into(), refresh: 60_000 }), Some(Transform::Normal), None, None);
        let r = |x, y, w, h| Rectangle::<i32, Physical>::new((x, y).into(), (w, h).into());
        assert!(covers(r(0, 0, 1920, 1080), &o) && covers(r(-10, -10, 1940, 1100), &o));
        assert!(!covers(r(-200, -100, 1920, 1080), &o), "moved: the background shows at the right and the bottom");
        assert!(!covers(r(0, 0, 1920, 1000), &o));
        o.change_current_state(None, Some(Transform::_90), None, None);
        assert!(covers(r(0, 0, 1080, 1920), &o) && !covers(r(0, 0, 1920, 1080), &o));
    }

    #[test]
    fn under_variable_refresh_only_the_games_frames_flip_at_once() {
        use super::{vrr_flip, Flip, GAME_WAIT};
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        // the game drew 5 ms ago and has not committed since: the pointer, a notification, a panel wait for its next frame,
        // at most until 1/24 s after its last one (so 40 ms after it, a game at 25 frames a second is still waited for)
        assert_eq!(vrr_flip(true, false, Some(ms(0)), ms(5)), Flip::Wait(t0 + GAME_WAIT));
        assert_eq!(vrr_flip(true, false, Some(ms(0)), ms(40)), Flip::Wait(t0 + GAME_WAIT));
        // the game committed: its frame flips at once (and takes whatever waited along)
        assert_eq!(vrr_flip(true, true, Some(ms(5)), ms(5)), Flip::Now);
        // the bound is reached, or the game is paused or under 24 frames a second: the change flips by itself
        assert_eq!(vrr_flip(true, false, Some(ms(0)), t0 + GAME_WAIT), Flip::Now);
        assert_eq!(vrr_flip(true, false, Some(ms(0)), ms(42)), Flip::Now);
        assert_eq!(vrr_flip(true, false, Some(ms(0)), ms(2000)), Flip::Now);
        // no full screen window has committed on this screen yet: nothing to wait for
        assert_eq!(vrr_flip(true, false, None, ms(5)), Flip::Now);
        // not paced (variable refresh off or just being switched, nothing full screen, the lock on): every change at once, as
        // before
        assert_eq!(vrr_flip(false, false, Some(ms(0)), ms(5)), Flip::Now);
        assert_eq!(vrr_flip(false, true, Some(ms(0)), ms(5)), Flip::Now);
        assert_eq!(GAME_WAIT, Duration::from_nanos(41_666_666));
    }

    #[test]
    fn only_a_game_under_variable_refresh_that_was_on_paces_its_screen() {
        use super::vrr_paced;
        // (variable refresh on before this frame, wanted for it, a full screen window on the screen, the lock on)
        assert!(vrr_paced(true, true, true, false), "a game under variable refresh");
        assert!(!vrr_paced(false, true, true, false), "the frame that switches it on goes out at once");
        assert!(!vrr_paced(true, false, false, false), "nor the one that switches it off (the game left full screen)");
        assert!(!vrr_paced(true, true, false, false), "variable refresh always on (YGGDRASIL_COMPOSITOR_VRR=1) with no game");
        assert!(!vrr_paced(true, true, true, true), "the lock over the game");
        assert!(!vrr_paced(false, false, false, false), "off variable refresh");
    }

    /// One screen as draw_all and draw see it, for `flips`: whether its frames are paced, the `Pacer` draw keeps for it,
    /// whether something changed since it was drawn, the game's commits so far, the timer for its wait, and the flips so far.
    struct Sim {
        paced: bool,
        t0: std::time::Instant,
        pacer: super::Pacer,
        dirty: bool,
        game: crate::state::GameCommits,
        timer: Option<std::time::Instant>,
        flips: Vec<(f64, bool)>,
    }

    impl Sim {
        /// draw for the screen at `now`, when it is to be drawn
        fn pass(&mut self, now: std::time::Instant) {
            if !self.dirty {
                return;
            }
            let carries = self.game.count != self.pacer.game_drawn;
            match self.pacer.flip(self.paced, self.game, now) {
                super::Flip::Now => {
                    self.flips.push(((now - self.t0).as_secs_f64() * 1000.0, carries));
                    (self.dirty, self.timer) = (false, None);
                }
                super::Flip::Wait(w) => self.timer = Some(w),
            }
        }
    }

    /// The flips one screen makes for a run of changes, as draw_all and draw decide them: a change (ms after the start; true:
    /// the game's commit, false: anything else) marks the screen to be drawn, and it is drawn when its `Pacer` says so, at once
    /// or when the timer for its wait fires. Gives each flip's time (ms) and whether it carried a game frame.
    fn flips(paced: bool, changes: &[(f64, bool)]) -> Vec<(f64, bool)> {
        let t0 = std::time::Instant::now();
        let at = |ms: f64| t0 + std::time::Duration::from_secs_f64(ms / 1000.0);
        let mut s = Sim { paced, t0, pacer: super::Pacer::default(), dirty: false, game: Default::default(), timer: None, flips: vec![] };
        for &(t, game) in changes {
            if let Some(w) = s.timer.filter(|w| *w <= at(t)) {
                s.pass(w);
            }
            if game {
                s.game = crate::state::GameCommits { count: s.game.count + 1, last: Some(at(t)) };
            }
            s.dirty = true;
            s.pass(at(t));
        }
        if let Some(w) = s.timer {
            s.pass(w);
        }
        s.flips
    }

    /// A game's frames at `fps` for `ms` milliseconds, each late or early by the next of `jitter` (ms, in turn), and the mouse
    /// moving all the while (1000 Hz), in time order.
    fn game_and_mouse(fps: f64, ms: usize, jitter: &[f64]) -> (Vec<f64>, Vec<(f64, bool)>) {
        let frames = (ms as f64 * fps / 1000.0) as usize;
        let game: Vec<f64> = (0..=frames).map(|i| i as f64 * 1000.0 / fps + jitter[i % jitter.len()]).collect();
        let mut changes: Vec<(f64, bool)> = game.iter().map(|t| (*t, true)).chain((0..ms).map(|i| (i as f64 + 0.5, false))).collect();
        changes.sort_by(|a, b| a.0.total_cmp(&b.0));
        (game, changes)
    }

    #[test]
    fn a_game_paces_the_screen_and_the_pointer_goes_out_with_its_frames() {
        let round = |v: Vec<(f64, bool)>| v.into_iter().map(|(t, g)| ((t * 10.0).round() / 10.0, g)).collect::<Vec<_>>();
        // a game at 60 frames a second for 100 ms and the mouse moving all the while: under variable refresh the screen flips
        // with the game's frames only, every one carrying a game frame; without, at every mouse event
        let (game, changes) = game_and_mouse(60.0, 100, &[0.0]);
        let paced = flips(true, &changes);
        assert_eq!(paced.len(), game.len(), "{paced:?}");
        assert!(paced.iter().zip(&game).all(|((t, g), want)| *g && (t - want).abs() < 0.01), "{paced:?}");
        assert_eq!(flips(false, &changes).len(), changes.len());
        // a game capped at 30 frames a second whose frames come up to 3 ms late or early (frame limiters do), for half a
        // second: still every flip is one of its frames, none the pointer's own (with the bound at exactly 1/30 s every late
        // frame would follow a flip of the pointer's)
        let (game, changes) = game_and_mouse(30.0, 500, &[0.0, 3.0, -3.0, 1.0, 3.0, -2.0, 0.5, 3.0]);
        let paced = flips(true, &changes);
        assert_eq!(paced.len(), game.len(), "{paced:?}");
        assert!(paced.iter().zip(&game).all(|((t, g), want)| *g && (t - want).abs() < 0.01), "{paced:?}");
        // a notification (or a panel) 10 ms after a frame of a game at 40 frames a second goes out with its next frame
        assert_eq!(round(flips(true, &[(0.0, true), (10.0, false), (25.0, true)])), [(0.0, true), (25.0, true)]);
        // the game stops right after the pointer moved: the pointer is shown 1/24 s after the game's last frame
        assert_eq!(round(flips(true, &[(0.0, true), (5.0, false)])), [(0.0, true), (41.7, false)]);
        // a paused game (its menu does not redraw): every move flips at once, the pointer at the screen's own rate
        assert_eq!(round(flips(true, &[(0.0, true), (500.0, false), (501.0, false), (502.0, false)])).len(), 4);
        // a game under 24 frames a second (20): the pointer waits for the bound, then moves by itself until the next frame
        assert_eq!(
            round(flips(true, &[(0.0, true), (10.0, false), (45.0, false), (50.0, true)])),
            [(0.0, true), (41.7, false), (45.0, false), (50.0, true)]
        );
    }

    /// What changes a screen: input (nothing drawn changes by itself), or a program's commit with something new to show or
    /// nothing, from the full screen window (`game`) or another one.
    #[derive(Clone, Copy)]
    enum Change {
        Input,
        Commit { new: bool, game: bool },
    }

    /// One screen at a fixed refresh as draw_all and draw hold it (`pacing::held`): a change marks it to be drawn, a pass draws
    /// it unless its hold still holds, a frame with something new is queued to flip at the next vblank (one frame in flight), a
    /// pass with nothing new holds the screen until that vblank, and the hold's end wakes it (`hold_timer`). Times in ms from
    /// the start, which is a flip.
    struct Holds {
        t0: std::time::Instant,
        now: std::time::Instant,
        period: std::time::Duration,
        last_flip: Option<std::time::Instant>,
        queued: Option<std::time::Instant>,
        hold: Option<crate::pacing::Hold>,
        dirty: bool,
        commit_dirty: bool,
        new: bool,
        game: u64,
        game_drawn: u64,
        passes: Vec<f64>,
        flips: Vec<f64>,
    }

    impl Holds {
        fn new(hz: i32) -> Holds {
            let t0 = std::time::Instant::now();
            Holds {
                t0,
                now: t0,
                period: crate::pacing::period_of(hz * 1000),
                last_flip: Some(t0),
                queued: None,
                hold: None,
                dirty: false,
                commit_dirty: false,
                new: false,
                game: 0,
                game_drawn: 0,
                passes: vec![],
                flips: vec![],
            }
        }

        fn ms(&self, t: std::time::Instant) -> f64 {
            ((t - self.t0).as_secs_f64() * 10_000.0).round() / 10.0
        }

        /// draw_all at `now`, for this screen
        fn pass(&mut self, now: std::time::Instant) {
            self.now = now;
            let pending = self.game != self.game_drawn;
            if !self.dirty || self.queued.is_some() || crate::pacing::held(self.hold, now, self.commit_dirty, pending).is_some() {
                return;
            }
            self.passes.push(self.ms(now));
            let by_commit = std::mem::take(&mut self.commit_dirty);
            (self.dirty, self.game_drawn) = (false, self.game);
            let until = crate::pacing::next_vblank(self.last_flip, self.period, now, false);
            if std::mem::take(&mut self.new) {
                (self.queued, self.hold) = (Some(until), None);
            } else {
                self.hold = Some(crate::pacing::Hold { until, strict: by_commit, by_game: pending });
            }
        }

        /// the flips and the ends of holds up to `to`, in time order (a hold that ended is not waited for again)
        fn run_to(&mut self, to: std::time::Instant) {
            loop {
                let flip = self.queued.filter(|f| *f <= to);
                let end = self.hold.map(|h| h.until).filter(|u| self.dirty && *u > self.now && *u <= to);
                match (flip, end) {
                    (Some(f), e) if e.is_none_or(|e| f <= e) => {
                        (self.queued, self.last_flip) = (None, Some(f));
                        self.flips.push(self.ms(f));
                        self.pass(f);
                    }
                    (_, Some(e)) => self.pass(e),
                    _ => return,
                }
            }
        }

        fn change(&mut self, ms: f64, c: Change) {
            let at = self.t0 + std::time::Duration::from_secs_f64(ms / 1000.0);
            self.run_to(at);
            self.dirty = true;
            if let Change::Commit { new, game } = c {
                self.commit_dirty = true;
                self.new |= new;
                self.game += u64::from(game);
            }
            self.pass(at);
        }

        fn finish(&mut self, ms: f64) {
            self.run_to(self.t0 + std::time::Duration::from_secs_f64(ms / 1000.0));
        }
    }

    #[test]
    fn a_commit_right_after_input_flips_at_the_next_vblank() {
        // 60 Hz: vblanks at 0, 16.7, 33.3 ms. A key at 2 ms makes a pass that draws nothing and holds the screen to 16.7; the
        // program's new frame at 5 ms is drawn at once and flips at 16.7, not a refresh later
        for game in [true, false] {
            let mut s = Holds::new(60);
            s.change(2.0, Change::Input);
            s.change(5.0, Change::Commit { new: true, game });
            s.finish(100.0);
            assert_eq!((s.passes.as_slice(), s.flips.as_slice()), ([2.0, 5.0].as_slice(), [16.7].as_slice()), "game: {game}");
        }
        // more input in the hold waits for its end
        let mut s = Holds::new(60);
        s.change(2.0, Change::Input);
        s.change(4.0, Change::Input);
        s.finish(100.0);
        assert_eq!(s.passes, [2.0, 16.7]);
        assert!(s.flips.is_empty());
    }

    #[test]
    fn a_program_that_commits_nothing_in_a_loop_gets_a_pass_a_refresh() {
        // 1000 empty commits a second for 100 ms at 60 Hz, from the full screen window (its hold is its own: `by_game`) and
        // from another window: one pass for each refresh, none flips
        for game in [true, false] {
            let mut s = Holds::new(60);
            for i in 0..100 {
                s.change(i as f64 + 0.5, Change::Commit { new: false, game });
            }
            s.finish(100.0);
            assert_eq!(s.passes, [0.5, 16.7, 33.3, 50.0, 66.7, 83.3, 100.0], "game: {game}");
            assert!(s.flips.is_empty());
            // a real frame in the hold of the last empty pass (to 116.7) waits for that vblank, where the frame callbacks go
            // out (a program that waits for its callback commits then anyway), and flips at the next one
            s.change(101.0, Change::Commit { new: true, game });
            s.finish(200.0);
            assert_eq!((s.passes.last(), s.flips.as_slice()), (Some(&116.7), [133.3].as_slice()), "game: {game}");
        }
    }

    #[test]
    fn the_gpu_with_the_screens_draws_and_the_variable_wins() {
        use std::path::{Path, PathBuf};
        let (c0, c1) = (PathBuf::from("/dev/dri/card0"), PathBuf::from("/dev/dri/card1"));
        let all = vec![c0.clone(), c1.clone()];
        let screens_on = |which: &'static str| move |p: &Path| p.ends_with(which);
        // one GPU, with or without a screen
        assert_eq!(super::render_gpu(Some(&c1), std::slice::from_ref(&c1), None, screens_on("card1")), Some((c1.clone(), "the only GPU")));
        // the boot card has the screens
        assert_eq!(super::render_gpu(Some(&c0), &all, None, screens_on("card0")).unwrap().0, c0);
        // the boot card has none: the one with the screens draws
        let (p, why) = super::render_gpu(Some(&c0), &all, None, screens_on("card1")).unwrap();
        assert_eq!((p, why), (c1.clone(), "the GPU the screens are connected to (not the boot one)"));
        // nothing connected yet: the boot card
        assert_eq!(super::render_gpu(Some(&c1), &all, None, |_| false).unwrap().0, c1);
        assert_eq!(super::render_gpu(None, &all, None, |_| false).unwrap().0, c0);
        // the variable, by path or name; one that names no GPU is ignored
        assert_eq!(
            super::render_gpu(Some(&c0), &all, Some("card1"), screens_on("card0")).unwrap(),
            (c1.clone(), "YGGDRASIL_COMPOSITOR_GPU")
        );
        assert_eq!(super::render_gpu(Some(&c0), &all, Some("/dev/dri/card1"), screens_on("card0")).unwrap().0, c1);
        assert_eq!(super::render_gpu(Some(&c0), &all, Some("card7"), screens_on("card0")).unwrap().0, c0);
        assert_eq!(super::render_gpu(None, &[], None, |_| true), None);
    }

    #[test]
    fn a_screen_counts_when_one_connector_of_that_gpu_says_connected() {
        let t = std::env::temp_dir().join(format!("ygg-sysfs-{}", std::process::id()));
        for (dir, status) in [
            ("card0-DP-1", "disconnected"),
            ("card1-HDMI-A-1", "disconnected"),
            ("card1-DP-2", "connected\n"),
            ("card10-DP-1", "connected"),
        ] {
            std::fs::create_dir_all(t.join(dir)).unwrap();
            std::fs::write(t.join(dir).join("status"), status).unwrap();
        }
        let (zero, one, two) = (
            super::has_screen(std::path::Path::new("/dev/dri/card0"), &t),
            super::has_screen(std::path::Path::new("/dev/dri/card1"), &t),
            super::has_screen(std::path::Path::new("/dev/dri/card2"), &t),
        );
        std::fs::remove_dir_all(&t).unwrap();
        assert!(!zero && one && !two);
    }

    use super::*;

    #[test]
    fn a_key_from_the_far_end_of_a_stream_is_told_from_one_here() {
        assert!(streamed("libvirtualhid Keyboard") && streamed("Keyboard passthrough") && streamed("Sunshine keyboard"));
        assert!(!streamed("Razer DSV2 Pro") && !streamed("AT Translated Set 2 keyboard") && !streamed(""));
    }

    /// An unknown command is answered with every command: each word the control socket takes on hardware is named in USAGE.
    /// This backend's own, the tools' (wmctl.rs) and the common ones (control.rs) are the first words of the arms of their
    /// `command`, read from the source (as headless.rs's test does); `watch` is served before any command.
    #[test]
    fn the_usage_names_every_command() {
        let named: Vec<&str> = USAGE.split([',', ';', ':']).filter_map(|c| c.split_whitespace().next()).collect();
        let arms = |src: &'static str| -> Vec<&'static str> {
            let body = src.split_once("fn command(").expect("a command function").1;
            let body = body.split_once("\n}\n").expect("its end").0;
            body.lines().filter_map(|l| l.trim_start().strip_prefix("[\"")?.split('"').next()).collect()
        };
        let (own, tools, common) = (arms(include_str!("udev.rs")), arms(include_str!("wmctl.rs")), arms(include_str!("control.rs")));
        assert!(own.contains(&"switches") && tools.contains(&"clients") && common.contains(&"quit"), "the arms were read: {own:?}");
        let missing: Vec<&&str> =
            own.iter().chain(&tools).chain(&common).chain(&["watch", "frame-times", "next-keys"]).filter(|c| !named.contains(c)).collect();
        assert!(missing.is_empty(), "not in USAGE: {missing:?}");
    }

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn the_pointer_is_drawn_at_its_own_pixels() {
        // YGG-94: on a scaled screen the picture (already scaled) must come out at its own size, not scaled again
        for (scale, px) in [(1.0, 24u32), (1.25, 30), (1.5, 36), (2.0, 48), (1.25, 24), (1.75, 42)] {
            let pic = crate::pointer::Picture { w: px, h: px, hot: (0, 0), data: vec![] };
            let (src, size) = pointer_rect(&pic, scale);
            assert_eq!(src.size, (px as f64, px as f64).into());
            let shown = size.to_f64().to_physical(scale);
            assert!((shown.w - px as f64).abs() <= 1.0, "scale {scale}: {px} px shown as {}", shown.w);
        }
    }

    #[test]
    fn the_backend_is_chosen() {
        assert!(wanted(&v(&["--drm"])));
        assert!(wanted(&v(&["--backend", "drm"])));
        assert!(wanted(&v(&["--backend=udev"])));
        assert!(!wanted(&v(&["--backend", "headless"])));
        assert!(!wanted(&v(&[])));
    }

    /// An EDID made up for the test: manufacturer "YGG", product 0x1234, serial number 77; a monitor name descriptor, and one
    /// with a serial number in words.
    fn edid(name: Option<&str>, serial: Option<&str>) -> Vec<u8> {
        let mut e = vec![0u8; 128];
        e[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        let code = |c: u8| (c - b'A' + 1) as u16;
        let m = (code(b'Y') << 10) | (code(b'G') << 5) | code(b'G');
        e[8..10].copy_from_slice(&m.to_be_bytes());
        e[10..12].copy_from_slice(&0x1234u16.to_le_bytes());
        e[12..16].copy_from_slice(&77u32.to_le_bytes());
        for (tag, said, at) in [(0xfc, name, 72), (0xff, serial, 90)] {
            let Some(n) = said else { continue };
            let d = &mut e[at..at + 18];
            d[3] = tag;
            let mut text = n.as_bytes().to_vec();
            text.push(b'\n');
            text.resize(13, b' ');
            d[5..18].copy_from_slice(&text);
        }
        e
    }

    #[test]
    fn a_monitor_is_told_by_its_edid() {
        let monitor = |model: &str, words: &str| Monitor { make: "YGG".into(), model: model.into(), serial: (77, words.into()) };
        assert_eq!(parse_edid(&edid(Some("Test Screen"), Some("A1B2"))), Some(monitor("Test Screen", "A1B2")));
        assert_eq!(parse_edid(&edid(None, None)), Some(monitor("0x1234", "")), "no name: the product code; no serial in words");
        assert_eq!(parse_edid(&[0u8; 128]), None, "not an EDID");
        assert_eq!(parse_edid(&edid(None, None)[..100]), None, "too short");
    }

    #[test]
    fn a_monitor_s_lowest_rate_is_read_from_its_edid() {
        use super::lowest_rate;
        let range = |offsets: u8, low: u8, high: u8| {
            let mut e = edid(Some("Test Screen"), None);
            e[108 + 3..108 + 7].copy_from_slice(&[0xfd, offsets, low, high]);
            e
        };
        assert_eq!(lowest_rate(&range(0, 48, 144)), Some(48));
        // over 255 Hz: the highest alone 255 more, or both
        assert_eq!(lowest_rate(&range(2, 48, 105)), Some(48));
        assert_eq!(lowest_rate(&range(3, 1, 105)), Some(256));
        // (bits 2 and 3 are of the horizontal rates)
        assert_eq!(lowest_rate(&range(0b1100, 30, 120)), Some(30));
        // no such descriptor, a range that is none, no EDID
        assert_eq!(lowest_rate(&edid(Some("Test Screen"), None)), None);
        assert_eq!(lowest_rate(&range(0, 0, 144)), None);
        assert_eq!(lowest_rate(&range(0, 60, 60)), None);
        assert_eq!(lowest_rate(&range(0, 48, 144)[..100]), None);
        // a timing whose numbers look like the tag is no descriptor
        let mut timing = edid(None, None);
        timing[54..61].copy_from_slice(&[0x10, 0x20, 0, 0xfd, 0, 48, 144]);
        assert_eq!(lowest_rate(&timing), None);
    }

    #[test]
    fn a_screen_is_kept_a_quarter_over_its_lowest_rate() {
        use super::kept_period;
        let hz = |low, mode| 1.0 / kept_period(low, mode).as_secs_f64();
        for (low, mode, want) in [
            (Some(48), 144_000, 60.0),
            (Some(30), 120_000, 37.5),
            (Some(1), 120_000, 1.25),
            (None, 144_000, 60.0),
            // never faster than the mode
            (Some(48), 50_000, 50.0),
            (None, 30_000, 30.0),
            (Some(u32::MAX), 60_000, 60.0),
        ] {
            assert!((hz(low, mode) - want).abs() < 0.01, "{low:?} at {mode}: {} Hz", hz(low, mode));
        }
    }

    #[test]
    fn a_frame_is_sent_again_only_while_a_game_under_variable_refresh_stands_still() {
        use super::{kept_period, repeat_at, GAME_WAIT};
        let t0 = std::time::Instant::now();
        let ms = |n: u64| t0 + std::time::Duration::from_millis(n);
        let kept = kept_period(Some(48), 144_000);
        // variable refresh off, nothing in full screen or the lock on (`vrr_paced`): never, so no timer
        assert_eq!(repeat_at(false, Some(t0), Some(t0), kept, None), None);
        // no flip yet
        assert_eq!(repeat_at(true, None, Some(t0), kept, None), None);
        // one picture, drawn as the window opened
        assert_eq!(repeat_at(true, Some(t0), None, kept, None), Some(t0 + kept));
        // the game's next frame is waited for first, as the pointer waits for it
        assert_eq!(repeat_at(true, Some(ms(1)), Some(t0), kept, None), Some(t0 + GAME_WAIT));
        // then again and again, each counted from the flip before it
        let mut flip = t0 + GAME_WAIT;
        for _ in 0..10 {
            let next = repeat_at(true, Some(flip), Some(t0), kept, None).unwrap();
            assert_eq!(next - flip, kept);
            flip = next;
        }
        // a game that draws, if only 30 times a second, is never in time for one: it is always further off than the next frame
        for i in 1..60u64 {
            assert!(repeat_at(true, Some(ms(i * 33 + 2)), Some(ms(i * 33)), kept, None) > Some(ms((i + 1) * 33)));
        }
        // a pass that drew nothing holds the screen: after that, when it ends later
        let at = |held| repeat_at(true, Some(ms(100)), Some(t0), kept, Some(ms(held)));
        assert_eq!((at(130), at(110)), (Some(ms(130)), Some(ms(100) + kept)));
    }

    #[test]
    fn a_refused_high_priority_falls_back_to_the_default() {
        // granted: the high-priority context, the default one never made
        assert_eq!(with_fallback(|| Ok::<_, String>("high"), || panic!("not asked")), Ok("high"));
        // refused (Mesa fails the context when amdgpu says no): the default priority
        assert_eq!(with_fallback(|| Err("EGL_BAD_ALLOC".to_string()), || Ok("default")), Ok("default"));
        // neither: the default's own error
        assert_eq!(
            with_fallback(|| Err::<&str, _>("refused".to_string()), || Err("no context".to_string())),
            Err("no context".to_string())
        );
        // what each GPU's line says, granted or not
        assert_eq!(priority_words(Some(ContextPriority::High)), "GPU priority high");
        assert!(priority_words(Some(ContextPriority::Medium)).contains("high not granted"));
        assert!(priority_words(None).contains("not reported"));
    }

    #[test]
    fn the_pointer_leaves_the_cursor_plane_when_switched_off() {
        // YGGDRASIL_COMPOSITOR_CURSOR_PLANE (read with crate::switched_on): a cursor, which Smithay may put on a plane, or an
        // element like the rest, which no plane takes
        assert_eq!(pointer_kind(crate::switched_on(None)), Kind::Cursor);
        assert_eq!(pointer_kind(crate::switched_on(Some("0"))), Kind::Unspecified);
        assert_eq!(pointer_kind(crate::switched_on(Some("off"))), Kind::Unspecified);
    }

    #[test]
    fn a_panels_orientation_is_its_turn() {
        // the kernel's words (drm_connector.c's panel orientation enum) as wl_output's numbers, as KWin and Mutter turn them
        let n = |w: &str| panel_turn(w).map(crate::outputs::transform_number);
        assert_eq!(n("Normal"), Some(0));
        assert_eq!(n("Left Side Up"), Some(1));
        assert_eq!(n("Upside Down"), Some(2));
        assert_eq!(n("Right Side Up"), Some(3), "a Steam Deck's");
        assert_eq!(n("Sideways"), None);
    }

    #[test]
    fn a_mode_the_screen_cannot_have_leaves_it_as_it_is() {
        use super::mode_to_set;
        let m = |w: i32, h: i32, mhz: i32| Mode { size: (w, h).into(), refresh: mhz };
        // an ultrawide's own size at 60 (its EDID's first), 144 and 180, and a smaller size
        let offered = [m(3440, 1440, 59_973), m(3440, 1440, 144_000), m(3440, 1440, 180_000), m(2560, 1440, 59_951)];
        let now = offered[0];
        // nothing asked, or the mode the CRTC has: nothing to set
        assert_eq!(mode_to_set(None, now, None, &offered), None);
        assert_eq!(mode_to_set(Some(now), now, Some(offered[2]), &offered), None);
        // another of its modes: that one, also when asked within half a hertz of it
        assert_eq!(mode_to_set(Some(offered[1]), now, None, &offered), Some((offered[1], Ok(1))));
        assert_eq!(mode_to_set(Some(m(3440, 1440, 180_400)), now, None, &offered), Some((m(3440, 1440, 180_400), Ok(2))));
        // the mode the GPU refused at the set-up (scan) is not asked of it again: the screen stays as it is
        let refused = mode_to_set(Some(offered[2]), now, Some(offered[2]), &offered);
        assert!(matches!(refused, Some((w, Err(_))) if w == offered[2]), "{refused:?}");
        // that refusal holds for that mode only
        assert_eq!(mode_to_set(Some(offered[1]), now, Some(offered[2]), &offered), Some((offered[1], Ok(1))));
        // a mode the connector does not have (another size; a rate more than half a hertz off)
        assert!(matches!(mode_to_set(Some(m(3840, 1600, 60_000)), now, None, &offered), Some((_, Err(_)))));
        assert!(matches!(mode_to_set(Some(m(3440, 1440, 165_000)), now, None, &offered), Some((_, Err(_)))));
    }

    #[test]
    fn a_flip_is_told_after_two_seconds_and_then_every_ten() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert_eq!(super::flip_overdue(t0, None, at(0)), None);
        assert_eq!(super::flip_overdue(t0, None, t0 + Duration::from_millis(1999)), None);
        assert_eq!(super::flip_overdue(t0, None, at(2)), Some(Duration::from_secs(2)));
        // told at 2 s: quiet until 12 s
        assert_eq!(super::flip_overdue(t0, Some(at(2)), at(11)), None);
        assert_eq!(super::flip_overdue(t0, Some(at(2)), at(12)), Some(Duration::from_secs(12)));
        // a clock that went back is not a stuck flip
        assert_eq!(super::flip_overdue(at(5), None, at(1)), None);
    }

    #[test]
    fn a_failure_that_repeats_is_told_first_then_every_ten_seconds_with_how_many_came_since() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut r = super::Repeats::default();
        assert_eq!(r.failed(at(0)), Some(0), "the first is told");
        // a failing frame every 16 ms for ten seconds: quiet
        assert!((1..625).all(|i| r.failed(at(i * 16)).is_none()));
        assert_eq!(r.failed(at(10_000)), Some(624), "ten seconds on: told, with how many came since");
        assert_eq!(r.failed(at(10_016)), None);
        // a frame went through: the next failure is told at once, and the untold one is not counted on
        r.clear();
        assert_eq!(r.failed(at(10_032)), Some(0));
        assert_eq!(super::more_since(0), "");
        assert_eq!(super::more_since(624), " (624 more since the last told)");
    }
}
