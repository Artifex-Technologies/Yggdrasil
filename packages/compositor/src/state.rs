//! The compositor's state and the protocol handlers: windows (xdg-shell), panels and backgrounds (layer-shell), the screen locker
//! (ext-session-lock), idle detection (ext-idle-notify), and the usual seat, output and clipboard parts.

use smithay::backend::input::InputTime;
use std::time::Duration;

use crate::deco::{self, Bar, Hit, Key as BarKey};
use crate::draw::Fonts;
use crate::grabs::{ByButton, ByFinger, ByPen, DragGrab, Follow, Move, PressedButton, Resize};
use crate::guests::{self, Guest};
use crate::shortcuts::{self, Action, Binding, Mods};
use crate::switcher;
use crate::tiling::{self, Profile};
use crate::toplevels::Toplevels;
use crate::xwayland::Stretch;
use smithay::backend::input::{
    AbsolutePositionEvent, Axis, ButtonState, Device, Event, InputBackend, InputEvent, KeyboardKeyEvent, PointerAxisEvent,
    PointerButtonEvent, PointerMotionEvent, TabletToolDescriptor,
};
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::pixman::PixmanRenderer;
use smithay::backend::renderer::utils::on_commit_buffer_handler;
use smithay::desktop::{layer_map_for_output, LayerSurface, PopupKind, PopupManager, Space, Window, WindowSurfaceType};
use smithay::input::dnd::{DnDGrab, DndFocus, DndGrabHandler, DndTarget, GrabType, OfferData, Source};
use smithay::input::keyboard::{keysyms, FilterResult, KeyboardHandle, Keysym};
use smithay::input::pointer::Focus;
use smithay::input::pointer::{
    AxisFrame, ButtonEvent, CursorImageStatus, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
    GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, MotionEvent, PointerHandle,
    PointerTarget, RelativeMotionEvent,
};
use smithay::input::tablet::tool::{self as pen, TabletToolTarget};
use smithay::input::tablet::Tablet;
use smithay::input::touch::{FrameMarker, TouchTarget};
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::output::Output;
use smithay::reexports::calloop::{LoopHandle, LoopSignal};
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecoMode;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge;
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason, ObjectId};
use smithay::reexports::wayland_server::protocol::{
    wl_buffer, wl_data_source::WlDataSource, wl_output::WlOutput, wl_seat, wl_surface::WlSurface,
};
use smithay::reexports::wayland_server::{Client, DisplayHandle, Resource};
use smithay::utils::Rectangle;
use smithay::utils::{FrameExtents, IsAlive, Scale};
use smithay::utils::{Logical, Point, Serial, SERIAL_COUNTER};
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    get_parent, is_sync_subsurface, with_states, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
};
use smithay::wayland::idle_notify::{IdleNotifierHandler, IdleNotifierState};
use smithay::wayland::output::{OutputHandler, OutputManagerState};
use smithay::wayland::seat::WaylandFocus;
use smithay::wayland::selection::data_device::{DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler, WlOfferData};
use smithay::wayland::selection::SelectionHandler;
use smithay::wayland::session_lock::SessionLockManagerState;
use smithay::wayland::shell::wlr_layer::{Layer, LayerSurface as WlrLayerSurface, WlrLayerShellHandler, WlrLayerShellState};
use smithay::wayland::shell::xdg::decoration::{XdgDecorationHandler, XdgDecorationState};
use smithay::wayland::shell::xdg::{PopupSurface, PositionerState, ToplevelStateSet, ToplevelSurface, XdgShellHandler, XdgShellState};
use smithay::xwayland::xwm::XwmOfferData;
use smithay::xwayland::X11Surface;
use std::collections::HashMap;
use std::sync::Arc;

mod bar;
mod frames;
mod lock;
mod present;
mod stacking;
mod waiting;
pub use bar::STRIP_H;
pub use present::ShownFifo;
use stacking::Under;
use waiting::X11_WAIT;

smithay::render_elements! {
    /// What is drawn each frame: the programs' own pictures and the title bars the compositor adds.
    pub Elem<=GlesRenderer>;
    Surface = WaylandSurfaceRenderElement<GlesRenderer>,
    Bar = MemoryRenderBufferRenderElement<GlesRenderer>,
    /// a full screen X11 window, drawn with its alpha channel ignored (see xwayland.rs)
    Opaque = crate::xwayland::OpaqueElement,
    /// a window's picture with its corners rounded, its border's and shadow's pieces (look.rs)
    Clipped = crate::look::Clipped<GlesRenderer>,
    Piece = crate::look::Piece<GlesRenderer>,
    Strip = crate::look::Strip,
    /// the screen drawn through a colour filter's shader (filter.rs)
    Filter = crate::filter::FilterElement,
    /// another screen's picture (copies.rs)
    Copied = crate::copies::CopyElement<smithay::backend::renderer::gles::GlesTexture>,
}

smithay::render_elements! {
    /// The same for the software renderer of the headless backend (headless.rs): no shaders, so no opaque variant.
    pub PixElem<=PixmanRenderer>;
    Surface = WaylandSurfaceRenderElement<PixmanRenderer>,
    Bar = MemoryRenderBufferRenderElement<PixmanRenderer>,
    Clipped = crate::look::Clipped<PixmanRenderer>,
    Piece = crate::look::Piece<PixmanRenderer>,
    Strip = crate::look::Strip,
    Copied = crate::copies::CopyElement<crate::copies::PixTexture>,
}

impl Elem {
    /// How the compositor changes a program's picture while drawing it (look::Change), which keeps its buffer off the planes.
    pub fn change(&self) -> Option<crate::look::Change> {
        match self {
            Elem::Clipped(c) => c.change(),
            Elem::Opaque(o) => o.change(),
            Elem::Filter(_) => Some(crate::look::Change::Filtered),
            _ => None,
        }
    }

    /// What it is, for the log's line on why a full screen window is copied (udev.rs).
    pub fn kind(&self) -> &'static str {
        match self {
            Elem::Surface(_) => "a program's surface (a panel, a menu, a notification or a window's own)",
            Elem::Bar(_) => "a picture of the compositor's (a title bar or the pointer's)",
            Elem::Opaque(_) => "a full screen X11 window",
            Elem::Clipped(_) => "a window",
            Elem::Piece(_) => "a window's border, corner or shadow",
            Elem::Strip(_) => "a solid strip (a border or the window switcher)",
            Elem::Filter(_) => "the screen's picture through the color filter",
            Elem::Copied(_) => "another screen's picture",
            _ => "something else",
        }
    }
}

impl PixElem {
    /// The same for the software renderer's elements.
    pub fn change(&self) -> Option<crate::look::Change> {
        match self {
            PixElem::Clipped(c) => c.change(),
            _ => None,
        }
    }

    /// The same as Elem::kind.
    pub fn kind(&self) -> &'static str {
        match self {
            PixElem::Surface(_) => "a program's surface (a panel, a menu, a notification or a window's own)",
            PixElem::Bar(_) => "a picture of the compositor's (a title bar or the pointer's)",
            PixElem::Clipped(_) => "a window",
            PixElem::Piece(_) => "a window's border, corner or shadow",
            PixElem::Strip(_) => "a solid strip (a border or the window switcher)",
            _ => "something else",
        }
    }
}

/// A renderer the scene can be drawn with: the GPU one of the nested window (GLES) and the software one of the headless
/// backend (pixman). They differ only in how a window that must be drawn opaque is drawn.
pub trait Draw:
    smithay::backend::renderer::Renderer + smithay::backend::renderer::ImportAll + smithay::backend::renderer::ImportMem + Sized
{
    type Elem: smithay::backend::renderer::element::RenderElement<Self>
        + From<WaylandSurfaceRenderElement<Self>>
        + From<MemoryRenderBufferRenderElement<Self>>
        + From<crate::look::Piece<Self>>
        + From<crate::look::Strip>
        + From<crate::look::Clipped<Self>>;
    /// A window's elements, clipped to its rounded rectangle; `opaque` when its alpha channel must be ignored (a full screen
    /// X11 window, a game).
    fn window_elements(
        app: &mut App,
        renderer: &mut Self,
        els: Vec<WaylandSurfaceRenderElement<Self>>,
        opaque: bool,
        shape: crate::look::Shape,
    ) -> Vec<Self::Elem>;
    /// What a screen shows of its `elements` with the colour filter's `matrix` (none: no filter): drawn through the shader pass
    /// (filter.rs). Software drawing has no filter: the elements as they are.
    fn filtered(
        pass: &mut crate::filter::Screen,
        renderer: &mut Self,
        output: &Output,
        matrix: Option<[f64; 9]>,
        elements: Vec<Self::Elem>,
        clear: [f32; 4],
    ) -> Vec<Self::Elem>;
    /// What the screen `copy` shows as a copy of `source`, on black (copies.rs).
    fn copied(app: &mut App, renderer: &mut Self, kept: &mut crate::copies::Kept, copy: &Output, source: &Output) -> Vec<Self::Elem>;
}

impl Draw for GlesRenderer {
    type Elem = Elem;
    fn window_elements(
        app: &mut App,
        renderer: &mut Self,
        els: Vec<WaylandSurfaceRenderElement<Self>>,
        opaque: bool,
        shape: crate::look::Shape,
    ) -> Vec<Elem> {
        match opaque.then(|| app.opaque_shader(renderer)).flatten() {
            // (a game: never rounded)
            Some(program) => {
                els.into_iter().map(|e| Elem::Opaque(crate::xwayland::OpaqueElement::new(e, program.clone(), shape))).collect()
            }
            None => els.into_iter().map(|e| Elem::Clipped(crate::look::Clipped::new(e, shape))).collect(),
        }
    }

    fn filtered(
        pass: &mut crate::filter::Screen,
        renderer: &mut Self,
        output: &Output,
        matrix: Option<[f64; 9]>,
        elements: Vec<Elem>,
        clear: [f32; 4],
    ) -> Vec<Elem> {
        pass.through(renderer, output, matrix, elements, clear)
    }

    fn copied(app: &mut App, renderer: &mut Self, kept: &mut crate::copies::Kept, copy: &Output, source: &Output) -> Vec<Elem> {
        crate::copies::with_gles(app, renderer, kept, copy, source)
    }
}

impl Draw for PixmanRenderer {
    type Elem = PixElem;
    // no shader to ignore the alpha channel with; games do not run headless
    fn window_elements(
        _: &mut App,
        _: &mut Self,
        els: Vec<WaylandSurfaceRenderElement<Self>>,
        _: bool,
        shape: crate::look::Shape,
    ) -> Vec<PixElem> {
        els.into_iter().map(|e| PixElem::Clipped(crate::look::Clipped::new(e, shape))).collect()
    }

    fn filtered(
        _: &mut crate::filter::Screen,
        _: &mut Self,
        _: &Output,
        _: Option<[f64; 9]>,
        els: Vec<PixElem>,
        _: [f32; 4],
    ) -> Vec<PixElem> {
        els
    }

    fn copied(app: &mut App, renderer: &mut Self, kept: &mut crate::copies::Kept, copy: &Output, source: &Output) -> Vec<PixElem> {
        crate::copies::with_pixman(app, renderer, kept, copy, source)
    }
}

/// An output's size in logical coordinates (its mode divided by its scale).
pub fn logical_size(o: &Output) -> smithay::utils::Size<i32, Logical> {
    let scale = o.current_scale().fractional_scale();
    o.current_mode().map(|m| o.current_transform().transform_size(m.size.to_f64().to_logical(scale).to_i32_round())).unwrap_or_default()
}

/// An output's place and size in the space, in logical coordinates.
pub fn output_rect(o: &Output) -> Rectangle<i32, Logical> {
    Rectangle::new(o.current_location(), logical_size(o))
}
use smithay::backend::input::KeyState;
use smithay::input::keyboard::ModifiersState;
use smithay::wayland::shm::{ShmHandler, ShmState};
use smithay::wayland::viewporter::ViewporterState;

// every Smithay protocol state dispatches through its user data (Dispatch2)
smithay::delegate_dispatch2!(App);

/// How the renderer takes in a program's GPU picture (true when it could).
pub type DmabufImport = Box<dyn FnMut(&smithay::backend::allocator::dmabuf::Dmabuf) -> bool>;
/// Shows the pointer the way it should look.
pub type CursorHook = Box<dyn FnMut(&CursorImageStatus)>;
/// Whether a screen (by name) can have a mode now: Err with the reason when its GPU refuses it.
pub type ModeCheck = Box<dyn FnMut(&str, smithay::output::Mode) -> Result<(), String>>;
/// Puts the keyboards' lights (Num Lock, Caps Lock, Scroll Lock) as the locks are.
pub type LedSink = Box<dyn FnMut(smithay::input::keyboard::LedState)>;

/// How many times the full screen windows on a screen committed, and when the last time was (`App::game_commits`).
#[derive(Clone, Copy, Debug, Default)]
pub struct GameCommits {
    pub count: u64,
    pub last: Option<std::time::Instant>,
}

/// A screen's `GameCommits`, kept with its output.
struct GameCommitsOf(std::cell::Cell<GameCommits>);

/// Which screens changed since the backend last looked (`App::take_dirty`): every one, or only those listed; and whether a
/// program's commit changed them (`by_commit`), which a screen's hold after input never keeps back (pacing.rs).
#[derive(Debug, Default)]
pub struct Dirty {
    pub all: bool,
    /// `all` came from a commit too
    pub all_by_commit: bool,
    pub outputs: Vec<(Output, bool)>,
}

pub struct App {
    /// GPU pictures from programs (linux-dmabuf): the protocol's state, and how the renderer takes one in (set by the backend;
    /// None until then, when every import fails and programs fall back to shared memory).
    pub dmabuf_state: smithay::wayland::dmabuf::DmabufState,
    pub dmabuf_import: Option<DmabufImport>,
    /// Explicit sync (linux-drm-syncobj-v1, sync.rs): offered when the render GPU can wait on a timeline; None otherwise.
    pub syncobj_state: Option<smithay::wayland::drm_syncobj::DrmSyncobjState>,
    /// Surfaces that keep the screen awake (idle-inhibit: a video, a game): while any is alive, idle does not start.
    pub inhibitors: Vec<WlSurface>,
    // The protocol states named with a leading _ (here and further down) are only held: each owns its global (what programs
    // see advertised) and no handler reads it back.
    pub _idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState,
    pub primary_selection_state: smithay::wayland::selection::primary_selection::PrimarySelectionState,
    /// ext_data_control_v1 (YGG-719): the clipboard for tools without a window (wl-paste for the clipboard history, wl-copy),
    /// offered only to clients outside a sandbox. The middle-click selection is not part of it.
    pub data_control_state: smithay::wayland::selection::ext_data_control::DataControlState,
    pub _fractional_scale_state: smithay::wayland::fractional_scale::FractionalScaleManagerState,
    pub activation_state: smithay::wayland::xdg_activation::XdgActivationState,
    pub _cursor_shape_state: smithay::wayland::cursor_shape::CursorShapeManagerState,
    pub _tablet_state: smithay::wayland::tablet_manager::TabletManagerState,
    /// What the pointer should look like, for the backend to show (nested: the host window's cursor).
    pub cursor_hook: Option<CursorHook>,
    /// Switches to another virtual terminal (Ctrl+Alt+Fn): set by the hardware backend (udev.rs), which owns the session.
    pub vt_switch: Option<Box<dyn FnMut(i32)>>,
    /// Asks the backend whether a screen can have a mode now, before a program is told its change succeeded
    /// (wlr-output-management, `App::modes_taken`): the hardware backend test-commits it on the screen's CRTC (udev.rs), the
    /// headless one refuses the modes `refuse-mode` named. None: any mode goes.
    pub mode_check: Option<ModeCheck>,
    /// Wakes the drawing: the screen is drawn only when something changed (a program committed a picture, input, a setting).
    ping: smithay::reexports::calloop::ping::Ping,
    /// what changed since the backend last drew (`wake`, `wake_outputs`)
    dirty: std::cell::RefCell<Dirty>,
    /// the one clock every frame callback is timed by (CLOCK_MONOTONIC, the clock of the kernel's page-flip times)
    pub frame_clock: smithay::utils::Clock<smithay::utils::Monotonic>,
    pub display_handle: DisplayHandle,
    pub loop_signal: LoopSignal,
    pub space: Space<Window>,
    pub popups: PopupManager,
    /// The open menus that end with a press elsewhere, in the order they were opened (menus.rs).
    pub menus: Vec<PopupSurface>,
    pub output: Output,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub _output_manager_state: OutputManagerState,
    pub _viewporter_state: ViewporterState,
    /// wp_alpha_modifier_v1: a program has a whole surface drawn see-through without painting it anew, for a fade (the surface's
    /// element carries the factor, so the picture, its damage, what it covers and its way to a plane all go by it)
    pub _alpha_modifier_state: smithay::wayland::alpha_modifier::AlphaModifierState,
    /// games' relative motion and pointer locks (constraints.rs)
    pub _pointer_gestures_state: smithay::wayland::pointer_gestures::PointerGesturesState,
    pub _relative_pointer_state: smithay::wayland::relative_pointer::RelativePointerManagerState,
    pub _pointer_constraints_state: smithay::wayland::pointer_constraints::PointerConstraintsState,
    pub lock_state: SessionLockManagerState,
    /// wp_security_context_manager_v1: a sandbox (Flatpak, Limbo) makes a socket of its own whose clients see no privileged
    /// global; offered only to privileged clients, so a sandboxed one cannot make another (YGG-158).
    pub _security_context_state: smithay::wayland::security_context::SecurityContextState,
    /// zwp_virtual_keyboard_v1 (an on-screen keyboard such as wvkbd, YGG-159), offered only to clients outside a sandbox.
    pub _virtual_keyboard_state: smithay::wayland::virtual_keyboard::VirtualKeyboardManagerState,
    pub vkeys: VirtualKeys,
    /// A window is being moved by the pointer or a finger (grabs.rs): the control socket's watchers hear it (YGG-145).
    pub moving: bool,
    /// The window being moved or resized by the pointer or a finger (grabs.rs): it is drawn where the hand puts it, not
    /// animated after it; every other window animates as usual (YGG-144).
    pub by_hand: Option<Window>,
    pub idle_state: IdleNotifierState<Self>,
    pub seat: Seat<Self>,
    pub keyboard: KeyboardHandle<Self>,
    pub pointer: PointerHandle<Self>,
    pub pointer_location: Point<f64, Logical>,
    /// What the pointer was last told is under it, and that surface's origin (`renew_pointer`).
    pub pointed: Option<(PtrFocus, Point<f64, Logical>)>,
    /// It was told of an X11 window whose place the X server had not taken yet, or XWayland dropped it (constraints.rs): told once
    /// more when that is over.
    pub pointed_early: bool,
    /// Where that X11 window was then, and when it was told (`renew_pointer`).
    pointed_in: Option<(Point<i32, Logical>, std::time::Instant)>,
    /// The X server may have the mouse elsewhere since it was told: a finger took XWayland's only pointer along, or the window moved
    /// right after. Told once more before the next press.
    pub pointed_unsure: bool,
    /// How XWayland stretched the X11 window that heard it (with a button held: the one that got the press).
    pub pointed_stretch: Option<Stretch>,
    /// Since when it waits for the X server to take the place of an X11 window that came under it.
    x11_since: Option<std::time::Instant>,
    /// What the mouse, a finger or a keyboard did that waits for the X server (state/waiting.rs).
    waiting: waiting::Waiting,
    /// The session is locked: only the lock surfaces are shown (one per output) and they alone get input.
    pub locked: bool,
    /// Who holds the lock, its surfaces and the answer it waits for (state/lock.rs).
    pub lock: lock::Lock,
    /// Tell logind when the session locks and unlocks (its LockedHint, which the lights service follows to pause drawn
    /// effects, YGG-227): only the hardware backend sets it, so a headless or nested compositor never marks the session it
    /// runs inside as locked.
    pub tell_logind: bool,
    opened: usize,
    /// Where a window was (and how big) before it was maximized or made full screen.
    saved: Vec<(WlSurface, Rectangle<i32, Logical>)>,
    /// Windows hidden with minimize (still alive, listed to shell programs, brought back with activate).
    pub minimized: Vec<Window>,
    pub toplevels: Toplevels,
    /// ext-workspace: the programs that asked for the workspaces
    pub workspaces: crate::workspaces::Workspaces,
    /// Copies of the screen asked for (wlr-screencopy, screencopy.rs) and outputs switched off (outputpower.rs).
    pub screencopy: crate::screencopy::Screencopy,
    pub power: crate::outputpower::OutputPower,
    /// The first tap on the touchscreen while its screen is off (touch.rs, YGG-102): a second within `DOUBLE_TAP` wakes it.
    pub touch_wake_at: Option<std::time::Instant>,
    /// Fingers that went down on a screen that was off: their moves and lifts reach no program either.
    pub touch_swallowed: Vec<smithay::backend::input::TouchSlot>,
    /// The fingers down on the touchscreen now (touch.rs): a finger's drag draws its icon at its finger, and a program moves,
    /// resizes or drags only with a finger still down.
    pub fingers: Vec<crate::touch::Finger>,
    /// The pen near the glass, and who hears it (pen.rs).
    pub pen: crate::pen::Pen,
    pub bindings: Vec<Binding>,
    /// Who is told the next keys (nextkeys.rs), and the keys told that are still down.
    pub next_keys: Option<crate::nextkeys::NextKeys>,
    pub keys_told: Vec<u32>,
    /// A modifier key with a tap binding went down and nothing else was pressed since (its key code and what letting go does):
    /// Super on its own opens the start menu, Ctrl on its own is a tap of Find my mouse.
    pub tap: Option<(u32, Action)>,
    /// Sticky, slow, bounce and mouse keys (accesskeys.rs).
    pub access: crate::accesskeys::AccessKeys,
    /// The keys held down, as what they act (input.conf's `key.N`).
    pub acting: yggdrasil_wm::acting::Acting,
    /// The panel listens on its connection to the control socket (control.rs); the lines it is to be told at the end of this pass
    /// of the loop.
    pub panel_hears: bool,
    pub for_panel: Vec<&'static str>,
    /// The key of a repeating binding held down now (its code and a number of its own: the repeat timer of an older press stops).
    repeating: Option<(u32, u64)>,
    repeat_serial: u64,
    /// Minimized windows shown over the desktop (Super+Shift+M): still minimized, on show.
    peek: Vec<WlSurface>,
    /// Keys whose press was taken by a shortcut: their release is not passed on either.
    taken: Vec<u32>,
    /// The modifiers that were pressed while the screens were off and are still held (`in_the_dark`).
    dark_mods: Vec<u32>,
    /// What the shortcuts asked for while the keyboard handler was busy.
    queued: Vec<Action>,
    /// The Wayland socket programs started by shortcuts connect to.
    pub socket: String,
    fonts: Option<Fonts>,
    bars: HashMap<WlSurface, Bar>,
    /// Where each decorated window's controls go and when its top strip is looked at next (corners.rs, state/bar.rs).
    corners: HashMap<WlSurface, crate::corners::Corner>,
    /// When the compositor is woken next to look at a window's top strip (one timer for all of them).
    corner_timer: Option<std::time::Instant>,
    /// Windows that have a title bar drawn by the compositor (they asked for server-side decoration).
    decorated: Vec<WlSurface>,
    decorate_all: bool,
    bar_hover: Option<(WlSurface, Hit)>,
    /// The window button that the mouse button went down on and is held on: it does what it is for when that is let go there.
    pub bar_pressed: Option<(WlSurface, Hit)>,
    /// The guest's window whose tag the pointer is on (guests.rs), and the tags' pictures.
    tag_hover: Option<WlSurface>,
    tags: guests::Tags,
    last_click: Option<(Duration, WlSurface)>,
    pub _decoration_state: XdgDecorationState,
    /// Windows, most recently used first (for the switcher).
    focus_order: Vec<WlSurface>,
    /// Hidden windows asked to close, and when: their frame requests are answered for a while (`frames_to_close_in`).
    close_frames: Vec<(WlSurface, std::time::Instant)>,
    /// Windows in the order they were opened (tiling follows it).
    opened_at: Vec<WlSurface>,
    /// The Alt+Tab switcher while it is open (switcher.rs): its cards in order, the chosen one, its screen and pictures.
    pub switcher: Option<switcher::Switcher>,
    /// The modifiers held down to keep the switcher open (those of the Tab binding): letting go of one picks the window.
    switcher_hold: Mods,
    /// The mouse buttons down now, each with whether its release is taken too: the switcher took its press, or the session
    /// locked or unlocked meanwhile (`let_go_of_input`).
    buttons: Vec<(u32, bool)>,
    /// While the switcher is open no program has the keyboard: what gets it back when the switcher closes with no window chosen
    /// (what had it when it opened, or what was given it meanwhile: `give_keyboard`).
    switcher_back: Option<WlSurface>,
    /// The hint while it shows (switcher.rs): Alt+Tab with no window open, Win+Tab; None (nothing kept or timed) otherwise.
    pub hint: Option<switcher::Hint>,
    /// Which modifiers sticky keys hold, while they hold any (accesskeys.rs).
    pub held_sign: Option<switcher::HeldSign>,
    current_ws: usize,
    /// How many workspaces there are now: `WORKSPACES_KEPT` and the ones made past them (at most `WORKSPACES`).
    ws_count: usize,
    /// The workspace profiles from workspaces.conf, and what was chosen for the workspaces that ask.
    ws_conf: tiling::Conf,
    asked: [Option<Profile>; WORKSPACES],
    /// Windows the user set floating on a tiling workspace.
    floating: Vec<WlSurface>,
    /// The profile question: (workspace, chosen card), and its picture.
    pub chooser: Option<(usize, usize)>,
    chooser_art: Option<((usize, usize), MemoryRenderBuffer)>,
    asked_at_start: bool,
    /// workspaces.conf's, shortcuts.conf's and opaque.conf's stamps as last read (configs.rs)
    conf_stamps: (crate::configs::Stamp, crate::configs::Stamp, crate::configs::Stamp),
    /// The wait between the config files' watch seeing a change and reload_config (configs.rs).
    pub config_wait: crate::configs::Wait,
    /// Programs always drawn opaque (opaque.conf, one app id per line: games that fill their alpha channel with junk), besides
    /// the ones recognised as games (xwayland::is_game).
    pub opaque_apps: Vec<String>,
    /// Windows on other workspaces: where they were, and which workspace they are on.
    parked: Vec<(Window, usize, Point<i32, Logical>)>,
    /// X11 windows snapped to a half of the screen (a Wayland window keeps that in its xdg state; X11 has no such state).
    x11_snapped: Vec<WlSurface>,
    /// New windows not yet placed: they are centred in the free room once their first picture says how big they are.
    unplaced: Vec<WlSurface>,
    /// The free room of each output (what the bar and the dock leave) when windows were last kept clear of them.
    clear_zones: Vec<Rectangle<i32, Logical>>,
    /// the X11 windows already said in the journal to be left over the bar because they cover their screen (keep_clear)
    left_alone: std::collections::HashSet<u32>,
    /// X11 programs (xwayland.rs): the window manager once XWayland is ready, its display number (DISPLAY=:n), and the X11
    /// menus and tooltips now shown (override-redirect windows: drawn where they ask, on top, never given the keyboard).
    pub xwm: Option<smithay::xwayland::X11Wm>,
    pub x11_display: Option<u32>,
    /// The display's sockets while no X11 program has connected yet (XWayland starts on them then: xwayland.rs, start).
    pub x11_sockets: Option<smithay::xwayland::X11Sockets>,
    /// The watches on those sockets, which all go when the first X11 program connects (xwayland.rs, watch).
    pub x11_watches: Vec<smithay::reexports::calloop::RegistrationToken>,
    /// The running XWayland's event source: removed when XWayland has gone away, which lets its display go (xwayland.rs).
    pub xwayland_source: Option<smithay::reexports::calloop::RegistrationToken>,
    /// GTK's settings.ini's stamp as last seen (configs.rs): XSETTINGS are published again when it changes (reload_config).
    gtk_ini_stamp: crate::configs::Stamp,
    /// The second connection to XWayland, on a thread of its own: the active X11 window, programs' own icons and WM_STATE
    /// (x11asked.rs).
    pub x11_reader: Option<crate::x11asked::Reader>,
    /// the X11 window last marked active (_NET_ACTIVE_WINDOW), while one has the keyboard
    pub x11_active: Option<u32>,
    pub xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState,
    pub overlays: Vec<X11Surface>,
    /// one of them came: they are drawn in the X server's order (`x11_stack`)
    pub overlays_came: bool,
    /// one stacked itself anew a moment ago: if it does so again, that waits
    pub overlays_rest: bool,
    /// the control socket's `frame-times NAME` streams: who watches which screen's flips (frametimes.rs)
    pub frame_times: crate::frametimes::Watchers,
    /// XWayland as a Wayland client: its client scale is the scale X11 programs draw at (xwayland.rs, follow_scale).
    pub xwayland_client: Option<smithay::reexports::wayland_server::Client>,
    /// xwayland.conf's stamp, as `reload_config` last saw it (configs.rs).
    xwayland_conf_stamp: crate::configs::Stamp,
    pub loop_handle: LoopHandle<'static, App>,
    /// The shader that draws full screen X11 windows opaque, made the first time one is drawn (None if it failed to build).
    opaque_shader: Option<Option<smithay::backend::renderer::gles::GlesTexProgram>>,
    /// Seconds without pointer motion after which the pointer is hidden (0: never), as Yggdrasil's tools set it (yggdrasil-idle
    /// while the screen is dimmed). Headless the pointer is then left out of the screen's
    /// picture (pointer.rs); nested, the host window draws the pointer and nothing is hidden.
    pub pointer_timeout: f64,
    /// A timer waits for the moment the resting pointer hides (`arm_pointer_hide`).
    pointer_hide_armed: bool,
    /// the timer that sends overdue frame callbacks is armed (frames.rs)
    frame_fallback: std::cell::Cell<bool>,
    /// wp_presentation, and wp_fifo_v1 and wp_commit_timing_v1 unless YGGDRASIL_COMPOSITOR_FIFO=0 leaves those two out
    /// (YGG-154, present.rs); a sandboxed program gets them too (a Flatpak game needs them)
    pub _presentation_state: smithay::wayland::presentation::PresentationState,
    pub _fifo_state: Option<smithay::wayland::fifo::FifoManagerState>,
    pub _commit_timing_state: Option<smithay::wayland::commit_timing::CommitTimingManagerState>,
    /// the surfaces that use fifo, commit timing or presentation feedback, and those of them out of sight at the slow pass's
    /// last tick (present.rs)
    paced: Vec<WlSurface>,
    hidden_before: Vec<WlSurface>,
    /// the timer for timed commits: when it fires (CLOCK_MONOTONIC) and its token (present.rs)
    commit_timer: Option<(Duration, smithay::reexports::calloop::RegistrationToken)>,
    /// another terminal has the screens (the hardware backend's session is paused): nothing is shown
    pub session_paused: bool,
    /// wp_tearing_control_v1: a program may ask for its frames to tear (YGG-157, tearing.rs); a sandboxed one too
    pub _tearing_control_state: smithay::wayland::tearing_control::TearingControlState,
    /// display.conf's switch for tearing (`tearing = off`), read again as the file changes
    pub tearing: bool,
    /// The magnifier: the screen under the pointer drawn this many times larger about the pointer (1: off; up to 8).
    pub zoom: f64,
    /// The pointer's theme and size as Yggdrasil's tools set it on the running compositor (ygg-theme); None: the files' (pointer.rs).
    pub cursor_theme: Option<(String, u32)>,
    /// Settings > Peripherals' mouse and keyboard settings (input.rs) and their file's stamp as last seen (configs.rs).
    pub input: yggdrasil_wm::input::InputConf,
    /// The locks' lights as they were last told to the keyboards, and what tells them (the hardware backend; None headless).
    pub leds: smithay::input::keyboard::LedState,
    pub led_sink: Option<LedSink>,
    /// The keymap or the locked modifiers are being set anew (`keeping_locks`): the locks' passing state is neither shown on
    /// the lights nor kept by Remember.
    pub leds_held: bool,
    /// the hardware backend's input devices (udev.rs), for `devices` and `input`; empty on the other backends
    pub input_devices: Vec<crate::input::DeviceInfo>,
    input_stamp: crate::configs::Stamp,
    /// The pointer the compositor draws (pointer.rs): what programs asked it to look like, when it last moved, the theme's pictures.
    pub cursor: crate::pointer::Pointer,
    /// A drag and drop a program started with the button held (a file dragged out of Minos): while it lasts the pointer is a
    /// closed hand whatever the windows under it ask for, and the drag's icon is drawn under the pointer.
    pub pointer_drag: Option<Drag>,
    /// One a program that hears the pen itself started with its tip (pen.rs): the same look, at the pen.
    pub pen_drag: Option<Drag>,
    /// One a program started with a finger (that finger's slot): its icon is drawn under the finger, and the pointer keeps its
    /// own look. Each device's drag is its own: the mouse, the pen and a finger can drag at once, and each drag ends on its own.
    pub finger_drag: Option<(smithay::backend::input::TouchSlot, Drag)>,
    /// Whose drag a call through a drag's grab is for (grabs.rs, `DragGrab`): the pointer's, the pen's, a finger's, or None
    /// outside one.
    pub drag_by: Option<GrabType>,
    /// The standard window list (ext-foreign-toplevel-list; its handles are kept in toplevels.rs) and the window and screen
    /// copies of ext-image-copy-capture (capture.rs: the panel's previews; headless only).
    pub toplevel_list: smithay::wayland::foreign_toplevel_list::ForeignToplevelListState,
    pub capture: crate::capture::Capture,
    /// The keyboard layout and variant in use: the system's (keymap.rs), or one set from outside (the installer's try-out);
    /// None: xkb's default.
    pub kb_layout: Option<(String, String)>,
    /// The system's keyboard files' stamps (keymap.rs, configs.rs) as last seen: a change brings their layout in.
    kb_stamps: [crate::configs::Stamp; 2],
    /// Where programs' windows were when their last one closed (places.rs: the session's window-places).
    places: std::collections::BTreeMap<String, crate::places::Rect>,
    /// Writes that list and Num Lock's state, on a thread of its own.
    pub kept: crate::kept::Kept,
    /// Windows that opened on a screen set to tile (they tile there, as the session's `tile-on-SCREEN` rules), and those
    /// screens (~/.config/yggdrasil/tiling, Settings > Displays) with the file's stamp as last seen (configs.rs).
    screen_tiled: Vec<WlSurface>,
    tiling_screens: Vec<String>,
    tiling_stamp: crate::configs::Stamp,
    /// The main display chosen in Settings > Displays (yggdrasil_conf::display), and its file's stamp as last seen (configs.rs).
    pub main_choice: Option<yggdrasil_conf::display::MainDisplay>,
    main_stamp: crate::configs::Stamp,
    /// The screens, on or off, their settings and wlr-output-management (outputs.rs). Headless only: nested has its window.
    pub heads: crate::outputs::Heads,
    /// The session's window look (look.rs): border, rounding, shadow, gaps, animations; its pictures per scale; the clock the
    /// animations run on; closing windows still shrinking away.
    pub look: crate::look::Look,
    art: crate::look::ArtCache,
    /// The same for the windows of Limbo's guests, by their colour (guests.rs).
    guest_art: HashMap<[u8; 3], crate::look::ArtCache>,
    /// appearance.conf's and panel.conf's stamps as last read (configs.rs)
    look_stamps: [crate::configs::Stamp; 2],
    pub clock: crate::look::Clock,
    /// the screens' colour matrices (ctm.rs: Night Light)
    pub ctm: crate::ctm::Ctm,
    /// the colour filter every screen is drawn through (panel.conf, Settings > Accessibility; filter.rs)
    pub filter: yggdrasil_conf::ColorFilter,
    /// Super on its own opens the start menu over a full screen window too (panel.conf's `start_over_fullscreen`).
    start_over_fullscreen: bool,
    /// Three fingers up and down on a touchpad open and close it (`start_swipe`), and the swipe going on now (gestures.rs).
    pub start_swipe: bool,
    pub swipe: crate::gestures::Swipe,
    pub closing: Vec<crate::look::Closing>,
    /// The backend takes a closing window's last picture from the screen (headless); without that there is no closing animation.
    pub pictures_of_closing: bool,
}

/// A drag and drop a program started, with the button or a finger: the picture the program gave for it (its icon) and where
/// that sits from the pointer's hotspot or the finger (the program's own offsets, added up as it commits them).
pub struct Drag {
    pub icon: Option<WlSurface>,
    pub offset: Point<i32, Logical>,
}

impl Drag {
    /// A drag starting now with `icon`: the offset its first picture was committed with (before the drag began).
    fn new(icon: Option<WlSurface>) -> Drag {
        let offset = icon.as_ref().and_then(buffer_delta).unwrap_or_default();
        Drag { icon, offset }
    }

    /// `surface` committed: when it is this drag's icon, a move its program made (wl_surface.offset) moves it from the pointer
    /// or finger.
    fn committed(&mut self, surface: &WlSurface) {
        if self.icon.as_ref() == Some(surface) {
            if let Some(d) = buffer_delta(surface) {
                self.offset += d;
            }
        }
    }
}

/// The offset a surface's last picture was committed with (wl_surface.offset), taken: each is counted once.
fn buffer_delta(surface: &WlSurface) -> Option<Point<i32, Logical>> {
    with_states(surface, |st| st.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take())
}

/// How many workspaces there are.
pub const WORKSPACES: usize = tiling::WORKSPACES;
pub const WORKSPACES_KEPT: usize = tiling::WORKSPACES_KEPT;

/// How long a hidden window asked to close has its frame requests answered (`App::frames_to_close_in`).
const CLOSE_FRAMES: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Set when the client came in through a sandbox's security-context socket (wp_security_context_v1, YGG-158).
    pub security_context: Option<smithay::wayland::security_context::SecurityContext>,
}

/// The modifiers `after` with Num Lock and Caps Lock as they were `before` (`App::keeping_locks`); None when they already are.
pub fn locks_kept(
    after: smithay::input::keyboard::ModifiersState,
    before: &smithay::input::keyboard::ModifiersState,
) -> Option<smithay::input::keyboard::ModifiersState> {
    if after.num_lock == before.num_lock && after.caps_lock == before.caps_lock {
        return None;
    }
    Some(smithay::input::keyboard::ModifiersState { num_lock: before.num_lock, caps_lock: before.caps_lock, ..after })
}

/// Whether a client may see the privileged globals (screen capture, window lists, output and colour control, layers, the
/// lock, the clipboard without a window): every client except those that came in through a sandbox's security-context socket (YGG-158). A client whose data
/// is not ours (none today) counts as ours.
pub fn privileged(client: &Client) -> bool {
    client.get_data::<ClientState>().is_none_or(|c| c.security_context.is_none())
}
impl ClientData for ClientState {
    fn initialized(&self, _: ClientId) {}
    fn disconnected(&self, _: ClientId, _: DisconnectReason) {}
}

/// Virtual keyboards (YGG-159): a virtual keyboard's key codes mean something only in its own keymap, so the seat takes that
/// keymap while it types, and the configured one again at the next key from a real keyboard (or when it goes).
#[derive(Default)]
pub struct VirtualKeys {
    /// The virtual keyboard whose keymap the seat has now; None: the configured one.
    pub active: Option<smithay::input::keyboard::KeyboardSource>,
    /// The configured keymap, kept while a virtual keyboard's is in use.
    pub configured: Option<smithay::input::keyboard::KeymapFile>,
    /// Every virtual keyboard there is, and the program it belongs to.
    pub clients: Vec<(smithay::input::keyboard::KeyboardSource, ClientId)>,
}

impl smithay::wayland::virtual_keyboard::VirtualKeyboardHandler for App {
    /// A virtual keyboard's keys go the way a real keyboard's do (the focused window, the shortcuts, idle), with its own keymap;
    /// only switching to another virtual terminal is a real keyboard's alone.
    fn process_virtual_keyboard_event(&mut self, event: InputEvent<smithay::wayland::virtual_keyboard::VirtualKeyboardBackend>) {
        use smithay::wayland::virtual_keyboard::VirtualKeyboardSpecialEvent as Special;
        if self.waits(None) {
            return self.later(move |app| app.process_virtual_keyboard_event(event));
        }
        match event {
            InputEvent::Keyboard { event } => {
                self.virtual_keymap(&event.device());
                self.key_from(event.device().source(), false, event.key_code(), event.state(), event.time());
            }
            InputEvent::Special(Special::Modifiers { device, mods_depressed, mods_latched, mods_locked, group }) => {
                self.virtual_keymap(&device);
                // its locked modifiers apply, but Num Lock and Caps Lock stay the seat's: an on-screen keyboard (wtype, wvkbd)
                // sends none locked, which would otherwise turn them off (and Remember keep Num Lock off)
                let keyboard = self.keyboard.clone();
                self.keeping_locks(|app| {
                    keyboard.with_xkb_state(app, |mut c| c.set_modifier_mask(mods_depressed, mods_latched, mods_locked, group))
                });
            }
            // the keymap in use changed: the new one is taken now
            InputEvent::Special(Special::KeymapChanged { device }) if self.vkeys.active == Some(device.source()) => {
                self.vkeys.active = None;
                self.virtual_keymap(&device);
            }
            InputEvent::DeviceAdded { device } => self.vkeys.clients.extend(device.client().map(|c| (device.source(), c.id()))),
            InputEvent::DeviceRemoved { device } => {
                self.vkeys.clients.retain(|(of, _)| *of != device.source());
                if self.vkeys.active == Some(device.source()) {
                    self.configured_keymap_back();
                }
            }
            _ => {}
        }
    }
}

/// Opens the start menu, or closes it, for a panel that does not listen to the compositor.
pub const START: &str = "yggdrasil-panelctl start";

impl App {
    /// The seat takes a virtual keyboard's keymap (the configured one kept); one that sent none types with the configured one.
    fn virtual_keymap(&mut self, device: &smithay::wayland::virtual_keyboard::VirtualKeyboardDevice) {
        if self.vkeys.active == Some(device.source()) {
            return;
        }
        let Some(map) = device.keymap() else {
            self.configured_keymap_back();
            return;
        };
        let keyboard = self.keyboard.clone();
        if self.vkeys.configured.is_none() {
            self.vkeys.configured = Some(keyboard.keymap_file());
        }
        match self.keeping_locks(|app| keyboard.set_keymap_from_keymap_file(app, map)) {
            Ok(()) => self.vkeys.active = Some(device.source()),
            Err(e) => eprintln!("yggdrasil-compositor: a virtual keyboard's keymap could not be used: {e:?}"),
        }
    }

    /// The configured keymap again, after a virtual keyboard's.
    fn configured_keymap_back(&mut self) {
        self.vkeys.active = None;
        if let Some(map) = self.vkeys.configured.take() {
            let keyboard = self.keyboard.clone();
            if let Err(e) = self.keeping_locks(|app| keyboard.set_keymap_from_keymap_file(app, map)) {
                eprintln!("yggdrasil-compositor: the keymap could not be put back: {e:?}");
            }
        }
    }

    /// The configured keymap was set anew (a layout chosen, a reload): it is the one a virtual keyboard gives way to.
    pub fn keymap_configured(&mut self) {
        self.vkeys = VirtualKeys::default();
    }

    /// Runs `change`, a new keymap or new locked modifiers for the seat, keeping Num Lock and Caps Lock as they were: Smithay
    /// starts a new keymap with every lock off, and a virtual keyboard's modifiers seldom have them. Meanwhile the lights and
    /// Remember (`led_state_changed`) wait, so neither sees the locks' passing state; afterwards they are told what changed.
    pub fn keeping_locks<T>(&mut self, change: impl FnOnce(&mut App) -> T) -> T {
        let keyboard = self.keyboard.clone();
        let before = keyboard.modifier_state();
        let leds_before = self.leds;
        self.leds_held = true;
        let out = change(self);
        if let Some(mods) = locks_kept(keyboard.modifier_state(), &before) {
            if keyboard.set_modifier_state(mods) != 0 {
                keyboard.advertise_modifier_state(self);
            }
        }
        self.leds_held = false;
        self.leds = leds_before;
        let leds = keyboard.led_state();
        if leds != leds_before {
            let seat = self.seat.clone();
            smithay::input::SeatHandler::led_state_changed(self, &seat, leds);
        }
        out
    }
}

impl smithay::wayland::security_context::SecurityContextHandler for App {
    /// A sandbox made a socket of its own: every client that connects through it is marked with the context, and so sees no
    /// privileged global. The socket closes when the sandbox hangs up its close_fd (Smithay's listener source).
    fn context_created(
        &mut self,
        source: smithay::wayland::security_context::SecurityContextListenerSource,
        context: smithay::wayland::security_context::SecurityContext,
    ) {
        let added = self.loop_handle.insert_source(source, move |stream, _, app: &mut App| {
            let data = ClientState { security_context: Some(context.clone()), ..ClientState::default() };
            if let Err(e) = app.display_handle.insert_client(stream, Arc::new(data)) {
                eprintln!("yggdrasil-compositor: a sandboxed client could not be added: {e}");
            }
        });
        if let Err(e) = added {
            eprintln!("yggdrasil-compositor: a sandbox's socket could not be watched: {e}");
        }
    }
}

/// Whether the program of `s` is being taken down. libwayland ends a program's objects one after another, with our `destroyed`
/// handlers called in between, and the others still look alive then; an event that names one of them (enter, leave, a finger
/// down) would end the compositor with the program: its bindings find no such program any more and panic, in a callback that
/// cannot unwind. The keyboard, the pointer and the fingers ask here before they tell a surface anything of the kind, so no
/// handler has to know which surface it may still give them to.
fn going(s: &WlSurface) -> bool {
    s.is_alive() && s.client().is_none()
}

/// Who has the keyboard: a Wayland surface (a window, a panel, the locker), or an X11 window. An X11 window needs more than its
/// surface: the X server must also be told which of its windows has the focus, or XWayland passes the keys to none of them
/// (Smithay's X11Surface does that, then hands the keys to its surface).
// X11Surface is large on Smithay main (432 bytes); there is one focus per seat, so boxing it would buy nothing
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum KbFocus {
    Wl(WlSurface),
    X11(X11Surface),
}

impl KbFocus {
    /// The surface that receives the keys (an X11 window's own surface).
    pub fn surface(&self) -> Option<WlSurface> {
        match self {
            KbFocus::Wl(s) => Some(s.clone()),
            KbFocus::X11(x) => x.wl_surface(),
        }
    }

    /// Its program is being taken down: it is told nothing (`going`).
    fn going(&self) -> bool {
        self.surface().is_some_and(|s| going(&s))
    }
}

impl IsAlive for KbFocus {
    fn alive(&self) -> bool {
        match self {
            KbFocus::Wl(s) => s.alive(),
            KbFocus::X11(x) => x.alive(),
        }
    }
}

impl WaylandFocus for KbFocus {
    fn wl_surface(&self) -> Option<std::borrow::Cow<'_, WlSurface>> {
        match self {
            KbFocus::Wl(s) => Some(std::borrow::Cow::Borrowed(s)),
            KbFocus::X11(x) => WaylandFocus::wl_surface(x),
        }
    }
}

impl smithay::input::keyboard::KeyboardTarget<App> for KbFocus {
    fn enter(&self, seat: &Seat<App>, data: &mut App, keys: Vec<smithay::input::keyboard::KeysymHandle<'_>>, serial: Serial) {
        let told = !self.going();
        match self {
            KbFocus::Wl(s) => {
                if told {
                    smithay::input::keyboard::KeyboardTarget::enter(s, seat, data, keys, serial);
                }
                // no X11 window is active now (Wine stops reading the keys of a game that lost the focus)
                if data.x11_active.take().is_some() {
                    if let Some(r) = &data.x11_reader {
                        r.activate(0);
                    }
                }
            }
            KbFocus::X11(x) => {
                if told {
                    smithay::input::keyboard::KeyboardTarget::enter(x, seat, data, keys, serial);
                }
                // marked active and given the X input focus, as EWMH window managers do (x11asked.rs)
                data.x11_active = Some(x.window_id());
                if let Some(r) = &data.x11_reader {
                    r.activate(x.window_id());
                }
            }
        }
    }
    fn leave(&self, seat: &Seat<App>, data: &mut App, serial: Serial) {
        // (`focus_changed` is not called when nobody gets it)
        data.menus_see_keyboard(None);
        let told = !self.going();
        match self {
            KbFocus::Wl(s) if told => smithay::input::keyboard::KeyboardTarget::leave(s, seat, data, serial),
            KbFocus::Wl(_) => {}
            KbFocus::X11(x) => {
                // before Smithay's release of the X focus, so a focus the second connection gives late is not left (YGG-258)
                if let Some(r) = &data.x11_reader {
                    r.left();
                }
                if told {
                    smithay::input::keyboard::KeyboardTarget::leave(x, seat, data, serial)
                }
                // nobody gets it (the window switcher opened): no X11 window is active either. Looked at once this is over: when
                // another window gets the keyboard, its `enter` says so, and the one that Wine watches is not none in between
                data.loop_handle.insert_idle(|data| {
                    let nobody = data.seat.get_keyboard().is_some_and(|k| k.current_focus().is_none());
                    if nobody && data.x11_active.take().is_some() {
                        if let Some(r) = &data.x11_reader {
                            r.activate(0);
                        }
                    }
                });
            }
        }
    }
    fn key(
        &self,
        seat: &Seat<App>,
        data: &mut App,
        key: smithay::input::keyboard::KeysymHandle<'_>,
        state: KeyState,
        serial: Serial,
        time: InputTime,
    ) {
        match self {
            KbFocus::Wl(s) => smithay::input::keyboard::KeyboardTarget::key(s, seat, data, key, state, serial, time),
            KbFocus::X11(x) => smithay::input::keyboard::KeyboardTarget::key(x, seat, data, key, state, serial, time),
        }
    }
    // called only for compositor-side key repeat (wl_keyboard 10), which is off here: clients repeat keys themselves
    fn key_repeat(
        &self,
        seat: &Seat<App>,
        data: &mut App,
        key: smithay::input::keyboard::KeysymHandle<'_>,
        serial: Serial,
        time: InputTime,
    ) {
        match self {
            KbFocus::Wl(s) => smithay::input::keyboard::KeyboardTarget::key_repeat(s, seat, data, key, serial, time),
            KbFocus::X11(x) => smithay::input::keyboard::KeyboardTarget::key_repeat(x, seat, data, key, serial, time),
        }
    }
    fn modifiers(&self, seat: &Seat<App>, data: &mut App, modifiers: ModifiersState, serial: Serial) {
        match self {
            KbFocus::Wl(s) => smithay::input::keyboard::KeyboardTarget::modifiers(s, seat, data, modifiers, serial),
            KbFocus::X11(x) => smithay::input::keyboard::KeyboardTarget::modifiers(x, seat, data, modifiers, serial),
        }
    }
}

/// What the pointer, a finger or the pen is over: a Wayland surface, or an X11 window (a window, a menu) and its surface. The
/// events go to the surface either way (XWayland reads an X11 window's on its surface); a drag needs the X11 window itself, to
/// speak XDND to the program.
// large for the same reason as KbFocus; it is made on every motion, and boxing it would add an allocation there
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum PtrFocus {
    Wl(WlSurface),
    /// The surface is part of what the focus is: an X11 window shown again gets a new surface from XWayland, which must be
    /// entered (XWayland ignores motion on a surface it was not told the pointer is in).
    X11(X11Surface, WlSurface),
}

impl PtrFocus {
    /// Whether it is this X11 window, one that is still there.
    pub fn is_x11(&self, x: &X11Surface) -> bool {
        matches!(self, PtrFocus::X11(on, _) if on == x)
    }

    /// The surface that receives the events (an X11 window's own surface).
    pub fn surface(&self) -> &WlSurface {
        match self {
            PtrFocus::Wl(s) | PtrFocus::X11(_, s) => s,
        }
    }
}

impl IsAlive for PtrFocus {
    fn alive(&self) -> bool {
        match self {
            PtrFocus::Wl(s) => s.alive(),
            PtrFocus::X11(x, s) => x.alive() && s.alive(),
        }
    }
}

impl WaylandFocus for PtrFocus {
    fn wl_surface(&self) -> Option<std::borrow::Cow<'_, WlSurface>> {
        Some(std::borrow::Cow::Borrowed(self.surface()))
    }
}

// (what a program being taken down is not told: `going`)
impl PointerTarget<App> for PtrFocus {
    fn enter(&self, seat: &Seat<App>, data: &mut App, event: &MotionEvent) {
        if going(self.surface()) {
            return;
        }
        match self {
            PtrFocus::Wl(s) => PointerTarget::enter(s, seat, data, event),
            // (Smithay puts right where XWayland thinks the pointer comes into a game it stretches)
            PtrFocus::X11(x, _) => PointerTarget::enter(x, seat, data, event),
        }
    }
    fn motion(&self, seat: &Seat<App>, data: &mut App, event: &MotionEvent) {
        PointerTarget::motion(self.surface(), seat, data, event)
    }
    fn relative_motion(&self, seat: &Seat<App>, data: &mut App, event: &RelativeMotionEvent) {
        PointerTarget::relative_motion(self.surface(), seat, data, event)
    }
    fn button(&self, seat: &Seat<App>, data: &mut App, event: &ButtonEvent) {
        PointerTarget::button(self.surface(), seat, data, event)
    }
    fn axis(&self, seat: &Seat<App>, data: &mut App, frame: AxisFrame) {
        PointerTarget::axis(self.surface(), seat, data, frame)
    }
    fn frame(&self, seat: &Seat<App>, data: &mut App) {
        PointerTarget::frame(self.surface(), seat, data)
    }
    fn gesture_swipe_begin(&self, seat: &Seat<App>, data: &mut App, event: &GestureSwipeBeginEvent) {
        PointerTarget::gesture_swipe_begin(self.surface(), seat, data, event)
    }
    fn gesture_swipe_update(&self, seat: &Seat<App>, data: &mut App, event: &GestureSwipeUpdateEvent) {
        PointerTarget::gesture_swipe_update(self.surface(), seat, data, event)
    }
    fn gesture_swipe_end(&self, seat: &Seat<App>, data: &mut App, event: &GestureSwipeEndEvent) {
        PointerTarget::gesture_swipe_end(self.surface(), seat, data, event)
    }
    fn gesture_pinch_begin(&self, seat: &Seat<App>, data: &mut App, event: &GesturePinchBeginEvent) {
        PointerTarget::gesture_pinch_begin(self.surface(), seat, data, event)
    }
    fn gesture_pinch_update(&self, seat: &Seat<App>, data: &mut App, event: &GesturePinchUpdateEvent) {
        PointerTarget::gesture_pinch_update(self.surface(), seat, data, event)
    }
    fn gesture_pinch_end(&self, seat: &Seat<App>, data: &mut App, event: &GesturePinchEndEvent) {
        PointerTarget::gesture_pinch_end(self.surface(), seat, data, event)
    }
    fn gesture_hold_begin(&self, seat: &Seat<App>, data: &mut App, event: &GestureHoldBeginEvent) {
        PointerTarget::gesture_hold_begin(self.surface(), seat, data, event)
    }
    fn gesture_hold_end(&self, seat: &Seat<App>, data: &mut App, event: &GestureHoldEndEvent) {
        PointerTarget::gesture_hold_end(self.surface(), seat, data, event)
    }
    fn leave(&self, seat: &Seat<App>, data: &mut App, serial: Serial, time: InputTime) {
        if !going(self.surface()) {
            PointerTarget::leave(self.surface(), seat, data, serial, time)
        }
    }
}

impl TouchTarget<App> for PtrFocus {
    fn down(&self, seat: &Seat<App>, data: &mut App, event: &smithay::input::touch::DownEvent) {
        if !going(self.surface()) {
            TouchTarget::down(self.surface(), seat, data, event)
        }
    }
    fn up(&self, seat: &Seat<App>, data: &mut App, event: &smithay::input::touch::UpEvent) {
        TouchTarget::up(self.surface(), seat, data, event)
    }
    fn motion(&self, seat: &Seat<App>, data: &mut App, event: &smithay::input::touch::MotionEvent) {
        TouchTarget::motion(self.surface(), seat, data, event)
    }
    fn frame(&self, seat: &Seat<App>, data: &mut App, marker: FrameMarker) {
        TouchTarget::frame(self.surface(), seat, data, marker)
    }
    fn cancel(&self, seat: &Seat<App>, data: &mut App, marker: FrameMarker) {
        TouchTarget::cancel(self.surface(), seat, data, marker)
    }
    fn shape(&self, seat: &Seat<App>, data: &mut App, event: &smithay::input::touch::ShapeEvent) {
        TouchTarget::shape(self.surface(), seat, data, event)
    }
    fn orientation(&self, seat: &Seat<App>, data: &mut App, event: &smithay::input::touch::OrientationEvent) {
        TouchTarget::orientation(self.surface(), seat, data, event)
    }
    fn last_frame(&self, seat: &Seat<App>, data: &mut App) -> Option<FrameMarker> {
        TouchTarget::last_frame(self.surface(), seat, data)
    }
}

impl TabletToolTarget<App> for PtrFocus {
    fn proximity_in(&self, seat: &Seat<App>, data: &mut App, tool: &TabletToolDescriptor, tablet: &Tablet, serial: Serial) {
        if !going(self.surface()) {
            TabletToolTarget::proximity_in(self.surface(), seat, data, tool, tablet, serial)
        }
    }
    fn proximity_out(&self, seat: &Seat<App>, data: &mut App, tool: &TabletToolDescriptor) {
        TabletToolTarget::proximity_out(self.surface(), seat, data, tool)
    }
    fn down(&self, seat: &Seat<App>, data: &mut App, tool: &TabletToolDescriptor, event: &pen::DownEvent) {
        TabletToolTarget::down(self.surface(), seat, data, tool, event)
    }
    fn up(&self, seat: &Seat<App>, data: &mut App, tool: &TabletToolDescriptor, event: &pen::UpEvent) {
        TabletToolTarget::up(self.surface(), seat, data, tool, event)
    }
    fn motion(&self, seat: &Seat<App>, data: &mut App, tool: &TabletToolDescriptor, event: &pen::MotionEvent) {
        TabletToolTarget::motion(self.surface(), seat, data, tool, event)
    }
    fn axis(&self, seat: &Seat<App>, data: &mut App, tool: &TabletToolDescriptor, frame: pen::AxisFrame) {
        TabletToolTarget::axis(self.surface(), seat, data, tool, frame)
    }
    fn button(&self, seat: &Seat<App>, data: &mut App, tool: &TabletToolDescriptor, event: &pen::ButtonEvent) {
        TabletToolTarget::button(self.surface(), seat, data, tool, event)
    }
    fn frame(&self, seat: &Seat<App>, data: &mut App, tool: &TabletToolDescriptor, time: InputTime) {
        TabletToolTarget::frame(self.surface(), seat, data, tool, time)
    }
}

// Windows are either Wayland (xdg toplevel) or X11 ones (through XWayland). These few helpers answer the questions the rest of
// the compositor asks about a window whichever kind it is, so both get the same treatment.

/// The program's surface of a window. An X11 window has none until XWayland has made it (shortly after it is mapped).
pub fn surface_of(w: &Window) -> Option<WlSurface> {
    w.wl_surface().map(|s| s.into_owned())
}

/// Is this the window of that surface?
pub fn is_window_of(w: &Window, s: &WlSurface) -> bool {
    w.wl_surface().is_some_and(|x| *x == *s)
}

/// What a program is told of a window in a tile: it is held on all four sides, so its size is not the program's to choose (one that
/// is not told opens at its own size, and lies over its neighbours and the screen's edge; YGG-775). A window snapped to a half is
/// told its own side alone.
const IN_A_TILE: [xdg_toplevel::State; 4] =
    [xdg_toplevel::State::TiledLeft, xdg_toplevel::State::TiledRight, xdg_toplevel::State::TiledTop, xdg_toplevel::State::TiledBottom];

/// Whether these states have `st`. Snapped to the left or right is not what a window in a tile is ([`IN_A_TILE`]).
fn has_among(states: &ToplevelStateSet, st: xdg_toplevel::State) -> bool {
    use xdg_toplevel::State as S;
    states.contains(st) && !(matches!(st, S::TiledLeft | S::TiledRight) && states.contains(S::TiledTop))
}

/// Whether a window is maximized or full screen: a Wayland window's xdg state, an X11 window's _NET_WM_STATE. (Or snapped to a
/// side, a Wayland window.)
pub fn win_has(w: &Window, st: xdg_toplevel::State) -> bool {
    if let Some(t) = w.toplevel() {
        return t.with_committed_state(|c| c.is_some_and(|c| has_among(&c.states, st)));
    }
    match (w.x11_surface(), st) {
        (Some(x), xdg_toplevel::State::Maximized) => x.is_maximized(),
        (Some(x), xdg_toplevel::State::Fullscreen) => x.is_fullscreen(),
        _ => false,
    }
}

/// Whether a Wayland window has been sent a state the compositor lays out (full screen, maximized, snapped: `fit_window` put it
/// there already) that its commits do not show yet. A program may commit its first picture before it has read that configure
/// (at its own size, the state not acked): it is still to be placed by the state, not centred as a floating window.
fn laid_out_ahead(w: &Window) -> bool {
    use xdg_toplevel::State as S;
    w.toplevel().is_some() && [S::Fullscreen, S::Maximized, S::TiledLeft, S::TiledRight].into_iter().any(|st| told(w, st))
}

/// Whether a window is in a state by what its program was told last, drawn or not.
fn told(w: &Window, st: xdg_toplevel::State) -> bool {
    w.toplevel().map_or_else(|| win_has(w, st), |t| t.with_pending_state(|p| has_among(&p.states, st)))
}

/// Whether a window is full screen, or its program was told it is and has not drawn it yet.
pub fn full_screen_ahead(w: &Window) -> bool {
    told(w, xdg_toplevel::State::Fullscreen)
}

/// Logical pixels in the pixels of a screen, `s` of them for each.
fn in_px(p: Point<i32, Logical>, s: f64) -> Point<i32, smithay::utils::Physical> {
    (((p.x as f64) * s).round() as i32, ((p.y as f64) * s).round() as i32).into()
}

/// A window's title and app id (for an X11 window: its WM_CLASS class, which is what desktop files match). The title of a guest's
/// window begins with the guest's name, and its app id is the guest's own (guests.rs).
pub fn title_app(w: &Window) -> (String, String) {
    match (w.x11_surface(), w.toplevel()) {
        (Some(x), _) => (x.title(), guests::own_app_id(x.class())),
        (_, Some(t)) => {
            let (title, app_id) = xdg_title_app(t.wl_surface());
            match Guest::of(t.wl_surface()) {
                Some(g) => (g.titled(&title), g.app_id()),
                None => (title, guests::own_app_id(app_id)),
            }
        }
        _ => Default::default(),
    }
}

fn xdg_title_app(s: &WlSurface) -> (String, String) {
    with_states(s, |st| {
        st.data_map
            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
            .map(|d| {
                let d = d.lock().unwrap();
                (d.title.clone().unwrap_or_default(), d.app_id.clone().unwrap_or_default())
            })
            .unwrap_or_default()
    })
}

/// The size the compositor asked a window for while the program has not drawn it at that size yet.
pub fn asked_size(w: &Window) -> Option<smithay::utils::Size<i32, Logical>> {
    let t = w.toplevel()?;
    let pending = t.with_pending_state(|p| p.size);
    let b = bar_height(w);
    pending.filter(|p| p.w > 0 && p.h > 0 && Some(*p) != t.with_committed_state(|c| c.and_then(|c| c.size))).map(|p| (p.w, p.h + b).into())
}

/// A window's size as it will be: the one asked for while the program has not drawn it yet, else its own.
pub fn size_to_be(w: &Window) -> smithay::utils::Size<i32, Logical> {
    asked_size(w).unwrap_or_else(|| window_size(w))
}

/// A window's size as the compositor holds it: a Wayland window's own (its geometry), an X11 window's as its X window was last
/// given, less its shadow (the X server has that size at once; the picture follows).
pub fn window_size(w: &Window) -> smithay::utils::Size<i32, Logical> {
    match w.x11_surface() {
        Some(x) => x11_rect(x).size,
        None => with_bar(w.geometry(), bar_height(w)).size,
    }
}

/// Does the window say that it has one size only (its least size is its greatest)?
fn one_size(w: &Window) -> bool {
    let (least, most) = if let Some(x) = w.x11_surface() {
        let (Some(least), Some(most)) = (x.min_size(), x.max_size()) else { return false };
        (least, most)
    } else {
        let Some(s) = surface_of(w) else { return false };
        with_states(&s, |st| {
            let mut sizes = st.cached_state.get::<smithay::wayland::shell::xdg::SurfaceCachedState>();
            (sizes.current().min_size, sizes.current().max_size)
        })
    };
    least == most && least.w > 0 && least.h > 0
}

/// The widest client-side shadow believed, on any side: GTK's are about 25 pixels. A program may write anything there (our
/// Smithay fork takes each side as 0 to 65535), and its X window was made that much bigger than the window (before the fork
/// did, a window's place plus such a side overflowed: a debug build ended).
const MAX_SHADOW: i32 = 256;

/// An X11 window's client-side shadow: `_GTK_FRAME_EXTENTS`, which GTK and Chromium draw inside their X window once the window
/// manager says it reads it, as Smithay's does. None when a side is wider than any real shadow (`MAX_SHADOW`), or when it
/// leaves nothing of the X window as it is now (a 100x100 one that says 60 on each side): no program draws either, and the
/// window is then all of its X window. Taken when the window is placed and when the program sizes its X window itself.
pub fn shadow(x: &X11Surface) -> FrameExtents<i32, Logical> {
    let s = x.frame_extents();
    let size = x.last_configure().size;
    let sides = [s.left, s.right, s.top, s.bottom].iter().all(|v| (0..=MAX_SHADOW).contains(v));
    let mut s = if sides && s.left + s.right < size.w && s.top + s.bottom < size.h { s } else { FrameExtents::default() };
    // the compositor's bar above it: its X window starts that far below the window's top
    s.top -= x11_bar(x);
    s
}

/// A window's geometry: the part of its surface that is the window, without a client-side shadow, from the surface's origin.
/// Drawing, hit tests, previews and copies take it from here. For an X11 window it is the surface less the shadow its X window
/// was placed with (`placed_shadow`), as it is listed (`x11_rect`): whether a shadow is believed depends on the X window's
/// size, so both take the one decided when it was placed. Smithay's own geometry takes any _GTK_FRAME_EXTENTS: a window whose
/// shadow was not believed was listed as all of its X window, but drawn and clicked as nothing of it or a strip. Smithay's
/// `Space` still uses its own to work out which outputs a window is on.
///
/// A window with the compositor's bar above its picture (corners.rs: its controls had no free corner) is the bar and the
/// picture together, from here and everywhere that places, sizes or hits it: its geometry starts `bar_height` above the
/// program's own (for an X11 window the bar is part of `shadow`, a top edge less than none, so its X window sits below it).
pub fn window_geometry(w: &Window) -> Rectangle<i32, Logical> {
    match w.x11_surface() {
        Some(x) => x.bbox() - placed_shadow(x),
        None => with_bar(w.geometry(), bar_height(w)),
    }
}

/// The compositor's bar above a window's picture: its height (0: none), kept with the window and its X11 surface.
pub struct BarHeight(pub std::cell::Cell<i32>);

/// The height of the bar a window has now (0: none).
pub fn bar_height(w: &Window) -> i32 {
    match w.x11_surface() {
        Some(x) => x11_bar(x),
        None => w.user_data().get::<BarHeight>().map(|b| b.0.get()).unwrap_or(0),
    }
}

fn x11_bar(x: &X11Surface) -> i32 {
    x.user_data().get::<BarHeight>().map(|b| b.0.get()).unwrap_or(0)
}

/// Give a window a bar of `h` (0: none). Only the record: the caller places the window anew (state/bar.rs, `apply_bar`).
pub fn set_bar_height(w: &Window, h: i32) {
    match w.x11_surface() {
        Some(x) => x.user_data().get_or_insert(|| BarHeight(std::cell::Cell::new(0))).0.set(h),
        None => w.user_data().get_or_insert(|| BarHeight(std::cell::Cell::new(0))).0.set(h),
    }
}

/// A Wayland window's own geometry with a bar of `b` above it; one that has drawn nothing yet stays nothing.
fn with_bar(g: Rectangle<i32, Logical>, b: i32) -> Rectangle<i32, Logical> {
    if b <= 0 || g.size.w <= 0 || g.size.h <= 0 {
        return g;
    }
    Rectangle::new((g.loc.x, g.loc.y - b).into(), (g.size.w, g.size.h + b).into())
}

/// The size to ask a Wayland program for, for a window of `size` (its bar comes off the height).
pub fn sent_size(w: &Window, size: smithay::utils::Size<i32, Logical>) -> smithay::utils::Size<i32, Logical> {
    (size.w, (size.h - bar_height(w)).max(1)).into()
}

/// The program's own part of a window: its geometry without the compositor's bar (what the program draws).
pub fn picture_geometry(w: &Window) -> Rectangle<i32, Logical> {
    let g = window_geometry(w);
    let b = bar_height(w);
    if b <= 0 || g.size.h <= b {
        return g;
    }
    Rectangle::new((g.loc.x, g.loc.y + b).into(), (g.size.w, g.size.h - b).into())
}

/// Where a window was when it was last minimized. (Not in `App::saved`: a full screen one still has its place from before there.)
struct MinimizedAt(std::cell::Cell<Point<i32, Logical>>);

/// Where a minimized window comes back to.
fn minimized_at(w: &Window) -> &std::cell::Cell<Point<i32, Logical>> {
    &w.user_data().get_or_insert(|| MinimizedAt(std::cell::Cell::new((80, 80).into()))).0
}

/// The shadow `x11_place` last placed an X11 window's X window around.
struct PlacedShadow(std::cell::Cell<FrameExtents<i32, Logical>>);

/// The client-side shadow an X11 window was last placed with (its present one before it was placed).
pub fn placed_shadow(x: &X11Surface) -> FrameExtents<i32, Logical> {
    x.user_data().get::<PlacedShadow>().map(|s| s.0.get()).unwrap_or_else(|| shadow(x))
}

/// An X11 window's place and size as the compositor keeps them: its X window less the shadow it was placed with, as a Wayland
/// window's geometry leaves its shadow out. Smithay's `Space` holds X11 windows there too (`window_geometry` is the same part).
pub fn x11_rect(x: &X11Surface) -> Rectangle<i32, Logical> {
    x.last_configure() - placed_shadow(x)
}

/// Tell an X11 window where it is and how big (X11 programs place their menus from it). Wayland windows are left alone.
/// `loc` and `size` are the window's as for any window: the X window is that with its client-side shadow around it (and the
/// shadow is kept: `placed_shadow`).
pub fn x11_place(w: &Window, loc: Point<i32, Logical>, size: smithay::utils::Size<i32, Logical>) {
    if let Some(x) = w.x11_surface() {
        let s = shadow(x);
        x.user_data().get_or_insert(|| PlacedShadow(std::cell::Cell::new(s))).0.set(s);
        let _ = x.configure(Rectangle::new(loc, size) + s);
    }
}

impl App {
    pub fn new(
        dh: &DisplayHandle,
        output: Output,
        handle: LoopHandle<'static, App>,
        loop_signal: LoopSignal,
        ping: smithay::reexports::calloop::ping::Ping,
    ) -> App {
        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(dh, "seat0");
        // the system's keyboard layout (keymap.rs); xkb's default when it cannot be loaded
        let system_kb = crate::keymap::system();
        // the key repeat from Settings > Peripherals (input.rs)
        let input_conf = yggdrasil_wm::input::InputConf::load();
        let (rate, delay) = crate::input::repeat(&input_conf);
        let (keyboard, kb_layout) = match seat.add_keyboard(crate::keymap::xkb(&system_kb), delay, rate) {
            Ok(k) => (k, Some((system_kb.layout.clone(), system_kb.variant.clone()))),
            Err(e) => {
                eprintln!(
                    "yggdrasil-compositor: the system's keyboard layout {system_kb:?} could not be loaded ({e:?}); using xkb's default"
                );
                (seat.add_keyboard(Default::default(), delay, rate).expect("keyboard"), None)
            }
        };
        // Num Lock as Settings > Peripherals > Keyboard says for the start of the session (input.rs)
        let mut mods = keyboard.modifier_state();
        mods.num_lock = crate::input::numlock_at_start(&input_conf, &crate::input::numlock_file());
        keyboard.set_modifier_state(mods);
        let leds = keyboard.led_state();
        let pointer = seat.add_pointer();
        let loop_handle = handle.clone();
        // presentation times are on CLOCK_MONOTONIC, the frame clock's (YGG-154)
        let frame_clock = smithay::utils::Clock::<smithay::utils::Monotonic>::new();
        let clock_id = frame_clock.id() as u32;
        let fifo = crate::switched_on(std::env::var("YGGDRASIL_COMPOSITOR_FIFO").ok().as_deref());
        App {
            ping,
            dirty: Default::default(),
            frame_clock,
            display_handle: dh.clone(),
            loop_signal,
            space: Space::default(),
            popups: PopupManager::default(),
            menus: vec![],
            output,
            compositor_state: CompositorState::new::<Self>(dh),
            xdg_shell_state: XdgShellState::new::<Self>(dh),
            layer_shell_state: WlrLayerShellState::new_with_filter::<Self, _>(dh, privileged),
            shm_state: ShmState::new::<Self>(dh, vec![]),
            dmabuf_state: smithay::wayland::dmabuf::DmabufState::new(),
            dmabuf_import: None,
            syncobj_state: None,
            inhibitors: vec![],
            _idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState::new::<Self>(dh),
            primary_selection_state: smithay::wayland::selection::primary_selection::PrimarySelectionState::new_with_filter::<Self, _>(
                dh,
                |c| !guests::closed(c),
            ),
            data_control_state: smithay::wayland::selection::ext_data_control::DataControlState::new::<Self, _>(dh, None, privileged),
            _fractional_scale_state: smithay::wayland::fractional_scale::FractionalScaleManagerState::new::<Self>(dh),
            activation_state: smithay::wayland::xdg_activation::XdgActivationState::new::<Self>(dh),
            _cursor_shape_state: smithay::wayland::cursor_shape::CursorShapeManagerState::new::<Self>(dh),
            _tablet_state: smithay::wayland::tablet_manager::TabletManagerState::new::<Self>(dh),
            cursor_hook: None,
            vt_switch: None,
            mode_check: None,
            seat_state,
            data_device_state: crate::closed::data_devices(dh),
            _output_manager_state: OutputManagerState::new_with_xdg_output::<Self>(dh),
            _viewporter_state: ViewporterState::new::<Self>(dh),
            _alpha_modifier_state: smithay::wayland::alpha_modifier::AlphaModifierState::new::<Self>(dh),
            _pointer_gestures_state: smithay::wayland::pointer_gestures::PointerGesturesState::new::<Self>(dh),
            _relative_pointer_state: smithay::wayland::relative_pointer::RelativePointerManagerState::new::<Self>(dh),
            _pointer_constraints_state: smithay::wayland::pointer_constraints::PointerConstraintsState::new::<Self>(dh),
            lock_state: SessionLockManagerState::new::<Self, _>(dh, privileged),
            _security_context_state: smithay::wayland::security_context::SecurityContextState::new::<Self, _>(dh, privileged),
            _virtual_keyboard_state: smithay::wayland::virtual_keyboard::VirtualKeyboardManagerState::new::<Self, _>(dh, privileged),
            vkeys: VirtualKeys::default(),
            moving: false,
            by_hand: None,
            idle_state: IdleNotifierState::new(dh, handle),
            seat,
            keyboard,
            pointer,
            pointer_location: (0.0, 0.0).into(),
            pointed: None,
            pointed_early: false,
            pointed_in: None,
            pointed_unsure: false,
            pointed_stretch: None,
            x11_since: None,
            waiting: Default::default(),
            locked: false,
            lock: Default::default(),
            tell_logind: false,
            opened: 0,
            saved: vec![],
            minimized: vec![],
            toplevels: Toplevels::default(),
            workspaces: Default::default(),
            screencopy: Default::default(),
            power: Default::default(),
            touch_wake_at: None,
            touch_swallowed: vec![],
            fingers: vec![],
            pen: Default::default(),
            bindings: {
                let text = std::fs::read_to_string(shortcuts::config_path()).unwrap_or_default();
                let (b, bad) = shortcuts::load(&text);
                for l in bad {
                    eprintln!("yggdrasil-compositor: shortcuts.conf: cannot use the line: {l}");
                }
                b
            },
            tap: None,
            next_keys: None,
            keys_told: vec![],
            access: Default::default(),
            acting: Default::default(),
            panel_hears: false,
            for_panel: vec![],
            repeating: None,
            repeat_serial: 0,
            peek: vec![],
            taken: vec![],
            dark_mods: vec![],
            queued: vec![],
            socket: String::new(),
            fonts: Fonts::load(),
            bars: HashMap::new(),
            corners: HashMap::new(),
            corner_timer: None,
            decorated: vec![],
            decorate_all: std::env::var("YGGDRASIL_COMPOSITOR_DECORATE").map(|v| v == "all").unwrap_or(false),
            bar_hover: None,
            bar_pressed: None,
            tag_hover: None,
            tags: guests::Tags::default(),
            last_click: None,
            _decoration_state: XdgDecorationState::new::<Self>(dh),
            focus_order: vec![],
            close_frames: vec![],
            opened_at: vec![],
            switcher: None,
            switcher_hold: Mods::default(),
            buttons: vec![],
            switcher_back: None,
            hint: None,
            held_sign: None,
            current_ws: 0,
            ws_count: WORKSPACES_KEPT,
            ws_conf: tiling::parse(&std::fs::read_to_string(tiling::config_path()).unwrap_or_default()),
            asked: [None; WORKSPACES],
            floating: vec![],
            chooser: None,
            chooser_art: None,
            asked_at_start: false,
            conf_stamps: (None, None, None),
            config_wait: Default::default(),
            opaque_apps: crate::xwayland::parse_opaque(&std::fs::read_to_string(crate::xwayland::opaque_path()).unwrap_or_default()),
            parked: vec![],
            x11_snapped: vec![],
            unplaced: vec![],
            clear_zones: vec![],
            left_alone: Default::default(),
            xwm: None,
            x11_display: None,
            x11_sockets: None,
            x11_watches: vec![],
            xwayland_source: None,
            gtk_ini_stamp: None,
            x11_reader: None,
            x11_active: None,
            xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState::new::<Self>(dh),
            overlays: vec![],
            overlays_came: false,
            overlays_rest: false,
            frame_times: Default::default(),
            xwayland_client: None,
            xwayland_conf_stamp: None,
            loop_handle,
            opaque_shader: None,
            pointer_timeout: 0.0,
            pointer_hide_armed: false,
            frame_fallback: Default::default(),
            _presentation_state: smithay::wayland::presentation::PresentationState::new::<Self>(dh, clock_id),
            _fifo_state: fifo.then(|| smithay::wayland::fifo::FifoManagerState::new::<Self>(dh)),
            _commit_timing_state: fifo.then(|| smithay::wayland::commit_timing::CommitTimingManagerState::new::<Self>(dh)),
            paced: vec![],
            hidden_before: vec![],
            commit_timer: None,
            session_paused: false,
            _tearing_control_state: smithay::wayland::tearing_control::TearingControlState::new::<Self>(dh),
            tearing: yggdrasil_conf::display::load_tearing(),
            zoom: 1.0,
            cursor_theme: None,
            cursor: Default::default(),
            pointer_drag: None,
            pen_drag: None,
            finger_drag: None,
            drag_by: None,
            input_stamp: crate::configs::stamp(yggdrasil_wm::input::InputConf::path()),
            input: input_conf,
            leds,
            led_sink: None,
            leds_held: false,
            input_devices: vec![],
            toplevel_list: smithay::wayland::foreign_toplevel_list::ForeignToplevelListState::new::<Self>(dh),
            capture: Default::default(),
            kb_layout,
            kb_stamps: crate::keymap::files().map(crate::configs::stamp),
            places: crate::places::load(),
            kept: Default::default(),
            screen_tiled: vec![],
            tiling_screens: yggdrasil_conf::tiling::outputs(),
            tiling_stamp: crate::configs::stamp(yggdrasil_conf::tiling::path()),
            main_choice: yggdrasil_conf::display::load(),
            main_stamp: crate::configs::stamp(yggdrasil_conf::display::path()),
            heads: Default::default(),
            look: crate::look::Look::load(),
            art: vec![],
            guest_art: HashMap::new(),
            look_stamps: [None, None],
            clock: Default::default(),
            ctm: Default::default(),
            filter: yggdrasil_conf::ColorFilter::None,
            start_over_fullscreen: true,
            start_swipe: true,
            swipe: Default::default(),
            closing: vec![],
            pictures_of_closing: false,
        }
    }

    /// Where the next window opens: one after another, a little offset.
    pub fn cascade(&mut self) -> Point<i32, Logical> {
        let n = self.opened;
        self.opened += 1;
        (60 + 36 * (n as i32 % 8), 60 + 36 * (n as i32 % 8)).into()
    }

    /// Every window gets the window controls (YGGDRASIL_COMPOSITOR_DECORATE=all, for testing).
    pub fn decorates_all(&self) -> bool {
        self.decorate_all
    }

    /// Give a window the window controls, or take them away.
    pub fn set_decorated(&mut self, surface: &WlSurface, on: bool) {
        if on && !self.decorated.contains(surface) {
            self.decorated.push(surface.clone());
        } else if !on {
            self.decorated.retain(|s| s != surface);
            self.bars.remove(surface);
            self.no_more_controls(surface);
        }
        self.wake();
    }

    pub fn x11_snapped_has(&self, surface: &WlSurface) -> bool {
        self.x11_snapped.contains(surface)
    }

    /// Would this window be a tile if it were not maximized or full screen (its workspace or its screen tiles, and it is not
    /// floating)?
    fn tiles(&self, s: &WlSurface) -> bool {
        (self.ws_profile(self.current_ws) == Some(Profile::Tiling) || self.screen_tiled.contains(s)) && !self.floating.contains(s)
    }

    /// Is this window laid out by tiling (the workspace showing tiles, or it opened on a screen set to tile; and it is not
    /// floating, maximized or full screen)? By what its program was told last: one that is maximized no longer is a tile at once,
    /// not at whatever lays the tiles out next.
    pub fn is_tiled(&self, w: &Window, s: &WlSurface) -> bool {
        self.tiles(s) && !told(w, xdg_toplevel::State::Maximized) && !told(w, xdg_toplevel::State::Fullscreen)
    }

    pub fn window_of(&self, surface: &ToplevelSurface) -> Option<Window> {
        self.space.elements().find(|w| w.toplevel().map(|t| t == surface).unwrap_or(false)).cloned()
    }

    /// Put a window on `area` (maximized, full screen or snapped to a half), remembering where it was.
    pub fn fit_window(&mut self, window: &Window, area: Rectangle<i32, Logical>, state: xdg_toplevel::State) {
        if !self.space.elements().any(|w| w == window) {
            return;
        }
        let surface = surface_of(window);
        let now = Rectangle::new(self.space.element_location(window).unwrap_or_default(), window_size(window));
        if let Some(s) = &surface {
            if !self.saved.iter().any(|(x, _)| x == s) {
                self.saved.push((s.clone(), now));
            }
        } else {
            // an X11 window that asks before XWayland has made its surface: its place is kept with it until then (adopt)
            let place = window.user_data().get_or_insert(|| crate::xwayland::PlaceBefore(std::cell::Cell::new(None)));
            place.0.set(place.0.get().or(Some(now)));
        }
        // a full screen window has no bar; any other keeps its own (state/bar.rs)
        set_bar_height(window, self.wanted_bar(window, state == xdg_toplevel::State::Fullscreen));
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                // (it leaves its tile, or the other half)
                IN_A_TILE.iter().for_each(|st| _ = s.states.unset(*st));
                s.states.set(state);
                s.size = Some(sent_size(window, area.size));
            });
            t.send_configure();
        } else if let Some(x) = window.x11_surface() {
            match state {
                xdg_toplevel::State::Maximized => {
                    let _ = x.set_maximized(true);
                }
                xdg_toplevel::State::Fullscreen => {
                    let _ = x.set_fullscreen(true);
                }
                _ => {
                    if let Some(s) = &surface {
                        if !self.x11_snapped.contains(s) {
                            self.x11_snapped.push(s.clone());
                        }
                    }
                }
            }
            x11_place(window, area.loc, area.size);
        }
        // in place in the stack: a window made full screen or maximized from behind (a game asking again, a tool) stays behind
        self.relocate(window, area.loc);
    }

    pub fn restore_window(&mut self, window: &Window) {
        if !self.space.elements().any(|w| w == window) {
            return;
        }
        let surface = surface_of(window);
        // back from full screen: its bar again, if it has one
        set_bar_height(window, self.wanted_bar(window, false));
        let back = surface.as_ref().and_then(|surface| self.saved.iter().position(|(s, _)| s == surface)).map(|i| self.saved.remove(i).1);
        // an X11 window shown full screen or maximized that leaves it before XWayland has made its surface: its place is still
        // with it (YGG-473)
        let back = back.or_else(|| window.user_data().get::<crate::xwayland::PlaceBefore>().and_then(|p| p.0.take()));
        // as the session's keep-clear does: a window that comes back nearly as big as the free room gets a normal size, and none
        // comes back under the bar or the dock
        let from_full_screen = win_has(window, xdg_toplevel::State::Fullscreen);
        let back = back.map(|r| {
            let (screen, zone) = self.screen_of(r);
            let r = crate::placement::normal(r, screen, zone, from_full_screen).unwrap_or(r);
            crate::placement::fit(r, screen, zone, window.x11_surface().is_some()).unwrap_or(r)
        });
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                for st in [xdg_toplevel::State::Maximized, xdg_toplevel::State::Fullscreen].iter().chain(&IN_A_TILE) {
                    s.states.unset(*st);
                }
                // one maximized before its first picture had no size yet: its program picks one
                s.size = back.filter(|r| r.size.w > 0 && r.size.h > 0).map(|r| sent_size(window, r.size));
            });
            t.send_configure();
        } else if let Some(x) = window.x11_surface() {
            let _ = x.set_maximized(false);
            let _ = x.set_fullscreen(false);
            self.x11_snapped.retain(|s| Some(s) != surface.as_ref());
            if let Some(r) = back {
                x11_place(window, r.loc, r.size);
            }
        }
        if let Some(r) = back {
            self.relocate(window, r.loc);
        }
        self.retile();
    }

    /// Is this window maximized or snapped to a half? By what its program was last told, not by what it has drawn (`win_has`), so
    /// one just restored is not.
    fn fitted(&self, w: &Window) -> bool {
        laid_out_ahead(w)
            || w.x11_surface().is_some_and(X11Surface::is_maximized)
            || surface_of(w).is_some_and(|s| self.x11_snapped.contains(&s))
    }

    /// Has the compositor laid this window out: is it maximized, snapped to a half or a tile?
    pub fn laid_out(&self, w: &Window) -> bool {
        self.fitted(w) || surface_of(w).is_some_and(|s| self.is_tiled(w, &s))
    }

    /// The move of a window by the button or finger that went down at `pressed` (grabs.rs). None for a full screen window: it
    /// has no title bar to be held by, and stays.
    pub fn move_of(&self, window: Window, pressed: Point<f64, Logical>) -> Option<Move> {
        if full_screen_ahead(&window) {
            return None;
        }
        let origin = self.space.element_location(&window)?;
        Some(Move::new(window, origin, pressed))
    }

    /// The resize of a window by its `edges` (grabs.rs). None for a full screen window, which stays as it is (YGG-501).
    pub fn resize_of(&self, window: Window, edges: ResizeEdge) -> Option<Resize> {
        if full_screen_ahead(&window) {
            return None;
        }
        let (origin, size) = (self.space.element_location(&window)?, window_size(&window));
        Some(Resize::new(window, edges, origin, size))
    }

    /// A laid out window is dragged out of its place (grabs.rs): a maximized or snapped one has its earlier size again, and
    /// where windows tile it floats, as with Super+T (a tile at the size it has; the others take its room).
    pub fn drag_out(&mut self, w: &Window) {
        let Some(s) = surface_of(w) else { return };
        if self.tiles(&s) {
            self.floating.push(s);
        }
        if self.fitted(w) {
            self.restore_window(w);
        } else {
            self.retile();
        }
    }

    /// Maximize a window: see `maximized_area`.
    pub fn maximize(&mut self, window: &Window) {
        let area = self.maximized_area(&self.window_output(window));
        self.fit_window(window, area, xdg_toplevel::State::Maximized);
    }

    /// Where a maximized window goes on a screen: from one side to the other, under the top bar (whose own room ends as far below
    /// its pills as they are from the screen's edge) and that far from a dock, on whichever side the dock is.
    fn maximized_area(&self, o: &Output) -> Rectangle<i32, Logical> {
        let (screen, zone, gap) = (output_rect(o), self.free_area(o), self.look.bar_gap);
        let end = |r: Rectangle<i32, Logical>| (r.loc.x + r.size.w, r.loc.y + r.size.h);
        let left = if zone.loc.x > screen.loc.x { gap } else { 0 };
        let right = if end(zone).0 < end(screen).0 { gap } else { 0 };
        let below = if end(zone).1 < end(screen).1 { gap } else { 0 };
        Rectangle::new((zone.loc.x + left, zone.loc.y).into(), ((zone.size.w - left - right).max(1), (zone.size.h - below).max(1)).into())
    }

    /// The maximized windows fill the room there is now: a dock that comes, goes or moves, and a bar that grows, change it.
    fn refit_maximized(&mut self) {
        use xdg_toplevel::State as S;
        for w in self.space.elements().cloned().collect::<Vec<_>>() {
            let area = self.maximized_area(&self.window_output(&w));
            // (by what its program was last told: one just restored is not maximized)
            let told = if let Some(t) = w.toplevel() {
                let own = sent_size(&w, area.size);
                t.with_pending_state(|p| {
                    (p.states.contains(S::Maximized) && !p.states.contains(S::Fullscreen)).then(|| p.size == Some(own))
                })
            } else {
                let x11 = w.x11_surface().filter(|x| x.is_maximized() && !x.is_fullscreen() && x.wl_surface().is_some());
                x11.map(|x| x11_rect(x).size == area.size)
            };
            let Some(fits) = told else { continue };
            if !fits || self.space.element_location(&w) != Some(area.loc) {
                self.maximize(&w);
            }
        }
    }

    /// Put a window at a place and size of the caller's choosing (Yggdrasil's tools: window zones, yggdrasil-snap), as a plain
    /// floating window: no longer maximized, full screen or snapped, and floating on a tiling workspace. Only a window on the
    /// workspace showing can be placed.
    pub fn place_window(&mut self, window: &Window, rect: Rectangle<i32, Logical>) -> bool {
        self.wake();
        if !self.space.elements().any(|w| w == window) {
            return false;
        }
        let Some(surface) = surface_of(window) else { return false };
        if self.is_tiled(window, &surface) {
            self.floating.push(surface.clone());
        }
        self.saved.retain(|(s, _)| s != &surface);
        self.unplaced.retain(|s| s != &surface);
        if let Some(t) = window.toplevel() {
            t.with_pending_state(|s| {
                for st in [xdg_toplevel::State::Maximized, xdg_toplevel::State::Fullscreen].iter().chain(&IN_A_TILE) {
                    s.states.unset(*st);
                }
                s.size = Some(sent_size(window, rect.size));
            });
            t.send_configure();
        } else if let Some(x) = window.x11_surface() {
            let _ = x.set_maximized(false);
            let _ = x.set_fullscreen(false);
            self.x11_snapped.retain(|s| s != &surface);
            x11_place(window, rect.loc, rect.size);
        }
        self.relocate(window, rect.loc);
        self.retile();
        true
    }

    /// The room the panels leave free on an output (what its bar and dock do not reserve), in the space's coordinates.
    pub fn free_area(&self, o: &Output) -> Rectangle<i32, Logical> {
        let mut zone = layer_map_for_output(o).non_exclusive_zone();
        zone.loc += o.current_location();
        zone
    }

    /// The screen a window is on (the one under its middle); the first one for a window not shown.
    pub fn window_output(&self, w: &Window) -> Output {
        match self.space.element_location(w) {
            Some(loc) => {
                let size = window_size(w);
                self.output_at(Point::from(((loc.x + size.w / 2) as f64, (loc.y + size.h / 2) as f64)))
            }
            None => self.output.clone(),
        }
    }

    /// The left or right half of a screen's free room, as yggdrasil-snap works them out: each w/2 wide, the right one ending at
    /// the room's right edge.
    fn half(&self, o: &Output, left: bool) -> Rectangle<i32, Logical> {
        let zone = self.free_area(o);
        let half = zone.size.w / 2;
        if left {
            Rectangle::new(zone.loc, (half, zone.size.h).into())
        } else {
            Rectangle::new((zone.loc.x + zone.size.w - half, zone.loc.y).into(), (half, zone.size.h).into())
        }
    }

    /// The output a window is shown on (the one under its middle), with the whole output's rectangle and its free room.
    fn screen_of(&self, r: Rectangle<i32, Logical>) -> (Rectangle<i32, Logical>, Rectangle<i32, Logical>) {
        let mid = Point::<f64, Logical>::from(((r.loc.x + r.size.w / 2) as f64, (r.loc.y + r.size.h / 2) as f64));
        let o = self.output_at(mid);
        (output_rect(&o), self.free_area(&o))
    }

    /// Floating windows on the workspace now showing (not tiled, maximized, full screen or snapped), bottom first.
    fn floating_shown(&self) -> Vec<Window> {
        self.space.elements().filter(|w| self.free_floating(w)).cloned().collect()
    }

    /// How much a window is drawn shrunk (1.0: as it is): a floating Wayland window without the compositor's bar whose program
    /// keeps it bigger than its screen's free room after being asked for less (placement.rs's `shrink_to_fit`, YGG-436). Its
    /// input is mapped back the same way (stacking.rs's `window_part`). Not while it is moved or resized by hand.
    pub(crate) fn fit_scale(&self, w: &Window) -> f64 {
        if w.toplevel().is_none() || self.by_hand.as_ref() == Some(w) || self.bar_visible(w) || !self.free_floating(w) {
            return 1.0;
        }
        let geo = window_geometry(w);
        let room = self.free_area(&self.window_output(w)).size;
        crate::placement::shrink_to_fit((geo.size.w, geo.size.h), (room.w, room.h), self.look.gaps_out)
    }

    /// Is this window floating free: not tiled, maximized, full screen or snapped to a side?
    pub(crate) fn free_floating(&self, w: &Window) -> bool {
        use xdg_toplevel::State as S;
        let Some(s) = surface_of(w) else { return false };
        !self.is_tiled(w, &s)
            && !self.x11_snapped.contains(&s)
            && ![S::Maximized, S::Fullscreen, S::TiledLeft, S::TiledRight].into_iter().any(|st| win_has(w, st))
    }

    /// Put a window at `r`, asking it for the new size when that differs.
    fn place_at(&mut self, w: &Window, r: Rectangle<i32, Logical>) {
        if let Some(t) = w.toplevel() {
            if r.size != size_to_be(w) {
                t.with_pending_state(|s| s.size = Some(sent_size(w, r.size)));
                t.send_pending_configure();
            }
        } else {
            x11_place(w, r.loc, r.size);
        }
        self.relocate(w, r.loc);
    }

    /// A new window's first picture (now its size is known): centred in the free room of the output it opens on, shortened to
    /// it when it asked for more (placement.rs's `centred` and `open`).
    /// A program whose window opens with none of its others open comes back where its last one was (the session's
    /// window-places: places.rs), when the middle of that spot is on a screen; kept clear of the bar and the dock as any other.
    fn place_new(&mut self, w: &Window) {
        let Some(s) = surface_of(w) else { return };
        self.unplaced.retain(|x| x != &s);
        if !self.floating_shown().contains(w) || laid_out_ahead(w) {
            return;
        }
        let o = self.window_output(w);
        let (screen, zone) = (output_rect(&o), self.free_area(&o));
        let size = window_geometry(w).size;
        // centred in the free room; one bigger than the room is made as big as it less the outer gap (keep-clear's open)
        let start = crate::placement::centred((size.w, size.h), zone);
        let opened = crate::placement::open(start, screen, zone, self.look.gaps_out).unwrap_or(start);
        let r = self.remembered_place(w).unwrap_or(opened);
        // where it is in the stack: it was put in front when it opened, and a window clicked since then stays in front of it
        self.place_at(w, r);
    }

    /// A floating window of one size that made itself larger (a question with more to say): moved so that all of it is in the free
    /// room, and asked to be as large as that where there is less.
    fn keep_on_screen(&mut self, w: &Window) {
        if !one_size(w) || !self.floating_shown().contains(w) || !self.free_floating(w) {
            return;
        }
        let Some(loc) = self.space.element_location(w) else { return };
        let (o, now) = (self.window_output(w), Rectangle::new(loc, window_size(w)));
        if let Some(r) = crate::placement::inside(now, output_rect(&o), self.free_area(&o), self.look.gaps_out) {
            self.place_at(w, r);
        }
    }

    /// Another window of the same program is open: one of the same class or of the same process (VS Code's dialogs are "code",
    /// its main window "com.microsoft.VSCode"), as the session's window places count them.
    fn program_has_another(&self, w: &Window, class: &str) -> bool {
        let pid = crate::wmctl::pid(self, w);
        self.all_windows().iter().any(|(x, _)| x != w && (title_app(x).1 == class || (pid > 0 && crate::wmctl::pid(self, x) == pid)))
    }

    /// Where a new window goes back to (places.rs), kept clear of the bar and the dock and no bigger than its screen now (the
    /// scale may have changed since); None: it opens as any other. One that cannot be resized keeps its own size, around the same
    /// middle.
    pub fn remembered_place(&self, w: &Window) -> Option<Rectangle<i32, Logical>> {
        let class = title_app(w).1;
        let mut p = *self.places.get(&class)?;
        if self.program_has_another(w, &class) {
            return None;
        }
        if one_size(w) {
            // (the password box: as high as what it asks)
            let size = window_size(w);
            p = Rectangle::new(p.loc + Point::from(((p.size.w - size.w) / 2, (p.size.h - size.h) / 2)), size);
        }
        let mid = Point::<f64, Logical>::from(((p.loc.x + p.size.w / 2) as f64, (p.loc.y + p.size.h / 2) as f64));
        if !self.space.outputs().any(|o| output_rect(o).to_f64().contains(mid)) {
            return None;
        }
        let (screen, zone) = self.screen_of(p);
        Some(crate::placement::open(p, screen, zone, self.look.gaps_out).unwrap_or(p))
    }

    /// A program's window closes: when it was its last one and a plain floating window (not tiled, maximized, full screen or
    /// minimized) of at least 120 x 80, its place and size are kept for its next window, in the session's file (places.rs).
    fn remember_place(&mut self, w: &Window) {
        use xdg_toplevel::State as S;
        let Some(s) = surface_of(w) else { return };
        if self.minimized.contains(w)
            || self.peek.contains(&s)
            || self.is_tiled(w, &s)
            || win_has(w, S::Maximized)
            || win_has(w, S::Fullscreen)
            // (nothing of a throwaway guest is kept)
            || s.client().is_some_and(|c| crate::guests::closed(&c))
        {
            return;
        }
        let class = title_app(w).1;
        if !crate::places::usable_class(&class) || self.program_has_another(w, &class) {
            return;
        }
        let Some(loc) = self.space.element_location(w).or_else(|| self.parked.iter().find(|(x, _, _)| x == w).map(|(_, _, at)| *at)) else {
            return;
        };
        let r = Rectangle::new(loc, window_size(w));
        if !crate::places::worth_keeping(r) || self.places.get(&class) == Some(&r) {
            return;
        }
        self.places.insert(class, r);
        self.kept.write(crate::places::path(), crate::places::format(&self.places));
    }

    /// The bar or the dock appeared, went or changed size: floating windows that now reach under them are moved out (and
    /// shortened if they must be: placement.rs's `fit`), and the windows of a tiling workspace are laid out in the new room.
    /// Only when the free room changed.
    pub fn keep_clear(&mut self) {
        let zones: Vec<Rectangle<i32, Logical>> = self.space.outputs().map(|o| self.free_area(o)).collect();
        if self.clear_zones == zones {
            return;
        }
        self.clear_zones = zones;
        // each moved in place in the stack (place_at), so a window behind a full screen one stays behind it
        for w in self.floating_shown() {
            // (full screen, maximized or snapped by what it was told, and not drawn yet: it has its place already)
            if laid_out_ahead(&w) {
                continue;
            }
            let Some(loc) = self.space.element_location(&w) else { continue };
            // the size asked for when the program has not drawn it yet (a screen just changed under it: windows_follow_outputs)
            let r = Rectangle::new(loc, size_to_be(&w));
            if r.size.w <= 0 || r.size.h <= 0 {
                continue;
            }
            let (screen, zone) = self.screen_of(r);
            // an X11 window places itself, and one that covers its screen exactly is left alone (a borderless game); said in
            // the journal once, because a program that only remembered the whole screen looks the same
            let x11 = w.x11_surface();
            let n = crate::placement::fit(r, screen, zone, x11.is_some()).unwrap_or(r);
            if let Some(x) = x11.filter(|_| n == r && r.loc == screen.loc && r.size == screen.size && zone != screen) {
                if self.left_alone.len() > 64 {
                    self.left_alone.clear();
                }
                if self.left_alone.insert(x.window_id()) {
                    let frame = if x.is_decorated() { "draws its own frame or none" } else { "asks for a frame" };
                    eprintln!("yggdrasil-compositor: {} (X11, {frame}) covers its screen and is left over the bar and the dock", x.class());
                }
            }
            self.place_at(&w, n);
        }
        // the tiles fill the room the bar, the dock and the taskbar leave: a dock that comes, goes, hides or shows changes it
        self.retile();
    }

    /// The keyboard goes back to the window used last on the workspace now showing (a panel's pop-up closed, or let go of it).
    pub fn focus_back(&mut self) {
        let next = self
            .focus_order
            .iter()
            .find(|s| self.space.elements().any(|w| is_window_of(w, s)))
            .cloned()
            .or_else(|| self.space.elements().rev().find_map(surface_of));
        self.give_keyboard(next, SERIAL_COUNTER.next_serial());
    }

    /// The window used last on the workspace now showing (the one shown as active; a panel may have the keyboard meanwhile).
    /// Only read here: which window is active is decided elsewhere.
    fn active_window(&self) -> Option<WlSurface> {
        self.focus_order.iter().find(|s| s.alive() && self.space.elements().any(|w| is_window_of(w, s))).cloned()
    }

    /// The keyboard stays with a panel (a layer surface) only while it is there: alive, on the layer map of a screen that is on,
    /// mapped (it has a picture) and asking for the keyboard. A panel that went (destroyed, its surface destroyed, unmapped, its
    /// screen gone, or no longer asking) gives it back through `focus_back` (the active window, or nobody): it must never hold
    /// the keyboard with nothing left to show for it (on the laptop a pop-up that went kept it and no window got a key). Called
    /// when a panel changes or goes, a surface is destroyed, and before every key. A window's keyboard and the lock's are left
    /// to their own rules: nothing here raises, reorders or activates a window.
    pub fn keyboard_check(&mut self) {
        if self.locked {
            return;
        }
        let Some(KbFocus::Wl(f)) = self.keyboard.current_focus() else { return };
        if self.window_for(&f).is_some() || (f.alive() && self.layer_holds(&f)) {
            return;
        }
        if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
            eprintln!("keyboard: {} went, the keyboard goes back", self.describe_focus(Some(&f)));
        }
        self.focus_back();
    }

    /// Whether `f` is a panel that may hold the keyboard (see `keyboard_check`).
    fn layer_holds(&self, f: &WlSurface) -> bool {
        use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, LayerSurfaceCachedState};
        let mapped = self.space.outputs().any(|o| layer_map_for_output(o).layer_for_surface(f, WindowSurfaceType::TOPLEVEL).is_some());
        mapped
            && smithay::backend::renderer::utils::with_renderer_surface_state(f, |s| s.buffer().is_some()).unwrap_or(false)
            && with_states(f, |st| {
                st.cached_state.get::<LayerSurfaceCachedState>().current().keyboard_interactivity != KeyboardInteractivity::None
            })
    }

    /// A panel's surface was committed: one that asks for the keyboard exclusively (the start menu) gets it as soon as it shows,
    /// and gives it back to the window when it hides or stops asking.
    fn layer_keyboard(&mut self, surface: &WlSurface) {
        use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, LayerSurfaceCachedState};
        if self.locked {
            return;
        }
        let (wants, layer) = with_states(surface, |st| {
            let c = *st.cached_state.get::<LayerSurfaceCachedState>().current();
            (c.keyboard_interactivity, c.layer)
        });
        let shown = smithay::backend::renderer::utils::with_renderer_surface_state(surface, |s| s.buffer().is_some()).unwrap_or(false);
        let has = self.focused_surface().as_ref() == Some(surface);
        if wants == KeyboardInteractivity::Exclusive && shown && matches!(layer, Layer::Top | Layer::Overlay) {
            if !has {
                self.give_keyboard(Some(surface.clone()), SERIAL_COUNTER.next_serial());
            }
        } else if has {
            // hidden, or no longer asking
            self.keyboard_check();
        }
    }

    /// Tells the programs whose windows are on `output` how to allocate their GPU buffers: the scanout feedback for a window
    /// the screen tried to show directly and could not for its buffer's format or the GPU's refusal (or does show directly),
    /// the asynchronous one (the formats the planes flip asynchronously) for a window that tears or was refused for it, the
    /// renderer's otherwise (Smithay's choice from the frame's states). A window is tried when its element (look::Clipped,
    /// xwayland::OpaqueElement) offers its buffer, which it does while it is drawn exactly as the program made it (a full
    /// screen window once it has settled); the element has the surface's own id, so the frame's state for it is the surface's.
    pub fn send_dmabuf_feedback(
        &self,
        output: &Output,
        render: &smithay::wayland::dmabuf::DmabufFeedback,
        scanout: &smithay::wayland::dmabuf::DmabufFeedback,
        asynchronous: &smithay::wayland::dmabuf::DmabufFeedback,
        states: &smithay::backend::renderer::element::RenderElementStates,
    ) {
        for w in self.space.elements() {
            if self.space.outputs_for_element(w).contains(output) {
                w.send_dmabuf_feedback(output, smithay::desktop::utils::surface_primary_scanout_output, |surface, _| {
                    smithay::backend::renderer::element::utils::select_dmabuf_feedback(surface, states, render, scanout, asynchronous)
                });
            }
        }
    }

    /// Whether a full screen window covers `output` now (on the workspace shown, drawn): when variable refresh is for
    /// (udev.rs).
    pub fn fullscreen_on(&self, output: &Output) -> bool {
        self.space.elements().any(|w| {
            win_has(w, xdg_toplevel::State::Fullscreen)
                && window_geometry(w).size.w > 0
                && self.space.outputs_for_element(w).contains(output)
        })
    }

    /// A full screen window committed (a game's frame): counted for each screen it covers (`game_commits`).
    fn count_game_commit(&self, w: &Window) {
        let now = std::time::Instant::now();
        for o in self.space.outputs_for_element(w) {
            let c = &o.user_data().get_or_insert(|| GameCommitsOf(std::cell::Cell::new(GameCommits::default()))).0;
            c.set(GameCommits { count: c.get().count + 1, last: Some(now) });
        }
    }

    /// The commits of the full screen windows on `output` since the start. Under variable refresh only these start a refresh
    /// of the screen; the pointer, the panels and every other change wait for the next one (udev.rs, `vrr_flip`).
    pub fn game_commits(&self, output: &Output) -> GameCommits {
        output.user_data().get::<GameCommitsOf>().map(|c| c.0.get()).unwrap_or_default()
    }

    /// Make a window full screen (the whole output).
    pub fn fullscreen(&mut self, window: &Window) {
        let r = output_rect(&self.window_output(window));
        self.fit_window(window, r, xdg_toplevel::State::Fullscreen);
    }

    /// A window has opened (an X11 one: XWayland has made its surface): list it for the panel, lay the workspace out again and
    /// give it the keyboard.
    pub fn adopt(&mut self, window: &Window, surface: &WlSurface, decorate: bool) {
        if decorate {
            self.decorated.push(surface.clone());
        }
        // an X11 window made full screen or maximized as it was shown goes back to where it would have gone (places are kept by
        // surface, which it has only now)
        if let Some(r) = window.user_data().get::<crate::xwayland::PlaceBefore>().and_then(|p| p.0.take()) {
            if !self.saved.iter().any(|(s, _)| s == surface) {
                self.saved.push((surface.clone(), r));
            }
        }
        // opened on a screen set to tile: it tiles (the session's tile-on-SCREEN rule, decided when a window opens)
        if self.tiling_screens.contains(&self.window_output(window).name()) && !self.screen_tiled.contains(surface) {
            self.screen_tiled.push(surface.clone());
        }
        self.opened_at.push(surface.clone());
        self.foreign_added(window);
        self.retile();
        // one that opened minimized (an X11 window that asked to) leaves the keyboard where it is, and so does a helper window
        // that takes no keyboard (Wine's tool and no-activate windows, 1x1 helpers: xwayland.rs, is_quiet) while a window or an open
        // menu of the desktop's has it
        if self.is_minimized(window) || (crate::xwayland::is_quiet_window(window) && self.focused_surface().is_some()) {
            return;
        }
        // the others are told they are no longer active (a full screen game under it would think it still has the keyboard)
        self.mark_active(window);
        self.give_keyboard(Some(surface.clone()), SERIAL_COUNTER.next_serial());
        self.touch_focus(surface);
    }

    /// Whether this window is minimized.
    pub fn is_minimized(&self, window: &Window) -> bool {
        self.minimized.contains(window)
    }

    /// A window has closed (an X11 one: unmapped or destroyed): forget it everywhere, and the keyboard goes to the window now on top.
    /// `is` picks the window out; `surface` is None for an X11 window that went before XWayland made its surface.
    pub fn window_gone(&mut self, surface: Option<&WlSurface>, is: impl Fn(&Window) -> bool) {
        self.wake();
        if let Some((w, _)) = self.all_windows().into_iter().find(|(w, _)| is(w)) {
            self.remember_place(&w);
        }
        let mut last_card = false;
        if let Some(s) = surface {
            self.screen_tiled.retain(|x| x != s);
            self.foreign_removed(s);
            self.capture_source_gone(|src| matches!(src, crate::capture::Source::Window(w) if w == s));
            self.decorated.retain(|x| x != s);
            self.corners.remove(s);
            self.focus_order.retain(|x| x != s);
            self.close_frames.retain(|(x, _)| x != s);
            self.opened_at.retain(|x| x != s);
            if let Some(sw) = &mut self.switcher {
                sw.forget(s);
                // its last window went: nothing is left to choose (it closes once the keyboard's next owner is known, below)
                last_card = sw.entries.is_empty();
            }
            self.bars.remove(s);
            self.saved.retain(|(x, _)| x != s);
            self.x11_snapped.retain(|x| x != s);
            self.floating.retain(|x| x != s);
            self.peek.retain(|x| x != s);
            // a window that went before its first picture was never placed
            self.unplaced.retain(|x| x != s);
        }
        self.parked.retain(|(w, _, _)| !is(w));
        self.minimized.retain(|w| !is(w));
        let gone = self.space.elements().find(|w| is(w)).cloned();
        if let Some(w) = gone {
            // shrinks and fades away from where it was last drawn (the backend takes its picture before the next frame)
            let shown = w.user_data().get::<std::cell::RefCell<crate::look::WinLook>>().and_then(|l| crate::look::shown(&l.borrow()));
            if let (true, true, Some(rect)) = (self.look.animate, self.pictures_of_closing, shown) {
                self.closing.push(crate::look::Closing {
                    id: smithay::backend::renderer::element::Id::new(),
                    rect,
                    start: self.clock.now(),
                    picture: None,
                });
            }
            self.space.unmap_elem(&w);
        }
        // the active look goes to the window now in front, and so does the keyboard, unless a panel's pop-up has it (the
        // calendar open while a program ends): what is typed belongs to what is open. The window in front is then the one used
        // last, so the keyboard goes to it when the pop-up goes (keyboard_check, focus_back)
        // (a helper window that takes no keyboard is passed over: xwayland.rs, is_quiet)
        let next = self.space.elements().rev().find(|w| surface_of(w).is_some() && !crate::xwayland::is_quiet_window(w)).cloned();
        if let Some(w) = &next {
            self.mark_active(w);
        }
        let next = next.as_ref().and_then(surface_of);
        if self.panel_has_keyboard() {
            if let Some(s) = &next {
                self.touch_focus(s);
            }
        } else {
            self.give_keyboard(next, SERIAL_COUNTER.next_serial());
        }
        if last_card {
            self.switcher_closed();
        }
        self.retile();
    }

    /// Whether a panel (a layer surface, not a window) has the keyboard and may keep it (`layer_holds`); while the switcher is
    /// open, whether it gets the keyboard back when the switcher closes.
    fn panel_has_keyboard(&self) -> bool {
        let f = if self.switcher.is_some() { self.switcher_back.clone() } else { self.focused_surface() };
        f.is_some_and(|f| f.alive() && self.window_for(&f).is_none() && self.layer_holds(&f))
    }

    /// The window of a surface, wherever it is (shown, minimized or on another workspace).
    pub fn window_for(&self, surface: &WlSurface) -> Option<Window> {
        self.space
            .elements()
            .chain(self.minimized.iter())
            .chain(self.parked.iter().map(|(w, _, _)| w))
            .find(|w| is_window_of(w, surface))
            .cloned()
    }

    /// The window of a surface on the workspace now showing.
    fn shown_window(&self, surface: &WlSurface) -> Option<Window> {
        self.space.elements().find(|w| is_window_of(w, surface)).cloned()
    }

    /// Whether the window of a surface is in a state (maximized, full screen, snapped left or right).
    fn has_state(&self, surface: &WlSurface, st: xdg_toplevel::State) -> bool {
        let Some(w) = self.window_for(surface) else { return false };
        if w.x11_surface().is_some() && matches!(st, xdg_toplevel::State::TiledLeft | xdg_toplevel::State::TiledRight) {
            return self.x11_snapped.contains(surface);
        }
        win_has(&w, st)
    }

    /// Give the keyboard to a surface (None: to nobody). The surface of an X11 window gets it as that X11 window (see KbFocus).
    pub fn give_keyboard(&mut self, surface: Option<WlSurface>, serial: Serial) {
        // while locked the keyboard is the lock's (a window opening or closing behind it must not take what is typed into the
        // lock); focus_back gives it to the window used last on unlocking
        if self.locked {
            return;
        }
        // while the switcher is open the keyboard is its own: this is what gets it when the switcher closes unchosen
        if self.switcher.is_some() {
            self.switcher_back = surface;
            return;
        }
        let focus = surface.map(|s| {
            let x11 = self.window_for(&s).and_then(|w| w.x11_surface().cloned());
            match x11 {
                Some(x) => KbFocus::X11(x),
                None => KbFocus::Wl(s),
            }
        });
        let kb = self.keyboard.clone();
        kb.set_focus(self, focus, serial);
    }

    /// The surface that has the keyboard (a window's, a panel's or the locker's).
    pub fn focused_surface(&self) -> Option<WlSurface> {
        self.keyboard.current_focus().and_then(|f| f.surface())
    }

    /// The window that has the keyboard, if a window has it.
    pub fn focused_window(&self) -> Option<Window> {
        self.focused_surface().and_then(|s| self.window_for(&s))
    }

    /// Show `window` as the active one and all others as not (Wayland windows hear it with their next configure).
    pub fn mark_active(&mut self, window: &Window) {
        for w in self.space.elements() {
            w.set_activated(w == window);
            if let Some(t) = w.toplevel() {
                t.send_pending_configure();
            }
        }
    }

    /// Bring a window forward (from minimized too) and give it the keyboard.
    pub fn activate_surface(&mut self, surface: &WlSurface) {
        self.wake();
        // a window on another workspace: go there first
        if let Some(ws) = self.parked.iter().find(|(w, _, _)| is_window_of(w, surface)).map(|(_, ws, _)| *ws) {
            self.switch_workspace(ws);
        }
        if let Some(i) = self.minimized.iter().position(|w| is_window_of(w, surface)) {
            self.unminimize(i);
        }
        // brought back for good (it was only on show with the minimized ones)
        self.peek.retain(|s| s != surface);
        let Some(window) = self.shown_window(surface) else { return };
        // its dialogs come with it, and one that must be answered first gets the keyboard (stacking.rs)
        self.raise_with_dialogs(&window);
        let window = self.keyboard_owner(&window);
        let Some(surface) = surface_of(&window) else { return };
        self.mark_active(&window);
        self.give_keyboard(Some(surface.clone()), SERIAL_COUNTER.next_serial());
        self.touch_focus(&surface);
    }

    /// A minimized window back on the desktop where it was (not yet raised or given the keyboard).
    fn unminimize(&mut self, i: usize) -> Window {
        let w = self.minimized.remove(i);
        let at = minimized_at(&w).get();
        if let Some(x) = w.x11_surface() {
            let _ = x.set_hidden(false);
            if let Some(r) = &self.x11_reader {
                r.iconic(x.window_id(), false);
            }
        }
        x11_place(&w, at, window_size(&w));
        self.space.map_element(w.clone(), at, true);
        self.retile();
        w
    }

    /// Super+Shift+M: the minimized windows shown over the desktop (still minimized: the dock and the window list say so), and
    /// again hidden. One brought forward from
    /// there (the dock, activate) stays on the desktop.
    pub fn toggle_peek(&mut self) {
        self.wake();
        if !self.peek.is_empty() {
            self.end_peek();
            self.focus_back();
            return;
        }
        let mut top = None;
        while !self.minimized.is_empty() {
            let w = self.unminimize(0);
            if let Some(s) = surface_of(&w) {
                self.peek.push(s);
            }
            top = Some(w);
        }
        if let Some(w) = top {
            self.mark_active(&w);
            let s = surface_of(&w);
            if let Some(s) = &s {
                self.touch_focus(s);
            }
            self.give_keyboard(s, SERIAL_COUNTER.next_serial());
        }
    }

    /// The minimized windows on show go back out of sight.
    fn end_peek(&mut self) {
        for s in std::mem::take(&mut self.peek) {
            self.minimize_surface(&s);
        }
    }

    pub fn close_surface(&mut self, surface: &WlSurface) {
        let Some(w) = self.window_for(surface) else { return };
        if let Some(t) = w.toplevel() {
            t.send_close();
        } else if let Some(x) = w.x11_surface() {
            // asked through WM_DELETE_WINDOW, or a program that cannot be asked ended (XKillClient: our Smithay fork)
            let _ = x.close();
        }
        self.close_frames.retain(|(s, _)| s != surface);
        self.close_frames.push((surface.clone(), std::time::Instant::now()));
        self.frames_to_close_in(surface);
    }

    /// A window that is not drawn (minimized, or on another workspace) gets about one frame a second (frames.rs), but a program
    /// may need them sooner to act on a close: an eframe program closes in its next frames, and a hidden Minos stopped a
    /// sign-out and a restart (2026-11-20).
    /// So for CLOSE_FRAMES after it was asked, a hidden window's frame requests are answered at once (when asked, and on each
    /// of its commits): only that window's, and only for a while, so a program that stays open (asking whether to save) does
    /// not keep drawing for nothing. A window on screen has its frames as usual.
    fn frames_to_close_in(&mut self, root: &WlSurface) {
        self.close_frames.retain(|(s, at)| s.alive() && at.elapsed() < CLOSE_FRAMES);
        if !self.close_frames.iter().any(|(s, _)| s == root) || self.space.elements().any(|w| is_window_of(w, root)) {
            return;
        }
        let Some(w) = self.window_for(root) else { return };
        let out = self.output.clone();
        w.send_frame(&out, self.mono_now(), Some(Duration::ZERO), |_, _| Some(out.clone()));
    }

    pub fn minimize_surface(&mut self, surface: &WlSurface) {
        self.wake();
        self.peek.retain(|s| s != surface);
        let Some(window) = self.shown_window(surface) else { return };
        self.put_away(&window);
        // the keyboard, and the active look, go to the window now on top
        let next = self.space.elements().rev().find(|w| surface_of(w).is_some()).cloned();
        if let Some(w) = &next {
            self.mark_active(w);
        }
        self.give_keyboard(next.as_ref().and_then(surface_of), SERIAL_COUNTER.next_serial());
    }

    /// Takes a window out of sight, to the minimized ones; who has the keyboard then is the caller's to say.
    pub fn put_away(&mut self, window: &Window) {
        minimized_at(window).set(self.space.element_location(window).unwrap_or_default());
        self.space.unmap_elem(window);
        // an X11 program is told it is hidden (_NET_WM_STATE_HIDDEN, and WM_STATE Iconic from Smithay), so a game may stop drawing
        if let Some(x) = window.x11_surface() {
            let _ = x.set_hidden(true);
            // and WM_STATE Iconic from our own connection, sent at once, which Wine watches (see x11asked.rs)
            if let Some(r) = &self.x11_reader {
                r.iconic(x.window_id(), true);
            }
        }
        // no longer the active window (an X11 one loses _NET_WM_STATE_FOCUSED)
        window.set_activated(false);
        if let Some(t) = window.toplevel() {
            t.send_pending_configure();
        }
        self.off_screen(window);
        self.minimized.push(window.clone());
        self.retile();
    }

    pub fn set_maximized(&mut self, surface: &WlSurface, on: bool) {
        let Some(w) = self.window_for(surface) else { return };
        if on {
            self.maximize(&w);
        } else {
            self.restore_window(&w);
        }
    }

    pub fn set_fullscreen(&mut self, surface: &WlSurface, on: bool) {
        let Some(w) = self.window_for(surface) else { return };
        if on {
            self.fullscreen(&w);
        } else {
            self.restore_window(&w);
        }
    }

    /// Whether a key is pressed in the dark: it lights the screens and does nothing else, since nobody saw what it would do (YGG-567). A
    /// modifier is known to the programs all the same, as it may be held for later keys, but what is pressed while it is held belongs
    /// to it, and it is no tap of Super. The media keys work in the dark as they do on the lock screen.
    fn in_the_dark(&mut self, code: u32, state: KeyState, mods: &ModifiersState, sym: u32, modifier: bool) -> bool {
        if state == KeyState::Released {
            self.dark_mods.retain(|c| *c != code);
            return false;
        }
        let dark = self.screens_dark();
        if !dark && self.dark_mods.is_empty() || shortcuts::find(&self.bindings, Mods::of(mods), sym).is_some_and(shortcuts::works_locked) {
            return false;
        }
        if dark {
            self.light_screens();
        }
        if modifier {
            self.dark_mods.push(code);
        }
        true
    }

    /// Decides what a key does: a shortcut (taken, not passed to the focused program) or nothing special.
    fn key_filter(&mut self, code: u32, state: KeyState, mods: &ModifiersState, sym: u32) -> FilterResult<Action> {
        // (AltGr and the lock keys too, which are no modifiers of a shortcut)
        let modifier = Keysym::from(sym).is_modifier_key();
        if self.in_the_dark(code, state, mods, sym, modifier) {
            (self.tap, self.repeating) = (None, None);
            if modifier {
                return FilterResult::Forward;
            }
            self.taken.push(code);
            return FilterResult::Intercept(Action::None);
        }
        if self.locked {
            // only the media keys' programs run on the lock screen (volume and brightness repeating); every other key goes to the lock
            self.tap = None;
            if state == KeyState::Pressed {
                self.repeating = None;
            }
            if state == KeyState::Pressed {
                if let Some(b) = shortcuts::find(&self.bindings, Mods::of(mods), sym).filter(|b| shortcuts::works_locked(b)) {
                    self.taken.push(code);
                    if b.repeat {
                        self.repeat_serial += 1;
                        self.repeating = Some((code, self.repeat_serial));
                    }
                    return FilterResult::Intercept(b.action.clone());
                }
            }
            if state == KeyState::Released {
                if self.repeating.is_some_and(|(c, _)| c == code) {
                    self.repeating = None;
                }
                if let Some(i) = self.taken.iter().position(|c| *c == code) {
                    self.taken.remove(i);
                    return FilterResult::Intercept(Action::None);
                }
            }
            return FilterResult::Forward;
        }
        // Settings records a shortcut: its keys go there and do nothing (the lock keys go on working)
        if state == KeyState::Pressed && (shortcuts::is_modifier(sym) || !modifier) && self.shortcut_told(Mods::of(mods), sym) {
            (self.tap, self.repeating) = (None, None);
            self.taken.push(code);
            return FilterResult::Intercept(Action::None);
        }
        if self.chooser.is_some() {
            // the profile question takes every key while it is open
            if state == KeyState::Pressed {
                self.chooser_key(sym);
            }
            return FilterResult::Intercept(Action::None);
        }
        if self.switcher.is_some() {
            // while the switcher is open: Tab moves on (below), the arrows move in the grid, Escape cancels, Enter or letting go
            // of Alt picks
            if state == KeyState::Pressed && shortcuts::is_escape(sym) {
                self.taken.push(code);
                return FilterResult::Intercept(Action::CancelSwitcher);
            }
            if state == KeyState::Pressed && (sym == keysyms::KEY_Return || sym == keysyms::KEY_KP_Enter) {
                self.taken.push(code);
                return FilterResult::Intercept(Action::CommitSwitcher);
            }
            let arrow = match sym {
                keysyms::KEY_Left => Some(switcher::Move::Left),
                keysyms::KEY_Right => Some(switcher::Move::Right),
                keysyms::KEY_Up => Some(switcher::Move::Up),
                keysyms::KEY_Down => Some(switcher::Move::Down),
                _ => None,
            };
            if let (KeyState::Pressed, Some(m)) = (state, arrow) {
                self.taken.push(code);
                self.switcher_step(m);
                return FilterResult::Intercept(Action::None);
            }
            if state == KeyState::Released && shortcuts::is_held_modifier(sym, self.switcher_hold) {
                self.queued.push(Action::CommitSwitcher);
            }
        }
        if state == KeyState::Released {
            if self.repeating.is_some_and(|(c, _)| c == code) {
                self.repeating = None;
            }
            if self.tap.as_ref().is_some_and(|(c, _)| *c == code) {
                if let Some((_, action)) = self.tap.take() {
                    self.queued.push(action);
                }
            }
            if let Some(i) = self.taken.iter().position(|c| *c == code) {
                self.taken.remove(i);
                return FilterResult::Intercept(Action::None);
            }
            return FilterResult::Forward;
        }
        // any other key pressed: a held key no longer repeats, a modifier held is no longer a tap
        self.repeating = None;
        self.tap = None;
        if shortcuts::is_modifier(sym) {
            // a modifier on its own does its binding when let go (Super: the start menu), and always reaches the program
            // (over a full screen window Super may be left to its program: a game that is played with it)
            let rests = !self.start_over_fullscreen && self.focused_window().is_some_and(|w| win_has(&w, xdg_toplevel::State::Fullscreen));
            self.tap = shortcuts::find(&self.bindings, Mods::of(mods), sym)
                .filter(|b| !(rests && b.action == Action::ToggleStart))
                .map(|b| (code, b.action.clone()));
            return FilterResult::Forward;
        }
        match shortcuts::find(&self.bindings, Mods::of(mods), sym) {
            Some(b) => {
                self.taken.push(code);
                if matches!(b.action, Action::NextWindow | Action::PrevWindow) {
                    // the switcher stays open while these modifiers (Alt for Alt+Tab) are held
                    self.switcher_hold = Mods { shift: false, ..Mods::of(mods) };
                }
                if b.repeat {
                    self.repeat_serial += 1;
                    self.repeating = Some((code, self.repeat_serial));
                }
                FilterResult::Intercept(b.action.clone())
            }
            None => FilterResult::Forward,
        }
    }

    /// A repeating binding's key was pressed: while it stays down, its action runs again after the keyboard's delay and then at
    /// its rate (the volume and brightness keys, the magnifier).
    fn start_repeat(&mut self, action: Action) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        let Some((_, serial)) = self.repeating else { return };
        let (rate, delay) = crate::input::repeat(&self.input);
        let every = Duration::from_millis(1000 / rate.max(1) as u64);
        let delay = Duration::from_millis(delay.max(0) as u64);
        let _ = self.loop_handle.insert_source(Timer::from_duration(delay), move |_, _, app| {
            // let go, or another key pressed meanwhile (on the lock screen too: its key handling ends a repeat the same way)
            if app.repeating.map(|(_, s)| s) != Some(serial) {
                return TimeoutAction::Drop;
            }
            app.run_action(action.clone());
            TimeoutAction::ToDuration(every)
        });
    }

    /// The tablet-mode switch changed (a 2-in-1 folded into a tablet, or opened): the tablet watcher is told
    /// (`/usr/lib/yggdrasil/tablet mode on|off`); it turns the built-in screen with the
    /// accelerometer (`transform`) and shows the on-screen keyboard while no keyboard is plugged in.
    pub fn tablet_mode(&self, on: bool) {
        const TABLET: &str = "/usr/lib/yggdrasil/tablet";
        if std::path::Path::new(TABLET).exists() {
            self.spawn(&format!("{TABLET} mode {}", if on { "on" } else { "off" }));
        }
    }

    /// A line for the panel's own connection, said at the end of this pass of the loop (control.rs).
    pub fn tell_panel(&mut self, line: &'static str) {
        if self.for_panel.len() < 16 {
            self.for_panel.push(line);
        }
    }

    pub fn spawn(&self, cmd: &str) {
        // /bin/sh by its path: the commands are looked up on the compositor's PATH by the shell (the tests give one of stand-ins)
        let mut c = std::process::Command::new("/bin/sh");
        crate::plain_signals(&mut c);
        // X11 programs go to this compositor's XWayland, never to the host's X server
        c.arg("-c").arg(cmd).env_remove("DISPLAY").env_remove("HYPRLAND_INSTANCE_SIGNATURE");
        if let Some(n) = self.x11_display {
            c.env("DISPLAY", format!(":{n}"));
        }
        if !self.socket.is_empty() {
            c.env("WAYLAND_DISPLAY", &self.socket);
        }
        match c.spawn() {
            // reaped in the background so no defunct processes pile up
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => eprintln!("yggdrasil-compositor: cannot start {cmd}: {e}"),
        }
    }

    /// The window the window shortcuts (close, maximize, snap ...) act on: the one with the keyboard, or, while a panel has it
    /// (the start menu, a pop-up), the window that was active under it: the compositor's shortcuts come before a panel's
    /// keyboard. Nothing while locked.
    fn focused(&self) -> Option<WlSurface> {
        if self.locked {
            return None;
        }
        match self.focused_surface() {
            Some(f) if self.space.elements().any(|w| is_window_of(w, &f)) => Some(f),
            _ => self.active_window(),
        }
    }

    pub fn run_action(&mut self, action: Action) {
        self.wake();
        use xdg_toplevel::State as S;
        let current = self.focused();
        let has = |app: &App, s: &WlSurface, st: S| app.has_state(s, st);
        match action {
            Action::None => {}
            // the panel's own actions through its command (yggdrasil-panelctl), as the session binds them
            // (a shell and two programs would take their time)
            Action::ToggleStart if self.panel_hears => self.tell_panel("start"),
            Action::ToggleStart => self.spawn(START),
            Action::Clipboard => self.spawn("yggdrasil-clipboard"),
            Action::Assistant => self.spawn("yggdrasil-panelctl ask-press"),
            Action::Calendar => self.spawn("yggdrasil-panelctl calendar"),
            Action::Fylgja(n) => self.spawn(&format!("yggdrasil-panelctl fylgja {n}")),
            Action::Exec(cmd) => self.spawn(&cmd),
            // the session's lock: logind asks the idle manager, which starts the lock screen (headless: no system bus, see headless.rs)
            Action::Lock => self.spawn("loginctl lock-session"),
            // the on-screen keyboard: the tablet watcher's when one runs, else yggdrasil-osk keeps it (packages/laptop)
            Action::Osk => self.spawn("yggdrasil-osk"),
            Action::Quit => self.quit(),
            Action::Close => {
                if let Some(s) = current {
                    // as the session's yggdrasil-close: a program that keeps running (keep-running) is minimized instead
                    let class = self.window_for(&s).map(|w| title_app(&w).1).unwrap_or_default();
                    if yggdrasil_conf::keep_running::keeps(&yggdrasil_conf::keep_running::load(), &class) {
                        self.minimize_surface(&s);
                    } else {
                        self.close_surface(&s);
                    }
                }
            }
            Action::Maximize => {
                if let Some(s) = current {
                    self.set_maximized(&s, !has(self, &s, S::Maximized));
                }
            }
            Action::Restore => {
                if let Some(s) = current {
                    if has(self, &s, S::Maximized)
                        || has(self, &s, S::Fullscreen)
                        || has(self, &s, S::TiledLeft)
                        || has(self, &s, S::TiledRight)
                    {
                        if let Some(w) = self.window_for(&s) {
                            self.restore_window(&w);
                        }
                    } else {
                        self.minimize_surface(&s);
                    }
                }
            }
            Action::Fullscreen => {
                if let Some(s) = current {
                    self.set_fullscreen(&s, !has(self, &s, S::Fullscreen));
                }
            }
            Action::Minimize => {
                if let Some(s) = current {
                    self.minimize_surface(&s);
                }
            }
            Action::ShowMinimized => self.toggle_peek(),
            Action::SnapLeft | Action::SnapRight => {
                let Some(t) = current.and_then(|s| self.window_for(&s)) else { return };
                let left = action == Action::SnapLeft;
                let area = self.half(&self.window_output(&t), left);
                self.fit_window(&t, area, if left { S::TiledLeft } else { S::TiledRight });
            }
            Action::NextWindow => self.cycle(1),
            Action::PrevWindow => self.cycle(-1),
            Action::CancelSwitcher => self.switcher_closed(),
            Action::CommitSwitcher => self.commit_switcher(),
            Action::TaskView => self.show_hint("Task view is not available yet"),
            Action::ToggleFloat => {
                if let Some(s) = current {
                    self.toggle_floating(&s);
                }
            }
            Action::Workspace(n) => self.switch_workspace(n),
            Action::WorkspaceNext => self.switch_workspace((self.current_ws + 1) % self.ws_count),
            Action::WorkspacePrev => self.switch_workspace((self.current_ws + self.ws_count - 1) % self.ws_count),
            Action::MoveToWorkspace(n) => {
                if let Some(s) = current {
                    self.move_to_workspace(&s, n);
                }
            }
        }
    }

    /// The profile of a workspace: set in workspaces.conf, or chosen when it was opened; None while it still has to be asked.
    fn ws_profile(&self, ws: usize) -> Option<Profile> {
        self.ws_conf.profile_of(ws).or(self.asked[ws])
    }

    /// Lay the windows of a tiling workspace out again (does nothing on a standard one).
    pub fn retile(&mut self) {
        self.wake();
        self.refit_maximized();
        // a window that is in a tile no more is told so: its size is its program's again
        for w in self.space.elements().filter(|w| surface_of(w).is_some_and(|s| !self.is_tiled(w, &s))) {
            let Some(t) = w.toplevel() else { continue };
            let was = t.with_pending_state(|s| {
                let was = s.states.contains(xdg_toplevel::State::TiledTop);
                if was {
                    IN_A_TILE.iter().for_each(|st| _ = s.states.unset(*st));
                }
                was
            });
            if was {
                t.send_pending_configure();
            }
        }
        // windows in the order they were opened, each on the screen it is on; maximized, full screen and floating ones keep out
        let mut tiled: Vec<(Window, Output)> = self
            .space
            .elements()
            .filter(|w| {
                // (an X11 window waits until XWayland has made its surface)
                let Some(s) = w.wl_surface() else { return false };
                self.is_tiled(w, &s)
            })
            .map(|w| (w.clone(), self.window_output(w)))
            .collect();
        if tiled.is_empty() {
            return;
        }
        tiled.sort_by_key(|(w, _)| w.wl_surface().and_then(|s| self.opened_at.iter().position(|x| *x == *s)).unwrap_or(usize::MAX));
        for o in self.space.outputs().cloned().collect::<Vec<_>>() {
            let here: Vec<Window> = tiled.iter().filter(|(_, x)| *x == o).map(|(w, _)| w.clone()).collect();
            if !here.is_empty() {
                self.tile_on(&o, &here);
            }
        }
    }

    /// Lay these windows out on one screen (dwindle in its free room).
    fn tile_on(&mut self, o: &Output, tiled: &[Window]) {
        let zone = self.free_area(o);
        // the session's gaps; each box holds the window and its border
        let b = self.look.border;
        let boxes = tiling::dwindle(zone, tiled.len(), self.look.gaps_in, self.look.gaps_out);
        let boxes = boxes
            .into_iter()
            .map(|r| Rectangle::new((r.loc.x + b, r.loc.y + b).into(), ((r.size.w - 2 * b).max(1), (r.size.h - 2 * b).max(1)).into()));
        for (w, r) in tiled.iter().zip(boxes) {
            if let Some(t) = w.toplevel() {
                t.with_pending_state(|s| {
                    IN_A_TILE.iter().for_each(|st| _ = s.states.set(*st));
                    s.size = Some(sent_size(w, r.size));
                });
                t.send_pending_configure();
            } else if w.x11_surface().is_some() {
                x11_place(w, r.loc, r.size);
            } else {
                continue;
            }
            self.relocate(w, r.loc);
        }
    }

    /// Ask for the profile of the workspace now showing, when it is empty and its profile is "ask".
    pub fn maybe_ask(&mut self) {
        if self.ws_profile(self.current_ws).is_none() && self.space.elements().next().is_none() && self.chooser.is_none() {
            self.chooser = Some((self.current_ws, 0));
        }
    }

    /// A key while the profile question is open.
    fn chooser_key(&mut self, sym: u32) {
        use smithay::input::keyboard::keysyms as k;
        let Some((ws, sel)) = self.chooser else { return };
        match sym {
            k::KEY_Left | k::KEY_Up | k::KEY_1 => self.chooser = Some((ws, 0)),
            k::KEY_Right | k::KEY_Down | k::KEY_Tab | k::KEY_2 => self.chooser = Some((ws, 1)),
            k::KEY_Return | k::KEY_KP_Enter => {
                self.asked[ws] = Some(if sel == 1 { Profile::Tiling } else { Profile::Standard });
                self.chooser = None;
                self.retile();
            }
            k::KEY_Escape => {
                self.asked[ws] = Some(Profile::Standard);
                self.chooser = None;
            }
            _ => {}
        }
    }

    /// Float or tile one window on a tiling workspace (Super+T).
    pub fn toggle_floating(&mut self, surface: &WlSurface) {
        if let Some(i) = self.floating.iter().position(|s| s == surface) {
            self.floating.remove(i);
        } else {
            self.floating.push(surface.clone());
        }
        self.retile();
    }

    /// Read the config files again that changed (their stamps, configs.rs): once a change the watch saw has rested
    /// (`config_changed`), and at once on `reload` (yggdrasil-wm asks for one after Settings saved a file). Every file read
    /// here is one of configs::files, the files the watch wakes the loop for.
    pub fn reload_config(&mut self) {
        self.wake();
        // which have something in them now, for the watch's wait (configs.rs: one of them missing or empty at the wait's end is
        // waited for once more)
        self.config_wait.read(crate::configs::files());
        use crate::configs::stamp;
        let (ws_t, sc_t) = (stamp(tiling::config_path()), stamp(shortcuts::config_path()));
        if ws_t != self.conf_stamps.0 {
            self.conf_stamps.0 = ws_t;
            self.ws_conf = tiling::parse(&std::fs::read_to_string(tiling::config_path()).unwrap_or_default());
            self.retile();
            self.maybe_ask();
        }
        // GTK's theme, icons or font changed (ygg-theme, Settings): X11 programs are told through XSETTINGS
        let gtk_t = stamp(crate::xwayland::gtk_ini_path());
        if gtk_t != self.gtk_ini_stamp {
            self.gtk_ini_stamp = gtk_t;
            self.x11_resources(false);
        }
        if sc_t != self.conf_stamps.1 {
            self.conf_stamps.1 = sc_t;
            let (b, _) = shortcuts::load(&std::fs::read_to_string(shortcuts::config_path()).unwrap_or_default());
            self.bindings = b;
        }
        // the accent, the style and "reduce motion" (appearance.conf, panel.conf), and the colour filter (panel.conf)
        let look_t = crate::look::Look::files().map(|f| f.and_then(stamp));
        if look_t != self.look_stamps {
            self.look_stamps = look_t;
            self.pointer_files_changed();
            let panel = yggdrasil_conf::PanelConf::load();
            (self.start_over_fullscreen, self.start_swipe) = (panel.start_over_fullscreen, panel.start_swipe);
            let filter = panel.color_filter;
            if filter != self.filter {
                eprintln!("yggdrasil-compositor: color filter: {}", filter.as_str());
                self.filter = filter;
                self.wake();
            }
            let look = crate::look::Look::load();
            if look != self.look {
                let gaps = (look.gaps_in, look.gaps_out, look.border, look.bar_gap)
                    != (self.look.gaps_in, self.look.gaps_out, self.look.border, self.look.bar_gap);
                let controls = look.controls != self.look.controls;
                let side = look.side != self.look.side;
                self.look = look;
                if gaps {
                    self.retile();
                }
                if controls {
                    // the controls of the other layout are another size: each window's corner is looked at again for them
                    let now = std::time::Instant::now();
                    for c in self.corners.values_mut() {
                        c.look_again(now);
                    }
                }
                if side {
                    self.controls_change_sides();
                }
            }
        }
        let op_t = stamp(crate::xwayland::opaque_path());
        if op_t != self.conf_stamps.2 {
            self.conf_stamps.2 = op_t;
            self.opaque_apps = crate::xwayland::parse_opaque(&std::fs::read_to_string(crate::xwayland::opaque_path()).unwrap_or_default());
        }
        // X11 programs at the screens' resolution, or stretched (xwayland.conf)
        let xw_t = stamp(yggdrasil_conf::x11::path());
        if xw_t != self.xwayland_conf_stamp {
            self.xwayland_conf_stamp = xw_t;
            self.follow_scale();
        }
        // the system's keyboard layout (keymap.rs): changed with localectl or by the installer
        let kb_t = crate::keymap::files().map(stamp);
        if kb_t != self.kb_stamps {
            self.kb_stamps = kb_t;
            let l = crate::keymap::system();
            let kb = self.keyboard.clone();
            self.keymap_configured();
            match self.keeping_locks(|app| kb.set_xkb_config(app, crate::keymap::xkb(&l))) {
                Ok(()) => self.kb_layout = Some((l.layout, l.variant)),
                Err(e) => eprintln!("yggdrasil-compositor: the system's keyboard layout {l:?} could not be loaded ({e:?})"),
            }
        }
        // the mouse and keyboard settings (Settings > Peripherals' input.conf, input.rs): key repeat at once
        let in_t = stamp(yggdrasil_wm::input::InputConf::path());
        if in_t != self.input_stamp {
            self.input_stamp = in_t;
            self.input = yggdrasil_wm::input::InputConf::load();
            let (rate, delay) = crate::input::repeat(&self.input);
            self.keyboard.change_repeat_info(rate, delay);
            self.access_keys_set();
        }
        // the screens that tile (Settings > Displays); windows opening there from now on tile
        let tl_t = stamp(yggdrasil_conf::tiling::path());
        if tl_t != self.tiling_stamp {
            self.tiling_stamp = tl_t;
            self.tiling_screens = yggdrasil_conf::tiling::outputs();
        }
        // Settings > Displays' main display (outputs.rs: the main screen)
        let md_t = stamp(yggdrasil_conf::display::path());
        if md_t != self.main_stamp {
            self.main_stamp = md_t;
            self.main_choice = yggdrasil_conf::display::load();
            self.choose_main();
            self.tearing = yggdrasil_conf::display::load_tearing();
        }
        // Settings > Displays' modes, scales and places (outputs.rs)
        self.reload_monitors();
    }

    pub fn touch_focus(&mut self, s: &WlSurface) {
        self.focus_order.retain(|x| x != s);
        self.focus_order.insert(0, s.clone());
    }

    /// Every window that exists, wherever it is (shown, minimized or on another workspace).
    pub fn all_windows(&self) -> Vec<(Window, bool)> {
        self.space
            .elements()
            .map(|w| (w.clone(), false))
            .chain(self.minimized.iter().map(|w| (w.clone(), true)))
            .chain(self.parked.iter().map(|(w, _, _)| (w.clone(), false)))
            .collect()
    }

    /// Alt+Tab: open the switcher (or move on in it). The card used last comes first, and the first Tab chooses the one before
    /// it (Shift+Tab the last); a single card is chosen either way. With no window at all, a hint says so.
    fn cycle(&mut self, dir: i32) {
        self.wake();
        match &mut self.switcher {
            Some(sw) => {
                if !sw.entries.is_empty() {
                    sw.index = (sw.index as i32 + dir).rem_euclid(sw.entries.len() as i32) as usize;
                }
            }
            None => {
                let entries = self.switcher_entries();
                if entries.is_empty() {
                    self.show_hint("No windows open");
                    return;
                }
                // one card is shown too (as Windows does), chosen; letting go of Alt then brings its window forward
                let i = if dir > 0 { 1.min(entries.len() - 1) } else { entries.len() - 1 };
                self.end_hint();
                self.switcher = Some(switcher::Switcher::new(entries, i, self.switcher_output(), switcher::Tones::load()));
                // the keyboard is the switcher's while it is open, as on Windows, KWin and Mutter: the window leaves it now
                // (wl_keyboard.leave; an X11 window loses the X input focus), so the keys meant for the switcher, Alt's release
                // among them, reach no program. The window kept it before, saw Alt go down and up with nothing between, took
                // that for a lone Alt and moved to its menu bar (VS Code, Vivaldi, GTK and Qt menus; YGG-246)
                self.switcher_back = self.focused_surface();
                let kb = self.keyboard.clone();
                kb.set_focus(self, None, SERIAL_COUNTER.next_serial());
            }
        }
    }

    /// The screen the switcher and the hint show on: the one of the window with the keyboard, else the one under the pointer.
    fn switcher_output(&self) -> Output {
        match self.focused_surface().and_then(|s| self.shown_window(&s)) {
            Some(w) => self.window_output(&w),
            None => self.output_at(self.pointer_location),
        }
    }

    /// Show a short line for `switcher::HINT_TIME` (a hint showing already gives way to it): drawn when it appears and once
    /// more when it goes, with one timer to end it.
    fn show_hint(&mut self, text: &str) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        self.end_hint();
        let ends = self.loop_handle.insert_source(Timer::from_duration(switcher::HINT_TIME), |_, _, app| {
            // the timer is spent (dropped here): the hint goes without removing it again
            if app.hint.take().is_some() {
                app.wake();
            }
            TimeoutAction::Drop
        });
        if let Ok(timer) = ends {
            self.hint = Some(switcher::Hint::new(text, self.switcher_output(), timer));
            self.wake();
        }
    }

    /// logind's LockedHint for this session (`busctl`, started and not waited for: the lock never waits on the bus), on the
    /// hardware backend only (`tell_logind`).
    fn locked_hint(&self, locked: bool) {
        if !self.tell_logind {
            return;
        }
        let mut c = std::process::Command::new("busctl");
        crate::plain_signals(&mut c)
            .args(["--system", "--timeout=5", "call", "org.freedesktop.login1", "/org/freedesktop/login1/session/auto"])
            .args(["org.freedesktop.login1.Session", "SetLockedHint", "b", if locked { "true" } else { "false" }])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        match c.spawn() {
            // reaped in the background so no defunct process is left
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => eprintln!("yggdrasil-compositor: logind not told the session is {}: {e}", if locked { "locked" } else { "unlocked" }),
        }
    }

    /// The hint goes now (the switcher opened, the screen locked), its timer with it.
    fn end_hint(&mut self) {
        if let Some(h) = self.hint.take() {
            self.loop_handle.remove(h.timer);
            self.wake();
        }
    }

    /// The hint's line while one shows, for the control socket.
    pub fn hint_info(&self) -> Vec<String> {
        self.hint.iter().map(|h| h.text.clone()).collect()
    }

    /// The switcher's cards, most recently used first: every window, those of a group (`groups`) together on one card at the
    /// place of the one of them used last.
    fn switcher_entries(&self) -> Vec<Vec<WlSurface>> {
        // (not the helper windows that are not listed either: xwayland.rs, is_quiet)
        let existing: Vec<WlSurface> =
            self.all_windows().iter().filter(|(w, _)| !crate::xwayland::is_quiet_window(w)).filter_map(|(w, _)| surface_of(w)).collect();
        let mut list: Vec<WlSurface> = self.focus_order.iter().filter(|s| existing.contains(s)).cloned().collect();
        for s in existing {
            if !list.contains(&s) {
                list.push(s);
            }
        }
        let groups = self.groups();
        let mut out: Vec<Vec<WlSurface>> = vec![];
        for s in &list {
            if out.iter().any(|e| e.contains(s)) {
                continue;
            }
            match groups.iter().find(|g| g.contains(s)) {
                Some(g) => out.push(list.iter().filter(|x| g.contains(x)).cloned().collect()),
                None => out.push(vec![s.clone()]),
            }
        }
        out
    }

    /// The windows that share a screen of the workspace showing, as the switcher groups them: on each screen, the windows
    /// snapped to its halves (Super+Left and Super+Right) when both halves are taken, and the windows tiled there (a tiling
    /// workspace, or a screen set to tile) when there are two or more. A window in neither is a card of its own.
    pub fn groups(&self) -> Vec<Vec<WlSurface>> {
        use xdg_toplevel::State as S;
        let mut out = vec![];
        for o in self.space.outputs() {
            let here: Vec<(Window, WlSurface)> = self
                .space
                .elements()
                .filter(|w| self.window_output(w) == *o && !self.peek.iter().any(|p| is_window_of(w, p)))
                .filter_map(|w| surface_of(w).map(|s| (w.clone(), s)))
                .collect();
            let side = |st: S| here.iter().filter(|(_, s)| self.has_state(s, st)).map(|(_, s)| s.clone()).collect::<Vec<_>>();
            let (left, right) = (side(S::TiledLeft), side(S::TiledRight));
            if !left.is_empty() && !right.is_empty() {
                out.push(left.into_iter().chain(right).collect());
            }
            let tiled: Vec<WlSurface> = here
                .iter()
                .filter(|(w, s)| self.is_tiled(w, s) && !self.has_state(s, S::TiledLeft) && !self.has_state(s, S::TiledRight))
                .map(|(_, s)| s.clone())
                .collect();
            if tiled.len() >= 2 {
                out.push(tiled);
            }
        }
        out
    }

    /// The switcher's cards as it draws them: each card's windows with their places, its title and app.
    fn switcher_cards(&self) -> Vec<switcher::Card> {
        let Some(sw) = &self.switcher else { return vec![] };
        sw.entries
            .iter()
            .map(|e| {
                let windows: Vec<(Window, Point<i32, Logical>)> = e
                    .iter()
                    .filter_map(|s| self.window_for(s))
                    .map(|w| {
                        let at = self.space.element_location(&w).unwrap_or_default();
                        (w, at)
                    })
                    .collect();
                let (title, app_id) = windows.first().map(|(w, _)| title_app(w)).unwrap_or_default();
                let title = if windows.len() > 1 { switcher::group_title(&title, windows.len() - 1) } else { title };
                // a native Steam game names its window after itself: its program's SteamAppId says which game it is
                let steam = windows
                    .first()
                    .filter(|_| yggdrasil_conf::guest::of(&app_id).is_none())
                    .and_then(|(w, _)| self.window_pid(w))
                    .and_then(crate::icons::steam_game_of);
                switcher::Card { windows, title, app_id, steam }
            })
            .collect()
    }

    /// The process a window belongs to: a Wayland one's client, an X11 one's as the X server knows it (x11asked.rs; until it has
    /// said, what the window says itself, _NET_WM_PID).
    pub fn window_pid(&self, w: &Window) -> Option<u32> {
        if let Some(x) = w.x11_surface() {
            return self.x11_reader.as_ref().and_then(|r| r.pid(x.window_id())).or_else(|| x.pid());
        }
        let s = w.toplevel()?.wl_surface().clone();
        let c = self.display_handle.get_client(s.id()).ok()?;
        c.get_credentials(&self.display_handle).ok().and_then(|cr| u32::try_from(cr.pid).ok()).filter(|pid| *pid > 0)
    }

    /// An arrow key in the switcher.
    fn switcher_step(&mut self, m: switcher::Move) {
        self.wake();
        let cards = self.switcher_cards();
        if let Some(sw) = &mut self.switcher {
            let g = switcher::grid_of(sw, &cards);
            sw.index = g.step(sw.index, m);
        }
    }

    /// Letting go of Alt, Enter or a click: the chosen card's windows come forward (a minimized one back, one on another
    /// workspace with it), its first window, the one used last, in front with the keyboard (told on entering that Alt is up
    /// when Alt's release chose it).
    fn commit_switcher(&mut self) {
        self.wake();
        let Some(sw) = self.switcher.take() else { return };
        if let Some(e) = sw.entries.get(sw.index) {
            for s in e.iter().rev() {
                self.activate_surface(s);
            }
        }
        if self.keyboard.current_focus().is_some() {
            self.switcher_back = None;
        } else {
            // none of the card's windows could come forward: the keyboard goes back as on Escape
            self.keyboard_back();
        }
    }

    /// The switcher closed with no window chosen (Escape, a click outside it, its last window gone).
    fn switcher_closed(&mut self) {
        self.switcher = None;
        self.keyboard_back();
    }

    /// The keyboard back from the switcher to what had it when it opened (or was given it meanwhile) while that is still there
    /// (a window on the workspace showing, a panel that may hold it: `layer_holds`), else to the window used last; nothing had
    /// it, nothing gets it.
    fn keyboard_back(&mut self) {
        match self.switcher_back.take() {
            Some(s) if s.alive() && (self.shown_window(&s).is_some() || self.layer_holds(&s)) => {
                self.give_keyboard(Some(s), SERIAL_COUNTER.next_serial());
            }
            Some(_) => self.focus_back(),
            None => {}
        }
    }

    /// A mouse button while the switcher is open: a click on a card picks it, one outside the panel closes it. Taken in any case.
    fn switcher_click(&mut self) {
        let cards = self.switcher_cards();
        let Some(sw) = &mut self.switcher else { return };
        let g = switcher::grid_of(sw, &cards);
        let at = self.pointer_location - sw.output.current_location().to_f64();
        match g.hit(at) {
            Some(i) => {
                sw.index = i;
                self.commit_switcher();
            }
            None if !g.panel.to_f64().contains(at) => {
                self.wake();
                self.switcher_closed();
            }
            None => {}
        }
    }

    /// What the switcher shows, for the control socket: one line per card (`*` the chosen one, else `-`; the app ids of its
    /// windows; where the card is, empty when it is out of sight), or nothing while it is closed.
    pub fn switcher_info(&self) -> Vec<String> {
        let cards = self.switcher_cards();
        let Some(sw) = &self.switcher else { return vec![] };
        let g = switcher::grid_of(sw, &cards);
        let o = sw.output.current_location();
        cards
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let apps: Vec<String> = c.windows.iter().map(|(w, _)| crate::wmctl::field(&title_app(w).1)).collect();
                let r = g.cards[i];
                let place =
                    if g.shows(i) { format!("{},{}\t{}x{}", o.x + r.loc.x, o.y + r.loc.y, r.size.w, r.size.h) } else { String::new() };
                format!("{}\t{}\t{}", if i == sw.index { "*" } else { "-" }, apps.join(","), place)
            })
            .collect()
    }

    /// How many workspaces there are now (see `tiling::WORKSPACES`).
    pub fn workspace_count(&self) -> usize {
        self.ws_count
    }

    /// One more workspace, past the last (ext-workspace's create): its number, or None when there are `WORKSPACES` already.
    /// It stays until it is left empty.
    pub fn make_workspace(&mut self) -> Option<usize> {
        (self.ws_count < WORKSPACES).then(|| {
            self.ws_count += 1;
            self.wake();
            self.ws_count - 1
        })
    }

    /// The workspaces past `WORKSPACES_KEPT` at the end that hold no window and are not shown go, the last first (the numbers
    /// of the others stay as they are).
    fn trim_workspaces(&mut self) {
        while self.ws_count > WORKSPACES_KEPT {
            let last = self.ws_count - 1;
            if last == self.current_ws || self.parked.iter().any(|(_, ws, _)| *ws == last) {
                break;
            }
            self.ws_count -= 1;
        }
    }

    /// Show another workspace: the windows of this one are put aside, those of the other come back. A workspace past the last
    /// one there is (up to `WORKSPACES`) is made.
    pub fn switch_workspace(&mut self, n: usize) {
        self.wake();
        let n = n.min(WORKSPACES - 1);
        self.ws_count = self.ws_count.max(n + 1);
        if n == self.current_ws {
            return;
        }
        // the minimized windows on show go out of sight first (they belong to no desktop)
        self.end_peek();
        let here = self.current_ws;
        let shown: Vec<Window> = self.space.elements().cloned().collect();
        for w in shown {
            let loc = self.space.element_location(&w).unwrap_or_default();
            self.space.unmap_elem(&w);
            self.off_screen(&w);
            self.parked.push((w, here, loc));
        }
        let mut still = vec![];
        for (w, ws, loc) in std::mem::take(&mut self.parked) {
            if ws == n {
                self.space.map_element(w, loc, false);
            } else {
                still.push((w, ws, loc));
            }
        }
        self.parked = still;
        self.current_ws = n;
        self.trim_workspaces();
        // an empty workspace asks again (when its profile is "ask")
        if self.space.elements().next().is_none() {
            self.asked[n] = None;
        }
        self.retile();
        self.maybe_ask();
        let next = self.focus_order.iter().find(|s| self.space.elements().any(|w| is_window_of(w, s))).cloned();
        self.give_keyboard(next, SERIAL_COUNTER.next_serial());
    }

    /// Send a window to another workspace, from the one showing (it disappears) or from any other. One that comes to the workspace
    /// showing is the window in use there. A minimized window stays where it is: it belongs to no workspace.
    pub fn move_to_workspace(&mut self, surface: &WlSurface, n: usize) {
        let n = n.min(WORKSPACES - 1);
        if let Some(i) = self.parked.iter().position(|(w, _, _)| is_window_of(w, surface)) {
            self.ws_count = self.ws_count.max(n + 1);
            if n == self.current_ws {
                let (window, _, loc) = self.parked.remove(i);
                self.space.map_element(window, loc, false);
                self.retile();
                self.activate_surface(surface);
            } else {
                self.parked[i].1 = n;
            }
            self.trim_workspaces();
            self.wake();
            return;
        }
        if n == self.current_ws {
            return;
        }
        if self.shown_window(surface).is_some() {
            self.ws_count = self.ws_count.max(n + 1);
        }
        let Some(window) = self.shown_window(surface) else { return };
        let loc = self.space.element_location(&window).unwrap_or_default();
        self.space.unmap_elem(&window);
        self.off_screen(&window);
        self.parked.push((window, n, loc));
        self.retile();
        let next = self.focus_order.iter().find(|s| *s != surface && self.space.elements().any(|w| is_window_of(w, s))).cloned();
        self.give_keyboard(next, SERIAL_COUNTER.next_serial());
    }

    /// The pointer's look for resizing at `pos`: the arrows of the edge a window is being resized by (the compositor's resize,
    /// whoever started it), else of the resize grip under the pointer while nothing holds the pointer. Not called from inside a
    /// grab (Smithay holds the grab's lock while one runs).
    fn resize_look(&self, pos: Point<f64, Logical>) -> Option<smithay::input::pointer::CursorIcon> {
        use smithay::input::pointer::CursorIcon as C;
        let by_button = self.pointer.with_grab(|_, g| g.downcast_ref::<ByButton<Resize>>().map(|r| r.what.edges));
        let by_pen = || {
            let tool = self.pen.tool.as_ref().filter(|_| self.pen.is_pen())?;
            tool.with_grab(|_, g| g.downcast_ref::<ByPen<Resize>>().map(|r| r.what.edges))
        };
        let edges = match by_button.or_else(by_pen) {
            Some(resizing) => resizing,
            None => self.edge_at(pos).map(|(_, e)| e),
        }?;
        Some(match edges {
            ResizeEdge::Top => C::NResize,
            ResizeEdge::Bottom => C::SResize,
            ResizeEdge::Left => C::WResize,
            ResizeEdge::Right => C::EResize,
            ResizeEdge::TopLeft => C::NwResize,
            ResizeEdge::TopRight => C::NeResize,
            ResizeEdge::BottomLeft => C::SwResize,
            ResizeEdge::BottomRight => C::SeResize,
            _ => return None,
        })
    }

    fn bar_visible(&self, w: &Window) -> bool {
        let Some(s) = w.wl_surface() else { return false };
        self.decorated.contains(&s) && !win_has(w, xdg_toplevel::State::Fullscreen)
    }

    /// The window controls (the pill), in screen coordinates: in the window's top corner on their side, the other one
    /// (corners.rs: the first held the program's own buttons), or at their end of its bar.
    fn bar_rect(&self, w: &Window) -> Option<Rectangle<i32, Logical>> {
        if !self.bar_visible(w) {
            return None;
        }
        let loc = self.space.element_location(w)?;
        let size = window_geometry(w).size;
        let layout = self.look.controls;
        let (width, margin) = (deco::width(layout), deco::margin_x(layout));
        let place = self.controls_place(w);
        let x = if self.controls_at_left(place) { loc.x + margin } else { loc.x + size.w - width - margin };
        // Windows-style buttons sit at the very top, in the corner, on a bar too
        let in_bar = if layout == yggdrasil_conf::DesktopLayout::Windows { 0 } else { (bar_height(w) - deco::PILL_H) / 2 };
        let y = if place == crate::corners::Place::Bar { in_bar } else { deco::MARGIN_Y };
        Some(Rectangle::new((x, loc.y + y).into(), (width, deco::PILL_H).into()))
    }

    /// What a window's controls are drawn from: the layout, whether the window is in front and maximized, the button under the
    /// pointer, whether the program's top strip under them is dark (as its corner was found, else the desktop's style), and how
    /// round the window's corner is where the Windows-style close button sits in it.
    fn bar_key(&self, w: &Window, surface: &WlSurface) -> BarKey {
        let corner = self.corners.get(surface);
        let dark = match corner.and_then(|c| c.seen_color()) {
            Some([r, g, b]) => 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) < 128_000,
            None => self.look.dark,
        };
        let in_corner = self.controls_place(w) != crate::corners::Place::Other;
        // while a button is held down no other one answers to the pointer
        let hover = self.bar_hover.as_ref().filter(|h| h.0 == *surface && self.bar_pressed.as_ref().is_none_or(|p| p == *h));
        let hover = hover.map(|(_, h)| *h);
        BarKey {
            layout: self.look.controls,
            side: self.look.side,
            active: self.focused_surface().as_ref() == Some(surface),
            hover,
            pressed: hover.is_some() && self.bar_pressed.is_some(),
            maximized: win_has(w, xdg_toplevel::State::Maximized),
            dark,
            corner: if in_corner && !win_has(w, xdg_toplevel::State::Maximized) { self.look.rounding } else { 0 },
            // (that of its own screen: another one it reaches onto shows the same picture)
            scale: self.window_output(w).current_scale().fractional_scale(),
        }
    }

    /// Super and the left button move the window under the pointer, Super and the right button resize it (from the nearest corner).
    fn super_drag(&mut self, serial: Serial, button: u32) -> bool {
        if !self.keyboard.modifier_state().logo || !(button == 0x110 || button == 0x111) {
            return false;
        }
        let pos = self.pointer_location;
        // the window in front at the pointer (not one behind a panel or another window: stacking.rs)
        let Some(window) = self.under(pos).and_then(|u| u.window().cloned()) else { return false };
        let Some(loc) = self.space.element_location(&window) else { return false };
        let Some(surface) = surface_of(&window) else { return false };
        let pointer = self.pointer.clone();
        let start = smithay::input::pointer::GrabStartData { focus: None, button, location: pos };
        // a full screen window's program gets the press
        if button == 0x110 {
            let Some(what) = self.move_of(window, pos) else { return false };
            self.activate_surface(&surface);
            pointer.set_grab(self, ByButton { start, what }, serial, Focus::Clear);
        } else {
            let size = window_size(&window);
            let (right, bottom) = (pos.x - loc.x as f64 > size.w as f64 / 2.0, pos.y - loc.y as f64 > size.h as f64 / 2.0);
            let edges = match (right, bottom) {
                (true, true) => ResizeEdge::BottomRight,
                (true, false) => ResizeEdge::TopRight,
                (false, true) => ResizeEdge::BottomLeft,
                (false, false) => ResizeEdge::TopLeft,
            };
            let Some(what) = self.resize_of(window, edges) else { return false };
            self.activate_surface(&surface);
            pointer.set_grab(self, ByButton { start, what: what.anywhere() }, serial, Focus::Clear);
        }
        true
    }

    /// A click on the window controls or a resize grip. Returns true when the compositor took it (the program under it never sees it).
    fn press_on_decoration(&mut self, serial: Serial, button: u32) -> bool {
        let pos = self.pointer_location;
        let pointer = self.pointer.clone();
        let start = smithay::input::pointer::GrabStartData { focus: None, button, location: pos };
        if let Some((window, edges)) = self.edge_at(pos) {
            let Some(surface) = surface_of(&window) else { return false };
            let Some(what) = self.resize_of(window, edges) else { return false };
            self.activate_surface(&surface);
            pointer.set_grab(self, ByButton { start, what }, serial, Focus::Clear);
            return true;
        }
        let Some((window, hit)) = self.bar_at(pos) else { return false };
        let Some(surface) = surface_of(&window) else { return false };
        // the other mouse buttons have nothing to do here, and the program under it does not see them
        if button != 0x110 {
            return true;
        }
        self.activate_surface(&surface);
        match hit {
            Hit::Close | Hit::Minimize | Hit::Maximize => {
                self.wake();
                self.bar_pressed = Some((surface, hit));
                pointer.set_grab(self, ByButton { start, what: PressedButton }, serial, Focus::Clear);
            }
            Hit::Drag => {
                let now = self.clock.now();
                let double =
                    matches!(&self.last_click, Some((t, s)) if s == &surface && now.saturating_sub(*t) < Duration::from_millis(400));
                self.last_click = Some((now, surface.clone()));
                if double {
                    let on = !self.has_state(&surface, xdg_toplevel::State::Maximized);
                    self.set_maximized(&surface, on);
                } else if let Some(what) = self.move_of(window, pos) {
                    pointer.set_grab(self, ByButton { start, what }, serial, Focus::Clear);
                }
            }
        }
        true
    }

    /// The window whose controls are under the pointer, and which part of them.
    fn bar_under_pointer(&self) -> Option<(WlSurface, Hit)> {
        self.bar_at(self.pointer_location).and_then(|(w, h)| Some((surface_of(&w)?, h)))
    }

    /// The mouse button that went down on a window button was let go: on it, that does what it is for; beside it, nothing.
    pub fn bar_released(&mut self, surface: &WlSurface, hit: Hit) {
        self.wake();
        if self.bar_under_pointer().is_none_or(|(s, h)| s != *surface || h != hit) {
            return;
        }
        match hit {
            Hit::Close => self.close_surface(surface),
            Hit::Minimize => self.minimize_surface(surface),
            Hit::Maximize => {
                let on = !self.has_state(surface, xdg_toplevel::State::Maximized);
                self.set_maximized(surface, on);
            }
            Hit::Drag => {}
        }
    }

    /// How this frame sees `output`: its corner and scale, and the magnifier's zoom about the pointer when the pointer is on it.
    pub fn camera(&self, output: &Output) -> crate::look::Camera {
        let origin = output.current_location();
        let scale = output.current_scale().fractional_scale();
        let mut cam = crate::look::Camera::plain(origin, scale);
        if self.zoom > 1.0 && output_rect(output).to_f64().contains(self.pointer_location) {
            cam.zoom = self.zoom;
            cam.focus = (self.pointer_location - origin.to_f64()).to_physical(scale);
        }
        cam
    }

    /// What is drawn this frame, front to back: panels on the top layers, the windows with their title bars, then the layers behind.
    /// One output's part: everything is placed relative to the output's own corner and drawn at its scale (the nested window has
    /// one output at 0,0 with scale 1; the headless backend may have several, side by side, at any scale). The switcher and the
    /// hint show on the screen that had the keyboard's window when they opened, the profile question on the first output.
    pub fn scene<R: Draw>(&mut self, renderer: &mut R, output: &Output) -> Vec<R::Elem>
    where
        R::TextureId: Send + Clone + 'static,
    {
        use smithay::backend::renderer::element::AsRenderElements;
        // a window that changed its place or size under a pointer at rest has another button there now, or none
        self.bar_hover = self.bar_under_pointer();
        let mut out: Vec<R::Elem> = vec![];
        let origin = output.current_location();
        let cam = self.camera(output);
        // A program's pictures are made at the output's scale (Smithay sizes them by it when drawn) and, under the magnifier,
        // stretched by the zoom about their zoomed corner (look::Clipped, as an animation stretches a window); the compositor's
        // own pictures are given their zoomed size.
        let scale = Scale::from(cam.scale);
        let zoomed = |size: smithay::utils::Size<i32, Logical>| (cam.zoom != 1.0).then(|| size.to_f64().upscale(cam.zoom).to_i32_round());
        let lift = |els: Vec<WaylandSurfaceRenderElement<R>>, at: Point<i32, smithay::utils::Physical>| -> Vec<R::Elem> {
            if cam.zoom == 1.0 {
                els.into_iter().map(R::Elem::from).collect()
            } else {
                let shape = crate::look::Shape { scale, clip: None, origin: at, rescale: Scale::from(cam.zoom) };
                els.into_iter().map(|e| R::Elem::from(crate::look::Clipped::new(e, shape))).collect()
            }
        };
        let s = cam.s();
        let primary = output == &self.output;
        let layer_els = |renderer: &mut R, layers: &[Layer], out: &mut Vec<R::Elem>| {
            let map = layer_map_for_output(output);
            for layer in layers {
                for l in map.layers_on(*layer).rev() {
                    let Some(geo) = map.layer_geometry(l) else { continue };
                    let at = cam.point((origin + geo.loc).to_f64()).to_i32_round();
                    out.extend(lift(l.render_elements::<WaylandSurfaceRenderElement<R>>(renderer, at, scale, 1.0), at));
                }
            }
        };
        if !self.asked_at_start {
            self.asked_at_start = true;
            self.maybe_ask();
        }
        // where a picture made by the compositor (in logical coordinates of the space) goes on this output
        let at = |p: Point<i32, Logical>| -> Point<f64, smithay::utils::Physical> { cam.point(p.to_f64()) };
        let screen = logical_size(output);
        // (from here to the layers: what lies over every panel, so a panel under it does not count as shown, `note_shown`)
        // the drags' icons: the pointer's under the pointer (which is drawn on top of the scene), a finger's under the finger
        for (icon, held, offset) in self.drag_icons() {
            if !icon.is_alive() {
                continue;
            }
            let p = at(held.to_i32_round() + offset).to_i32_round();
            let els =
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<R>>(renderer, icon, p, scale, 1.0, Kind::Unspecified);
            match Guest::of(icon) {
                Some(g) => {
                    let all = smithay::desktop::utils::bbox_from_surface_tree(icon, (0, 0));
                    let room = Rectangle::new(all.loc, (all.size.w.min(guests::ICON_MAX), all.size.h.min(guests::ICON_MAX)).into());
                    let rect = Rectangle::new(p + in_px(room.loc, s), in_px(room.size.to_point(), s).to_size());
                    out.extend(
                        guests::frame(icon, rect, in_px((guests::FRAME, 0).into(), s).x, g.colour, false).into_iter().map(R::Elem::from),
                    );
                    let shape = crate::look::Shape { scale, clip: Some((rect, 0)), origin: p, rescale: Scale::from(cam.zoom) };
                    out.extend(els.into_iter().map(|e| R::Elem::from(crate::look::Clipped::new(e, shape))));
                }
                None => out.extend(lift(els, p)),
            }
        }
        out.extend(self.held_elements(renderer, output));
        if let Some(h) = self.hint.as_mut().filter(|h| h.output == *output) {
            out.extend(switcher::hint_elements(renderer, h, self.fonts.as_ref()));
        }
        if primary {
            if let Some((ws, sel)) = self.chooser {
                if self.chooser_art.as_ref().map(|(k, _)| *k != (ws, sel)).unwrap_or(true) {
                    if let Some(f) = &self.fonts {
                        self.chooser_art = Some(((ws, sel), switcher::make_chooser(f, ws, sel, &switcher::Tones::load())));
                    }
                }
                if let Some((_, buf)) = &self.chooser_art {
                    let (w, h) = switcher::chooser_size();
                    let p = at(origin + Point::from(((screen.w - w) / 2, (screen.h - h) / 2)));
                    let size = zoomed((w, h).into());
                    if let Ok(el) = MemoryRenderBufferRenderElement::from_buffer(renderer, p, buf, None, None, size, Kind::Unspecified) {
                        out.push(R::Elem::from(el));
                    }
                }
            }
        }
        if self.switcher.as_ref().is_some_and(|sw| sw.output == *output) {
            let cards = self.switcher_cards();
            if let Some(sw) = &mut self.switcher {
                out.extend(switcher::elements(renderer, sw, &cards, self.fonts.as_ref()));
            }
        }
        // X11 menus and tooltips, last shown in front, over everything but the switcher and the profile question; each where its
        // X window is (its surface is all of the X window, a shadow drawn into it included)
        for x in self.overlays.iter().rev() {
            let loc = cam.point(self.overlay_rect(x).loc.to_f64()).to_i32_round();
            let els = x.render_elements::<WaylandSurfaceRenderElement<R>>(renderer, loc, scale, 1.0);
            if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
                // only when it changes, so a frame loop does not fill the log
                static SEEN: std::sync::Mutex<Vec<(u32, usize)>> = std::sync::Mutex::new(Vec::new());
                let mut seen = SEEN.lock().unwrap();
                let now = (x.window_id(), els.len());
                if !seen.contains(&now) {
                    // and only for the menus there are (an id stayed for every menu ever shown)
                    let open: Vec<u32> = self.overlays.iter().map(|o| o.window_id()).collect();
                    seen.retain(|(w, _)| *w != now.0 && open.contains(w));
                    seen.push(now);
                    eprintln!("x11: menu or tooltip {} drawn with {} pieces at {loc:?}", now.0, now.1);
                }
            }
            out.extend(lift(els, loc));
        }
        // A full screen window in front (a game, a video) covers the top bar and the dock: the Top layer then goes behind the
        // windows. The Overlay layer (the lock's own picture, alerts that must be seen) stays in front.
        // (on this screen alone, and the same rule the pointer follows: stacking.rs)
        let full_front = self.fullscreen_in_front(output);
        layer_els(renderer, if full_front { &[Layer::Overlay][..] } else { &[Layer::Overlay, Layer::Top][..] }, &mut out);
        let now = self.clock.now();
        let art = crate::look::art(&mut self.art, &self.look, s);
        // closed windows shrinking away, over the windows
        self.closing.retain(|c| crate::look::closing_place(c, now).is_some());
        for c in &self.closing {
            let Some((buffer, on)) = &c.picture else { continue };
            if *on != output.name() {
                continue;
            }
            if let Some((rect, alpha)) = crate::look::closing_place(c, now) {
                let geo = rect.seen(&cam);
                out.extend(crate::look::closing_piece(renderer, c, buffer, geo, alpha).map(R::Elem::from));
            }
        }
        let front = self.front_window();
        let windows: Vec<Window> = self.space.elements().rev().cloned().collect();
        let front_full = full_front.then(|| windows.iter().find(|w| self.window_output(w) == *output).cloned()).flatten();
        for w in windows {
            let Some(loc) = self.space.element_location(&w) else { continue };
            let geo = window_geometry(&w);
            if geo.size.w <= 0 || geo.size.h <= 0 {
                // nothing drawn yet (a window waiting for its first picture)
                continue;
            }
            let full = win_has(&w, xdg_toplevel::State::Fullscreen);
            // where it should be: its place, and the size the compositor asked for while the program has not drawn it yet
            let asked = asked_size(&w);
            // a window that will not fit its screen is drawn shrunk to fit (fit_scale), stretched there as an animation is
            let fit = self.fit_scale(&w);
            let shown = if fit < 1.0 { geo.size.to_f64().upscale(fit).to_i32_round() } else { geo.size };
            let goal = Rectangle::new(loc, asked.unwrap_or(shown));
            let wl = w.user_data().get_or_insert(|| std::cell::RefCell::new(crate::look::WinLook::default()));
            // the window moved or resized by hand is drawn where the hand puts it, not animated after it; a button or a finger held
            // anywhere else stops no other window's animation (YGG-144)
            let by_hand = self.by_hand.as_ref() == Some(&w);
            let (rect, alpha) = crate::look::place(&mut wl.borrow_mut(), goal, asked.is_some(), self.look.animate, by_hand, now);
            let guest = Guest::of_window(&w);
            if let Some(g) = &guest {
                // (every screen draws every window: only its own says whether it is in front)
                let on_its_screen = self.window_output(&w) == *output;
                out.extend(self.guest_tag(
                    renderer,
                    &w,
                    g,
                    rect,
                    &cam,
                    on_its_screen.then_some(full && front_full.as_ref() == Some(&w)),
                    full,
                    now,
                ));
            }
            // the controls sit on top of the program's own picture, so they come first in a front-to-back list
            if let (Some(r), Some(surface)) = (self.bar_rect(&w), surface_of(&w)) {
                let key = self.bar_key(&w, &surface);
                if self.bars.get(&surface).map(|b| b.key != key).unwrap_or(true) {
                    self.bars.insert(surface.clone(), deco::make(key));
                }
                if let Some(bar) = self.bars.get(&surface) {
                    if let Ok(el) = MemoryRenderBufferRenderElement::from_buffer(
                        renderer,
                        at(r.loc),
                        &bar.buffer,
                        None,
                        Some(bar.whole()),
                        zoomed(r.size).or(Some(r.size)),
                        Kind::Unspecified,
                    ) {
                        out.push(R::Elem::from(el));
                    }
                }
                // the bar under the pill, above the program's picture, in the colour of the program's own top strip
                if let Some((strip, id, rgb)) = self.bar_strip(&w) {
                    let corner = at(strip.loc).to_i32_round();
                    let size = strip.size.to_f64().upscale(cam.zoom).to_physical_precise_round(cam.scale);
                    out.push(R::Elem::from(crate::look::Strip::new(id, Rectangle::new(corner, size), [rgb[0], rgb[1], rgb[2], 255])));
                }
            }
            // drawn at `rect`: its picture stretched there while an animation runs, else as it is
            // (made at the output's scale `s0`, stretched about the corner by the animation and the magnifier together)
            let s0 = cam.scale;
            let (sx, sy) = crate::look::stretch(rect, geo.size);
            let stretch = Scale::from((sx * cam.zoom, sy * cam.zoom));
            let corner = crate::look::RectF { x: rect.x, y: rect.y, w: 0.0, h: 0.0 }.seen(&cam).loc;
            let draw_at: Point<i32, smithay::utils::Physical> =
                corner - Point::from(((geo.loc.x as f64 * s0).round() as i32, (geo.loc.y as f64 * s0).round() as i32));
            let main: Vec<WaylandSurfaceRenderElement<R>> = match w.toplevel() {
                Some(t) => {
                    let shape = crate::look::Shape { scale: Scale::from(s0), clip: None, origin: corner, rescale: stretch };
                    // its menus (xdg popups) in front, not clipped (a guest's: each to its own size, in a frame)
                    let mut menus = vec![];
                    // (from the program's own picture: a bar above it is not part of its surface)
                    let own = picture_geometry(&w).loc;
                    for (popup, offset) in PopupManager::popups_for_surface(t.wl_surface()) {
                        let size = popup.geometry().size;
                        let o = (own + offset - popup.geometry().loc).to_physical_precise_round(s0);
                        let els = render_elements_from_surface_tree::<R, WaylandSurfaceRenderElement<R>>(
                            renderer,
                            popup.wl_surface(),
                            draw_at + o,
                            s0,
                            alpha,
                            Kind::Unspecified,
                        );
                        let Some(g) = &guest else {
                            menus.extend(els);
                            continue;
                        };
                        let from = own + offset - geo.loc;
                        let place = crate::look::RectF {
                            x: rect.x + from.x as f64 * sx,
                            y: rect.y + from.y as f64 * sy,
                            w: size.w as f64 * sx,
                            h: size.h as f64 * sy,
                        };
                        let place = place.seen(&cam);
                        let px = in_px((guests::FRAME, 0).into(), s).x;
                        out.extend(guests::frame(popup.wl_surface(), place, px, g.colour, false).into_iter().map(R::Elem::from));
                        out.extend(R::window_elements(self, renderer, els, false, crate::look::Shape { clip: Some((place, 0)), ..shape }));
                    }
                    out.extend(R::window_elements(self, renderer, menus, false, shape));
                    render_elements_from_surface_tree(renderer, t.wl_surface(), draw_at, s0, alpha, Kind::Unspecified)
                }
                None => w.render_elements::<WaylandSurfaceRenderElement<R>>(renderer, draw_at, Scale::from(s0), alpha),
            };
            let square = full || win_has(&w, xdg_toplevel::State::Maximized);
            let clip = crate::look::clip_of(rect, &cam, &self.look, square);
            // the border in front of the picture, the shadow behind it; neither in full screen nor maximized
            let around = (!square).then(|| {
                let active = front.as_ref().is_some_and(|f| is_window_of(&w, f));
                match &guest {
                    Some(g) => {
                        let look = g.look(&self.look);
                        let art = crate::look::art(self.guest_art.entry(g.colour).or_default(), &look, s);
                        crate::look::deco(renderer, &art, &wl.borrow(), clip.0, active, alpha, &look)
                    }
                    None => crate::look::deco(renderer, &art, &wl.borrow(), clip.0, active, alpha, &self.look),
                }
            });
            // a guest's window is never without its frame: there inside its edges, and round one too small for the other
            if let (Some(g), Some(t)) = (&guest, w.toplevel()) {
                if around.as_ref().is_none_or(|d| d.strips.is_empty()) {
                    let px = in_px((guests::FRAME, 0).into(), s).x;
                    out.extend(guests::frame(t.wl_surface(), clip.0, px, g.colour, square).into_iter().map(R::Elem::from));
                }
            }
            let mut back = vec![];
            if let Some(d) = around {
                out.extend(d.front.into_iter().map(R::Elem::from));
                out.extend(d.strips.into_iter().map(R::Elem::from));
                back = d.back;
            }
            // a full screen X11 window, a game, or a program in opaque.conf is drawn opaque: see OPAQUE_SHADER in xwayland.rs
            let opaque = w
                .x11_surface()
                .is_some_and(|x| x.is_fullscreen() || crate::xwayland::is_game(x) || crate::xwayland::listed(x, &self.opaque_apps));
            let shape = crate::look::Shape { scale: Scale::from(s0), clip: Some(clip), origin: corner, rescale: stretch };
            out.extend(R::window_elements(self, renderer, main, opaque, shape));
            out.extend(back.into_iter().map(R::Elem::from));
        }
        layer_els(
            renderer,
            if full_front { &[Layer::Top, Layer::Bottom, Layer::Background][..] } else { &[Layer::Bottom, Layer::Background][..] },
            &mut out,
        );
        out
    }

    /// The tag of a guest's window drawn at `rect` (guests.rs): none while the pointer is on it, and in full screen only for the
    /// first seconds in front.
    #[allow(clippy::too_many_arguments)]
    fn guest_tag<R: Draw>(
        &mut self,
        renderer: &mut R,
        w: &Window,
        guest: &Guest,
        rect: crate::look::RectF,
        cam: &crate::look::Camera,
        in_front: Option<bool>,
        full: bool,
        now: Duration,
    ) -> Option<R::Elem>
    where
        R::TextureId: Send + Clone + 'static,
    {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        let surface = surface_of(w)?;
        if let Some(since) = in_front.and_then(|front| guests::full_since(&surface, front, now)) {
            if since == now {
                // one more frame when its time is over
                let _ = self.loop_handle.insert_source(Timer::from_duration(guests::TAG_FULL), |_, _, app| {
                    app.wake();
                    TimeoutAction::Drop
                });
            }
        }
        if !self.tag_shown(&surface, full, now) || self.tag_hover.as_ref() == Some(&surface) {
            return None;
        }
        let fonts = self.fonts.as_ref()?;
        let at =
            Rectangle::new((rect.x.round() as i32, rect.y.round() as i32).into(), (rect.w.round() as i32, rect.h.round() as i32).into());
        let (r, place) = guests::tag_rect(fonts, &guest.name, at, full, self.tag_room(w));
        let s = cam.s();
        let px = switcher::art_px(r.size, s);
        let buf = self.tags.picture(fonts, guest, place, s);
        let src = Rectangle::from_size((px.0 as f64, px.1 as f64).into());
        let size = if cam.zoom == 1.0 { r.size } else { r.size.to_f64().upscale(cam.zoom).to_i32_round() };
        switcher::picture_element(renderer, crate::look::RectF::of(r).seen(cam).loc, buf, src, size).map(R::Elem::from)
    }

    /// Whether the tag of a guest's window has its time: always but in full screen.
    fn tag_shown(&self, surface: &WlSurface, full: bool, now: Duration) -> bool {
        !full || guests::shown_since(surface).is_some_and(|t| now.saturating_sub(t) < guests::TAG_FULL)
    }

    /// What the tag of a guest's window may take above it: its screen without the bar, and nothing for a tile (another may be there)
    /// or a maximized window.
    fn tag_room(&self, w: &Window) -> Option<Rectangle<i32, Logical>> {
        let tile = surface_of(w).is_none_or(|s| self.is_tiled(w, &s));
        (!tile && !win_has(w, xdg_toplevel::State::Maximized)).then(|| self.free_area(&self.window_output(w)))
    }

    /// The guest's window whose tag is at `pos`, when no window lies over it there.
    fn tag_at(&self, pos: Point<f64, Logical>) -> Option<WlSurface> {
        let fonts = self.fonts.as_ref()?;
        for w in self.space.elements().rev() {
            let Some(at) = self.space.element_location(w) else { continue };
            let shown = Rectangle::new(at, window_geometry(w).size.to_f64().upscale(self.fit_scale(w)).to_i32_round());
            if let Some(guest) = Guest::of_window(w) {
                let full = win_has(w, xdg_toplevel::State::Fullscreen);
                let (tag, _) = guests::tag_rect(fonts, &guest.name, shown, full, self.tag_room(w));
                if tag.to_f64().contains(pos) {
                    return surface_of(w);
                }
            }
            if shown.to_f64().contains(pos) {
                return None;
            }
        }
        None
    }

    /// The window whose border shows the accent: the one with the keyboard, or, while a panel has it (the start menu), the one
    /// that had it last.
    fn front_window(&self) -> Option<WlSurface> {
        let f = self.focused_surface()?;
        if self.space.elements().any(|w| is_window_of(w, &f)) {
            return Some(f);
        }
        let on_layer = self.space.outputs().any(|o| layer_map_for_output(o).layer_for_surface(&f, WindowSurfaceType::ALL).is_some());
        on_layer.then(|| self.focus_order.iter().find(|s| self.space.elements().any(|w| is_window_of(w, s))).cloned()).flatten()
    }

    /// Something is moving: frames go on being drawn until it has settled (never while the clock is stopped).
    pub fn animating(&self) -> bool {
        self.clock.running()
            && (!self.closing.is_empty()
                || self.space.elements().any(|w| {
                    w.user_data().get::<std::cell::RefCell<crate::look::WinLook>>().is_some_and(|l| crate::look::animating(&l.borrow()))
                }))
    }

    /// The shader for opaque X11 windows, built once (the first time a full screen X11 window is drawn).
    fn opaque_shader(&mut self, renderer: &mut GlesRenderer) -> Option<smithay::backend::renderer::gles::GlesTexProgram> {
        if self.opaque_shader.is_none() {
            let built = renderer.compile_custom_texture_shader(crate::xwayland::OPAQUE_SHADER, &[]);
            if let Err(e) = &built {
                eprintln!("yggdrasil-compositor: the shader for opaque X11 windows did not build, they are drawn as they are: {e}");
            }
            self.opaque_shader = Some(built.ok());
        }
        self.opaque_shader.clone().flatten()
    }

    /// Something changed: draw the screens again soon (every screen; `wake_outputs` when only some changed).
    pub fn wake(&self) {
        self.dirty.borrow_mut().all = true;
        self.ping.ping();
    }

    /// A program's commit changed something that may show on any screen (a menu, a window that moved or changed size).
    pub fn wake_all_by_commit(&self) {
        {
            let mut d = self.dirty.borrow_mut();
            d.all = true;
            d.all_by_commit = true;
        }
        self.ping.ping();
    }

    /// Only these screens changed: by a program's commit (`by_commit`), or by input or the compositor itself.
    pub fn wake_outputs(&self, outputs: &[Output], by_commit: bool) {
        {
            let mut d = self.dirty.borrow_mut();
            for o in outputs {
                match d.outputs.iter_mut().find(|(x, _)| x == o) {
                    Some((_, c)) => *c |= by_commit,
                    None => d.outputs.push((o.clone(), by_commit)),
                }
            }
        }
        self.ping.ping();
    }

    /// What changed since the last time the backend asked (its ping handler asks once a pass).
    /// A copy changed with the screen it copies.
    pub fn take_dirty(&self) -> Dirty {
        let mut d = std::mem::take(&mut *self.dirty.borrow_mut());
        let copies: Vec<(Output, bool)> =
            self.copies().filter_map(|(copy, of)| Some((copy.clone(), d.outputs.iter().find(|(o, _)| o == of)?.1))).collect();
        d.outputs.extend(copies);
        d
    }

    /// Now on the frame clock (CLOCK_MONOTONIC): the time every frame callback is sent with.
    pub fn mono_now(&self) -> Duration {
        self.frame_clock.now().into()
    }

    pub fn quit(&mut self) {
        self.loop_signal.stop();
    }

    /// An output changed size or scale (the nested window was resized, the headless backend was told to): lay the panels out
    /// again, resize the lock surfaces and tell the programs the new scale.
    pub fn output_resized(&mut self) {
        self.wake();
        for o in self.space.outputs().cloned().collect::<Vec<_>>() {
            layer_map_for_output(&o).arrange();
        }
        self.retile();
        self.resize_lock_surfaces();
        self.apply_scale();
    }

    /// A screen went (switched off or unplugged): out of the space, its panels told they are closed, its lock surface dropped.
    /// A panel or lock surface of it that had the keyboard gives it back (to the window used last, or to another lock surface).
    pub fn output_gone(&mut self, o: &Output) {
        let focus = self.focused_surface();
        let layers: Vec<LayerSurface> = layer_map_for_output(o).layers().cloned().collect();
        let mut had = false;
        for l in layers {
            had |= focus.as_ref() == Some(l.wl_surface());
            l.layer_surface().send_close();
            layer_map_for_output(o).unmap_layer(&l);
        }
        self.space.unmap_output(o);
        self.capture_source_gone(|src| matches!(src, crate::capture::Source::Output(x) if x == o));
        self.power.off.retain(|n| *n != o.name());
        if self.locked {
            self.lock_screen_gone(o);
        } else if had {
            self.focus_back();
        }
    }

    /// The screens changed (`before`: the name and rectangle of each that was on): windows go along with their screen, keeping
    /// their place on it, and those on a screen that went move to the first one; then each is fitted to its screen again
    /// (maximized, full screen and snapped ones to its room; floating ones pulled back inside its free room, so a smaller mode or
    /// scale leaves none of them off the screen, and kept clear of the bar and the dock). Windows on other desktops and minimized
    /// ones are moved alike.
    pub fn windows_follow_outputs(&mut self, before: &[(String, Rectangle<i32, Logical>)]) {
        use xdg_toplevel::State as S;
        for o in self.space.outputs().cloned().collect::<Vec<_>>() {
            layer_map_for_output(&o).arrange();
        }
        let now: Vec<(Output, Rectangle<i32, Logical>)> = self.space.outputs().map(|o| (o.clone(), output_rect(o))).collect();
        let main = self.output.clone();
        // where a window goes with its screen, and that screen; None when its screen stayed as it was
        let follow = |r: Rectangle<i32, Logical>| -> Option<(Rectangle<i32, Logical>, Output)> {
            let mid = Point::<i32, Logical>::from((r.loc.x + r.size.w / 2, r.loc.y + r.size.h / 2));
            let (name, old) = before.iter().find(|(_, o)| o.contains(mid))?;
            let (o, new) = now.iter().find(|(o, _)| o.name() == *name).or_else(|| now.iter().find(|(o, _)| *o == main))?;
            (new != old).then(|| (Rectangle::new(new.loc + (r.loc - old.loc), r.size), o.clone()))
        };
        let gap = self.look.gaps_out;
        // inside the screen it went with (a window that covered its old screen exactly, a borderless game, covers the new one)
        let inside = |app: &Self, r: Rectangle<i32, Logical>, old: Rectangle<i32, Logical>, o: &Output| {
            let screen = output_rect(o);
            if before.iter().any(|(_, b)| *b == old) {
                return screen;
            }
            crate::placement::inside(r, screen, app.free_area(o), gap).unwrap_or(r)
        };
        // which one (an index), where it was, where it goes with its screen, and that screen
        type Moved = (usize, Rectangle<i32, Logical>, Rectangle<i32, Logical>, Output);
        let saved: Vec<Moved> = self.saved.iter().enumerate().filter_map(|(i, (_, r))| follow(*r).map(|(n, o)| (i, *r, n, o))).collect();
        for (i, r, n, o) in saved {
            self.saved[i].1 = inside(self, n, r, &o);
        }
        for w in &self.minimized {
            let r = Rectangle::new(minimized_at(w).get(), window_size(w));
            if let Some((n, o)) = follow(r) {
                minimized_at(w).set(inside(self, n, r, &o).loc);
            }
        }
        let parked: Vec<Moved> = self
            .parked
            .iter()
            .enumerate()
            .filter_map(|(i, (w, _, at))| {
                let r = Rectangle::new(*at, size_to_be(w));
                follow(r).map(|(n, o)| (i, r, n, o))
            })
            .collect();
        for (i, r, n, o) in parked {
            let w = self.parked[i].0.clone();
            let floating = ![S::Maximized, S::Fullscreen, S::TiledLeft, S::TiledRight].into_iter().any(|st| win_has(&w, st));
            let n = if floating { inside(self, n, r, &o) } else { n };
            self.parked[i].2 = n.loc;
            if n.size != r.size {
                if let Some(t) = w.toplevel() {
                    t.with_pending_state(|s| s.size = Some(sent_size(&w, n.size)));
                    t.send_pending_configure();
                }
            }
            x11_place(&w, n.loc, n.size);
        }
        for w in self.space.elements().cloned().collect::<Vec<_>>() {
            let Some(loc) = self.space.element_location(&w) else { continue };
            let r = Rectangle::new(loc, size_to_be(&w));
            let Some((n, o)) = follow(r) else { continue };
            self.relocate(&w, n.loc);
            x11_place(&w, n.loc, n.size);
            let Some(s) = surface_of(&w) else { continue };
            if win_has(&w, S::Fullscreen) {
                self.fullscreen(&w);
            } else if win_has(&w, S::Maximized) {
                self.maximize(&w);
            } else if self.has_state(&s, S::TiledLeft) || self.has_state(&s, S::TiledRight) {
                let left = self.has_state(&s, S::TiledLeft);
                let area = self.half(&o, left);
                self.fit_window(&w, area, if left { S::TiledLeft } else { S::TiledRight });
            } else if !self.is_tiled(&w, &s) {
                let f = inside(self, n, r, &o);
                if f != n {
                    self.place_at(&w, f);
                }
            }
        }
    }

    /// The output a surface is shown on (a panel's own, a window's first), else the first one.
    pub fn output_of(&self, surface: &WlSurface) -> Output {
        for o in self.space.outputs() {
            if layer_map_for_output(o).layer_for_surface(surface, WindowSurfaceType::ALL).is_some() {
                return o.clone();
            }
        }
        if let Some(w) = self.space.elements().find(|w| is_window_of(w, surface)) {
            if let Some(o) = self.space.outputs_for_element(w).into_iter().next() {
                return o;
            }
        }
        self.output.clone()
    }

    /// Settles which screens each window is on (`Space::refresh`). A window that came to a screen of another scale (moved there,
    /// or its desktop shown there after the screens changed) is told that scale: it would go on drawing for the old one and be
    /// stretched.
    pub fn refresh_space(&mut self) {
        self.space.refresh();
        let moved = self.space.elements().any(|w| {
            let o = self.space.outputs_for_element(w).into_iter().next();
            o.is_some_and(|o| self.told_scale(w, &o))
        });
        if moved {
            self.apply_scale();
        }
    }

    /// Notes the scale of `o` as the one window `w` is told; whether it was told another before.
    fn told_scale(&self, w: &Window, o: &Output) -> bool {
        struct Told(std::cell::Cell<f64>);
        let scale = o.current_scale().fractional_scale();
        let told = w.user_data().get_or_insert(|| Told(std::cell::Cell::new(0.0)));
        told.0.replace(scale) != scale
    }

    /// Every panel and window is told the scale of its output: the fractional scale (wp-fractional-scale) and the whole-number
    /// buffer scale (wl_surface version 6). Only changes are sent.
    pub fn apply_scale(&self) {
        let tell = |o: &Output, surface: &WlSurface, states: &smithay::wayland::compositor::SurfaceData| {
            let s = o.current_scale();
            smithay::wayland::fractional_scale::with_fractional_scale(states, |fs| fs.set_preferred_scale(s.fractional_scale()));
            // never a transform: the nested window's output is "flipped" only because of how OpenGL counts rows
            smithay::wayland::compositor::send_surface_state(surface, states, s.integer_scale(), smithay::utils::Transform::Normal);
        };
        for o in self.space.outputs() {
            for l in layer_map_for_output(o).layers() {
                l.with_surfaces(|surface, states| tell(o, surface, states));
            }
        }
        for w in self.space.elements() {
            let o = self.space.outputs_for_element(w).into_iter().next().unwrap_or_else(|| self.output.clone());
            w.with_surfaces(|surface, states| tell(&o, surface, states));
            self.told_scale(w, &o);
        }
    }

    /// While locked: the locker's own picture for this output, and nothing of the session's. Only the modifiers that sticky keys
    /// hold are said over it.
    pub fn lock_elements<R: Draw>(&mut self, renderer: &mut R, output: &Output) -> Vec<R::Elem>
    where
        R::TextureId: Send + Clone + 'static,
    {
        let scale = output.current_scale().fractional_scale();
        let mut out = self.held_elements(renderer, output);
        if let Some(s) = self.lock_surface_on(output) {
            let els: Vec<WaylandSurfaceRenderElement<R>> =
                render_elements_from_surface_tree(renderer, s, (0, 0), scale, 1.0, Kind::Unspecified);
            out.extend(els.into_iter().map(R::Elem::from));
        }
        out
    }

    /// Where the sign of held modifiers may be on a screen, from the screen's own corner: beside the panels, or anywhere over the
    /// lock screen.
    fn held_area(&self, output: &Output) -> Rectangle<i32, Logical> {
        if self.locked {
            return Rectangle::from_size(logical_size(output));
        }
        let mut free = self.free_area(output);
        free.loc -= output.current_location();
        free
    }

    /// Where the sign is on a screen, in the space.
    pub fn held_sign_at(&self, output: &Output) -> Option<Rectangle<i32, Logical>> {
        let sign = self.held_sign.as_ref()?;
        let mut r = sign.rect(self.fonts.as_ref(), self.held_area(output));
        r.loc += output.current_location();
        Some(r)
    }

    fn held_elements<R: Draw>(&mut self, renderer: &mut R, output: &Output) -> Vec<R::Elem>
    where
        R::TextureId: Send + Clone + 'static,
    {
        let area = self.held_area(output);
        let fonts = self.fonts.as_ref();
        self.held_sign.as_mut().map(|s| s.elements(renderer, fonts, output, area)).unwrap_or_default()
    }

    /// The output a point of the space is on (the first one when it is on none).
    pub fn output_at(&self, pos: Point<f64, Logical>) -> Output {
        self.space.outputs().find(|o| output_rect(o).to_f64().contains(pos)).cloned().unwrap_or_else(|| self.output.clone())
    }

    /// The surface under a point, and where that surface's origin is on screen: the frontmost one, in the order things are drawn
    /// (stacking.rs); none over the compositor's own window controls and grips.
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        self.under(pos).and_then(Under::surface)
    }

    /// What pointer and touch events at a point go to, and where its surface's origin is on screen: as `surface_under`, with an
    /// X11 window as itself (a drag over it speaks XDND).
    pub fn target_under(&self, pos: Point<f64, Logical>) -> Option<(PtrFocus, Point<f64, Logical>)> {
        self.under(pos).and_then(Under::target)
    }

    /// What the pointer's events go to: what is seen under it. Only a game that holds the pointer (constraints.rs) keeps it when a
    /// panel or a pop-up comes up over it there, as long as the game's window has the keyboard.
    pub fn pointer_target(&self) -> Option<(PtrFocus, Point<f64, Logical>)> {
        let seen = self.under(self.pointer_location);
        let game = matches!(seen, Some(Under::Layer(..))).then(|| self.window_under(self.pointer_location)).flatten();
        let game = game.filter(|g| g.window().is_some_and(|w| surface_of(w).is_some_and(|s| Some(s) == self.focused_surface())));
        game.and_then(Under::target).filter(|(f, _)| self.holds_pointer(f.surface())).or_else(|| seen.and_then(Under::target))
    }

    /// A click gives the keyboard to what is under the pointer (a window, raised, or a panel that asks for the keyboard).
    pub fn focus_under_pointer(&mut self, serial: Serial) {
        self.focus_at(self.pointer_location, serial);
    }

    /// A click or a touch at `pos` gives the keyboard to what is there (as `focus_under_pointer`).
    pub fn focus_at(&mut self, pos: Point<f64, Logical>, serial: Serial) {
        if self.locked {
            return;
        }
        // what is in front there, as it is drawn (stacking.rs): a panel hidden behind a full screen window takes nothing, and a
        // click in an X11 menu leaves the keyboard where it is (the menu's own window keeps it)
        let window = match self.under(pos) {
            Some(Under::Layer(l, layer, ..)) => {
                use smithay::wayland::shell::wlr_layer::{KeyboardInteractivity, LayerSurfaceCachedState};
                let wants = with_states(l.wl_surface(), |st| {
                    st.cached_state.get::<LayerSurfaceCachedState>().current().keyboard_interactivity != KeyboardInteractivity::None
                });
                if wants && matches!(layer, Layer::Overlay | Layer::Top) {
                    self.give_keyboard(Some(l.wl_surface().clone()), serial);
                }
                return;
            }
            Some(u) => match u.window() {
                Some(w) => w.clone(),
                None => return,
            },
            None => return,
        };
        // its dialogs come with it, and one that must be answered first gets the keyboard (stacking.rs)
        self.raise_with_dialogs(&window);
        let window = self.keyboard_owner(&window);
        let surface = surface_of(&window);
        self.mark_active(&window);
        if let Some(s) = &surface {
            self.touch_focus(s);
        }
        self.give_keyboard(surface, serial);
    }

    /// Input from the nested window (winit) or from the devices themselves (libinput, the hardware backend in udev.rs). The
    /// headless backend calls the same steps (key, pointer_to, button) with input of its own, made from the control socket: never
    /// from a real device. `own_settings`: the devices are this compositor's (hardware), so input.conf's scroll factor is applied
    /// here (libinput itself is told the speed, profile, natural scrolling and left-handed buttons); nested, the host applied them.
    pub fn on_input<B: InputBackend>(&mut self, event: InputEvent<B>, own_settings: bool) {
        use smithay::backend::input::{
            GestureBeginEvent as _, GestureEndEvent as _, GesturePinchUpdateEvent as _, GestureSwipeUpdateEvent as _,
        };
        // the touchscreen and the pen (touch.rs)
        if self.on_touch(&event, own_settings) {
            return;
        }
        match event {
            InputEvent::Keyboard { event } => self.key(event.key_code(), event.state(), event.time()),
            InputEvent::PointerMotionAbsolute { event } => {
                // a tablet, a touch screen used as a pointer, a virtual machine's pointer: the whole of the screens
                let area = self.space.outputs().map(output_rect).reduce(|a, b| a.merge(b)).unwrap_or_else(|| output_rect(&self.output));
                let pos = event.position_transformed(area.size) + area.loc.to_f64();
                self.pointer_to(pos, event.time());
            }
            InputEvent::PointerMotion { event } => {
                // a mouse or touchpad: moved by what libinput made of the movement (its speed and acceleration), kept on the
                // screens, and told as relative motion to a game (constraints.rs: it stays put while a game has locked it)
                self.pointer_moved_by(event.delta(), event.delta_unaccel(), event.time());
            }
            InputEvent::PointerButton { event } => self.button(event.button_code(), event.state(), event.time()),
            InputEvent::PointerAxis { event } => {
                let factor = if own_settings { self.scroll_factor_of(&event.device().name()) } else { 1.0 };
                let of = |a: Axis| (event.amount(a), event.amount_v120(a));
                let frame = crate::input::axis_frame(event.time(), event.source(), factor, of(Axis::Horizontal), of(Axis::Vertical));
                if let Some(frame) = frame {
                    self.wheel(frame);
                }
            }
            InputEvent::GestureSwipeBegin { event } => self.swipe_begin(event.fingers(), event.time()),
            InputEvent::GestureSwipeUpdate { event } => self.swipe_update(event.delta(), event.time()),
            InputEvent::GestureSwipeEnd { event } => self.swipe_end(event.cancelled(), event.time()),
            InputEvent::GesturePinchBegin { event } => self.pinch_begin(event.fingers(), event.time()),
            InputEvent::GesturePinchUpdate { event } => self.pinch_update(event.delta(), event.scale(), event.rotation(), event.time()),
            InputEvent::GesturePinchEnd { event } => self.pinch_end(event.cancelled(), event.time()),
            InputEvent::GestureHoldBegin { event } => self.hold_begin(event.fingers(), event.time()),
            InputEvent::GestureHoldEnd { event } => self.hold_end(event.cancelled(), event.time()),
            _ => {}
        }
    }

    /// input.conf's scroll factor for a device, by libinput's name for it (a touchpad's own, input.rs).
    fn scroll_factor_of(&self, raw: &str) -> f64 {
        let s = match self.input_devices.iter().find(|d| d.raw == raw) {
            Some(d) => crate::input::mouse_of(&crate::input::settings(&self.input, &d.name, d.kind)).scroll,
            None => crate::input::mouse(&self.input, raw).scroll,
        };
        s.abs().max(0.01)
    }

    /// Any input: draw again soon, and the user is not idle.
    pub fn input_seen(&mut self) {
        self.wake();
        self.idle_state.notify_activity(&self.seat);
        self.locker_heard();
    }

    /// A key went down or up (an xkb key code: the kernel's code + 8). Shortcuts are taken here; the rest goes to the focus.
    pub fn key(&mut self, code: smithay::input::keyboard::Keycode, state: KeyState, time: InputTime) {
        if self.waits(None) {
            return self.later(move |app| app.key(code, state, time));
        }
        if self.key_told(code, state) {
            return;
        }
        // a key that acts as another one is that one from here on
        match self.acting.heard(&self.input.acting, u32::from(code).saturating_sub(8), state == KeyState::Pressed) {
            Some(key) => self.key_in((key + 8).into(), state, time),
            None => self.input_seen(),
        }
    }

    /// A key as the seat is to hear it: from a real keyboard, after sticky, slow and bounce keys (accesskeys.rs), or one the
    /// compositor presses itself.
    pub fn key_heard(&mut self, code: smithay::input::keyboard::Keycode, state: KeyState, time: InputTime) {
        if self.waits(None) {
            return self.later(move |app| app.key_heard(code, state, time));
        }
        // a real keyboard types with the configured keymap, also after a virtual one (YGG-159)
        if self.vkeys.active.is_some() {
            self.configured_keymap_back();
        }
        self.key_from(smithay::input::keyboard::KeyboardSource::MAIN, true, code, state, time);
    }

    /// A key from `source`: a real keyboard (`real`) or a virtual one, which may not switch to another virtual terminal.
    fn key_from(
        &mut self,
        source: smithay::input::keyboard::KeyboardSource,
        real: bool,
        code: smithay::input::keyboard::Keycode,
        state: KeyState,
        time: InputTime,
    ) {
        self.input_seen();
        // a panel that went does not take this key (keyboard_check)
        self.keyboard_check();
        let keyboard = self.keyboard.clone();
        let serial = SERIAL_COUNTER.next_serial();
        let repeating_before = self.repeating;
        let mut vt = None;
        let taken = keyboard.input_from_source::<Action, _>(source, self, code, state, serial, time, |app, mods, handle| {
            // Ctrl+Alt+F1..F12 (xkb's XF86Switch_VT_n): another virtual terminal, before anything else (also while locked: the
            // session stays locked behind it). Only on the hardware backend, which knows how (nested and headless: a plain key).
            if real && state == KeyState::Pressed && app.vt_switch.is_some() {
                if let Some(n) = shortcuts::switch_vt(handle.modified_sym().raw()) {
                    app.taken.push(u32::from(code));
                    vt = Some(n);
                    return FilterResult::Intercept(Action::None);
                }
            }
            let sym = handle.raw_latin_sym_or_raw_current_sym().map(|s| shortcuts::lower(s.raw())).unwrap_or(0);
            app.key_filter(u32::from(code), state, mods, sym)
        });
        if let (Some(n), Some(f)) = (vt, self.vt_switch.as_mut()) {
            f(n);
        }
        if let Some(a) = taken {
            if self.repeating.is_some() && self.repeating != repeating_before {
                self.start_repeat(a.clone());
            }
            self.queued.push(a);
        }
        for a in std::mem::take(&mut self.queued) {
            self.run_action(a);
        }
    }

    /// The pointer moved to `pos` (in the space's coordinates): input, so it shows again if it was resting. Only the screens
    /// it left and reached are drawn again, unless something that shows elsewhere follows it: a grab (a window resized), a
    /// drag, a window being moved, the magnifier, or a window bar's hover changing (a guest's tag's, too).
    pub fn pointer_to(&mut self, pos: Point<f64, Logical>, time: InputTime) {
        if self.waits(None) {
            return self.later(move |app| app.pointer_to(pos, time));
        }
        // the mouse has it now, a pen that rests near the glass no longer
        self.pen.gives_way();
        self.pointer_goes(pos, time);
    }

    /// The mouse or the pen brings the pointer to `pos` (`pointer_to`, pen.rs).
    pub fn pointer_goes(&mut self, pos: Point<f64, Logical>, time: InputTime) {
        self.idle_state.notify_activity(&self.seat);
        let mut screens = self.pointer_screens(self.pointer_location);
        let hover = (self.bar_hover.clone(), self.tag_hover.clone());
        self.pointer_motion_seen();
        self.motion(pos, time, true);
        let wide = self.pointer.is_grabbed()
            || self.drags()
            || self.finger_drag.is_some()
            || self.by_hand.is_some()
            || self.zoom != 1.0
            || hover != (self.bar_hover.clone(), self.tag_hover.clone());
        if wide {
            self.wake();
        } else {
            // where its picture was and where it is now (with the picture the place it went to set)
            screens.extend(self.pointer_screens(self.pointer_location));
            self.wake_outputs(&screens, false);
        }
    }

    /// Whether a window's commit changes only its own screens: it is not sliding or fading (an animation), and neither the
    /// window switcher nor the workspace chooser, which show every window, is open.
    fn stays_put(&self, w: &Window) -> bool {
        self.switcher.is_none()
            && self.chooser.is_none()
            && !w.user_data().get::<std::cell::RefCell<crate::look::WinLook>>().is_some_and(|l| crate::look::animating(&l.borrow()))
    }

    /// The screens a window's commit can change (YGG-448): those it was on when last drawn (`Space::outputs_for_element`, as of
    /// the last pass, menus included) and those its box, its menus included, reaches now or reached at `was`.
    fn screens_of(&self, w: &Window, was: Option<Rectangle<i32, Logical>>) -> Vec<Output> {
        let mut out = self.space.outputs_for_element(w);
        let now = self.space.element_bbox(w);
        let reached: Vec<Output> = self
            .space
            .outputs()
            .filter(|o| !out.contains(o))
            .filter(|o| self.space.output_geometry(o).is_some_and(|g| [now, was].into_iter().flatten().any(|r| r.overlaps(g))))
            .cloned()
            .collect();
        out.extend(reached);
        out
    }

    /// The window a menu (xdg_popup, or a menu of one) belongs to, when its commit changes only that window's screens: a
    /// Wayland window that is placed and stays put (`stays_put`). None for any other menu (a panel's, one whose window is
    /// gone), which draws every screen.
    fn menu_window(&self, surface: &WlSurface) -> Option<Window> {
        let popup = self.popups.find_popup(surface)?;
        let top = smithay::desktop::find_popup_root_surface(&popup).ok()?;
        let w = self.space.elements().find(|w| is_window_of(w, &top)).cloned()?;
        (w.x11_surface().is_none() && !self.unplaced.contains(&top) && self.stays_put(&w)).then_some(w)
    }

    /// Where a menu (xdg_popup) goes, in its parent's coordinates: where its program asks, turned over, moved or made smaller
    /// (whichever of them the program allows, in this order) where it would leave the screen (YGG-711). The screen is the one
    /// under the point the menu hangs on; its room is what the bar and the dock leave free, as they are drawn over the windows,
    /// and all of it for a full screen window or a panel's own menu.
    fn menu_place(&self, popup: &PopupSurface, positioner: PositionerState) -> Rectangle<i32, Logical> {
        let asked = positioner.get_geometry();
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = smithay::desktop::find_popup_root_surface(&kind) else { return asked };
        // where the parent's corner is in the space (the parent is the window or panel, or another menu of it)
        let within = smithay::desktop::get_popup_toplevel_coords(&kind);
        let window = self.space.elements().find(|w| is_window_of(w, &root));
        let (corner, all) = if let Some(w) = window {
            let Some(loc) = self.space.element_location(w) else { return asked };
            // the program counts from its own picture, below the bar a window may have
            let corner = loc + picture_geometry(w).loc - window_geometry(w).loc;
            (corner + within, win_has(w, xdg_toplevel::State::Fullscreen))
        } else {
            let on = |o: &Output| {
                let map = layer_map_for_output(o);
                let layer = map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)?;
                Some(o.current_location() + map.layer_geometry(layer)?.loc)
            };
            let Some(corner) = self.space.outputs().find_map(on) else { return asked };
            (corner + within, true)
        };
        let hook = positioner.anchor_rect;
        let hook = corner + hook.loc + Point::from((hook.size.w / 2, hook.size.h / 2));
        let screen = self.space.outputs().find(|o| output_rect(o).contains(hook)).cloned();
        let screen = screen.or_else(|| window.map(|w| self.window_output(w))).unwrap_or_else(|| self.output.clone());
        let mut room = if all { output_rect(&screen) } else { self.free_area(&screen) };
        room.loc -= corner;
        positioner.get_unconstrained_geometry(room)
    }

    /// The pointer moved: its rest starts again (`pointer_resting`).
    pub fn pointer_motion_seen(&mut self) {
        self.cursor.last_motion = std::time::Instant::now();
        self.arm_pointer_hide();
    }

    /// While a timeout hides a resting pointer (yggdrasil-idle sets one while the screen is dimmed), a timer draws the frame
    /// that hides it: nothing else would, as the compositor sleeps until something changes. None while the timeout is 0, as it
    /// is unless the screen is dimmed; one at a time, waiting on when the pointer moved again.
    pub fn arm_pointer_hide(&mut self) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        if self.pointer_timeout <= 0.0 || self.pointer_hide_armed {
            return;
        }
        let wait = std::time::Duration::from_secs_f64(self.pointer_timeout);
        let armed = self.loop_handle.insert_source(Timer::from_duration(wait), |_, _, app| {
            let rested = app.cursor.last_motion.elapsed().as_secs_f64();
            if app.pointer_timeout > 0.0 && rested < app.pointer_timeout {
                return TimeoutAction::ToDuration(std::time::Duration::from_secs_f64(app.pointer_timeout - rested));
            }
            app.pointer_hide_armed = false;
            if app.pointer_timeout > 0.0 {
                app.wake();
            }
            TimeoutAction::Drop
        });
        self.pointer_hide_armed = armed.is_ok();
    }

    /// The pointer put somewhere by the compositor (its screen went): not input, the idle time and a resting pointer stay.
    pub fn pointer_moved_to(&mut self, pos: Point<f64, Logical>) {
        self.wake();
        let time = InputTime::now();
        self.motion(pos, time, false);
        if let Some(tool) = self.pen.tool.clone() {
            tool.frame(self, time);
        }
    }

    /// What the pointer is in now, or the pen when its program hears the pen itself.
    pub fn has_pointer(&self) -> Option<PtrFocus> {
        match self.pen.tool.as_ref().filter(|_| self.pen.is_pen()) {
            Some(tool) => tool.current_focus(),
            None => self.pointer.current_focus(),
        }
    }

    /// The pointer is on what is seen under it now, though the mouse did not move: a surface came there, went, moved or got another
    /// size. So a press goes to what is seen, and counts on what came up under a mouse at rest. A held button leaves it with what
    /// got the press, and a finger that is down is alone: a program would take the mouse's place for that of the finger moving
    /// its window. Not input: a hidden pointer stays hidden, a dark screen dark, and the idle time goes on. All of it goes for a
    /// pen at rest near the glass as well, and for its tip as for a button (pen.rs).
    ///
    /// An X11 window that moves under it is not told: the X server keeps the pointer's place on the screen and works the rest out.
    /// But a place it was told within `X11_WAIT` before may reach the X server only after the move (the two come over different
    /// connections), and is then taken for one in the window's new place: that is told once more, before the next press.
    /// A menu that moves is: it moves itself, and the X server may have read the pointer's place in it for where it was before.
    /// One that comes under it is told once the X server has the window's new place, or it would count from the old one; after
    /// `X11_WAIT`, or with a press (`now`: it waited as long, state/waiting.rs), it is told anyway, and once more then. One that the
    /// mouse moves on while the X server may still have another in front there (`motion`) is told as late, but not once more: the X
    /// server finds the one in front itself as the order changes. A program that locked the pointer hears nothing.
    ///
    /// A press or the wheel after a finger's tap tells an X11 program the mouse's place first: XWayland has its pointer where the
    /// finger was. Not as the finger is lifted: what opened under it would be left at once.
    ///
    /// A game that picked a resolution (YGG-481) is told as well when XWayland stretches its window from now on, no longer or from
    /// another size: the place the X server keeps is another one of the game's picture then, or outside of its window, and a press
    /// went to the window behind it. With a button held it hears so too, as it got the press; and once more as a lock on the pointer
    /// ends (constraints.rs).
    pub fn renew_pointer(&mut self, now: bool) {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        let since = self.x11_since.take();
        let has = self.has_pointer();
        let restretched = has.as_ref().and_then(Stretch::of) != self.pointed_stretch;
        if !self.buttons.is_empty() || !self.fingers.is_empty() || self.pen.holds() {
            let pressed = self.fingers.is_empty() && (self.pointer.is_grabbed() || self.pen.holds());
            if pressed && restretched && self.pointer_held() != Some("locked") {
                self.pointer_moved_to(self.pointer_location);
                self.constraint_check();
            }
            return;
        }
        let under = self.pointer_target();
        let on = under.as_ref().map(|u| &u.0);
        // (as a held button is let go, the pointer is still on what got the press)
        let left_behind = !self.pointer.is_grabbed() && has.as_ref() != on;
        let stays = !left_behind && on == self.pointed.as_ref().map(|u| &u.0);
        let taken = match on {
            Some(PtrFocus::X11(x, _)) if !x.is_override_redirect() => Some(self.x11_ready(x, Some(self.pointer_location))),
            _ => None,
        };
        if let (Some(PtrFocus::X11(x, _)), Some((at, told))) = (on, &mut self.pointed_in) {
            let moved = std::mem::replace(at, x.last_configure().loc) != *at;
            self.pointed_unsure |= moved && told.elapsed() < X11_WAIT;
        }
        let unsure = now && self.pointed_unsure && matches!(on, Some(PtrFocus::X11(..)));
        let again = unsure || self.pointed_early && (now || taken == Some(true));
        let nothing_new = !again && !restretched && (taken.is_some() || under == self.pointed);
        if stays && !self.pen_turns() && (nothing_new || self.pointer_held() == Some("locked")) {
            return;
        }
        if taken == Some(false) && !now {
            let since = since.unwrap_or_else(|| {
                // (the end of the wait is a pass of the loop, no more; begun before the timer, or that could end just before it)
                let begun = std::time::Instant::now();
                let _ = self.loop_handle.insert_source(Timer::from_duration(X11_WAIT), |_, _, _| TimeoutAction::Drop);
                begun
            });
            if since.elapsed() < X11_WAIT {
                self.x11_since = Some(since);
                return;
            }
        }
        self.pointer_moved_to(self.pointer_location);
        self.constraint_check();
    }

    /// The pointer is at `pos`: the mouse or the pen `moved` it there, or the compositor did.
    pub fn motion(&mut self, pos: Point<f64, Logical>, time: InputTime, moved: bool) {
        let pointer = self.pointer.clone();
        let from = self.output_at(self.pointer_location);
        self.pointer_location = pos;
        if self.zoom > 1.0 {
            // the magnified picture follows the pointer
            self.wake();
        }
        if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
            eprintln!("pointer {:.0},{:.0}", pos.x, pos.y);
        }
        if !self.capture.sessions.is_empty() {
            // a copy of a screen with the pointer painted in has something new
            let to = self.output_at(pos);
            self.capture_output_changed(&from, true);
            self.capture_output_changed(&to, true);
        }
        let serial = SERIAL_COUNTER.next_serial();
        self.bar_hover = self.bar_under_pointer();
        self.tag_hover = self.tag_at(pos);
        let under = self.pointer_target();
        let on_program = under.is_some();
        let held = pointer.is_grabbed() || self.pen.holds();
        if moved && !held && matches!(&under, Some((PtrFocus::X11(x, _), _)) if self.x11_covered(x, pos)) {
            // XWayland could still give it to a window that is out of sight by now: told in a moment (`renew_pointer`)
            self.pointed = None;
            self.pen.held_back(pos);
            return pointer.frame(self);
        }
        self.pointed.clone_from(&under);
        self.pointed_early = matches!(&under, Some((PtrFocus::X11(x, _), _)) if !self.x11_taken(x));
        self.pointed_in = match &under {
            Some((PtrFocus::X11(x, _), _)) => Some((x.last_configure().loc, std::time::Instant::now())),
            _ => None,
        };
        self.pointed_unsure = false;
        let had = pointer.current_focus();
        // (the pen first: the pointer's look is the arrow when it leaves a program, whatever the one the pen left had)
        let under = if self.pen_follows(&under, pos, serial, time) { None } else { under };
        pointer.motion(self, under, &MotionEvent { location: pos, serial, time });
        let has = pointer.current_focus();
        self.pointed_stretch = self.has_pointer().as_ref().and_then(Stretch::of);
        // An X11 program that hears a place, not only that the pointer came in (`PtrFocus::enter`), though the mouse did not move:
        // with a movement of nothing, or XWayland makes one of the place for games that read the mouse itself (raw motion).
        if !moved && matches!(has, Some(PtrFocus::X11(..))) && (has == had || self.pointed_stretch.is_some()) {
            let none = Point::from((0.0, 0.0));
            pointer.relative_motion(self, self.pointed.clone(), &RelativeMotionEvent { delta: none, delta_unaccel: none, time });
        }
        // after the motion, as Smithay gives the pointer the default look when it leaves a program
        if !self.drags() {
            // a window being resized, or one of the compositor's resize grips: the arrows for that edge; over no program (the
            // background, the compositor's own title bars): the default arrow
            let resize = self.resize_look(pos);
            let look = match resize {
                Some(icon) => Some(icon),
                // and off a grip onto a program: the arrow until it sets its own (it hears the pointer came in only after this)
                None if !on_program || self.cursor.resize_look => Some(smithay::input::pointer::CursorIcon::Default),
                None => None,
            };
            self.cursor.resize_look = resize.is_some();
            if let Some(icon) = look.filter(|i| !matches!(self.cursor.status, CursorImageStatus::Named(n) if n == *i)) {
                self.cursor.status = CursorImageStatus::Named(icon);
            }
        }
        pointer.frame(self);
    }

    /// A wheel turned, or fingers scrolled on a touchpad.
    pub fn wheel(&mut self, frame: AxisFrame) {
        if self.waits(self.hears_pointer().filter(|_| !self.x11_stands_still())) {
            return self.later(move |app| app.wheel(frame));
        }
        self.input_seen();
        if self.pointer_in_the_dark() {
            return self.light_screens();
        }
        self.pen.gives_way();
        self.renew_pointer(true);
        let pointer = self.pointer.clone();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// A pointer button went down or up (a kernel button code: 0x110 is the left one).
    pub fn button(&mut self, button: u32, state: ButtonState, time: InputTime) {
        if self.waits(self.hears_pointer()) {
            let made_on = self.waits_for().filter(|_| state == ButtonState::Pressed);
            return self.later(move |app| {
                if made_on.is_none_or(|x| app.hears_pointer().is_some_and(|(on, _)| on.is_x11(&x))) {
                    app.button(button, state, time);
                }
            });
        }
        self.input_seen();
        if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
            eprintln!("button at {:?}, over {:?}", self.pointer_location, self.surface_under(self.pointer_location).map(|x| x.0.id()));
        }
        // it lights the screens, and nobody saw what it would press (YGG-567): neither it nor its release goes further
        if state == ButtonState::Pressed && self.pointer_in_the_dark() {
            self.tap = None;
            self.buttons.retain(|b| b.0 != button);
            self.buttons.push((button, true));
            return self.light_screens();
        }
        // (a pen that is the pointer comes here itself)
        if self.pen.is_pen() {
            self.pen.gives_way();
        }
        // (what is there may have changed since the last pass of the loop)
        self.renew_pointer(true);
        let pointer = self.pointer.clone();
        let serial = SERIAL_COUNTER.next_serial();
        if state == ButtonState::Pressed {
            // Super held for a Super+drag is not a tap of Super
            self.tap = None;
            // the switcher takes the mouse's buttons while it is open, their release too
            let taken = self.switcher.is_some() && !self.locked;
            // one entry for a button, as Smithay has it: a release that got lost would leave one that takes a later click
            self.buttons.retain(|b| b.0 != button);
            self.buttons.push((button, taken));
            if taken {
                self.switcher_click();
                return;
            }
        } else {
            // the release of a press that was taken, or of none
            let down = self.buttons.iter().position(|b| b.0 == button).map(|i| self.buttons.remove(i));
            if down.is_none_or(|(_, taken)| taken) {
                return;
            }
        }
        if state == ButtonState::Pressed && !pointer.is_grabbed() {
            self.menus_see_press(self.pointer_location);
        }
        if state == ButtonState::Pressed
            && !pointer.is_grabbed()
            && !self.locked
            && (self.press_on_decoration(serial, button) || self.super_drag(serial, button))
        {
            return;
        }
        if state == ButtonState::Pressed && !pointer.is_grabbed() {
            self.focus_under_pointer(serial);
        }
        pointer.button(self, &ButtonEvent { button, state, serial, time });
        pointer.frame(self);
        if state == ButtonState::Released {
            self.sticky_clicked(time);
        }
    }
}

/// What the headless backend's control socket reports (headless.rs): the windows wherever they are, the keyboard's focus, the
/// workspace and the lock.
pub struct WindowInfo {
    pub window: Window,
    /// 0-based
    pub workspace: usize,
    pub at: Point<i32, Logical>,
    pub states: Vec<&'static str>,
}

impl App {
    pub fn workspace(&self) -> usize {
        self.current_ws
    }

    /// What the panel's desktops show: the workspace shown, and how many windows each holds (cheap: asked after every pass of the
    /// loop while the panel watches).
    pub fn desktops_key(&self) -> (usize, usize, [usize; WORKSPACES]) {
        let mut n = [0; WORKSPACES];
        n[self.current_ws.min(WORKSPACES - 1)] = self.space.elements().count() + self.minimized.len();
        for (_, ws, _) in &self.parked {
            if let Some(c) = n.get_mut(*ws) {
                *c += 1;
            }
        }
        (self.current_ws, self.ws_count, n)
    }

    /// Every window: those showing (bottom first), then minimized ones, then those on other workspaces.
    pub fn window_infos(&self) -> Vec<WindowInfo> {
        use xdg_toplevel::State as S;
        let focus = self.focused_surface();
        let states = |w: &Window, minimized: bool| {
            let s = surface_of(w);
            let mut v = vec![];
            if s.is_some() && s == focus {
                v.push("active");
            }
            v.push(match &s {
                Some(s) if self.is_tiled(w, s) => "tiled",
                _ => "floating",
            });
            for (st, name) in [(S::Maximized, "maximized"), (S::Fullscreen, "fullscreen"), (S::TiledLeft, "left"), (S::TiledRight, "right")]
            {
                if win_has(w, st) {
                    v.push(name);
                }
            }
            if minimized || s.as_ref().is_some_and(|s| self.peek.contains(s)) {
                v.push("minimized");
            }
            v
        };
        let mut out: Vec<WindowInfo> = self
            .space
            .elements()
            .map(|w| WindowInfo {
                window: w.clone(),
                workspace: self.current_ws,
                at: self.space.element_location(w).unwrap_or_default(),
                states: states(w, false),
            })
            .collect();
        for w in &self.minimized {
            let at = minimized_at(w).get();
            out.push(WindowInfo { window: w.clone(), workspace: self.current_ws, at, states: states(w, true) });
        }
        for (w, ws, at) in &self.parked {
            out.push(WindowInfo { window: w.clone(), workspace: *ws, at: *at, states: states(w, false) });
        }
        out
    }

    /// What has the keyboard: "window APP TITLE", "layer NAMESPACE OUTPUT", "lock OUTPUT", "surface" or "none" (tab separated).
    pub fn focus_info(&self) -> String {
        self.describe_focus(self.focused_surface().as_ref())
    }

    /// What a surface with the keyboard is, as `focus` tells it (also in the debug log; reads no keyboard state, so it may be
    /// called while the keyboard changes its focus).
    fn describe_focus(&self, f: Option<&WlSurface>) -> String {
        let Some(f) = f else { return "none".into() };
        if !f.alive() {
            return "gone".into();
        }
        if let Some(o) = self.lock_surface_screen(f) {
            return format!("lock\t{}", o.name());
        }
        if let Some(w) = self.window_for(f) {
            let (title, app_id) = title_app(&w);
            return format!("window\t{app_id}\t{title}");
        }
        for o in self.space.outputs() {
            let map = layer_map_for_output(o);
            if let Some(l) = map.layer_for_surface(f, WindowSurfaceType::TOPLEVEL) {
                return format!("layer\t{}\t{}", l.namespace(), o.name());
            }
        }
        "surface".into()
    }
}

impl CompositorHandler for App {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        // XWayland is a client of its own kind (Smithay starts it with its own client data)
        if let Some(x) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &x.compositor_state;
        }
        &client.get_data::<ClientState>().unwrap().compositor_state
    }
    /// A surface was destroyed: when it had the keyboard (a panel that ended its surface before its layer), the keyboard goes
    /// back (keyboard_check).
    /// A surface that kept the screen awake stops doing so with it: a program that ends (or is killed) never destroys its
    /// inhibitor, and Smithay tells only of a destroy asked for, so the surface stayed listed and the screen never slept again.
    fn destroyed(&mut self, surface: &WlSurface) {
        if self.keyboard.current_focus() == Some(KbFocus::Wl(surface.clone())) {
            self.keyboard_check();
        }
        self.lock_surface_gone(surface);
        if self.inhibitors.contains(surface) {
            self.inhibitors.retain(|s| s != surface && s.is_alive());
            self.idle_state.set_is_inhibited(!self.inhibitors.is_empty());
        }
    }
    /// Every new surface's GPU buffers are used only once the program's GPU has drawn them (sync.rs), and its timed commits
    /// set the commit timer (present.rs).
    fn new_surface(&mut self, surface: &WlSurface) {
        crate::sync::wait_for_gpu(surface);
        present::watch(surface);
    }
    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.timing_commit(surface);
        // the screens this commit can change: a window's own, and when it moved or changed size the screens it was on as well; a
        // window's menu's, its window's; a panel's, a lock picture's or the pointer picture's own. None: every screen (an X11
        // window or menu, a window sliding or fading, a drag's icon, a panel's menu)
        let mut only: Option<Vec<Output>> = None;
        if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
            if let Some(x) = self.overlays.iter().find(|x| x.wl_surface().as_ref() == Some(surface)) {
                let size = smithay::backend::renderer::utils::with_renderer_surface_state(surface, |s| s.buffer_size()).flatten();
                eprintln!("x11: menu or tooltip {} committed, its picture {size:?}", x.window_id());
            }
        }
        // a drag's icon moved by its program (wl_surface.offset): it keeps its place from the pointer or finger
        if let Some(d) = self.pointer_drag.as_mut() {
            d.committed(surface);
        }
        if let Some(d) = self.pen_drag.as_mut() {
            d.committed(surface);
        }
        if let Some((_, d)) = self.finger_drag.as_mut() {
            d.committed(surface);
        }
        self.popups.commit(surface);
        // a menu's (xdg_popup's) first commit is answered with its first configure: without it the program never shows the menu
        if let Some(PopupKind::Xdg(p)) = self.popups.find_popup(surface) {
            if !p.is_initial_configure_sent() {
                let _ = p.send_configure();
            }
        }
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(p) = get_parent(&root) {
                root = p;
            }
            if !self.capture.sessions.is_empty() {
                self.capture_window_changed(&root);
            }
            self.list_refresh(&root);
            if !self.close_frames.is_empty() {
                self.frames_to_close_in(&root);
            }
            let found = self.space.elements().find(|w| is_window_of(w, &root)).cloned();
            if let Some(w) = found {
                let before = self.space.element_bbox(&w);
                let size_before = window_size(&w);
                w.on_commit();
                if win_has(&w, xdg_toplevel::State::Fullscreen) {
                    self.count_game_commit(&w);
                }
                let unplaced = self.unplaced.contains(&root);
                if unplaced {
                    let size = window_geometry(&w).size;
                    if size.w > 0 && size.h > 0 {
                        self.place_new(&w);
                    }
                } else if size_before.h > 0 && size_before != window_size(&w) {
                    self.keep_on_screen(&w);
                }
                // an X11 window is left out: Smithay's Space may count it on the wrong screen (docs/COMPOSITOR.md), and its
                // own screen would then never be drawn
                if let Some(was) = before.filter(|_| !unplaced && self.stays_put(&w) && w.x11_surface().is_none()) {
                    only = Some(if Some(was) == self.space.element_bbox(&w) {
                        self.space.outputs_for_element(&w)
                    } else {
                        // moved or changed size (YGG-448): the screens it was on and those it is on now
                        self.screens_of(&w, Some(was))
                    });
                }
            } else if let Some(w) = self.menu_window(&root) {
                // a menu (xdg_popup) of a window: the screens the window and its menus were on and are on now (YGG-448)
                only = Some(self.screens_of(&w, None));
            }
        }
        // Panels and backgrounds: their size and place are settled on every commit, and the first commit is answered with the
        // first configure (arrange() never sends that one by itself).
        use smithay::wayland::shell::wlr_layer::LayerSurfaceData;
        for o in self.space.outputs().cloned().collect::<Vec<_>>() {
            let mut map = layer_map_for_output(&o);
            if let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).cloned() {
                map.arrange();
                let sent = with_states(layer.wl_surface(), |st| {
                    st.data_map.get::<LayerSurfaceData>().map(|d| d.lock().unwrap().initial_configure_sent).unwrap_or(false)
                });
                if !sent {
                    // the first configure, with the output's scale told before it (a program then draws its first picture sharp)
                    let s = o.current_scale();
                    layer.with_surfaces(|surface, states| {
                        smithay::wayland::fractional_scale::with_fractional_scale(states, |fs| {
                            fs.set_preferred_scale(s.fractional_scale())
                        });
                        smithay::wayland::compositor::send_surface_state(
                            surface,
                            states,
                            s.integer_scale(),
                            smithay::utils::Transform::Normal,
                        );
                    });
                    layer.layer_surface().send_configure();
                }
                drop(map);
                self.keep_clear();
                self.layer_keyboard(surface);
                only = Some(vec![o.clone()]);
                break;
            }
        }
        if let Some(o) = self.lock_surface_screen(surface) {
            only = Some(vec![o]);
        }
        if matches!(&self.cursor.status, CursorImageStatus::Surface(s) if s == surface) {
            only = Some(self.pointer_screens(self.pointer_location));
        }
        match only {
            Some(outputs) if !outputs.is_empty() => self.wake_outputs(&outputs, true),
            _ => self.wake_all_by_commit(),
        }
    }
}

impl BufferHandler for App {
    fn buffer_destroyed(&mut self, _: &wl_buffer::WlBuffer) {}
}
impl ShmHandler for App {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

// GPU pictures (linux-dmabuf): a program renders with the GPU (Vulkan, OpenGL) into a buffer and hands it over without a copy.
// The import is checked against the renderer at once, so a buffer the GPU cannot read is refused when it is made, not when drawn.
impl smithay::wayland::dmabuf::DmabufHandler for App {
    fn dmabuf_state(&mut self) -> &mut smithay::wayland::dmabuf::DmabufState {
        &mut self.dmabuf_state
    }
    fn dmabuf_imported(
        &mut self,
        _global: &smithay::wayland::dmabuf::DmabufGlobal,
        dmabuf: smithay::backend::allocator::dmabuf::Dmabuf,
        notifier: smithay::wayland::dmabuf::ImportNotifier,
    ) {
        let ok = self.dmabuf_import.as_mut().is_some_and(|f| f(&dmabuf));
        if ok {
            let _ = notifier.successful::<App>();
        } else {
            notifier.failed();
        }
    }
}

// Keeping the screen awake (idle-inhibit): a video player or game asks while its surface shows; the idle timer stops while any asks.
impl smithay::wayland::idle_inhibit::IdleInhibitHandler for App {
    fn inhibit(&mut self, surface: WlSurface) {
        if !self.inhibitors.contains(&surface) {
            self.inhibitors.push(surface);
        }
        self.idle_state.set_is_inhibited(true);
    }
    fn uninhibit(&mut self, surface: WlSurface) {
        self.inhibitors.retain(|s| s != &surface);
        self.inhibitors.retain(|s| s.is_alive());
        self.idle_state.set_is_inhibited(!self.inhibitors.is_empty());
    }
}

// Middle-click paste (primary selection), beside the ordinary clipboard.
impl smithay::wayland::selection::primary_selection::PrimarySelectionHandler for App {
    fn primary_selection_state(&mut self) -> &mut smithay::wayland::selection::primary_selection::PrimarySelectionState {
        &mut self.primary_selection_state
    }
}

// Fractional scaling: programs are told the output's scale so they draw sharp at 125 % or 150 % (the nested window is always 1.0; headless outputs have the scale
// they were given). Changes later are sent by apply_scale().
impl smithay::wayland::fractional_scale::FractionalScaleHandler for App {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.output_of(&surface).current_scale().fractional_scale();
        smithay::wayland::compositor::with_states(&surface, |states| {
            smithay::wayland::fractional_scale::with_fractional_scale(states, |fs| fs.set_preferred_scale(scale));
        });
    }
}

// Focus requests between programs (xdg-activation): a program may bring a window forward only with a token made in answer to
// the person's own input in the last 10 seconds (a click on a link, a launcher), so nothing can steal the keyboard on its own.
impl smithay::wayland::xdg_activation::XdgActivationHandler for App {
    fn activation_state(&mut self) -> &mut smithay::wayland::xdg_activation::XdgActivationState {
        &mut self.activation_state
    }
    fn request_activation(
        &mut self,
        token: smithay::wayland::xdg_activation::XdgActivationToken,
        data: smithay::wayland::xdg_activation::XdgActivationTokenData,
        surface: WlSurface,
    ) {
        let fresh = data.timestamp.elapsed() < std::time::Duration::from_secs(10);
        if fresh && data.serial.is_some() {
            self.activate_surface(&surface);
        }
        self.activation_state.remove_token(&token);
    }
}

// The pen through tablet-v2 (pen.rs); cursor-shape-v1 needs its seat part too.
impl smithay::input::tablet::TabletSeatHandler for App {
    type ToolFocus = PtrFocus;

    /// A program the pen is over set the pen's look (zwp_tablet_tool_v2.set_cursor or cursor-shape-v1; Smithay takes it only
    /// from the program the tool is in, with its proximity serial): the pointer shows it while the pen is a pen there.
    fn tablet_tool_image(&mut self, _: &TabletToolDescriptor, image: CursorImageStatus) {
        if self.pen.is_pen() {
            self.pen_look(image);
        }
    }
}

impl SeatHandler for App {
    type KeyboardFocus = KbFocus;
    type PointerFocus = PtrFocus;
    type TouchFocus = PtrFocus;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }
    /// The program with the keyboard is the one offered the clipboard and the middle-click selection (Smithay offers them only
    /// to the focused program; without this, what one program copied reached no other, X11 or Wayland).
    fn focus_changed(&mut self, seat: &Seat<Self>, focus: Option<&KbFocus>) {
        if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
            eprintln!("keyboard: to {}", self.describe_focus(focus.and_then(|f| f.surface()).as_ref()).replace('\t', " "));
        }
        let surface = focus.and_then(|f| f.surface());
        self.menus_see_keyboard(surface.as_ref());
        let client = surface.and_then(|s| self.display_handle.get_client(s.id()).ok());
        smithay::wayland::selection::data_device::set_data_device_focus(&self.display_handle, seat, client.clone());
        smithay::wayland::selection::primary_selection::set_primary_focus(&self.display_handle, seat, client);
    }
    /// The locks changed (a key, or a new keymap once `keeping_locks` has put them back): the keyboards' lights follow, and
    /// Remember keeps Num Lock's state.
    fn led_state_changed(&mut self, _: &Seat<Self>, led_state: smithay::input::keyboard::LedState) {
        if self.leds_held {
            return;
        }
        let num_changed = led_state.num != self.leds.num;
        self.leds = led_state;
        if let Some(sink) = self.led_sink.as_mut() {
            sink(led_state);
        }
        if let (true, Some(on), Some(yggdrasil_wm::input::NumLock::Remember)) = (num_changed, led_state.num, self.input.numlock) {
            self.kept.write(crate::input::numlock_file(), if on { "on\n" } else { "off\n" }.into());
        }
    }
    fn cursor_image(&mut self, _: &Seat<Self>, image: CursorImageStatus) {
        if self.drags() {
            // the drag's closed hand stays; a window under it (its edge, a column divider) does not change it
            return;
        }
        self.show_cursor(image);
    }
}

impl App {
    /// The pointer looks as `image` says (a program's own picture, a named shape, or hidden).
    pub fn show_cursor(&mut self, image: CursorImageStatus) {
        if let Some(f) = self.cursor_hook.as_mut() {
            f(&image);
        }
        self.cursor.status = image;
        self.cursor.resize_look = false;
        self.wake();
    }
}

impl SelectionHandler for App {
    type SelectionUserData = ();

    /// A Wayland program copied something (or the clipboard emptied): X11 programs are offered it too.
    fn new_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        source: Option<smithay::wayland::selection::SelectionSource>,
        _seat: Seat<Self>,
    ) {
        if let Some(wm) = self.xwm.as_mut() {
            if let Err(e) = wm.new_selection(ty, source.map(|s| s.mime_types())) {
                eprintln!("yggdrasil-compositor: X11 programs could not be offered the clipboard: {e}");
            }
        }
    }

    /// A Wayland program pastes what an X11 program copied (the X11 one is asked through the window manager).
    fn send_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
        _seat: Seat<Self>,
        _: &(),
    ) {
        if let Some(wm) = self.xwm.as_mut() {
            if let Err(e) = wm.send_selection(ty, mime_type, fd) {
                eprintln!("yggdrasil-compositor: could not paste from an X11 program: {e}");
            }
        }
    }
}
impl smithay::wayland::selection::ext_data_control::DataControlHandler for App {
    fn data_control_state(&mut self) -> &mut smithay::wayland::selection::ext_data_control::DataControlState {
        &mut self.data_control_state
    }
}
impl DataDeviceHandler for App {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.data_device_state
    }
}

/// Did the button, the finger or the pen's tip held go down on a surface of the program that owns `asker`? Smithay checks only
/// a request's serial, and serials are one counter every program sees (a program learns them from its own configures): without
/// this, any program could take another program's press, or the compositor's own Super+drag (a grab on no surface), for its drag
/// or its move.
fn pressed_by(focus: Option<&(PtrFocus, Point<f64, Logical>)>, asker: &ObjectId) -> bool {
    focus.is_some_and(|(f, _)| f.surface().id().same_client_as(asker))
}

/// The button, the finger or the pen's tip a program's own move or resize request came with (`App::own_press`): where it went
/// down, and on which surface (the pen's with its tool).
pub enum Press {
    Button(smithay::input::pointer::GrabStartData<App>),
    Finger(smithay::input::touch::GrabStartData<App>),
    Pen(pen::TabletToolHandle<App>, pen::GrabStartData<App>),
}

impl Press {
    /// Where it went down.
    pub fn at(&self) -> Point<f64, Logical> {
        match self {
            Press::Button(start) => start.location,
            Press::Finger(start) => start.location,
            Press::Pen(_, start) => start.location,
        }
    }
}

impl WaylandDndGrabHandler for App {
    /// A program started dragging, with the left button held or a finger or the pen's tip down on its own window: the drag grab
    /// that routes the offer to the window under the pointer, the finger or the pen, and the drag's look: with the button or the
    /// pen, a closed hand and its icon under it; with a finger, its icon under the finger (the pointer stays as it is). A program
    /// asking with a press that is not its own, or with a finger that has lifted (`finger_down`), is told its drag is cancelled,
    /// and nothing changes.
    fn dnd_requested<S: Source>(&mut self, source: S, icon: Option<WlSurface>, seat: Seat<Self>, serial: Serial, type_: GrabType) {
        // the program asking: its data source's, or without one (a drag within the program) its origin surface's
        let any: &dyn std::any::Any = &source;
        let Some(asker) =
            any.downcast_ref::<WlDataSource>().map(Resource::id).or_else(|| any.downcast_ref::<WlSurface>().map(Resource::id))
        else {
            return source.cancel();
        };
        // each look is set only after its grab: a drag the new one replaced (the program's own earlier one with the same press or
        // finger) was cancelled as it went, which ended that look
        match type_ {
            GrabType::Pointer => {
                let pointer = seat.get_pointer().unwrap();
                let Some(start) = pointer.grab_start_data().filter(|s| pressed_by(s.focus.as_ref(), &asker)) else {
                    return source.cancel();
                };
                let grab = DnDGrab::new_pointer(&self.display_handle, start, source, seat);
                pointer.set_grab(self, DragGrab { grab, by: type_ }, serial, smithay::input::pointer::Focus::Keep);
                self.pointer_drag = Some(Drag::new(icon));
                self.cursor.status = CursorImageStatus::Named(smithay::input::pointer::CursorIcon::Grabbing);
            }
            GrabType::Touch => {
                let Some(touch) = seat.get_touch() else { return source.cancel() };
                // Smithay found the touchscreen's grab under `serial`, which outlasts its finger while another is down
                let Some(start) = touch.grab_start_data().filter(|s| self.finger_down(serial) && pressed_by(s.focus.as_ref(), &asker))
                else {
                    return source.cancel();
                };
                let slot = start.slot;
                let grab = DnDGrab::new_touch(&self.display_handle, start, source, seat);
                touch.set_grab(self, DragGrab { grab, by: type_ }, serial);
                self.finger_drag = Some((slot, Drag::new(icon)));
            }
            GrabType::TabletTool => {
                let tool = self.pen.tool.clone().filter(|t| t.has_grab(serial));
                let start = tool.as_ref().and_then(|t| t.grab_start_data()).filter(|s| pressed_by(s.focus.as_ref(), &asker));
                let (Some(tool), Some(start)) = (tool, start) else { return source.cancel() };
                let grab = DnDGrab::new_tablet_tool(&self.display_handle, start, source, seat);
                tool.set_grab(self, DragGrab { grab, by: type_ }, InputTime::now(), serial, Focus::Keep);
                self.pen_drag = Some(Drag::new(icon));
                self.cursor.status = CursorImageStatus::Named(smithay::input::pointer::CursorIcon::Grabbing);
            }
        }
        self.wake();
    }
}

impl DndGrabHandler for App {
    /// A drag ended with a drop (on a window, or let go where nothing takes it): its look ends (`drag_ended`).
    fn dropped(&mut self, _target: Option<DndTarget<'_, Self>>, _validated: bool, _seat: Seat<Self>, _at: Point<f64, Logical>) {
        self.drag_ended();
    }

    /// A drag ended without a drop: the touchscreen cancelled the finger, the pen was taken away, another grab took the button,
    /// the finger or the tip (the program's own move), or the program went away. The same as a drop: Smithay main ends these here,
    /// not in `dropped`.
    fn cancelled(&mut self, _seat: Seat<Self>, _at: Point<f64, Logical>) {
        self.drag_ended();
    }
}

/// What a drag offers the program under the pointer: a Wayland program a wl_data_offer, an X11 program XDND's messages (sent by
/// Smithay's window manager, which also stands in for Wayland windows when an X11 program drags).
pub enum DragOffer<S: Source> {
    Wl(WlOfferData<S>),
    X11(XwmOfferData<S>),
}

impl<S: Source> DragOffer<S> {
    // each target is only ever given back the offer it made
    fn wl(&mut self) -> Option<&mut WlOfferData<S>> {
        match self {
            DragOffer::Wl(o) => Some(o),
            DragOffer::X11(_) => None,
        }
    }

    fn x11(&mut self) -> Option<&mut XwmOfferData<S>> {
        match self {
            DragOffer::X11(o) => Some(o),
            DragOffer::Wl(_) => None,
        }
    }
}

impl<S: Source> OfferData for DragOffer<S> {
    fn disable(&self) {
        match self {
            DragOffer::Wl(o) => o.disable(),
            DragOffer::X11(o) => o.disable(),
        }
    }
    fn drop(&self) {
        match self {
            DragOffer::Wl(o) => OfferData::drop(o),
            DragOffer::X11(o) => OfferData::drop(o),
        }
    }
    fn validated(&self) -> bool {
        match self {
            DragOffer::Wl(o) => o.validated(),
            DragOffer::X11(o) => o.validated(),
        }
    }
}

/// A drag (a Wayland program's or an X11 program's) over a Wayland surface or an X11 window: Smithay's own handling of each. An
/// X11 window whose XWayland went away (`App::has_x11`) takes nothing, and nothing is said to it.
impl DndFocus<App> for PtrFocus {
    type OfferData<S: Source> = DragOffer<S>;

    fn enter<S: Source>(
        &self,
        data: &mut App,
        dh: &DisplayHandle,
        source: Arc<S>,
        seat: &Seat<App>,
        at: Point<f64, Logical>,
        serial: &Serial,
    ) -> Option<DragOffer<S>> {
        match self {
            // (Smithay would take a drop there, though nobody was offered anything)
            PtrFocus::Wl(s) if s.client().is_none_or(|c| guests::closed(&c)) => None,
            PtrFocus::Wl(s) => DndFocus::enter(s, data, dh, source, seat, at, serial).map(DragOffer::Wl),
            PtrFocus::X11(x, _) if data.has_x11(x) => DndFocus::enter(x, data, dh, source, seat, at, serial).map(DragOffer::X11),
            PtrFocus::X11(..) => None,
        }
    }

    fn motion<S: Source>(
        &self,
        data: &mut App,
        offer: Option<&mut DragOffer<S>>,
        seat: &Seat<App>,
        at: Point<f64, Logical>,
        time: InputTime,
    ) {
        match self {
            PtrFocus::Wl(s) => DndFocus::motion(s, data, offer.and_then(DragOffer::wl), seat, at, time),
            PtrFocus::X11(x, _) if data.has_x11(x) => DndFocus::motion(x, data, offer.and_then(DragOffer::x11), seat, at, time),
            PtrFocus::X11(..) => {}
        }
    }

    fn leave<S: Source>(&self, data: &mut App, offer: Option<&mut DragOffer<S>>, seat: &Seat<App>) {
        match self {
            PtrFocus::Wl(s) => DndFocus::leave(s, data, offer.and_then(DragOffer::wl), seat),
            PtrFocus::X11(x, _) if data.has_x11(x) => DndFocus::leave(x, data, offer.and_then(DragOffer::x11), seat),
            PtrFocus::X11(..) => {}
        }
    }

    fn drop<S: Source>(&self, data: &mut App, offer: Option<&mut DragOffer<S>>, seat: &Seat<App>) {
        match self {
            PtrFocus::Wl(s) => DndFocus::drop(s, data, offer.and_then(DragOffer::wl), seat),
            PtrFocus::X11(x, _) if data.has_x11(x) => DndFocus::drop(x, data, offer.and_then(DragOffer::x11), seat),
            PtrFocus::X11(..) => {}
        }
    }
}

impl App {
    /// A drag ended (`dropped`, `cancelled`): its look ends with its grab, and only its own (`drag_by` says whose). The
    /// pointer's drag, or the pen's, takes its icon and closed hand with it (the arrow until a window sets its own); a finger's
    /// takes its icon and leaves the pointer as it is. An X11 program's drag (Smithay's window manager starts it, and the program
    /// draws its own icon and sets the pointer through XWayland) leaves the arrow, unless the pointer is in a drag of its own.
    /// Smithay reports every end of a drag's grab here, so nothing else ends a look: a finger's drag goes on while the mouse
    /// moves, and the mouse's while a finger moves or lifts.
    fn drag_ended(&mut self) {
        match self.drag_by {
            Some(GrabType::Touch) => self.finger_drag = None,
            Some(by) => {
                *(if by == GrabType::Pointer { &mut self.pointer_drag } else { &mut self.pen_drag }) = None;
                self.cursor.status = CursorImageStatus::default_named();
            }
            None if !self.drags() => self.cursor.status = CursorImageStatus::default_named(),
            None => return,
        }
        self.wake();
    }

    /// A Wayland program's drag with a button or the pen goes on: the pointer looks as a closed hand.
    pub fn drags(&self) -> bool {
        self.pointer_drag.is_some() || self.pen_drag.is_some()
    }

    /// The drags' icons, each with where its pointer, pen or finger is (the icon goes at its offset from there).
    pub fn drag_icons(&self) -> impl Iterator<Item = (&WlSurface, Point<f64, Logical>, Point<i32, Logical>)> + '_ {
        let pointer = self.pointer_drag.as_ref().map(|d| (d, self.pointer_location));
        let finger = self.finger_drag.as_ref().and_then(|(slot, d)| Some((d, self.fingers.iter().find(|f| f.slot == *slot)?.at)));
        let pen = self.pen_drag.as_ref().map(|d| (d, self.pen.at));
        pointer.into_iter().chain(pen).chain(finger).filter_map(|(d, at)| Some((d.icon.as_ref()?, at, d.offset)))
    }

    /// What a program may move or resize its window with: the pointer's grab under `serial`, else the touchscreen's, else the
    /// pen's (its tip on a program that hears the pen itself, pen.rs), if that button, finger or tip went down on one of the
    /// program's own surfaces (`pressed_by`), and a finger only while it is still down (`finger_down`; the pen's grab ends with
    /// its lift).
    fn own_press(&self, surface: &ToplevelSurface, serial: Serial) -> Option<Press> {
        let asker = surface.wl_surface().id();
        if let Some(start) = self.pointer.with_grab(|s, g| (s == serial).then(|| g.start_data().clone())).flatten() {
            return pressed_by(start.focus.as_ref(), &asker).then_some(Press::Button(start));
        }
        let touch = self.seat.get_touch().and_then(|t| t.with_grab(|s, g| (s == serial).then(|| g.start_data().clone())).flatten());
        if let Some(start) = touch {
            return (self.finger_down(serial) && pressed_by(start.focus.as_ref(), &asker)).then_some(Press::Finger(start));
        }
        let tool = self.pen.tool.clone()?;
        let start = tool.with_grab(|s, g| (s == serial).then(|| g.start_data().clone())).flatten()?;
        pressed_by(start.focus.as_ref(), &asker).then_some(Press::Pen(tool, start))
    }

    /// The window follows the finger down on its program until that finger lifts, as when the program asks for a move with it (the
    /// control socket's `finger-move`, YGG-500). False when no finger is down on it, or it is full screen.
    pub fn move_with_finger(&mut self, window: Window, surface: &WlSurface) -> bool {
        let finger = self.seat.get_touch().and_then(|t| t.with_grab(|s, g| (s, g.start_data().clone())));
        let Some((serial, start)) = finger.filter(|(s, g)| self.finger_down(*s) && pressed_by(g.focus.as_ref(), &surface.id())) else {
            return false;
        };
        let Some(what) = self.move_of(window, start.location) else { return false };
        self.follow_press(Press::Finger(start), serial, what);
        true
    }

    /// The window does `what` (a move or a resize) as the button, the finger or the pen's tip of a program's own request goes,
    /// until that button is let go, that finger or the tip lifts (grabs.rs).
    pub fn follow_press(&mut self, press: Press, serial: Serial, what: impl Follow) {
        match press {
            Press::Button(start) => self.pointer.clone().set_grab(self, ByButton { start, what }, serial, Focus::Clear),
            Press::Finger(start) => {
                if let Some(touch) = self.seat.get_touch() {
                    touch.set_grab(self, ByFinger::new(start, what), serial);
                }
            }
            Press::Pen(tool, start) => tool.set_grab(self, ByPen { start, what }, InputTime::now(), serial, Focus::Clear),
        }
    }
}

impl OutputHandler for App {
    /// XWayland binds a screen: it is told the screen's resolution in its pixels (xwayland.rs, `tell_x11_mode`).
    fn output_bound(&mut self, output: Output, wl_output: WlOutput) {
        if wl_output.client().is_some_and(|c| self.xwayland_client.as_ref() == Some(&c)) {
            self.tell_x11_mode(&output, output.current_scale().fractional_scale(), self.x11_client_scale(), false, true);
        }
    }
}

impl XdgShellHandler for App {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.wake();
        // New windows open on the screen the pointer is on, one after another, a little offset (until
        // their first picture says how big they are: place_new), and take the keyboard.
        let at = self.output_at(self.pointer_location).current_location() + self.cascade();
        let window = Window::new_wayland_window(surface.clone());
        // the room it has, so a program that sizes itself can stay inside it (xdg_toplevel.configure_bounds, YGG-436)
        let room = self.free_area(&self.output_at(self.pointer_location)).size;
        surface.with_pending_state(|s| {
            s.states.set(xdg_toplevel::State::Activated);
            s.bounds = (room.w > 0 && room.h > 0).then_some(room);
        });
        surface.send_configure();
        self.space.map_element(window.clone(), at, true);
        // centred in the free room once its first picture says how big it is (place_new)
        self.unplaced.push(surface.wl_surface().clone());
        let decorate = self.decorate_all;
        self.adopt(&window, surface.wl_surface(), decorate);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.window_gone(Some(surface.wl_surface()), |w| w.toplevel() == Some(&surface));
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, serial: Serial) {
        let press = self.own_press(&surface, serial);
        if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
            let with = match &press {
                Some(Press::Button(_)) => "the button",
                Some(Press::Finger(_)) => "a finger",
                Some(Press::Pen(..)) => "the pen's tip",
                None => "no press of its own",
            };
            eprintln!("move request, serial {serial:?}, with {with}");
        }
        let (Some(press), Some(window)) = (press, self.window_of(&surface)) else {
            return;
        };
        if let Some(what) = self.move_of(window, press.at()) {
            self.follow_press(press, serial, what);
        }
    }

    fn resize_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, serial: Serial, edges: ResizeEdge) {
        let (Some(press), Some(window)) = (self.own_press(&surface, serial), self.window_of(&surface)) else {
            return;
        };
        if let Some(what) = self.resize_of(window, edges) {
            self.follow_press(press, serial, what);
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        self.minimize_surface(surface.wl_surface());
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(w) = self.window_of(&surface) {
            self.maximize(&w);
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(w) = self.window_of(&surface) {
            self.restore_window(&w);
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<WlOutput>) {
        if let Some(w) = self.window_of(&surface) {
            self.fullscreen(&w);
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(w) = self.window_of(&surface) {
            self.restore_window(&w);
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        let geometry = self.menu_place(&surface, positioner);
        surface.with_pending_state(|s| s.geometry = geometry);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }
    fn grab(&mut self, surface: PopupSurface, _: wl_seat::WlSeat, _: Serial) {
        self.menu_opened(surface);
    }
    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        let geometry = self.menu_place(&surface, positioner);
        surface.with_pending_state(|s| {
            s.geometry = geometry;
            s.positioner = positioner;
        });
        surface.send_repositioned(token);
    }
}

impl WlrLayerShellHandler for App {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(&mut self, surface: WlrLayerSurface, output: Option<WlOutput>, _layer: Layer, namespace: String) {
        self.wake();
        let out = output.as_ref().and_then(Output::from_resource).unwrap_or_else(|| self.output.clone());
        let mut map = layer_map_for_output(&out);
        let _ = map.map_layer(&LayerSurface::new(surface, namespace));
    }

    /// A panel's menu: which panel it belongs to is only told now, after `XdgShellHandler::new_popup`.
    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        let positioner = popup.with_pending_state(|s| s.positioner);
        let geometry = self.menu_place(&popup, positioner);
        popup.with_pending_state(|s| s.geometry = geometry);
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        self.wake();
        for o in self.heads.list.iter().map(|h| h.output.clone()).chain(self.space.outputs().cloned()).collect::<Vec<_>>() {
            let mut map = layer_map_for_output(&o);
            let found = map.layers().find(|l| l.layer_surface() == &surface).cloned();
            if let Some(l) = found {
                map.unmap_layer(&l);
            }
        }
        // the keyboard goes back to the window when it was this panel's
        self.keyboard_check();
        self.keep_clear();
    }
}

impl IdleNotifierHandler for App {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.idle_state
    }
}

impl XdgDecorationHandler for App {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        // until the program says what it wants, a bar is the safe answer (a program that draws its own says so at once)
        self.use_server_side(&toplevel);
    }
    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: DecoMode) {
        // What the program asks for is what it gets: Settings, Minos and the Marketplace ask for client-side (they draw their own
        // bar) and must not get a second one; Qt programs ask for server-side and get ours.
        match mode {
            DecoMode::ClientSide => self.use_client_side(&toplevel),
            _ => self.use_server_side(&toplevel),
        }
    }
    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.use_server_side(&toplevel);
    }
    /// The program withdrew its decoration object: the protocol says no server-side decoration from then on, so our bar goes
    /// (its mode is already back to none; nothing is configured).
    fn decoration_destroyed(&mut self, toplevel: ToplevelSurface) {
        self.decorated.retain(|s| s != toplevel.wl_surface());
        self.bars.remove(toplevel.wl_surface());
        self.no_more_controls(toplevel.wl_surface());
        self.retile();
    }
}

impl App {
    fn use_client_side(&mut self, t: &ToplevelSurface) {
        t.with_pending_state(|s| s.decoration_mode = Some(DecoMode::ClientSide));
        self.decorated.retain(|s| s != t.wl_surface());
        self.bars.remove(t.wl_surface());
        self.no_more_controls(t.wl_surface());
        t.send_pending_configure();
        self.retile();
    }

    fn use_server_side(&mut self, t: &ToplevelSurface) {
        t.with_pending_state(|s| s.decoration_mode = Some(DecoMode::ServerSide));
        if !self.decorated.contains(t.wl_surface()) {
            self.decorated.push(t.wl_surface().clone());
        }
        t.send_pending_configure();
    }
}

#[cfg(test)]
mod tests {
    use smithay::input::keyboard::ModifiersState;

    #[test]
    fn a_new_keymap_keeps_num_lock_and_caps_lock_and_the_rest_as_it_has_them() {
        let before = ModifiersState { num_lock: true, caps_lock: true, ..Default::default() };
        // a fresh keymap: every lock off, Shift held as the keys pressed say
        let after = ModifiersState { shift: true, ..Default::default() };
        let kept = super::locks_kept(after, &before).expect("the locks are put back");
        assert!(kept.num_lock && kept.caps_lock && kept.shift && !kept.ctrl);
        // nothing to put back
        assert_eq!(super::locks_kept(before, &before), None);
        let off = ModifiersState::default();
        assert_eq!(super::locks_kept(ModifiersState { ctrl: true, ..off }, &off), None);
        // a lock that was off stays off, though the change turned it on
        assert_eq!(super::locks_kept(ModifiersState { caps_lock: true, ..off }, &off).map(|m| m.caps_lock), Some(false));
    }
}
