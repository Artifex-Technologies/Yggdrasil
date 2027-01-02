//! yggdrasil-panel: Yggdrasil's top bar and dock, written for Wayland (wlr-layer-shell) and drawn
//! on the CPU. Windows come from the compositor through the standard wlr-foreign-toplevel-management
//! protocol.
//!
//! One full bar on every screen except the tiling screen (which gets a slim one), and the dock on
//! the main screen (Settings > Displays: the chosen monitor, else the one at the top left;
//! yggdrasil_conf::display). Screens coming, going or changing are Wayland events, and the
//! settings files are watched (inotify), so a change in Settings takes effect at once. So are
//! the app and icon folders (appwatch): an app installed or removed shows at once.

mod a11y;
mod addons;
mod apps;
mod appwatch;
mod asks;
mod assist;
mod assistant;
mod barkeys;
mod barplan;
mod bus;
mod calendar;
mod calm;
mod capture;
mod centre;
mod cheatsheet;
mod clock;
mod confirm;
mod convo;
mod covers;
mod daywall;
mod devices;
mod dock;
mod dockname;
mod drawn;
mod finder;
mod folders;
mod foldlist;
mod follow;
mod fylgja;
mod glide;
mod iconwork;
mod letters;
mod lowspace;
mod media;
mod notify;
mod offered;
mod older;
mod osd;
mod paint;
mod pills;
mod players;
mod plugged;
mod previews;
mod quick;
#[cfg(test)]
mod readable;
mod reminders;
mod saver;
mod shell;
mod sleep;
mod slideshow;
mod snwatcher;
mod started;
mod startmenu;
mod stats;
mod status;
mod taskbar;
mod told;
mod tones;
mod tray;
mod trayui;
mod under;
mod unpack;
mod updated;
mod voicewave;
mod vpn;
mod wallpaper;
mod wm;
mod zones;

use std::collections::HashMap;
use std::os::fd::AsFd;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use calloop::timer::{TimeoutAction, Timer};
use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use memmap2::MmapMut;
use resvg::tiny_skia::Pixmap;
use wayland_client::globals::{registry_queue_init, GlobalList, GlobalListContents};
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_callback::{self, WlCallback};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::{self, WlSurface};
use wayland_client::protocol::wl_touch::{self, WlTouch};
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{self, WpFractionalScaleV1};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
    zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1};
use xkbcommon::xkb;

use drawn::Counted;
use shell::{Action, Hit, Model, Win};
use startmenu::StartState;
use yggdrasil_conf::notifyrules::NotifyRules;
use yggdrasil_conf::{dock as pins, nightlight, DesktopLayout, DockPos, PanelConf, StartTheme, TaskbarEdge};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Bar {
        slim: bool,
    },
    /// A strip along the dock's screen edge, as wide as the screen (or as tall): the dock is drawn in it
    /// and only the dock itself takes clicks. Like the bar the strip spans its edge and reserves its
    /// thickness, so windows keep clear of the dock.
    Dock,
    /// A popover (the calendar): a transparent surface over the whole screen, so a click anywhere
    /// outside the card closes it. The card is drawn at the top right.
    Popup,
    /// The wallpaper, when the desktop draws it itself (own_wallpaper): a background layer under everything.
    Wallpaper,
    /// The volume / brightness pop-up: a small pill a little above the dock.
    Osd,
    /// Notification pop-ups, stacked at the bottom right of the main screen.
    Toast,
    /// The voice island: grows out of the notch while the assistant listens, thinks or speaks.
    Voice,
    /// Log out / restart / shut down, with a countdown (Yggdrasil's own session): a card in the middle of the screen.
    Confirm,
    /// The name beside the dock's icon under the pointer, or Proton VPN's state beside the bar (dockname.rs); takes no clicks.
    DockName,
    /// Find my mouse: the spotlight on the pointer, over the whole screen; takes no clicks or keys (finder.rs).
    Finder,
    /// The keyboard shortcuts card (Win + /), over the whole screen: any key or click closes it (cheatsheet.rs).
    Cheat,
    /// Settings > Displays > Identify: the display's number, large, in the middle of it for a few seconds.
    Identify(u32),
    /// The Windows-style layout's taskbar (taskbar.rs): one strip along an edge of the main display, in place of the bar and the
    /// dock. Like the bar it spans its edge and reserves its thickness.
    Taskbar,
    /// Where the taskbar being dragged would go: its outline on that edge, over everything; takes no clicks.
    TaskbarDrop,
    /// The edge of the auto-hidden taskbar or dock: a strip a pixel thick that brings it out when the pointer arrives; draws
    /// nothing.
    AutohideEdge,
}

/// The panel's own D-Bus service, so a key press elsewhere (the Super key, through yggdrasil-panelctl) can reach it:
/// `busctl --user call org.yggdrasil.Panel /Panel org.yggdrasil.Panel ToggleStart`.
struct PanelBus(calloop::channel::Sender<BusMsg>, media::Players);

/// How many pictures each surface was given since the panel started, by what it is (`State::surface_name`) and the screen it is on.
type Pictures = Arc<std::sync::Mutex<std::collections::BTreeMap<(String, String), u64>>>;

/// For tests, and to see what is drawn: on the bus only with YGGDRASIL_PANEL_DEBUG set.
/// `busctl --user call org.yggdrasil.Panel /Panel org.yggdrasil.Panel.Debug Pictures`.
struct DebugBus(Pictures);

#[zbus::interface(name = "org.yggdrasil.Panel.Debug")]
impl DebugBus {
    fn pictures(&self) -> Vec<(String, String, u64)> {
        let count = self.0.lock().map(|c| c.clone()).unwrap_or_default();
        count.into_iter().map(|((name, screen), n)| (name, screen, n)).collect()
    }
}

/// What a request over D-Bus asks the panel to do.
#[derive(Clone, Debug)]
enum BusMsg {
    ToggleStart,
    /// Open the start menu if it is not open (true), close it if it is (three fingers on a touchpad).
    StartMenu(bool),
    /// The screen was locked (the compositor says so): an open menu closes.
    Locked,
    ShowClipboard,
    Ask,
    /// The talk key going down (true) or up, as `yggdrasil-panelctl ask-press` and `ask-release` report it.
    AskKey(bool),
    ToggleCalendar,
    FylgjaSection(u32),
    /// Win + B: the keyboard goes to the pop-ups, the dock and the bar (barkeys.rs).
    Keys,
    /// Ctrl tapped on its own (Find my mouse), and Win + / (the shortcuts card).
    CursorTap,
    ToggleShortcuts,
    /// Window zones for the window in front: Super+Shift+Z (zones.rs; a drag the panel notices itself).
    ZonesPick,
    /// Settings > Displays > Identify: each screen (connector) and the number to show on it.
    Identify(Vec<(String, u32)>),
    /// The taskbar's quick settings (the Windows-style layout), opened or closed.
    ToggleQuick,
    /// The restart, asked for as the start menu does (Agora's Updates page after an update). A countdown that runs already goes on, also
    /// one of another kind.
    Restart,
}

/// "DP-1=1,DP-3=2" from Settings: screen names and the numbers to show (a few, small numbers; anything else is left out).
fn identify_list(s: &str) -> Vec<(String, u32)> {
    s.split(',')
        .filter_map(|p| {
            let (n, k) = p.split_once('=')?;
            let (n, k) = (n.trim(), k.trim().parse::<u32>().ok()?);
            let ok = !n.is_empty() && n.len() <= 32 && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
            (ok && (1..=99).contains(&k)).then(|| (n.to_string(), k))
        })
        .take(16)
        .collect()
}

#[zbus::interface(name = "org.yggdrasil.Panel")]
impl PanelBus {
    /// Open the start menu, or close it if it is open.
    fn toggle_start(&self) {
        let _ = self.0.send(BusMsg::ToggleStart);
    }

    /// Open the clipboard window (yggdrasil-clipboard), or close it. Kept for compositors and scripts that still call it.
    fn show_clipboard(&self) {
        let _ = self.0.send(BusMsg::ShowClipboard);
    }

    /// Start recording a question for the assistant (if one is installed); call again to send it.
    fn ask(&self) {
        let _ = self.0.send(BusMsg::Ask);
    }

    /// The talk key went down: a tap starts a hands-free conversation, a tap ends it.
    fn ask_press(&self) {
        let _ = self.0.send(BusMsg::AskKey(true));
    }

    /// The talk key came up (kept for older bindings; not used: only the press counts).
    fn ask_release(&self) {
        let _ = self.0.send(BusMsg::AskKey(false));
    }

    /// Open the calendar (with the Notification Center pane when that is on), or close it.
    fn toggle_calendar(&self) {
        let _ = self.0.send(BusMsg::ToggleCalendar);
    }

    /// Open Fylgja on a section (0 Controls, 1 Today, 2 Stats, 3 Notifications, 4 Wallpaper, 5 Power), or close it.
    fn show_fylgja(&self, section: u32) {
        let _ = self.0.send(BusMsg::FylgjaSection(section));
    }

    /// The keyboard goes to the desktop's own parts: a pop-up when there is one, else the dock or taskbar, else the bar; again: to the
    /// next of them.
    fn keyboard(&self) {
        let _ = self.0.send(BusMsg::Keys);
    }

    /// Ctrl was tapped on its own (the compositor's release bind): two taps in a row put a spotlight on the pointer.
    fn cursor_tap(&self) {
        let _ = self.0.send(BusMsg::CursorTap);
    }

    /// Restart the computer after the countdown, which can be cancelled.
    fn restart(&self) {
        let _ = self.0.send(BusMsg::Restart);
    }

    /// Show the keyboard shortcuts card, or close it.
    fn toggle_shortcuts(&self) {
        let _ = self.0.send(BusMsg::ToggleShortcuts);
    }

    /// Open the zones sheet for the window in front, or close it (Super+Shift+Z).
    fn zones_pick(&self) {
        let _ = self.0.send(BusMsg::ZonesPick);
    }

    /// Show each screen's number on it for a few seconds: "DP-1=1,DP-3=2" (Settings > Displays > Identify).
    fn identify(&self, screens: &str) {
        let _ = self.0.send(BusMsg::Identify(identify_list(screens)));
    }

    /// Open quick settings beside the taskbar (the Windows-style layout), or close it; in the macOS-style layout Fylgja on its
    /// Controls section, or anything open closed (Super+A, as Win+A).
    fn toggle_quick_settings(&self) {
        let _ = self.0.send(BusMsg::ToggleQuick);
    }

    /// The bus name of the music player that Fylgja and quick settings show, for the media keys (yggdrasil-mediakey); empty when
    /// there is none.
    fn media_player(&self) -> String {
        self.1.counts()
    }
}

/// The talk key, as `yggdrasil-panelctl ask-press` (and the older `ask-release`) report it; the compositor binds Super+S and
/// Ctrl+Alt+S to the press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VoiceKey {
    Down,
    Up,
}

/// A popover and what it shows.
struct Popup {
    kind: PopupKind,
}

enum PopupKind {
    /// The calendar, this many months from the current one. `month`: it was asked for where it had made way for a notification.
    Calendar {
        offset: i32,
        month: bool,
    },
    Start(StartState),
    /// An app's menu, or the list of what is behind the bar's arrow.
    Tray(trayui::TrayPop),
    /// Fylgja, the notch, on this section.
    Fylgja(fylgja::FyState),
    /// A bar add-on's card, by its index in Model::addons.
    Addon(usize),
    /// Window zones: where to put a window (zones.rs).
    Zones(zones::Session),
    /// Snap Assist: the layout's other zones offered to the other windows (assist.rs).
    Assist(assist::Assist),
    /// Quick settings beside the taskbar (the Windows-style layout; quick.rs).
    Quick(quick::QState),
    /// The notification centre beside the taskbar (the Windows-style layout; centre.rs).
    Centre(centre::CState),
}

impl PopupKind {
    /// Whether both are the same list or card: the press that opened one closes it, a press for another opens that one.
    fn same(&self, other: &PopupKind) -> bool {
        match (self, other) {
            (PopupKind::Addon(a), PopupKind::Addon(b)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

struct Buffer {
    buffer: WlBuffer,
    map: MmapMut,
    w: u32,
    h: u32,
    busy: Arc<AtomicBool>,
}

impl Drop for Buffer {
    /// Dropping the proxy alone sends nothing, so the buffer lived on in the compositor and kept its memory mapped there:
    /// on 2026-11-09 the compositor held 819 of the panel's old buffers, about 4 GB, after a day and a half (each redraw at a
    /// new size, each pop-up, toast and dock rebuild left one behind). A buffer is only dropped when the compositor is
    /// done with it (not busy) or its surface is gone.
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

struct Surf {
    id: usize,
    kind: Kind,
    /// Global name of the output this sits on.
    output: u32,
    wl: WlSurface,
    layer: Option<ZwlrLayerSurfaceV1>,
    /// Logical size the compositor gave us, and the size we asked for.
    w: u32,
    h: u32,
    want: (u32, u32),
    /// The dock's float distance last sent to the compositor.
    gap: i32,
    configured: bool,
    bufs: Vec<Buffer>,
    hits: Vec<Hit>,
    hover: Option<usize>,
    /// Fractional scaling: the scale object and the viewport that lets the buffer be a fractional multiple of the surface.
    frac: Option<(WpFractionalScaleV1, WpViewport)>,
    /// The scale the compositor prefers for this surface (0 until it says).
    fscale: f32,
    /// What the wallpaper's surface shows (wallpaper.rs).
    stamp: Option<wallpaper::Shown>,
    /// The waiting questions it shows (the pop-ups, or an open list), each since when it is where it is.
    seen: notify::Seen,
    /// The picture it shows, and when the next one may follow (drawn.rs).
    drawn: drawn::Surface,
    /// What it hides of the surfaces made before it, as it was last drawn (`State::hides`).
    hides: Vec<notify::Rect>,
}

impl Surf {
    /// Takes the surface away (Drop does the work: a surface removed any other way goes too).
    fn destroy(self) {}
}

impl Drop for Surf {
    /// Like the buffers, a surface whose proxies were only dropped would stay in the compositor. The objects that give it a role
    /// or a size go before it (the protocols ask for that order); its buffers go right after it, when the fields are dropped.
    fn drop(&mut self) {
        if let Some((f, v)) = self.frac.take() {
            f.destroy();
            v.destroy();
        }
        if let Some(l) = self.layer.take() {
            l.destroy();
        }
        self.wl.destroy();
    }
}

struct Out {
    wl: WlOutput,
    name: String,
    /// The monitor's maker and model (wl_output's geometry): the main display is chosen by them.
    make: String,
    model: String,
    scale: i32,
    ready: bool,
    /// Where the compositor says this output is in the global space, in logical pixels (x, y, width, height), from xdg-output.
    logical: Option<(i32, i32, u32, u32)>,
    xdg: Option<ZxdgOutputV1>,
}

impl Out {
    /// A screen just bound: its name, monitor and size come in its events.
    fn new(wl: WlOutput, xdg: Option<ZxdgOutputV1>) -> Out {
        Out { wl, name: String::new(), make: String::new(), model: String::new(), scale: 1, ready: false, logical: None, xdg }
    }
}

impl Drop for Out {
    /// A screen that went away (or was bound again): its xdg-output and the wl_output go in the compositor too. Every time a
    /// monitor was switched off and on again the old pair stayed behind.
    fn drop(&mut self) {
        if let Some(x) = self.xdg.take() {
            x.destroy();
        }
        if self.wl.version() >= 3 {
            self.wl.release();
        }
    }
}

struct Assets {
    fonts: paint::Fonts,
    /// The font settings' files when `fonts` were loaded (yggdrasil_conf::fonts::signature): Settings > Appearance > Font notes a new
    /// choice in appearance.conf, and the fonts are loaded again when these changed.
    font_sig: u64,
    icons: paint::Icons,
}

struct State {
    qh: QueueHandle<State>,
    conn: Connection,
    compositor: WlCompositor,
    layer_shell: ZwlrLayerShellV1,
    xdg_output_mgr: Option<ZxdgOutputManagerV1>,
    frac_mgr: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    shm: WlShm,
    model: Model,
    /// The panel for screen readers (AT-SPI); None when switched off with YGGDRASIL_A11Y=off.
    a11y: Option<a11y::A11y>,
    /// A picture went up since the screen readers were last told what is there.
    untold: bool,
    assets: Assets,
    surfs: Vec<Surf>,
    next_surf: usize,
    /// What each bar and taskbar (by its `Surf::id`) had room for when it was last drawn, and what is behind its arrow.
    folds: HashMap<usize, barplan::Fold>,
    outputs: HashMap<u32, Out>,
    /// The screens that tile (the tiling setting).
    tiling: Vec<String>,
    /// The surfaces are made for the screens and settings there are; false: they are to be made anew.
    built: bool,
    /// What is asked of the compositor (asks.rs), and the questions that come up again and again: whether the screens are covered,
    /// whether the pop-ups' corner is, and where the pointer is (`check_dock_peek`, `zones_follow`).
    asks: asks::Asks<State>,
    cover_asked: asks::Turn,
    corner_asked: asks::Turn,
    pointer_asked: asks::Turn,
    /// The screen that had the focus when the compositor was last asked (`at_focus`).
    in_use: Option<u32>,
    /// The main display chosen in Settings > Displays (None: the screen at the top left).
    main_choice: Option<yggdrasil_conf::display::MainDisplay>,
    pointer_surface: Option<usize>,
    /// Screens where the focused window is full screen: the bar and the dock step aside there (own session only).
    covered: Vec<u32>,
    /// Over a full-screen window the dock is away; the pointer at the screen's edge brings it back over the window (this
    /// screen), until the pointer has left it for a moment (since then).
    dock_peek: Option<(u32, Option<Instant>)>,
    /// It slides out from its edge or back into it (glide.rs); None: it is in its place, or away.
    glide: Option<glide::Glide>,
    /// The surfaces are made anew for that alone (`peek`).
    only_peek: bool,
    /// The windows changed since `covered` was worked out.
    covered_stale: bool,
    /// A window appeared since the last look for a game (assistant::rest_for_a_game).
    new_window: bool,
    cursor: Option<WpCursorShapeDeviceV1>,
    cursor_mgr: Option<WpCursorShapeManagerV1>,
    seat: Option<WlSeat>,
    next_key: u32,
    /// Something happened: every surface is to be looked at again (`redraw`), and drawn if its picture is another one (drawn.rs).
    dirty: bool,
    /// For what the start menu's icons were asked for ahead (`icons_ahead`).
    icons_for: u128,
    /// The moment the look now is for.
    now: drawn::Moment,
    /// The moment the power confirmation's bar shows: it moves with each second, not with whatever else is drawn.
    confirm_at: Instant,
    /// How many pictures each surface was given, for who asks for that (`DebugBus`).
    pictures: Option<Pictures>,
    /// A surface had no buffer to draw into (all with the compositor): the next one that comes back redraws.
    buffers_starved: bool,
    /// The calendar popover, when open: its output and how many months from this one it shows.
    popup: Option<Popup>,
    /// The popover card's rectangle in logical pixels.
    popup_card: (f32, f32, f32, f32),
    /// The open add-on card's Settings button, if it has one.
    addon_hits: Vec<(shell::Rect, shell::CardHit)>,
    /// The open card's text field: its id and what was typed.
    addon_field: Option<(String, String)>,
    /// What the keys have reached on the card, with its place in `addon_hits` (two buttons can do the same).
    card_on: Option<(usize, shell::CardHit)>,
    /// The `refresh_at` already asked for (so it is asked once).
    addon_refreshed: Option<i64>,
    /// The dock app the pointer rests on, since when, where (screen x of its icon) and on which output; opens the window list after a moment.
    dock_hover: Option<(String, Instant, f32, u32)>,
    /// The name beside the dock's icon under the pointer, while there is one.
    dock_name: Option<dockname::Name>,
    /// The key being held (for the start menu) and when it repeats next; Wayland leaves repeating to the client.
    repeat: Option<(u32, Instant)>,
    repeat_rate: u32,
    repeat_delay: u32,
    /// When the window list should close if the pointer has not come back to it or the dock.
    preview_close: Option<Instant>,
    /// What can be clicked in the open start menu, and how far its list can scroll.
    start_hits: Vec<shell::StartHit>,
    start_max: i32,
    /// Where its parts are that scroll by themselves.
    start_parts: shell::StartParts,
    /// What can be clicked in Fylgja (the notch), and what its poller last read.
    fy_hits: Vec<fylgja::FHit>,
    /// The zones sheet's zones on its surface.
    zone_hits: Vec<(zones::Rect4, (usize, usize))>,
    /// Snap Assist waiting to open after a drop (the dragged app first gets the pointer back, so it hears its drag ended).
    assist_after: Option<(zones::Session, (usize, usize), Instant)>,
    /// Notices a window dragged to the notch, and the drop (the mouse's left button, watched while window zones are on: see
    /// zones::Spotter).
    zone_spotter: zones::Spotter,
    /// The short timers that run only while what they are for goes on (`Tick`): each is armed when that starts and dropped when it
    /// ends (`arm_timers`, after every pass of the event loop). Nothing ticks while the desktop is idle.
    ticks: [Option<calloop::RegistrationToken>; TICKS.len()],
    /// The timer for the next moment something waits for (a held key's repeat, the dock's window list, ...), and that moment.
    deadline: Option<(calloop::RegistrationToken, Instant)>,
    /// The bar's clock (a wall-clock timer), and how it is armed: every second or every minute, and the moment it fires (the first
    /// minute or second after `clock_shown`, or a moment of Focus before it: its end, or the countdown's next minute while the
    /// notification centre shows it). None: arm it again.
    clock: Option<clock::Clock>,
    clock_armed: Option<(bool, i64)>,
    /// The second (since 1970) the time on screen was read at (`read_clock`).
    clock_shown: i64,
    handle: Option<calloop::LoopHandle<'static, State>>,
    /// Snap Assist's window tiles on its surface, and the zone they are in.
    assist_hits: Vec<(zones::Rect4, usize)>,
    assist_area: zones::Rect4,
    fy_active: Arc<AtomicBool>,
    fy_shared: Arc<std::sync::Mutex<fylgja::Snapshot>>,
    /// What quick settings reads besides Fylgja's snapshot, the page it shows (its poller reads the networks or the devices only
    /// on theirs) and a fresh look for networks asked for.
    quick_shared: Arc<std::sync::Mutex<quick::QSnap>>,
    quick_page: Arc<std::sync::atomic::AtomicU8>,
    quick_rescan: Arc<AtomicBool>,
    /// The Wi-Fi and Bluetooth switches turned on the card, held until a reading agrees (fylgja::hold).
    fy_wishes: (Option<fylgja::Wish>, Option<fylgja::Wish>),
    /// A volume slider being dragged: which one, its rectangle, and the last level and time sent.
    drag: Option<(fylgja::Slider, (f32, f32, f32, f32))>,
    drag_sent: (std::time::Instant, u32),
    /// An app in the dock, or a pinned one on the taskbar, pressed with the left button: its id, where the press was (on the dock, logical
    /// pixels) and whether it is being dragged. Released without moving it is a click; dragged along the dock it moves to another place
    /// (`dock::Memory::held` says where it is meanwhile).
    dock_press: Option<(String, (f32, f32), bool)>,
    /// The dock's icons growing under the pointer.
    dock_growth: dock::Growth,
    /// The dock's surface (its id) and where it takes the pointer, as last told to the compositor.
    dock_takes: Option<(usize, dock::Rect)>,
    /// The taskbar pressed on an empty part with the left button: where (its own units), and the edge the pointer points at once
    /// it is being dragged (None until it moved `taskbar::DRAG_START`). Released, it moves to that edge.
    bar_move: Option<((f32, f32), Option<TaskbarEdge>)>,
    /// A finger on what cannot be dragged, the Trash or an app on the taskbar that is not pinned: it is clicked when the finger lifts
    /// (a tap), so a long press can open its menu instead (the others wait for the release anyway, in `dock_press`).
    dock_tap: Option<String>,
    /// A finger held on a dock app: its id, when it went down, where the app's menu hangs and the screen. Held for `HOLD` it is
    /// the right click (YGG-147): the app's menu opens, and the press is not also a tap. Lifting, sliding off the app or
    /// dragging it along the dock ends it.
    dock_hold: Option<(String, Instant, f32, u32)>,
    /// Night Light's thread: it keeps the screens' tint as the settings and the clock say (yggdrasil_conf::nightlight).
    night_tx: std::sync::mpsc::Sender<nightlight::Cmd>,
    /// The music players, what plays (as last told, and the place in it goes on by the clock), and the covers being read.
    players: media::Players,
    song: Option<media::Song>,
    covers: covers::Covers,
    /// The volume or brightness pop-up being shown, and a count that tells its hide timer if it is the latest.
    osd: Option<osd::OsdState>,
    /// A log-out, restart or shut-down waiting for its countdown.
    confirm: Option<confirm::Confirm>,
    osd_gen: u64,
    /// The Identify numbers are showing until then.
    identify_until: Option<Instant>,
    osd_hide_tx: calloop::channel::Sender<u64>,
    /// Find my mouse: the Ctrl taps, and the spotlight being shown.
    finder_taps: finder::Taps,
    /// The app in the dock that was clicked last, and when.
    dock_clicked: Option<(String, Instant)>,
    finder: Option<finder::Spot>,
    /// The keyboard shortcuts card, while it is open: what it lists.
    cheat: Option<Vec<yggdrasil_conf::shortcuts::Shortcut>>,
    /// The Notification Center pane (when on): what can be clicked in its list, and where the list starts.
    pane_hits: Vec<(notify::Rect, notify::NAct)>,
    pane_top: f32,
    /// The notification centre (the Windows-style layout): what can be clicked, where its list is, its calendar card while it shows a
    /// month (the wheel turns it), and what it keeps between openings (the month shown or folded, Focus's minutes).
    centre_hits: Vec<centre::CHit>,
    centre_list: centre::Rect,
    centre_month: Option<centre::Rect>,
    /// The notifications' pop-ups; `toast_hide_tx` is how their timers report.
    toasts: notify::Toasts,
    /// A question's pop-up has only the time of any other now, and comes back after (`check_toasts`).
    toasts_pass: bool,
    /// The pop-ups lie over a full-screen window (`look_under_toasts`), and whether to look again: a window, a desktop or a screen
    /// changed, or a question came.
    toasts_covered: bool,
    toasts_stale: bool,
    /// A list of the kept notifications is open.
    list_shown: bool,
    /// The reply field of a pop-up (a notification that takes a typed reply) once it was clicked: what is typed, and whether
    /// typing goes there (the pop-up has the keyboard only then).
    reply: Option<notify::Reply>,
    /// What can be clicked in the tray pop-up, the row of it that the keys have reached, and the sender the tray threads report
    /// through.
    tray_hits: Vec<(trayui::Rect, trayui::RowAct)>,
    key_row: Option<trayui::RowAct>,
    /// The keyboard is on a pop-up, the dock, the taskbar or the bar (barkeys.rs).
    keys: Option<barkeys::At>,
    /// The list or card the keyboard went from (None: as far as is known, to another surface of the panel).
    popup_left: Option<WlSurface>,
    tray_tx: Option<calloop::channel::Sender<tray::TrayMsg>>,
    /// The menu entries of the tray icons a bar add-on stands in for, as its card's buttons, by the icon's key (an empty
    /// list: asked for and not read yet).
    tray_menus: HashMap<String, Vec<addons::Button>>,
    /// The tab chosen on each add-on's card that has tabs, by the add-on's id (the first one until one is chosen).
    addon_tabs: HashMap<String, usize>,
    /// The line whose rows are open on the open card: the add-on's id and the line's title.
    addon_opened: Option<(String, String)>,
    walls: wallpaper::Walls,
    /// Light or dark and the accent, as far as they go with the wallpaper.
    follow: follow::Follow,
    toast_hide_tx: calloop::channel::Sender<u32>,
    /// The pop-up the pointer was moved onto: it stays while the pointer does (one that came up under it does not).
    toast_held: Option<u32>,
    /// When Minos's generated icon file last changed (it follows the accent colour; looked at only without the folder watch).
    icon_stamp: Option<std::time::SystemTime>,
    /// The icon pack chosen in Settings, to notice a change.
    icon_pack: Option<String>,
    /// The pointer is on the notch's tab (kept even when the small card was put away).
    tab_hover: bool,
    stats_shared: Arc<std::sync::Mutex<stats::StatsSnap>>,
    /// What the bar add-ons last printed (their thread writes it), and the flag that asks them to run now.
    addons_shared: Arc<std::sync::Mutex<Vec<addons::View>>>,
    addons_now: Arc<addons::Now>,
    stats_wanted: Arc<AtomicBool>,
    /// Resting the pointer on the notch's tab opens Fylgja after a short delay: the count of the
    /// latest rest, whether the pointer is still on the tab, and its screen.
    tab_tx: calloop::channel::Sender<u64>,
    /// Pictures of windows for the dock's window list, by window uuid, and where finished ones arrive.
    thumbs: Counted<HashMap<String, Pixmap>>,
    thumb_tx: calloop::channel::Sender<(String, Pixmap)>,
    tab_gen: u64,
    tab_on: bool,
    /// The touch screen (when the seat has one) and the finger being followed: taps act as clicks.
    touch: Option<WlTouch>,
    touch_id: Option<i32>,
    /// The surface the finger in `touch_id` went down on (its `Surf::id`). When that surface goes while the finger is down (a tap
    /// outside a popover closes it), the compositor sends no `up` for it, and without this the next touch was ignored.
    touch_surf: Option<usize>,
    /// The finger on the open list of the kept notifications.
    list_touch: Option<ListTouch>,
    /// A finger on the start menu.
    start_touch: Option<StartTouch>,
    /// When and where a caret of that list was pressed: a second press there right after it is for the caret alone.
    whole_at: Option<(Instant, (f32, f32))>,
    /// Where the mouse is on one of the panel's surfaces (its `Surf::id`, and the place in it), as a finger does not move it: a
    /// finger's taps go through `pointer_pos` as the mouse's do.
    mouse_at: Option<(usize, f64, f64)>,
    /// A finger pulling Fylgja down from the notch: where it touched (the bar's logical y), how far down the card hangs
    /// (0 to 1) and whether the finger has moved (a tap opens it fully).
    fy_pull: Option<(f32, f32, bool)>,
    tab_output: u32,
    /// A question for the assistant being recorded, and when it began; its answer comes back on `voice_tx`.
    rec: Option<(std::process::Child, std::path::PathBuf)>,
    rec_since: Option<std::time::Instant>,
    /// The voice island's state while it is showing.
    viz: Option<voicewave::Viz>,
    /// Writes panel.conf and the dock's list, away from this thread.
    saver: saver::Saver,
    /// The power saver is in use.
    power_saver: bool,
    /// The assistant has been asked to speak (when); its loudness comes from the envelope file the speaking script writes.
    speech_since: Option<std::time::Instant>,
    /// Her voice saying an answer sentence by sentence while the rest is still being written.
    speaker: Option<fylgja::Speaker>,
    /// Answers closed with the talk key before they came: dropped when they arrive.
    drop_answers: u32,
    /// This answer was (or is being) said sentence by sentence: the whole of it is not said again when it is complete.
    streamed: bool,
    /// In a conversation: listen again at this moment (a breath after she has finished, so the end of her voice is not heard as the owner).
    listen_at: Option<std::time::Instant>,
    speech_env: Option<(Vec<u8>, i64)>,
    speech_env_mtime: Option<std::time::SystemTime>,
    /// The speaking script was seen running (so its end means she is done).
    speech_seen: bool,
    /// Conversation: a tap listens until you stop talking, and after her answer it listens again; a hold is one question.
    conv: bool,
    /// The current recording ends by itself when you stop talking (a tap), instead of when the key comes up (a hold).
    vad_mode: bool,
    vad: convo::Vad,
    /// When the last question was sent (a new one within convo::CONTINUE_SECS continues the conversation).
    conv_last: Option<std::time::Instant>,
    /// The conversation's id (her session continues across its turns), and how many turns in a row had nothing to hear.
    conv_id: Option<String>,
    conv_misses: u32,
    /// When the island's last step was (`viz_next`).
    last_tick: Instant,
    voice_tx: calloop::channel::Sender<Result<String, String>>,
    /// What the assistant understood of the question, sent as soon as it is known (before her answer).
    heard_tx: calloop::channel::Sender<String>,
    /// Each sentence of her answer as it is written.
    say_tx: calloop::channel::Sender<String>,
    /// The wallpaper slideshow's one timer and its place in the event loop (none while the slideshow is off), the settings it
    /// last ran with (on, minutes), and the picture it last put up.
    slide_timer: Option<(slideshow::Timer, calloop::RegistrationToken)>,
    slide_seen: Option<(bool, u32)>,
    slide_set: Option<String>,
    /// A change is due and waits for the folders to answer, until then at the latest.
    slide_waits: Option<i64>,
    /// The pictures on offer, folder by folder.
    offered: offered::Offered,
    /// When the app folders last changed: the apps are read again when this does (an install or removal; looked at only without
    /// the folder watch).
    apps_stamp: Vec<(std::path::PathBuf, Option<std::time::SystemTime>)>,
    /// The app and icon folders' watch (None, or stopped: past the inotify watch limit they are looked at every 4 s).
    appwatch: Option<appwatch::Watch<State>>,
    /// Fylgja sliding down (opening) or up (closing), and when it began.
    fy_anim: Option<(std::time::Instant, bool)>,
    /// Turns key presses into letters (set when the compositor sends its keymap).
    xkb: Option<xkb::State>,
    pointer_pos: (f32, f32),
    /// The output of the surface that was just clicked.
    click_output: Option<u32>,
    keyboard: Option<WlKeyboard>,
    /// The pointer (its cursor-shape device is `cursor`); given back when the seat loses it, made again when it returns.
    pointer: Option<WlPointer>,
    /// The scroll came from a wheel (counted in steps) rather than smoothly.
    axis_wheel: bool,
    axis_acc: f32,
}

// ------------------------------------------------------------------ small helpers

/// The signed-in user's full name (or login) for the start menu.
fn user_name() -> String {
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() {
            return std::env::var("USER").unwrap_or_default();
        }
        let gecos = std::ffi::CStr::from_ptr((*pw).pw_gecos).to_string_lossy().to_string();
        let first = gecos.split(',').next().unwrap_or("").trim().to_string();
        if first.is_empty() {
            std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().to_string()
        } else {
            first
        }
    }
}

/// The Identify card's size (logical pixels).
const IDENTIFY_SIZE: u32 = 180;

/// A dark card with the accent's edge and the display's number, large (Settings > Displays > Identify).
fn paint_identify(pix: &mut Pixmap, s: f32, n: u32, fonts: &paint::Fonts) {
    pix.fill(paint::color((0, 0, 0, 0)));
    let side = pix.width().min(pix.height()) as f32;
    paint::fill_rounded(pix, 0.0, 0.0, side, side, 28.0 * s, tones::at(tones::night().raised, 235));
    paint::stroke_rounded(pix, 2.0 * s, 2.0 * s, side - 4.0 * s, side - 4.0 * s, 26.0 * s, 4.0 * s, paint::night_accent(255));
    let label = n.to_string();
    let size = 120.0 * s;
    let w = paint::text_width(&fonts.bold, size, &label);
    paint::draw_text(pix, &fonts.bold, size, (side - w) / 2.0, side / 2.0, tones::WHITE, &label);
}

/// An inotify watch on the settings folder (~/.config/yggdrasil, made when missing): files written, replaced (written beside and
/// renamed) or removed there.
fn config_watch() -> std::io::Result<std::os::fd::OwnedFd> {
    let dir = yggdrasil_conf::dirs::config();
    std::fs::create_dir_all(&dir)?;
    watch_dir(&dir)
}

/// /dev/input (zones::input_dir): a mouse plugged in or out, or made readable to this user (udev sets its permissions just after
/// the node appears).
fn input_watch() -> std::io::Result<std::os::fd::OwnedFd> {
    use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
    let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    inotify::add_watch(&fd, zones::input_dir(), WatchFlags::CREATE | WatchFlags::DELETE | WatchFlags::ATTRIB | WatchFlags::ONLYDIR)?;
    Ok(fd)
}

fn watch_dir(dir: &std::path::Path) -> std::io::Result<std::os::fd::OwnedFd> {
    use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
    let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    inotify::add_watch(&fd, dir, WatchFlags::CLOSE_WRITE | WatchFlags::MOVED_TO | WatchFlags::MOVED_FROM | WatchFlags::DELETE)?;
    Ok(fd)
}

/// The names of the files an inotify watch saw change since it was last read, each once.
fn changed_files(fd: &impl AsFd) -> Vec<String> {
    let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 4096];
    let mut reader = rustix::fs::inotify::Reader::new(fd, &mut buf);
    let mut names: Vec<String> = vec![];
    // until the queue is empty (EAGAIN: the watch does not block)
    while let Ok(ev) = reader.next() {
        if let Some(n) = ev.file_name().map(|n| n.to_string_lossy().into_owned()) {
            if !n.is_empty() && !names.contains(&n) {
                names.push(n);
            }
        }
    }
    names
}

/// Whether the desktop style is dark (Settings > Appearance; one small file read, no program started).
fn system_dark() -> bool {
    yggdrasil_conf::appearance::load().dark
}

/// The most buffers one surface keeps. Two take turns as a rule (one on the screen, one being drawn); more are made only while the
/// compositor still holds the others.
const MAX_BUFS: usize = 4;

/// What a surface does with its buffers before drawing: the free ones of another size go (`drop`, places in rising order), then
/// it draws into one of the rest, a new one, or none for now.
#[derive(Debug, PartialEq)]
struct Pick {
    drop: Vec<usize>,
    then: Then,
}

#[derive(Debug, PartialEq)]
enum Then {
    /// The free one at this place (counted after `drop`).
    Reuse(usize),
    New,
    /// All MAX_BUFS are still with the compositor: draw when one comes back.
    Wait,
}

/// Chooses from a surface's buffers, each (width, height, still with the compositor), for a picture of `w` x `h`. A buffer the
/// compositor still holds is never let go here; it goes when it comes back and is not needed, or with its surface. Pure, for tests.
fn pick_buffer(bufs: &[(u32, u32, bool)], w: u32, h: u32) -> Pick {
    let stale = |&(bw, bh, busy): &(u32, u32, bool)| !busy && (bw, bh) != (w, h);
    let drop: Vec<usize> = (0..bufs.len()).filter(|&i| stale(&bufs[i])).collect();
    let kept: Vec<&(u32, u32, bool)> = bufs.iter().filter(|b| !stale(b)).collect();
    // what is kept and free is the right size
    let then = match kept.iter().position(|b| !b.2) {
        Some(i) => Then::Reuse(i),
        None if kept.len() >= MAX_BUFS => Then::Wait,
        None => Then::New,
    };
    Pick { drop, then }
}

fn new_buffer(shm: &WlShm, qh: &QueueHandle<State>, w: u32, h: u32) -> Option<Buffer> {
    let stride = w * 4;
    let size = (stride * h) as usize;
    let fd = rustix::fs::memfd_create(c"yggdrasil-panel", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
    rustix::fs::ftruncate(&fd, size as u64).ok()?;
    let file = std::fs::File::from(fd);
    let map = unsafe { MmapMut::map_mut(&file).ok()? };
    let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let busy = Arc::new(AtomicBool::new(false));
    let buffer = pool.create_buffer(0, w as i32, h as i32, stride as i32, wl_shm::Format::Argb8888, qh, busy.clone());
    pool.destroy();
    Some(Buffer { buffer, map, w, h, busy })
}

/// The login screen's copy of the main display brought up to this account's choice, at sign-in and when the choice changes
/// (yggdrasil_conf::display::share_command): the helper runs as root through pkexec, which never asks (polkit says yes to
/// whoever is signed in at this computer, no to anyone else). Nothing when the helper is not installed or the copy holds it.
fn hand_main_display_to_login_screen(choice: Option<&yggdrasil_conf::display::MainDisplay>) {
    use yggdrasil_conf::display as d;
    if !std::path::Path::new(d::SYSTEM_HELPER).is_file() {
        return;
    }
    let copy = d::load_system(std::path::Path::new(d::SYSTEM_PATH), 0);
    let Some(cmd) = d::share_command(choice, copy.as_ref()) else { return };
    // waited for on a thread of its own: never on the one that draws, and no process left behind
    std::thread::spawn(move || {
        let _ = std::process::Command::new(&cmd[0])
            .args(&cmd[1..])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

/// A dock app's menu (a right click, or a finger held on it): while it runs its windows (the list a pointer resting on it
/// shows, which a finger cannot rest to get), then open it (a new window while it runs), close it, its page in Settings, keep
/// it in the dock or remove it.
/// A dock app's menu (or a taskbar app's: `taskbar`, the Windows-style layout, pins to the taskbar in Windows' words).
fn dock_menu_items(running: bool, pinned: bool, taskbar: bool) -> Vec<tray::MenuItem> {
    let mk =
        |id: i32, label: &str| tray::MenuItem { id, label: label.into(), enabled: true, separator: false, checked: None, children: vec![] };
    let mut menu = vec![];
    if running {
        menu.push(mk(5, "Show windows"));
    }
    menu.push(mk(1, if running { "New window" } else { "Open" }));
    if running {
        menu.push(mk(2, "Close"));
    }
    menu.push(tray::MenuItem { id: 0, label: String::new(), enabled: false, separator: true, checked: None, children: vec![] });
    menu.push(mk(4, "App settings"));
    menu.push(mk(
        3,
        match (pinned, taskbar) {
            (true, false) => "Remove from dock",
            (false, false) => "Keep in dock",
            (true, true) => "Unpin from taskbar",
            (false, true) => "Pin to taskbar",
        },
    ));
    menu
}

/// The menu of a guest of Limbo's: its windows belong to no app of this computer, so there is none to open, to set or to keep.
fn guest_menu_items() -> Vec<tray::MenuItem> {
    dock_menu_items(true, false, false).into_iter().filter(|i| [2, 5].contains(&i.id) && !i.separator).collect()
}

/// The trash's menu in the dock: open it and, while it holds something, empty it (hidden while it is empty). `label` is the
/// layout's words for emptying it.
fn trash_menu_items(full: bool, label: &str) -> Vec<tray::MenuItem> {
    let mk =
        |id: i32, label: &str| tray::MenuItem { id, label: label.into(), enabled: true, separator: false, checked: None, children: vec![] };
    let mut menu = vec![mk(1, "Open")];
    if full {
        menu.push(mk(6, label));
    }
    menu
}

/// What the trash's "Empty" runs: Minos in its pop-up-only mode, the ask to delete everything for good and no file window.
const EMPTY_TRASH_COMMAND: [&str; 5] = ["setsid", "-f", "minos", "trash:", "--empty-trash"];

/// What a click on "Drive connected" runs: Minos opens the drive as on a click in its window, and says or asks what it has to.
fn open_disk_command(dev: &str) -> [&str; 5] {
    ["setsid", "-f", "minos", "--open-disk", dev]
}

/// What "App settings" runs: Settings on the app's own page (Settings > Apps; an id it does not know shows the list).
fn app_settings_command(app_id: &str) -> Vec<String> {
    ["setsid", "-f", "yggdrasil-settings"].iter().map(|s| s.to_string()).chain([format!("apps:{app_id}")]).collect()
}

fn run(cmd: &[&str]) {
    let Some((p, a)) = cmd.split_first() else { return };
    started::start(
        std::process::Command::new(p)
            .args(a)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    );
}

fn open_task_manager() {
    run(&["setsid", "-f", taskbar::TASK_MANAGER]);
}

impl State {
    /// The scale of a surface's buffer: the fractional one the compositor prefers, else its screen's whole-number scale.
    fn buffer_scale_of(&self, s: &Surf) -> f32 {
        if s.fscale > 0.0 {
            return s.fscale;
        }
        self.outputs.get(&s.output).map(|o| o.scale).unwrap_or(1).max(1) as f32
    }

    /// How dark and how bright it is under the bar, the dock or the taskbar; nothing else that is drawn lets the wallpaper through.
    fn under(&self, surf: &Surf) -> under::Under {
        let c = &self.model.conf;
        let (edge, over_windows) = match surf.kind {
            Kind::Bar { .. } => (TaskbarEdge::Top, false),
            Kind::Dock => (c.dock_pos.edge(), c.dock_autohide),
            Kind::Taskbar => (c.taskbar_edge, c.taskbar_autohide),
            _ => return under::Under::NOTHING,
        };
        if over_windows {
            return under::Under::ANYTHING;
        }
        let thick = if edge.vertical() { surf.w } else { surf.h } as f32 * self.buffer_scale_of(surf);
        let wall = self.surfs.iter().find(|s| s.kind == Kind::Wallpaper && s.output == surf.output);
        wall.and_then(|s| s.stamp.as_ref()).map_or(under::Under::NOTHING, |s| s.edges.under(edge, thick.ceil() as u32))
    }

    /// How much bigger a surface's content is drawn for Settings > Accessibility's text size (`paint::zoom`): the bar, the
    /// pop-ups, the menus and cards, the volume pill, the log-out card and the voice island (it grows out of the bar's notch).
    /// Their sizes, the pointer and what they draw are then in units of that many logical pixels. The dock keeps its own icon
    /// size (Settings > Dock), and the wallpaper, the zones sheet, the snap assist (laid out on the compositor's windows), the
    /// spotlight and a display's number are not text.
    fn zoom_of(&self, s: &Surf) -> f32 {
        let zoomed = match s.kind {
            Kind::Bar { .. } | Kind::Taskbar | Kind::Toast | Kind::Osd | Kind::Confirm | Kind::Cheat | Kind::Voice | Kind::DockName => true,
            Kind::Popup => !matches!(self.popup, Some(Popup { kind: PopupKind::Zones(_) | PopupKind::Assist(_), .. })),
            Kind::Dock | Kind::TaskbarDrop | Kind::AutohideEdge | Kind::Wallpaper | Kind::Finder | Kind::Identify(_) => false,
        };
        if zoomed {
            paint::zoom(&self.model.conf)
        } else {
            1.0
        }
    }

    /// The scale to draw a surface at: its buffer's, times its zoom.
    fn scale_of(&self, s: &Surf) -> f32 {
        self.buffer_scale_of(s) * self.zoom_of(s)
    }

    /// A size in the zoomed surfaces' own units (`zoom_of`) in logical pixels, for the compositor.
    fn zoomed(&self, w: u32, h: u32) -> (u32, u32) {
        let z = paint::zoom(&self.model.conf);
        ((w as f32 * z).round() as u32, (h as f32 * z).round() as u32)
    }

    /// The text size changed (Settings > Accessibility): the bar, the pop-ups, the volume pill, the log-out card and the voice
    /// island ask for their new sizes (the bar reserves its new height), and an open menu or card closes (it was laid out for
    /// the old one).
    fn rezoom(&mut self) {
        if self.popup.is_some() {
            self.close_popup();
        }
        let bar = shell::bar_h(&self.model.conf);
        for i in 0..self.surfs.len() {
            let want = match self.surfs[i].kind {
                Kind::Bar { .. } => (0, bar),
                Kind::Taskbar => taskbar::surface_size(&self.model.conf),
                Kind::Toast => self.zoomed(notify::TOAST_W, notify::surface_h()),
                Kind::Osd => self.zoomed(osd::WIDTH, osd::HEIGHT),
                Kind::Confirm => self.zoomed(confirm::WIDTH, confirm::HEIGHT),
                Kind::Voice => (0, self.zoomed(voicewave::WIDTH, voicewave::HEIGHT).1),
                _ => continue,
            };
            let s = &mut self.surfs[i];
            if s.want == want {
                continue;
            }
            s.want = want;
            if want.0 > 0 {
                s.w = want.0;
            }
            if want.1 > 0 {
                s.h = want.1;
            }
            if let Some(layer) = &s.layer {
                layer.set_size(want.0, want.1);
                match s.kind {
                    Kind::Bar { .. } => layer.set_exclusive_zone(want.1 as i32),
                    Kind::Taskbar => layer.set_exclusive_zone(if self.model.conf.taskbar_autohide { 0 } else { want.0.max(want.1) as i32 }),
                    _ => {}
                }
            }
            s.wl.commit();
        }
        self.dirty = true;
    }

    /// A place on the surface under the pointer (logical pixels, as Wayland gives it) in that surface's own units (`zoom_of`).
    fn own_units(&self, x: f64, y: f64) -> (f32, f32) {
        let z = self.pointer_surface.and_then(|i| self.surfs.get(i)).map(|s| self.zoom_of(s)).unwrap_or(1.0);
        (x as f32 / z, y as f32 / z)
    }

    /// Ask for the fractional scale and a viewport on a surface, once; without them the whole-number scale is used.
    fn scale_surface(&mut self, i: usize) {
        let (Some(mgr), Some(vp)) = (self.frac_mgr.clone(), self.viewporter.clone()) else { return };
        let s = &mut self.surfs[i];
        if s.frac.is_none() {
            let f = mgr.get_fractional_scale(&s.wl, &self.qh, s.id);
            let v = vp.get_viewport(&s.wl, &self.qh, ());
            s.frac = Some((f, v));
        }
    }

    /// An output's place in the global space (x, y, width, height in logical pixels), once the compositor has said it (xdg-output).
    fn area_of(&self, output: u32) -> Option<(i32, i32, u32, u32)> {
        self.outputs.get(&output)?.logical.filter(|(_, _, w, h)| *w > 0 && *h > 0)
    }

    /// The main display: the monitor chosen in Settings > Displays when it is connected, else the screen at the top left of the
    /// space (left first, then up). Notifications, the on-screen volume and the menus opened by a key go there too.
    fn main_output(&self) -> Option<u32> {
        let ready: Vec<(u32, &Out, (i32, i32))> = self
            .outputs
            .iter()
            .filter(|(_, o)| o.ready && !o.name.is_empty())
            .map(|(k, o)| (*k, o, self.area_of(*k).map(|(x, y, _, _)| (x, y)).unwrap_or((i32::MAX, i32::MAX))))
            .collect();
        let seen: Vec<yggdrasil_conf::display::Seen> = ready
            .iter()
            .map(|(_, o, (x, y))| yggdrasil_conf::display::Seen { connector: &o.name, make: &o.make, model: &o.model, x: *x, y: *y })
            .collect();
        yggdrasil_conf::display::pick(self.main_choice.as_ref(), &seen).map(|i| ready[i].0)
    }

    /// Which output the dock goes on: the main display unless it is a tiling one.
    fn dock_output(&self) -> Option<u32> {
        let ready = || self.outputs.iter().filter(|(_, o)| o.ready && !o.name.is_empty());
        let is_tiling = |o: &Out| self.tiling.contains(&o.name);
        let main = self.main_output();
        ready()
            .find(|(k, o)| Some(**k) == main && !is_tiling(o))
            .or_else(|| ready().find(|(_, o)| !is_tiling(o)))
            .or_else(|| ready().next())
            .map(|(k, _)| *k)
    }

    /// Looks for the screens whose focused window is full screen (a game, a video), in Yggdrasil's own session. The bar and the dock
    /// are taken away there while it is: any surface above a full-screen window, even one it hides, can make a compositor draw every
    /// frame itself instead of handing the game's frames straight to the monitor (more input delay). What only the compositor knows
    /// is asked, and until it has answered everything stays as it is.
    fn look_for_covered(&mut self) {
        if !yggdrasil_conf::own_session() {
            return self.cover(vec![]);
        }
        let full: Vec<&Win> = self.model.wins.iter().filter(|w| w.fills_the_screen()).collect();
        let mut keys: Vec<u32> = full
            .iter()
            .flat_map(|w| w.outputs.iter())
            .filter_map(|wl| self.outputs.iter().find(|(_, o)| o.wl == *wl).map(|(k, _)| *k))
            .collect();
        // the compositor's window list does not say which screen a window is on (no output_enter): the focused window is on the
        // focused screen
        let mut focused = full.iter().any(|w| w.outputs.is_empty());
        if let Some(only) = self.only_output().filter(|_| focused) {
            keys.push(only);
            focused = false;
        }
        // no window has the focus: a menu or list of the panel's own has it, or just gave it back. What was covered still is while
        // the window in front there is full screen
        let mut places = vec![];
        if !self.model.wins.iter().any(Win::active) {
            let middle = |k: &u32| self.area_of(*k).map(|(x, y, w, h)| (*k, (x + w as i32 / 2, y + h as i32 / 2)));
            places = self.covered.iter().filter_map(middle).collect();
        }
        if !focused && places.is_empty() {
            self.cover_asked.late();
            return self.cover(keys);
        }
        if !self.cover_asked.go() {
            return;
        }
        let question = move || {
            let full: Vec<_> = places.into_iter().map(|(k, at)| (k, wm::full_screen_at(at))).collect();
            (focused.then(wm::focused_monitor), full)
        };
        self.asks.ask(question, move |st, (name, full)| {
            if st.cover_asked.back() {
                return st.check_covered();
            }
            // (where there was no answer, it stays as it was)
            match name {
                Some(Some(name)) => keys.extend(st.outputs.iter().filter(|(_, o)| o.name == name).map(|(k, _)| *k)),
                Some(None) => keys.extend(&st.covered),
                None => {}
            }
            keys.extend(full.iter().filter(|(_, full)| full.unwrap_or(true)).map(|(k, _)| *k));
            st.cover(keys);
        });
    }

    /// These screens are covered. An open list of the kept notifications stays until it is closed, which looks here again: over a
    /// full-screen window it is where a question is answered (to make the bar and the dock come or go everything is made anew).
    fn cover(&mut self, mut now: Vec<u32>) {
        now.sort_unstable();
        now.dedup();
        if now == self.covered || self.list_open() && self.built {
            return;
        }
        let names: Vec<&str> = now.iter().filter_map(|k| self.outputs.get(k)).map(|o| o.name.as_str()).collect();
        eprintln!("yggdrasil-panel: full-screen window focused on {names:?}: the bar and the dock step aside there");
        self.covered = now;
        self.built = false;
    }

    /// Every tenth of a second while the dock's screen has a full-screen window in front: the pointer pushed against the
    /// dock's edge brings the dock back over the window; once the pointer has been off it for 0.4 s it goes again. The
    /// pointer is read from the compositor's control socket (no program started), and only while a window is full screen.
    ///
    /// The Windows-style layout's auto-hidden taskbar comes out the same way, and stays while the pointer is within its reach or a
    /// menu or card it opened is open; it is brought out by the pointer arriving on a strip along its edge (`add_autohide_edge`),
    /// so the pointer is looked at only while it is out. Over a full-screen window it stays away, as Windows' does. The
    /// macOS-style layout's auto-hidden dock (`dock_autohide`) comes and goes the same way, and stays while a menu or list it
    /// opened is open.
    fn check_dock_peek(&mut self) {
        let Some(out) = self.dock_output() else { return };
        if self.peeks(out).is_none() {
            if self.dock_peek.take().is_some() {
                self.glide = None;
                self.built = false;
            }
        } else if self.pointer_asked.go() {
            self.asks.ask(zones::cursor, |st, cursor| {
                st.pointer_asked.back();
                if let (Some(cursor), Some(out)) = (cursor, st.dock_output()) {
                    st.peek_at(out, cursor);
                }
            });
        }
    }

    /// The edge the dock or taskbar of this screen comes out from while it hides, and how near to it the pointer keeps it out.
    fn peeks(&self, out: u32) -> Option<(TaskbarEdge, f32)> {
        let c = &self.model.conf;
        let (active, edge, reach) = if self.windows_layout() {
            (c.taskbar_autohide && !self.covered.contains(&out), c.taskbar_edge, taskbar::thickness(c) as f32 + 24.0)
        } else {
            (
                self.covered.contains(&out) || c.dock_autohide,
                c.dock_pos.edge(),
                dock::thickness(c.dock_icon) as f32 + dock::rise(c.dock_icon, shell::dock_grow(c)) + c.dock_gap as f32 + 24.0,
            )
        };
        active.then_some((edge, reach))
    }

    /// The pointer is there (`check_dock_peek`).
    fn peek_at(&mut self, out: u32, cursor: (f64, f64)) {
        let (Some((edge, reach)), Some((x, y, w, h))) = (self.peeks(out), self.area_of(out)) else { return };
        let peeking = self.dock_peek.is_some();
        let want = shell::dock_peeks(edge, (x as f32, y as f32, w as f32, h as f32), reach, (cursor.0 as f32, cursor.1 as f32), peeking)
            || (peeking && self.keys.is_some())
            || (self.windows_layout() && (self.popup.is_some() || self.bar_move.is_some()))
            || (!self.windows_layout() && peeking && (self.popup.is_some() || self.dock_press.is_some()));
        match (peeking, want) {
            // (not while a list is open, which would go: `check_covered`)
            (false, true) if !self.list_open() => {
                self.peek(Some((out, None)));
            }
            (true, true) => {
                self.dock_peek = Some((out, None));
                // it was on its way back
                if self.glide.is_some_and(|g| !g.out) {
                    self.turn(true);
                }
            }
            (true, false) if self.glide.is_some_and(|g| !g.out) => {}
            (true, false) => {
                let since = self.dock_peek.and_then(|(_, t)| t).unwrap_or_else(Instant::now);
                if since.elapsed() < Duration::from_millis(400) {
                    self.dock_peek = Some((out, Some(since)));
                } else if self.model.conf.still() || self.hider().is_none() {
                    self.peek(None);
                } else {
                    // it goes once it is behind the edge (`run_deadlines`)
                    self.turn(false);
                }
            }
            (false, _) => {}
        }
    }

    /// The auto-hidden taskbar or dock comes out (`to`: `dock_peek`) or goes: the surfaces are made anew, but for the pop-ups.
    fn peek(&mut self, to: Option<(u32, Option<Instant>)>) {
        self.slides_out(to);
        self.only_peek = std::mem::take(&mut self.built);
    }

    /// `dock_peek` is `to` for the surfaces made next: what comes out slides out.
    fn slides_out(&mut self, to: Option<(u32, Option<Instant>)>) {
        let comes = to.is_some() && self.dock_peek.is_none() && !self.model.conf.still();
        self.dock_peek = to;
        self.glide = comes.then(glide::Glide::out);
    }

    /// The surface of the dock or taskbar that comes and goes.
    fn hider(&self) -> Option<usize> {
        self.surfs.iter().position(|s| matches!(s.kind, Kind::Dock | Kind::Taskbar))
    }

    /// The dock or taskbar that is out, or on its way, slides back behind its edge, or out again.
    fn turn(&mut self, out: bool) {
        let now = Instant::now();
        self.glide = Some(glide::Glide::turned(self.glide, out, now));
        if let Some(i) = self.hider() {
            self.surfs[i].drawn.wants(now);
        }
    }

    /// Its distance from the edge at this moment, for something `thick` that stands `gap` away from it when it is out.
    fn edge_distance(&self, thick: i32, gap: i32) -> i32 {
        self.glide.map_or(gap, |g| glide::margin(thick, gap, g.share(self.now.at)))
    }

    /// With its next commit, surface `i` is where it is to be on its way out or back.
    fn glides(&mut self, i: usize) {
        let kind = self.surfs[i].kind;
        if !matches!(kind, Kind::Dock | Kind::Taskbar) {
            return;
        }
        let at = self.now.at;
        let Some(g) = self.glide.as_mut() else { return };
        g.begin(at);
        self.place_hider(i);
    }

    /// Tells surface `i`, the dock or the taskbar, its distance from the edge as it is now.
    fn place_hider(&self, i: usize) {
        let s = &self.surfs[i];
        let Some(layer) = &s.layer else { return };
        let m = if s.kind == Kind::Dock { self.dock_margin() } else { self.taskbar_margin() };
        layer.set_margin(m.0, m.1, m.2, m.3);
    }

    /// (Top, right, bottom, left, as the protocol has them.)
    fn dock_margin(&self) -> (i32, i32, i32, i32) {
        let c = &self.model.conf;
        Self::edge_margin(c.dock_pos.edge(), self.edge_distance(dock::thickness(c.dock_icon) as i32, c.dock_gap as i32))
    }

    fn taskbar_margin(&self) -> (i32, i32, i32, i32) {
        let c = &self.model.conf;
        Self::edge_margin(c.taskbar_edge, self.edge_distance(taskbar::thickness(c) as i32, 0))
    }

    fn edge_margin(edge: TaskbarEdge, m: i32) -> (i32, i32, i32, i32) {
        match edge {
            TaskbarEdge::Top => (m, 0, 0, 0),
            TaskbarEdge::Right => (0, m, 0, 0),
            TaskbarEdge::Bottom => (0, 0, m, 0),
            TaskbarEdge::Left => (0, 0, 0, m),
        }
    }

    /// The slide's end: in its place, or gone.
    fn end_glide(&mut self) {
        // a card or the keyboard came to it at the last moment: it stays
        if self.glide.is_some_and(|g| !g.out) && (self.popup.is_some() || self.keys.is_some()) {
            self.turn(true);
            return;
        }
        let Some(g) = self.glide.take() else { return };
        if !g.out {
            self.peek(None);
        } else if let Some(i) = self.hider() {
            self.place_hider(i);
            self.surfs[i].wl.commit();
        }
    }

    /// A full-screen window (a game, a video) has the focus, on whichever screen it is: its sound is heard, and a pop-up seen,
    /// beside it too (YGG-320).
    fn full_screen(&self) -> bool {
        self.model.wins.iter().any(Win::fills_the_screen)
    }

    /// No pop-ups but those that must be seen: Do not disturb is on, or a full-screen window has the focus.
    fn quiet(&self) -> bool {
        self.model.conf.notify_dnd || self.full_screen()
    }

    /// Whether `n` pops up now (yggdrasil_conf::notifyrules).
    fn pops_up(&self, rules: &NotifyRules, n: &notify::Notif) -> bool {
        let minute = yggdrasil_conf::notifyrules::minute_now();
        // (a reminder waits for its answer, but not through Do not disturb: it stays in the list with its buttons)
        let now = updated::cannot_wait(n) && !reminders::is_one(n);
        rules.pops_up(&n.group_key(), n.urgency, now, self.quiet(), minute)
    }

    /// It got quiet, or an app was muted: the pop-ups go, and the questions that wait for a place, but those that would come now all
    /// the same.
    fn hush_toasts(&mut self) {
        let rules = std::cell::LazyCell::new(NotifyRules::load);
        let mut toasts = std::mem::take(&mut self.toasts);
        let went = toasts.keep(|id| self.model.notifs.get(id).is_some_and(|n| self.pops_up(&rules, n)));
        self.toasts = toasts;
        if went {
            self.toasts_changed();
        }
    }

    /// The middle of the pop-ups' corner, when a full-screen window may lie under them: a question waits and a window is full screen.
    fn toasts_middle(&self) -> Option<(i32, i32)> {
        if !self.model.notifs.waits() || !self.model.wins.iter().any(Win::full_screen) {
            return None;
        }
        let (x, y, w, h) = self.dock_output().and_then(|o| self.area_of(o))?;
        let (cw, ch) = self.zoomed(notify::TOAST_W, notify::CORNER_H as u32);
        Some((x + w as i32 - TOAST_MARGIN - cw as i32 / 2, y + h as i32 - TOAST_MARGIN - ch as i32 / 2))
    }

    /// Looks whether the pop-ups lie over a full-screen window: the one in front in their corner is full screen. Their own screen
    /// counts, whichever has the keyboard. The panel's list does not say where a window is, so the compositor is asked.
    fn look_under_toasts(&mut self) {
        let Some(middle) = self.toasts_middle() else {
            self.corner_asked.late();
            self.toasts_covered = false;
            return;
        };
        if self.corner_asked.go() {
            self.asks.ask(
                move || wm::full_screen_at(middle),
                |st, full| {
                    st.toasts_stale |= st.corner_asked.back();
                    if !st.toasts_stale {
                        st.toasts_covered = full.unwrap_or_else(|| st.full_screen());
                    }
                },
            );
        }
    }

    /// Whether something of the panel's own is open in the pop-ups' corner (`corner_taken`).
    fn corner_taken(&self) -> Option<bool> {
        let Some(out) = self.dock_output() else { return Some(false) };
        let (cw, ch) = self.zoomed(notify::TOAST_W, notify::CORNER_H as u32);
        let (cw, ch, edge) = (cw as f32, ch as f32, TOAST_MARGIN as f32);
        // the zones' sheet hangs from the top, and lights a zone only while a window is over it
        let zones = matches!(self.popup, Some(Popup { kind: PopupKind::Zones(_) }));
        let open = self.surfs.iter().filter(|s| s.output == out && !(zones && s.kind == Kind::Popup));
        corner_taken(open.map(|s| (s.kind, !s.bufs.is_empty(), &s.hides[..])), (-edge - cw, -edge - ch, cw, ch))
    }

    /// A part of the pop-ups' surface or of an open menu or card, in logical pixels from the corner of the screen's free room that
    /// the pop-ups are in.
    fn place_from_corner(&self, s: &Surf, (x, y, w, h): notify::Rect) -> notify::Rect {
        // the pop-ups' parts are in the picture's pixels, those of a menu or card in its own units
        let (k, edge) = if s.kind == Kind::Toast { (1.0 / self.buffer_scale_of(s), TOAST_MARGIN as f32) } else { (self.zoom_of(s), 0.0) };
        (x * k - s.w as f32 - edge, y * k - s.h as f32 - edge, w * k, h * k)
    }

    /// The room that the bar, the dock and the taskbar reserve on this screen as they are now.
    fn reserved(&self, output: u32) -> Reserved {
        let mut r = Reserved::default();
        for s in self.surfs.iter().filter(|s| s.output == output) {
            match s.kind {
                Kind::Bar { .. } => r.top += s.h,
                Kind::Dock if self.dock_peek.is_none() && !self.model.conf.dock_autohide => {
                    let gap = s.gap.max(0) as u32;
                    match self.model.conf.dock_pos {
                        DockPos::Bottom => r.bottom += s.h + gap,
                        DockPos::Left => r.left += s.w + gap,
                        DockPos::Right => r.right += s.w + gap,
                    }
                }
                Kind::Taskbar => {
                    let zone = self.taskbar_zone() as u32;
                    match self.model.conf.taskbar_edge {
                        TaskbarEdge::Bottom => r.bottom += zone,
                        TaskbarEdge::Top => r.top += zone,
                        TaskbarEdge::Left => r.left += zone,
                        TaskbarEdge::Right => r.right += zone,
                    }
                }
                _ => {}
            }
        }
        r
    }

    /// What surface `s`, drawn as it is now, hides of the pop-ups and lists under it, from the corner that `place_from_corner`
    /// counts from. Nothing for the bar, the dock, the taskbar and the wallpaper, which are under those.
    fn hides(&self, s: &Surf) -> Vec<notify::Rect> {
        let card = |h: &Hit| matches!(h.action, Action::ToastOpen(_) | Action::ToastCard(_)).then(|| self.place_from_corner(s, h.rect));
        match s.kind {
            Kind::Toast => return s.hits.iter().filter_map(card).collect(),
            Kind::Popup if !matches!(self.popup, Some(Popup { kind: PopupKind::Zones(_) })) => {
                return vec![self.place_from_corner(s, self.popup_card)];
            }
            _ => {}
        }
        let Some((_, _, sw, sh)) = self.area_of(s.output) else { return vec![] };
        let size = match s.kind {
            // it spans the screen, its pill does not
            Kind::Voice => (self.zoomed(voicewave::WIDTH, 0).0, s.h),
            _ => (s.w, s.h),
        };
        let edge = self.bar_move.and_then(|(_, to)| to);
        card_from_corner(s.kind, size, (sw, sh), self.reserved(s.output), self.osd_margin(), edge).into_iter().collect()
    }

    /// Surface `i` no longer hides these places: a question there, on a surface made before it, counts as shown from now on.
    fn uncover(&mut self, i: usize, places: &[notify::Rect]) {
        let (output, now) = (self.surfs[i].output, Instant::now());
        for j in (0..i).filter(|j| self.surfs[*j].output == output).collect::<Vec<_>>() {
            let mut seen = std::mem::take(&mut self.surfs[j].seen);
            seen.uncovered(|r| hidden(self.place_from_corner(&self.surfs[j], r), places), now);
            self.surfs[j].seen = seen;
        }
    }

    /// Where a question's pop-up has only the time of any other, and comes back after (YGG-516): over a full-screen window, where
    /// it would be in the way of a game for minutes, and while something of the panel's own is open in its corner. When that
    /// changed, the questions on screen go if they had their ordinary time, or the ones that had it come back.
    fn check_toasts(&mut self) {
        if std::mem::take(&mut self.toasts_stale) {
            self.look_under_toasts();
        }
        let Some(taken) = self.corner_taken() else { return };
        let pass = taken || self.toasts_covered;
        if pass != self.toasts_pass {
            self.toasts_pass = pass;
            if pass {
                self.toasts.up().into_iter().for_each(|id| self.time_toast(id));
            }
            self.toasts_changed();
        }
    }

    fn check_covered(&mut self) {
        if self.quiet() {
            self.hush_toasts();
        }
        self.look_for_covered();
    }

    /// The Windows-style layout (Settings > Appearance > Layout): the taskbar instead of the bar and the dock.
    fn windows_layout(&self) -> bool {
        self.model.conf.layout == DesktopLayout::Windows
    }

    /// Whether there is a screen to make surfaces for; at the start, whether all of them are known.
    fn screens_known(&self) -> bool {
        self.outputs.values().any(|o| o.ready && !o.name.is_empty()) && (!self.surfs.is_empty() || self.outputs.values().all(|o| o.ready))
    }

    /// Make the surfaces match the screens and the layout: a bar on each and the dock on one, or (the Windows-style layout) the
    /// taskbar on the main display and no bar.
    fn build_surfaces(&mut self) {
        if !self.screens_known() {
            return;
        }
        let ready: Vec<(u32, String)> =
            self.outputs.iter().filter(|(_, o)| o.ready && !o.name.is_empty()).map(|(k, o)| (*k, o.name.clone())).collect();
        // the pop-ups stay as they are, where they are, when only the taskbar comes or goes beside them (a dock that comes over a
        // full-screen window can lie over them)
        let stay = std::mem::take(&mut self.only_peek) && self.covered.is_empty();
        if !stay {
            // typing into a pop-up ends with its surface (or the new pop-up would wait for it for good); the text stays in the field
            self.reply_leave();
        }
        for i in (0..self.surfs.len()).rev() {
            if !stay || self.surfs[i].kind != Kind::Toast {
                self.take_surf(i).destroy();
            }
        }
        self.hold_toast(self.toast_held.filter(|_| self.pointer_surface.is_some()));
        self.popup = None;
        self.model.notifs.closed();
        self.bar_move = None;
        let dock_out = self.dock_output();
        let mut sorted = ready;
        sorted.sort_by(|a, b| a.1.cmp(&b.1));
        let own_wall = (self.model.conf.own_wallpaper || yggdrasil_conf::own_session()) && yggdrasil_conf::wallpaper().is_some();
        if own_wall {
            self.walls.try_again();
        } else {
            self.walls.forget();
        }
        for (key, name) in sorted {
            let slim = self.tiling.contains(&name);
            if own_wall {
                self.add_wallpaper(key);
            }
            if self.covered.contains(&key) {
                // the dock peeking over the full-screen window: on top of it, and reserving no room
                if !self.windows_layout() && Some(key) == dock_out && self.dock_peek.is_some_and(|(k, _)| k == key) {
                    self.add_layer_dock(key);
                }
                continue;
            }
            if self.windows_layout() {
                if Some(key) == dock_out {
                    // auto-hide: away until the pointer reaches the edge (a strip there notices it), then out until it leaves
                    if !self.model.conf.taskbar_autohide || self.dock_peek.is_some_and(|(k, _)| k == key) {
                        self.add_taskbar(key);
                    } else {
                        self.add_autohide_edge(key);
                    }
                }
                continue;
            }
            self.add_surface(key, Kind::Bar { slim });
            if Some(key) == dock_out {
                if self.model.conf.dock_autohide && !self.dock_peek.is_some_and(|(k, _)| k == key) {
                    // auto-hide: away until the pointer reaches the edge (a strip there notices it), then out until it leaves
                    self.add_autohide_edge(key);
                } else {
                    // a layer-shell surface on the edge that reserves its own room
                    self.add_layer_dock(key);
                }
            }
        }
        if self.viz.is_some() {
            // (it went with the others while the assistant listens or speaks)
            self.ensure_voice_surface();
        }
        if self.confirm.is_some() {
            self.add_confirm_surface();
        }
        // the pop-ups still up went with the other surfaces (a question asked over a game is there when I leave the game, YGG-320),
        // and one can have come before the first screen was known, at sign-in
        self.sync_toasts();
        self.built = true;
    }

    /// The wallpaper: a layer-shell surface on the background layer that fills the screen, drawn from the picture in
    /// ~/.config/yggdrasil/wallpaper. It takes no input and reserves no room.
    fn add_wallpaper(&mut self, output: u32) {
        let id = self.next_surf;
        self.next_surf += 1;
        let Some(out) = self.outputs.get(&output) else { return };
        let wl = self.compositor.create_surface(&self.qh, ());
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Background, "yggdrasil-wallpaper".into(), &self.qh, id);
        layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let region = self.compositor.create_region(&self.qh, ());
        wl.set_input_region(Some(&region));
        region.destroy();
        self.surfs.push(Surf {
            id,
            kind: Kind::Wallpaper,
            output,
            wl,
            layer: Some(layer),
            w: 0,
            h: 0,
            want: (0, 0),
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
        // the scale is asked for first, and so known with the size: the picture is made once
        let i = self.surfs.len() - 1;
        self.scale_surface(i);
        self.surfs[i].wl.commit();
    }

    fn add_surface(&mut self, output: u32, kind: Kind) {
        let id = self.next_surf;
        self.next_surf += 1;
        let Some(out) = self.outputs.get(&output) else { return };
        let wl = self.compositor.create_surface(&self.qh, ());
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Top, "yggdrasil-panel".into(), &self.qh, id);
        let size = (0, shell::bar_h(&self.model.conf));
        layer.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
        layer.set_size(size.0, size.1);
        layer.set_exclusive_zone(size.1 as i32);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind,
            output,
            wl,
            layer: Some(layer),
            w: size.0,
            h: size.1,
            want: size,
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
    }

    /// The taskbar: a layer-shell surface along its edge, as long as the edge, that reserves its thickness (maximized windows
    /// stop at it).
    fn add_taskbar(&mut self, output: u32) {
        let id = self.next_surf;
        self.next_surf += 1;
        let Some(out) = self.outputs.get(&output) else { return };
        let wl = self.compositor.create_surface(&self.qh, ());
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Top, "yggdrasil-taskbar".into(), &self.qh, id);
        let edge = self.model.conf.taskbar_edge;
        let want = taskbar::surface_size(&self.model.conf);
        layer.set_anchor(Self::edge_anchor(edge));
        layer.set_size(want.0, want.1);
        layer.set_exclusive_zone(self.taskbar_zone());
        let m = self.taskbar_margin();
        layer.set_margin(m.0, m.1, m.2, m.3);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind: Kind::Taskbar,
            output,
            wl,
            layer: Some(layer),
            w: want.0,
            h: want.1,
            want,
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
    }

    /// The room the taskbar reserves: its thickness, none while auto-hidden (it comes out over the windows).
    fn taskbar_zone(&self) -> i32 {
        if self.model.conf.taskbar_autohide {
            0
        } else {
            taskbar::thickness(&self.model.conf) as i32
        }
    }

    /// The auto-hidden taskbar's or dock's edge: a strip a pixel thick along it that takes the pointer arriving there and brings
    /// it out (State's pointer enter). It draws nothing and reserves nothing.
    fn add_autohide_edge(&mut self, output: u32) {
        let id = self.next_surf;
        self.next_surf += 1;
        let Some(out) = self.outputs.get(&output) else { return };
        let wl = self.compositor.create_surface(&self.qh, ());
        let (edge, namespace) = if self.windows_layout() {
            (self.model.conf.taskbar_edge, "yggdrasil-taskbar-edge")
        } else {
            (self.model.conf.dock_pos.edge(), "yggdrasil-dock-edge")
        };
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Top, namespace.into(), &self.qh, id);
        let want = if edge.vertical() { (1, 0) } else { (0, 1) };
        layer.set_anchor(Self::edge_anchor(edge));
        layer.set_size(want.0, want.1);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind: Kind::AutohideEdge,
            output,
            wl,
            layer: Some(layer),
            w: want.0,
            h: want.1,
            want,
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
    }

    /// A surface along a whole screen edge: anchored to it and to both its ends.
    fn edge_anchor(edge: TaskbarEdge) -> Anchor {
        match edge {
            TaskbarEdge::Bottom => Anchor::Bottom | Anchor::Left | Anchor::Right,
            TaskbarEdge::Top => Anchor::Top | Anchor::Left | Anchor::Right,
            TaskbarEdge::Left => Anchor::Left | Anchor::Top | Anchor::Bottom,
            TaskbarEdge::Right => Anchor::Right | Anchor::Top | Anchor::Bottom,
        }
    }

    /// The taskbar's drop preview on `edge` (as big as the taskbar would be there), in place of the one shown before; None takes
    /// it away.
    fn show_taskbar_drop(&mut self, edge: Option<TaskbarEdge>) {
        while let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::TaskbarDrop) {
            let s = self.take_surf(i);
            s.destroy();
        }
        let Some(edge) = edge else { return };
        let Some(output) = self.surfs.iter().find(|s| s.kind == Kind::Taskbar).map(|s| s.output) else { return };
        let Some(out) = self.outputs.get(&output) else { return };
        let id = self.next_surf;
        self.next_surf += 1;
        let wl = self.compositor.create_surface(&self.qh, ());
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Overlay, "yggdrasil-taskbar-drop".into(), &self.qh, id);
        let there = PanelConf { taskbar_edge: edge, ..self.model.conf };
        let want = taskbar::surface_size(&there);
        layer.set_anchor(Self::edge_anchor(edge));
        layer.set_size(want.0, want.1);
        // against the edge itself, whatever the taskbar there now reserves
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let region = self.compositor.create_region(&self.qh, ());
        wl.set_input_region(Some(&region));
        region.destroy();
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind: Kind::TaskbarDrop,
            output,
            wl,
            layer: Some(layer),
            w: want.0,
            h: want.1,
            want,
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
    }

    /// The dock: a layer-shell surface anchored to the dock's edge (centred along it)
    /// that reserves its own room.
    fn add_layer_dock(&mut self, output: u32) {
        let id = self.next_surf;
        self.next_surf += 1;
        let Some(out) = self.outputs.get(&output) else { return };
        let want = self.dock_layout(output).1.size();
        let wl = self.compositor.create_surface(&self.qh, ());
        // over a full-screen window it must be on the overlay layer (the compositor draws a full-screen window above the top one)
        let level = if self.dock_peek.is_some() && self.covered.contains(&output) { Layer::Overlay } else { Layer::Top };
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), level, "yggdrasil-dock".into(), &self.qh, id);
        self.configure_layer_dock(&layer, want);
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind: Kind::Dock,
            output,
            wl,
            layer: Some(layer),
            w: want.0,
            h: want.1,
            want,
            gap: self.model.conf.dock_gap as i32,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
    }

    /// The edge, size, reserved room (of the dock at rest) and distance from the edge of a layer-shell dock.
    fn configure_layer_dock(&self, layer: &ZwlrLayerSurfaceV1, want: (u32, u32)) {
        let anchor = match self.model.conf.dock_pos {
            DockPos::Bottom => Anchor::Bottom,
            DockPos::Left => Anchor::Left,
            DockPos::Right => Anchor::Right,
        };
        let margin = self.dock_margin();
        // (the compositor adds the distance from the edge to the room itself, as the protocol says)
        let zone = dock::thickness(self.model.conf.dock_icon) as i32;
        layer.set_anchor(anchor);
        layer.set_size(want.0, want.1);
        layer.set_exclusive_zone(if self.dock_peek.is_some() || self.model.conf.dock_autohide { 0 } else { zone });
        layer.set_margin(margin.0, margin.1, margin.2, margin.3);
        // (a dock that gets another size while the keyboard is on it keeps it)
        let keys = self.keys_at().is_some_and(|i| self.surfs[i].kind == Kind::Dock);
        layer.set_keyboard_interactivity(if keys { KeyboardInteractivity::OnDemand } else { KeyboardInteractivity::None });
    }

    fn toggle_calendar(&mut self) {
        // the Windows-style layout has the calendar in the notification centre
        if self.windows_layout() {
            self.toggle_centre();
            return;
        }
        self.toggle_popup(PopupKind::Calendar { offset: 0, month: false });
    }

    /// The notification centre beside the taskbar, or closed (the Windows-style layout only).
    fn toggle_centre(&mut self) {
        if !self.windows_layout() {
            return;
        }
        if matches!(self.popup, Some(Popup { kind: PopupKind::Centre(_), .. })) {
            self.close_popup();
            return;
        }
        if self.popup.is_some() {
            self.close_popup();
        }
        if self.click_output.is_none() {
            self.click_output = self.dock_output();
        }
        self.toggle_popup(PopupKind::Centre(centre::CState::new()));
    }

    /// Something in the notification centre that the notification list does not have.
    fn centre_act(&mut self, act: centre::CAct) {
        use centre::CAct;
        let now = notify::now_secs();
        match act {
            CAct::N(n) => {
                self.notif_act(n);
                return;
            }
            CAct::Settings => {
                run(&["setsid", "-f", "yggdrasil-settings", "appearance:notifs"]);
                self.close_popup();
            }
            CAct::Focus(minutes) => {
                self.change_dnd(|c| c.start_focus(now, minutes));
            }
            CAct::EndFocus => {
                self.change_dnd(|c| c.set_dnd(false));
            }
            CAct::Calendar => {
                // (on a small screen it may have made way for a notification)
                let show = self.centre_month.is_none();
                if let Some(Popup { kind: PopupKind::Centre(st), .. }) = &mut self.popup {
                    st.month = show;
                }
                self.change_conf(|c| c.centre_month = show);
            }
            CAct::Minutes(up) => self.change_dnd(|c| c.focus_minutes = centre::focus_step(c.focus_minutes, up)),
            CAct::Month(_) | CAct::Today => {
                if let Some(Popup { kind: PopupKind::Centre(st), .. }) = &mut self.popup {
                    st.offset = if let CAct::Month(by) = act { (st.offset + by).clamp(-1200, 1200) } else { 0 };
                }
            }
        }
        self.dirty = true;
    }

    /// Turns Do not disturb on or off (or starts, moves or ends a Focus): written to panel.conf for Settings and the next start, and the
    /// pop-ups on screen go (`hush_toasts`) while it is on.
    fn change_dnd(&mut self, f: impl FnOnce(&mut PanelConf)) {
        self.change_conf(f);
        self.model.notifs.dnd = notify::Dnd::of(&self.model.conf);
        if self.model.conf.notify_dnd {
            self.hush_toasts();
        }
        self.dirty = true;
    }

    /// Focus's moment the clock also wakes for (seconds since 1970): its end and, while the notification centre shows the
    /// countdown, the next minute of it. An end that has passed is woken for at once, to turn Do not disturb off.
    fn focus_wake(&self, now: u64) -> Option<i64> {
        let until = self.model.conf.notify_dnd_until;
        if until == 0 {
            return None;
        }
        let shown = matches!(self.popup, Some(Popup { kind: PopupKind::Centre(_), .. }));
        let at = if shown { centre::next_count(until, now).unwrap_or(until) } else { until };
        Some(at as i64)
    }

    /// Do not disturb whose end has come goes off (a Focus over, also one that ended while the panel was not running).
    fn expire_dnd(&mut self) {
        let mut ended = self.model.conf;
        if ended.dnd_expire(notify::now_secs()) {
            self.change_dnd(|c| *c = ended);
        }
    }

    fn toggle_start(&mut self) {
        self.toggle_popup(PopupKind::Start(StartState::default()));
    }

    fn start_menu(&mut self, open: bool) {
        let is_open = self.popup.as_ref().is_some_and(|p| matches!(p.kind, PopupKind::Start(_)));
        if open == is_open {
            return;
        }
        if self.popup.is_some() {
            self.close_popup();
        }
        if open {
            self.toggle_start();
        }
    }

    /// Open a popover on the screen that was clicked, in the place of another one that is open, or close it when it is open itself.
    fn toggle_popup(&mut self, kind: PopupKind) {
        if let Some(open) = &self.popup {
            let same = open.kind.same(&kind);
            self.close_popup();
            if same {
                return;
            }
        }
        // the start menu or the calendar opened by a key while the taskbar is auto-hidden: the taskbar comes out with it
        if self.windows_layout()
            && self.model.conf.taskbar_autohide
            && self.dock_peek.is_none()
            && matches!(kind, PopupKind::Start(_) | PopupKind::Calendar { .. } | PopupKind::Quick(_) | PopupKind::Centre(_))
        {
            if let Some(out) = self.dock_output().filter(|o| !self.covered.contains(o)) {
                self.slides_out(Some((out, None)));
                self.build_surfaces();
            }
        }
        let Some(output) = self.click_output.or_else(|| self.dock_output()) else { return };
        let Some(out) = self.outputs.get(&output) else { return };
        let id = self.next_surf;
        self.next_surf += 1;
        let wl = self.compositor.create_surface(&self.qh, ());
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Overlay, "yggdrasil-popup".into(), &self.qh, id);
        // The surface lies in the free room (under the bar, above the dock's strip), at its top, and is as high as that room: the
        // menus start just under the bar, where Fylgja's section titles stay in view.
        let full_h = self.area_of(output).map(|(_, _, _, h)| h).unwrap_or(0);
        // (a side taskbar or dock takes from the width, which the compositor gives; an auto-hidden one reserves nothing, and the
        // cards keep clear of it: `Hang::inset`)
        let taken = self.reserved(output);
        let mut h = if full_h > 0 { full_h.saturating_sub(taken.top + taken.bottom) } else { 0 };
        self.model.hang = self.hang_for(&kind);
        // (while the screen's size is not known the compositor gives the height too: it does so between two edges only, and ends a
        // panel that asks for it at one)
        let mut ends = if h == 0 { Anchor::Bottom } else { Anchor::empty() };
        if self.dock_card(&kind).is_some() && taken.by_dock() && self.model.conf.dock_pos == DockPos::Bottom {
            // a dock app's card and the ground the pointer crosses to it reach down to the dock
            (h, ends) = (0, Anchor::Bottom);
        }
        layer.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right | ends);
        layer.set_size(0, h);
        // 0, not -1: the surface keeps out of the bar's reserved strip. With -1 it is laid out over the bar (what the protocol
        // says), where the notch's card hid Fylgja's section titles.
        layer.set_exclusive_zone(0);
        // What is opened by a press or a key takes the keyboard at once: the start menu is typed in, the lists and the menus are gone
        // through, and Escape closes any of them. What a pointer at rest opens leaves it to the window in front, and so does the
        // calendar without the notifications under it.
        layer.set_keyboard_interactivity(
            if matches!(
                &kind,
                PopupKind::Start(_) | PopupKind::Assist(_) | PopupKind::Quick(_) | PopupKind::Centre(_) | PopupKind::Addon(_)
            ) || matches!(&kind, PopupKind::Tray(p) if p.mode.has_keys())
                || matches!(&kind, PopupKind::Fylgja(f) if f.pinned)
                || matches!(&kind, PopupKind::Calendar { .. } if self.model.conf.notify_pane)
            {
                KeyboardInteractivity::Exclusive
            } else {
                KeyboardInteractivity::OnDemand
            },
        );
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind: Kind::Popup,
            output,
            wl,
            layer: Some(layer),
            w: 0,
            h: 0,
            want: (0, 0),
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
        if matches!(kind, PopupKind::Fylgja(_) | PopupKind::Quick(_)) {
            // the card opens with what plays as far as it is known, and the players are asked where they are
            self.players.look();
            self.show_song();
            let fy = &mut self.model.fylgja;
            self.covers.opens(&mut fy.art, fy.media.as_ref().and_then(|m| m.art.as_deref()));
        }
        if matches!(kind, PopupKind::Quick(_)) {
            // Fylgja's Controls readings, and quick settings' own, while it is open
            self.fy_active.store(true, Ordering::Relaxed);
            self.quick_page.store(quick::page_code(quick::Page::Main), Ordering::Relaxed);
            fylgja::spawn_poller(self.fy_active.clone(), self.fy_shared.clone());
            quick::spawn_poller(self.fy_active.clone(), self.quick_page.clone(), self.quick_rescan.clone(), self.quick_shared.clone());
            self.dirty = true;
        }
        if matches!(kind, PopupKind::Fylgja(_)) {
            self.fy_active.store(true, Ordering::Relaxed);
            fylgja::spawn_poller(self.fy_active.clone(), self.fy_shared.clone());
            stats::spawn_poller(self.fy_active.clone(), self.stats_wanted.clone(), self.stats_shared.clone());
            self.start_anim(true);
            self.model.fylgja.task_manager = taskbar::on_path(taskbar::TASK_MANAGER);
            // the pictures on offer, read again each time (a picture added to a folder shows), on the page of the one in use
            self.model.fylgja.wall_page_goes = true;
            self.list_wallpapers();
            self.dirty = true;
        }
        self.popup = Some(Popup { kind });
        self.key_row = None;
    }

    /// Where along the dock a card of one of its apps hangs, its menu or the list of its windows; None for any other card.
    fn dock_card(&self, kind: &PopupKind) -> Option<f32> {
        let PopupKind::Tray(pop) = kind else { return None };
        let its = match &pop.mode {
            trayui::TrayMode::Windows { .. } => true,
            trayui::TrayMode::Menu { key, .. } => key.starts_with("dock:"),
            trayui::TrayMode::Folded(_) => false,
        };
        (its && !self.windows_layout()).then_some(pop.anchor_x)
    }

    /// Where a menu or card opened now hangs beside the taskbar, or beside the dock when an app there opened it (None: under the
    /// macOS-style layout's bar). On the taskbar at the
    /// taskbar's button under the pointer, else at the button that opens it (a key opened it), else where the last one hung. The
    /// start menu of a centred taskbar opens in the middle, as Windows 11's does.
    fn hang_for(&self, kind: &PopupKind) -> Option<taskbar::Hang> {
        if !self.windows_layout() {
            let along = self.dock_card(kind)?;
            let c = &self.model.conf;
            let output = self.click_output.or_else(|| self.dock_output())?;
            // beside the icon as large as it gets. A dock that reserves no room has the pop-up's surface over it, any other one below it
            let layout = self.dock_layout(output).1;
            let reaches = (dock::thickness(layout.in_use()) + c.dock_gap) as f32 + layout.rise();
            let free = if self.reserved(output).by_dock() { dock::thickness(c.dock_icon) + c.dock_gap } else { 0 };
            let under = (reaches - free as f32).max(0.0);
            let inset = under / paint::zoom(c) + DOCK_CARD_GAP - taskbar::MARGIN;
            return Some(taskbar::Hang { edge: c.dock_pos.edge(), along, inset });
        }
        let edge = self.model.conf.taskbar_edge;
        let bar = self.surfs.iter().position(|s| s.kind == Kind::Taskbar);
        // its length; one just made has not been given it yet, and one that is away for a full-screen window has none: its screen's
        let len = |(w, h): (u32, u32)| if edge.vertical() { h } else { w };
        let long = bar.map(|i| len((self.surfs[i].w, self.surfs[i].h))).filter(|l| *l > 0);
        let long = long.or_else(|| self.area_of(self.dock_output()?).map(|(_, _, w, h)| len((w, h))));
        let len = long.unwrap_or(0) as f32 / paint::zoom(&self.model.conf);
        let inset = if self.model.conf.taskbar_autohide { taskbar::thick_of(edge) } else { 0.0 };
        if matches!(kind, PopupKind::Start(_)) && self.model.conf.taskbar_align == yggdrasil_conf::TaskbarAlign::Center {
            return Some(taskbar::Hang { edge, along: len / 2.0, inset });
        }
        let on_bar = |hit: Option<&Hit>| Some(taskbar::along_of(edge, hit?.rect, self.scale_of(&self.surfs[bar?])));
        let along = if let Some(bar) = bar.filter(|i| self.pointer_surface == Some(*i)).map(|i| &self.surfs[i]) {
            let pointer = if edge.vertical() { self.pointer_pos.1 } else { self.pointer_pos.0 };
            on_bar(bar.hover.and_then(|h| bar.hits.get(h))).unwrap_or(pointer)
        } else {
            let opener = match kind {
                PopupKind::Start(_) => Some(Action::Logo),
                PopupKind::Calendar { .. } | PopupKind::Centre(_) => Some(Action::Clock),
                PopupKind::Quick(_) => Some(Action::QuickSettings),
                PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Folded(_), .. }) => Some(Action::Fold),
                _ => None,
            };
            let hit = opener.and_then(|a| self.surfs[bar?].hits.iter().find(|h| h.action == a));
            on_bar(hit).or(self.model.hang.map(|h| h.along)).unwrap_or(len)
        };
        Some(taskbar::Hang { edge, along, inset })
    }

    /// Quick settings beside the taskbar, or closed (the Windows-style layout only: the macOS-style one has Fylgja's Controls).
    fn toggle_quick(&mut self) {
        // the macOS-style layout's quick settings are Fylgja's Controls
        if !self.windows_layout() {
            self.show_fylgja_section(fylgja::CONTROLS);
            return;
        }
        if matches!(self.popup, Some(Popup { kind: PopupKind::Quick(_), .. })) {
            self.close_popup();
            return;
        }
        if self.popup.is_some() {
            self.close_popup();
        }
        if self.click_output.is_none() {
            self.click_output = self.dock_output();
        }
        self.toggle_popup(PopupKind::Quick(quick::QState::default()));
    }

    /// Something in quick settings that Fylgja's Controls do not have.
    fn quick_act(&mut self, act: quick::QAct) {
        use quick::QAct;
        let settings = |page: &str| run(&["setsid", "-f", "yggdrasil-settings", page]);
        match act {
            QAct::Page(p) => {
                if let Some(Popup { kind: PopupKind::Quick(st), .. }) = &mut self.popup {
                    st.page = p;
                }
                self.quick_page.store(quick::page_code(p), Ordering::Relaxed);
                if p == quick::Page::Wifi {
                    self.quick_rescan.store(true, Ordering::Relaxed);
                }
            }
            QAct::Tiles(n) => {
                if let Some(Popup { kind: PopupKind::Quick(st), .. }) = &mut self.popup {
                    st.tiles = n;
                }
            }
            QAct::Airplane => {
                run(&["yggdrasil-mediakey", "airplane"]);
                let q = &mut self.model.fylgja.quick;
                q.airplane = q.airplane.map(|on| !on);
            }
            QAct::Saver => {
                let q = &mut self.model.fylgja.quick;
                let on = !q.saver.unwrap_or(false);
                q.saver = Some(on);
                let [dest, path, iface] = quick::PPD;
                let profile = if on { "power-saver" } else { "balanced" };
                run(&["busctl", "--system", "set-property", dest, path, iface, "ActiveProfile", "s", profile]);
            }
            QAct::Calm => self.change_conf(|c| {
                c.calm = if c.calm == yggdrasil_conf::Calm::Off { yggdrasil_conf::Calm::On } else { yggdrasil_conf::Calm::Off };
            }),
            QAct::Refresh => self.quick_rescan.store(true, Ordering::Relaxed),
            QAct::InUse(..) => {}
            QAct::Network(ssid) => {
                // a network joined before joins again; any other asks in Settings (a password, a sign-in page)
                let known = self.model.fylgja.quick.networks.iter().any(|n| n.ssid == ssid && n.known);
                if known {
                    run(&["nmcli", "connection", "up", "id", &ssid]);
                } else {
                    settings(&format!("network:wifi={ssid}"));
                    self.close_popup();
                }
            }
            QAct::Device(mac) => {
                if let Some(d) = self.model.fylgja.quick.devices.iter_mut().find(|d| d.mac == mac) {
                    run(&["bluetoothctl", if d.connected { "disconnect" } else { "connect" }, &mac]);
                    d.connected = !d.connected;
                }
            }
            QAct::Accessibility | QAct::Settings | QAct::MoreWifi | QAct::MoreBluetooth | QAct::MoreSound | QAct::AddDevice => {
                settings(match act {
                    QAct::Accessibility => "accessibility",
                    QAct::MoreWifi => "network",
                    QAct::MoreBluetooth | QAct::AddDevice => "bluetooth",
                    QAct::MoreSound => "sound",
                    _ => "general",
                });
                self.close_popup();
            }
        }
        self.dirty = true;
    }

    /// The pointer has rested on the notch's tab: open Fylgja (the small card) on that screen.
    fn open_fylgja(&mut self, output: u32) {
        if self.popup.is_none() {
            self.click_output = Some(output);
            self.toggle_popup(PopupKind::Fylgja(fylgja::FyState::default()));
        }
    }

    /// Whether what plays is on screen, or can be: Fylgja or quick settings is open.
    fn song_shows(&self) -> bool {
        matches!(self.popup, Some(Popup { kind: PopupKind::Fylgja(_) | PopupKind::Quick(_), .. }))
    }

    /// What plays, and how far into it that is by now.
    fn show_song(&mut self) {
        // (nothing moves under a slider that is being dragged)
        if self.drag.is_some() {
            return;
        }
        let media = self.song.as_ref().map(|s| s.now(Instant::now()));
        if media != self.model.fylgja.media {
            self.model.fylgja.media = media;
            self.dirty |= self.song_shows();
        }
        // the small card with nothing playing has nothing to show: put it away
        if matches!(&self.popup, Some(Popup { kind: PopupKind::Fylgja(f), .. }) if !f.pinned && !fylgja::visible(&self.model, f)) {
            self.close_popup();
        }
    }

    /// The pointer is on the closed tab and the wheel turned (or it was clicked): open the full notch.
    fn open_full_from_tab(&mut self) -> bool {
        if self.popup.is_some() {
            return false;
        }
        if !self.tab_hover {
            return false;
        }
        self.click_output = Some(self.tab_output);
        self.toggle_popup(PopupKind::Fylgja(fylgja::FyState {
            section: 0,
            open: true,
            pinned: false,
            picker: false,
            mixer: false,
            night: false,
            wall_menu: None,
            focus: None,
        }));
        true
    }

    /// The clipboard history is a window of its own now (Super+V): running it again closes it.
    fn show_clipboard(&mut self) {
        self.close_popup();
        started::start(std::process::Command::new("yggdrasil-clipboard").stdin(std::process::Stdio::null()));
    }

    /// Opens Fylgja pinned on a section, or closes it when that section is open. In the Windows-style layout its Notifications section is
    /// the notification centre (Super+N, as Win+N).
    fn show_fylgja_section(&mut self, section: usize) {
        if section == fylgja::NOTIFS && self.windows_layout() {
            self.toggle_centre();
            return;
        }
        let section = section.min(fylgja::SECTIONS.len() - 1);
        let shown = matches!(&self.popup, Some(Popup { kind: PopupKind::Fylgja(st), .. }) if st.open && st.section == section);
        self.close_popup();
        if !shown {
            self.toggle_popup(PopupKind::Fylgja(fylgja::FyState {
                section,
                open: true,
                pinned: true,
                picker: false,
                mixer: false,
                night: false,
                wall_menu: None,
                focus: None,
            }));
        }
    }

    /// Asking the assistant by D-Bus (a fallback when the held shortcut is not available): the first call records, the next sends it.
    fn ask_key(&mut self) {
        if assistant::get().is_none() {
            return;
        }
        match self.model.fylgja.voice {
            fylgja::Voice::Listening(_) => self.send_recording(),
            fylgja::Voice::Thinking(_) => {}
            _ => self.begin_listening(),
        }
    }

    /// The talk key: a tap starts a hands-free conversation, a tap during it ends it (convo::tap). Its release is not used. A question within
    /// convo::CONTINUE_SECS of the last one carries on the same conversation; after that a new one begins.
    fn voice_key(&mut self, k: VoiceKey) {
        if k == VoiceKey::Up {
            return;
        }
        let listening = matches!(self.model.fylgja.voice, fylgja::Voice::Listening(_));
        let thinking = matches!(self.model.fylgja.voice, fylgja::Voice::Thinking(_));
        let speaking = self.speaker.is_some() || self.speech_since.is_some();
        match convo::tap(listening, thinking, speaking) {
            convo::Tap::Close => {
                if listening {
                    // the recording so far is dropped, not sent
                    self.cancel_voice();
                }
                if thinking {
                    // the answer still on its way is dropped when it comes (voice_rx); sentences already stop at Idle
                    self.drop_answers += 1;
                    self.model.fylgja.voice = fylgja::Voice::Idle;
                }
                // a conversation does not listen again by itself; its session stays for a follow-up within CONTINUE_SECS
                self.conv = false;
                self.vad_mode = false;
                self.conv_last = Some(std::time::Instant::now());
                self.stop_speech();
                self.dirty = true;
            }
            convo::Tap::Start => {
                if !convo::continues(self.conv_last.map(|t| t.elapsed())) {
                    self.forget_conversation();
                }
                if self.conv_id.is_none() {
                    self.conv_id = Some(format!(
                        "{}",
                        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
                    ));
                }
                // hands-free: she sends when you stop talking, answers, and listens again until a tap ends it
                self.vad_mode = true;
                self.conv = true;
                self.conv_misses = 0;
                self.begin_listening();
            }
        }
    }

    /// Drops the conversation's session (her memory of what was said in it), so the next question starts afresh.
    fn forget_conversation(&mut self) {
        if let (Some(id), Some(dir)) = (self.conv_id.take(), assistant::get().and_then(|a| a.runtime_dir())) {
            let _ = std::fs::remove_file(dir.join(format!("conv-{id}.session")));
        }
    }

    /// Ends the conversation: stops listening and talking, and forgets its session.
    fn end_conversation(&mut self) {
        self.conv = false;
        self.vad_mode = false;
        self.conv_misses = 0;
        if let (Some(id), Some(dir)) = (self.conv_id.take(), assistant::get().and_then(|a| a.runtime_dir())) {
            let _ = std::fs::remove_file(dir.join(format!("conv-{id}.session")));
        }
        self.cancel_voice();
    }

    /// Starts recording a question. No card opens: the notch grows into the voice island and its wave follows the microphone.
    fn begin_listening(&mut self) {
        self.stop_speech();
        // a recording still running (its key-up was never heard) is stopped and dropped first: it must never go on recording unseen
        if let Some((mut child, path)) = self.rec.take() {
            fylgja::stop_recording(&mut child);
            let _ = std::fs::remove_file(path);
        }
        match fylgja::start_recording() {
            Ok((child, path)) => {
                self.rec = Some((child, path));
                self.rec_since = Some(std::time::Instant::now());
                self.model.fylgja.voice = fylgja::Voice::Listening(0);
                self.vad = convo::Vad::new();
                self.start_viz();
            }
            Err(e) => self.voice_failed(&e),
        }
    }

    /// She has finished talking: in a conversation, listen again.
    fn after_speech(&mut self) {
        if self.conv && matches!(self.model.fylgja.voice, fylgja::Voice::Idle) {
            self.vad_mode = true;
            self.begin_listening();
        }
    }

    /// Ends the recording and hands it to the assistant.
    fn send_recording(&mut self) {
        if let Some((mut child, path)) = self.rec.take() {
            fylgja::stop_recording(&mut child);
            self.rec_since = None;
            self.model.fylgja.voice = fylgja::Voice::Thinking(String::new());
            fylgja::ask_assistant(path, self.conv_id.clone(), self.heard_tx.clone(), self.say_tx.clone(), self.voice_tx.clone());
            self.dirty = true;
        }
    }

    /// Drops a recording that was not sent, and stops the assistant talking.
    fn cancel_voice(&mut self) {
        if let Some((mut child, path)) = self.rec.take() {
            fylgja::stop_recording(&mut child);
            let _ = std::fs::remove_file(path);
        }
        self.rec_since = None;
        self.stop_speech();
        if !matches!(self.model.fylgja.voice, fylgja::Voice::Thinking(_)) {
            self.model.fylgja.voice = fylgja::Voice::Idle;
        }
    }

    /// No answer to show: a notification says why (and she says it, when she speaks).
    fn voice_failed(&mut self, why: &str) {
        self.model.fylgja.voice = fylgja::Voice::Idle;
        let streamed = std::mem::take(&mut self.streamed);
        if let Some(sp) = self.speaker.take() {
            sp.end(); // the reason is already being said: the voice finishes it
        }
        if self.conv && fylgja::unheard(why) {
            // nothing to hear in a conversation: listen once more quietly, and end it after two in a row
            self.conv_misses += 1;
            if self.conv_misses >= 2 {
                self.conversation_faded("Stopped listening because your words weren't clear.");
            } else {
                self.vad_mode = true;
                self.begin_listening();
            }
            return;
        }
        if self.conv {
            self.conv = false; // a real failure ends the conversation (she says why below)
            self.vad_mode = false;
        }
        let name = assistant::name();
        started::start(
            Command::new("notify-send").args(["-a", name, "-i", "audio-input-microphone", name, why]).stdin(std::process::Stdio::null()),
        );
        if self.model.conf.assistant_speaks && !streamed {
            self.start_speech(why.split(['.', '!', '?']).next().unwrap_or(why));
        }
    }

    /// Her answer: said aloud when she speaks, otherwise shown as a notification. No card either way.
    fn voice_answer(&mut self, reply: &str) {
        self.model.fylgja.voice = fylgja::Voice::Idle;
        self.conv_misses = 0;
        let text = fylgja::spoken_part(reply);
        let streamed = std::mem::take(&mut self.streamed);
        if let Some(sp) = self.speaker.take() {
            sp.end(); // already being said, sentence by sentence: the voice finishes what it has
        } else if streamed {
            // said while it was written, and stopped by the owner meanwhile: not said again
        } else if self.model.conf.assistant_speaks {
            self.start_speech(&text);
        } else {
            let name = assistant::name();
            started::start(
                Command::new("notify-send").args(["-a", name, "-i", "dialog-information", name, &text]).stdin(std::process::Stdio::null()),
            );
        }
    }

    fn start_speech(&mut self, text: &str) {
        self.speech_since = Some(std::time::Instant::now());
        self.speech_env = None;
        self.speech_env_mtime = None;
        self.speech_seen = false;
        fylgja::speak(text);
        self.start_viz();
    }

    fn stop_speech(&mut self) {
        if let Some(sp) = self.speaker.take() {
            sp.end();
        }
        self.listen_at = None;
        if self.speech_since.take().is_some() {
            fylgja::stop_speaking();
        }
        self.speech_env = None;
    }

    /// A sentence of her answer, as soon as it is written: said at once (the rest follows as it comes), with the island speaking.
    fn voice_sentence(&mut self, line: &str) {
        if !self.model.conf.assistant_speaks || !matches!(self.model.fylgja.voice, fylgja::Voice::Thinking(_)) && self.speaker.is_none() {
            return;
        }
        if self.speaker.is_none() {
            let Some(sp) = fylgja::Speaker::start() else { return };
            self.speaker = Some(sp);
            self.streamed = true;
            self.model.fylgja.voice = fylgja::Voice::Idle;
            self.speech_since = Some(std::time::Instant::now());
            self.speech_env = None;
            self.speech_env_mtime = None;
            self.speech_seen = false;
            self.start_viz();
        }
        if let Some(sp) = self.speaker.as_mut() {
            sp.say(line);
        }
        self.dirty = true;
    }

    /// The conversation ended on its own (quiet for a while, or nothing understood twice): said in a notification, so it does not look
    /// like she stopped for no reason.
    fn conversation_faded(&mut self, why: &str) {
        self.end_conversation();
        let name = assistant::name();
        let body =
            format!("{why} Press {} to continue.", crate::assistant::get().map(|a| a.shortcut()).unwrap_or_else(|| "Win + S".into()));
        started::start(
            Command::new("notify-send").args(["-a", name, "-i", "audio-input-microphone", name, &body]).stdin(std::process::Stdio::null()),
        );
    }

    /// The voice island's surface. It is there only while the island shows: an idle surface above a full-screen game makes the
    /// compositor draw every frame of the game itself instead of handing it straight to the monitor (more input delay).
    fn ensure_voice_surface(&mut self) {
        if self.surfs.iter().any(|s| s.kind == Kind::Voice) {
            return;
        }
        let Some(output) =
            self.surfs.iter().find(|s| matches!(s.kind, Kind::Bar { slim: false })).map(|s| s.output).or_else(|| self.dock_output())
        else {
            return;
        };
        let Some(out) = self.outputs.get(&output) else { return };
        let id = self.next_surf;
        self.next_surf += 1;
        let wl = self.compositor.create_surface(&self.qh, ());
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Overlay, "yggdrasil-voice".into(), &self.qh, id);
        // It spans the screen's top edge, is see-through and takes no clicks, and the pill is drawn in its middle.
        layer.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
        // as much bigger as the notch it grows out of
        let (vw, vh) = self.zoomed(voicewave::WIDTH, voicewave::HEIGHT);
        layer.set_size(0, vh);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // it takes no clicks: they go to whatever is under it
        let region = self.compositor.create_region(&self.qh, ());
        wl.set_input_region(Some(&region));
        region.destroy();
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind: Kind::Voice,
            output,
            wl,
            layer: Some(layer),
            w: vw,
            h: vh,
            want: (0, vh),
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
    }

    /// Makes the island appear (if it is not); it moves from then on (`viz_next`).
    fn start_viz(&mut self) {
        if self.viz.is_none() {
            self.viz = Some(voicewave::Viz { mode: voicewave::Mode::Listening, level: 0.0, phase: 0.0, shown: 0.0 });
            self.last_tick = Instant::now();
        }
        self.ensure_voice_surface();
    }

    /// When the island's next step is: thirty a second are enough for a wave, each once the screen has shown the last one. A step also
    /// listens for the end of what is said, so they go on by the clock when no screen shows them.
    fn viz_next(&self) -> Option<Instant> {
        self.viz?;
        let step = self.last_tick + VIZ_STEP;
        let free = self.surfs.iter().find(|s| s.kind == Kind::Voice).and_then(|s| s.drawn.free_at());
        Some(free.map_or(step, |f| step.max(f)))
    }

    /// One step of the island's animation (`viz_next` says when).
    fn viz_tick(&mut self) {
        let mode = match &self.model.fylgja.voice {
            fylgja::Voice::Listening(_) => Some(voicewave::Mode::Listening),
            fylgja::Voice::Thinking(_) => Some(voicewave::Mode::Thinking),
            _ if self.speech_since.is_some() => Some(voicewave::Mode::Speaking),
            _ => None,
        };
        let phase_now = self.viz.map(|v| v.phase).unwrap_or(0.0);
        let raw = match mode {
            Some(voicewave::Mode::Listening) => self.rec.as_ref().map(|(_, p)| voicewave::mic_level(p)).unwrap_or(0.0),
            Some(voicewave::Mode::Thinking) => 0.25 + 0.1 * (phase_now * 0.6).sin(),
            Some(voicewave::Mode::Speaking) => self.speech_level(),
            None => 0.0,
        };
        // a tapped recording ends when you stop talking
        let now = Instant::now();
        let dt = now.saturating_duration_since(self.last_tick).min(Duration::from_millis(200));
        self.last_tick = now;
        self.now = drawn::Moment::now();
        if mode == Some(voicewave::Mode::Listening) && self.vad_mode {
            match self.vad.feed(raw, dt.as_millis() as u32) {
                convo::Event::EndOfSpeech => self.send_recording(),
                convo::Event::GaveUp => self.conversation_faded("Stopped listening because it was quiet for a while."),
                _ => {}
            }
        }
        let Some(v) = self.viz.as_mut() else { return };
        // as fast on a screen that is slow to show it
        let steps = dt.as_secs_f32() / VIZ_STEP.as_secs_f32();
        v.phase += 0.14 * steps;
        v.level = voicewave::smooth(v.level, raw);
        let target = if let Some(m) = mode {
            v.mode = m;
            1.0
        } else {
            0.0
        };
        // reduce motion: it is there, or gone, at once
        v.shown = if paint::reduce_motion() { target } else { v.shown + (target - v.shown) * (1.0 - 0.78f32.powf(steps)) };
        if mode.is_none() && v.shown < 0.03 {
            // the conversation is over, however it ended; one that goes on listens again in a moment
            if self.listen_at.is_none() {
                assistant::rest_for_a_game(true);
            }
            self.viz = None;
            if let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Voice) {
                self.take_surf(i).destroy();
                let _ = self.conn.flush();
            }
            return;
        }
        if let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Voice) {
            self.draw(i);
            let _ = self.conn.flush();
        }
    }

    /// How loud her voice is right now: from the envelope file the speaking script writes just before each sentence plays (one number per 50 ms),
    /// read again whenever it changes (the next sentence). While the first sentence is still being made, a gentle wave. Speech is over when the
    /// speaking script has been seen running and is no longer (or never showed up).
    fn speech_level(&mut self) -> f32 {
        let Some(since) = self.speech_since else { return 0.0 };
        let Some(dir) = assistant::get().and_then(|a| a.runtime_dir()) else { return 0.0 };
        let alive = std::fs::read_to_string(dir.join("speaking.pid"))
            .ok()
            .and_then(|t| t.trim().parse::<u32>().ok())
            .map(|p| std::path::Path::new(&format!("/proc/{p}")).exists())
            .unwrap_or(false);
        if alive {
            self.speech_seen = true;
        } else if self.speech_seen || since.elapsed() > Duration::from_secs(45) {
            self.speech_since = None; // she has finished (or the voice never started: no voice installed)
            self.speech_env = None;
            self.speech_seen = false;
            if let Some(sp) = self.speaker.take() {
                sp.end();
            }
            // a breath before listening again: the tail of her voice through the speakers must not be heard as the owner
            if self.conv {
                self.listen_at = Some(std::time::Instant::now() + Duration::from_millis(400));
            }
            return 0.0;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        let p = dir.join("speech.env");
        let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        if mtime.is_some() && mtime != self.speech_env_mtime {
            if let Ok(t) = std::fs::read_to_string(&p) {
                let mut lines = t.lines();
                let start: Option<i64> = lines.next().and_then(|l| l.trim().parse().ok());
                let env: Vec<u8> = lines.next().unwrap_or("").split_whitespace().filter_map(|n| n.parse().ok()).collect();
                if let Some(st) = start {
                    if !env.is_empty() && now - st < 60_000 {
                        self.speech_env = Some((env, st));
                        self.speech_env_mtime = mtime;
                    }
                }
            }
        }
        match &self.speech_env {
            Some((env, start)) => {
                let ms = (now - start).max(0) as u64;
                voicewave::envelope_at(env, ms).unwrap_or(0.0) // between sentences: flat until the next one
            }
            None => 0.2,
        }
    }

    /// Ctrl tapped on its own: the second tap close after the first puts the spotlight on the pointer (Settings can switch it off).
    fn cursor_tap(&mut self) {
        if !self.finder_taps.tap(Instant::now()) || !yggdrasil_conf::tools::ToolsConf::load().find_mouse {
            return;
        }
        self.asks.ask(finder::locate, |st, at| at.into_iter().for_each(|at| st.show_finder(at)));
    }

    /// The spotlight on the pointer, which is there on the screen of this name.
    fn show_finder(&mut self, (name, x, y): (String, f32, f32)) {
        let Some(output) = self.outputs.iter().find(|(_, o)| o.name == name).map(|(k, _)| *k) else { return };
        self.finder = Some(finder::Spot { x, y, start: Instant::now() });
        // a new spotlight replaces one still showing (on whichever screen)
        if let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Finder) {
            self.take_surf(i).destroy();
        }
        self.add_overlay(output, Kind::Finder, "yggdrasil-find-mouse", false);
    }

    /// The spotlight has had its time.
    fn end_finder(&mut self) {
        self.finder = None;
        if let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Finder) {
            self.take_surf(i).destroy();
        }
        let _ = self.conn.flush();
    }

    /// Win + /: the shortcuts card on the focused screen, or close it.
    fn toggle_shortcuts(&mut self) {
        if self.cheat.is_some() {
            self.close_cheat();
            return;
        }
        self.at_focus(|st| st.asks.ask(cheatsheet::load, State::show_shortcuts));
    }

    fn show_shortcuts(&mut self, list: Vec<yggdrasil_conf::shortcuts::Shortcut>) {
        // (asked for twice before the compositor answered)
        if self.cheat.is_some() {
            return;
        }
        let Some(output) = self.screen_in_use() else { return };
        self.cheat = Some(list);
        self.add_overlay(output, Kind::Cheat, "yggdrasil-shortcuts", true);
        self.dirty = true;
    }

    /// Settings > Displays > Identify: a card with the number in the middle of each screen named, for 3 seconds; it takes no
    /// clicks or keys.
    fn show_identify(&mut self, list: &[(String, u32)]) {
        self.close_identify();
        for (name, n) in list {
            let Some((output, out)) = self.outputs.iter().find(|(_, o)| o.ready && o.name == *name).map(|(k, o)| (*k, o.wl.clone())) else {
                continue;
            };
            let id = self.next_surf;
            self.next_surf += 1;
            let wl = self.compositor.create_surface(&self.qh, ());
            let layer = self.layer_shell.get_layer_surface(&wl, Some(&out), Layer::Overlay, "yggdrasil-identify".into(), &self.qh, id);
            layer.set_size(IDENTIFY_SIZE, IDENTIFY_SIZE);
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            let region = self.compositor.create_region(&self.qh, ());
            wl.set_input_region(Some(&region));
            region.destroy();
            wl.commit();
            self.surfs.push(Surf {
                id,
                kind: Kind::Identify(*n),
                output,
                wl,
                layer: Some(layer),
                w: IDENTIFY_SIZE,
                h: IDENTIFY_SIZE,
                want: (IDENTIFY_SIZE, IDENTIFY_SIZE),
                gap: 0,
                configured: false,
                bufs: vec![],
                hits: vec![],
                hover: None,
                frac: None,
                fscale: 0.0,
                stamp: None,
                seen: Default::default(),
                drawn: Default::default(),
                hides: vec![],
            });
        }
        self.identify_until = Some(Instant::now() + Duration::from_secs(3));
        self.dirty = true;
    }

    fn close_identify(&mut self) {
        self.identify_until = None;
        while let Some(i) = self.surfs.iter().position(|s| matches!(s.kind, Kind::Identify(_))) {
            self.take_surf(i).destroy();
        }
    }

    fn close_cheat(&mut self) {
        self.cheat = None;
        if let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Cheat) {
            self.take_surf(i).destroy();
        }
        self.dirty = true;
    }

    /// A surface over the whole of a screen, above everything (the bar too). `input`: it takes the keyboard and clicks (the shortcuts
    /// card); otherwise clicks and keys go through to whatever is under it (the spotlight).
    fn add_overlay(&mut self, output: u32, kind: Kind, namespace: &str, input: bool) {
        let Some(out) = self.outputs.get(&output) else { return };
        let id = self.next_surf;
        self.next_surf += 1;
        let wl = self.compositor.create_surface(&self.qh, ());
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Overlay, namespace.into(), &self.qh, id);
        layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(if input { KeyboardInteractivity::Exclusive } else { KeyboardInteractivity::None });
        if !input {
            let region = self.compositor.create_region(&self.qh, ());
            wl.set_input_region(Some(&region));
            region.destroy();
        }
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind,
            output,
            wl,
            layer: Some(layer),
            w: 0,
            h: 0,
            want: (0, 0),
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
    }

    /// How far the volume pop-up is from the bottom of the free room.
    fn osd_margin(&self) -> i32 {
        // the compositor puts a surface at the bottom above the dock's reserved room; with the dock on a side there is none, so
        // the margin has to make the room
        let bottom_taken = match self.model.conf.layout {
            DesktopLayout::MacOs => self.model.conf.dock_pos == DockPos::Bottom,
            DesktopLayout::Windows => self.model.conf.taskbar_edge == TaskbarEdge::Bottom,
        };
        if bottom_taken {
            14
        } else {
            64
        }
    }

    /// Shows the volume or brightness pop-up (or updates it) and starts its hide timer.
    fn show_osd(&mut self, st: osd::OsdState) {
        // the taskbar's sound icon follows the volume (read from PipeWire when it changes, never looked at otherwise)
        if st.kind == osd::OsdKind::Volume && self.model.fylgja.snap.master != Some((st.percent, st.muted)) {
            self.model.fylgja.snap.master = Some((st.percent, st.muted));
            self.dirty = true;
        }
        // Fylgja and quick settings show the value themselves while open, and a slider being dragged would flicker it
        if self.drag.is_some()
            || matches!(&self.popup, Some(Popup { kind: PopupKind::Fylgja(f), .. }) if f.open)
            || matches!(&self.popup, Some(Popup { kind: PopupKind::Quick(_), .. }))
        {
            return;
        }
        self.osd = Some(st);
        self.osd_gen += 1;
        let (g, tx) = (self.osd_gen, self.osd_hide_tx.clone());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1800));
            let _ = tx.send(g);
        });
        if !self.surfs.iter().any(|s| s.kind == Kind::Osd) {
            let Some(output) = self.dock_output() else { return };
            let Some(out) = self.outputs.get(&output) else { return };
            let id = self.next_surf;
            self.next_surf += 1;
            let wl = self.compositor.create_surface(&self.qh, ());
            let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Overlay, "yggdrasil-osd".into(), &self.qh, id);
            layer.set_anchor(Anchor::Bottom);
            let (ow, oh) = self.zoomed(osd::WIDTH, osd::HEIGHT);
            layer.set_size(ow, oh);
            layer.set_exclusive_zone(0);
            layer.set_margin(0, 0, self.osd_margin(), 0);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            // it takes no clicks: they go to whatever is under it
            let region = self.compositor.create_region(&self.qh, ());
            wl.set_input_region(Some(&region));
            region.destroy();
            wl.commit();
            self.surfs.push(Surf {
                id,
                kind: Kind::Osd,
                output,
                wl,
                layer: Some(layer),
                w: osd::WIDTH,
                h: osd::HEIGHT,
                want: (osd::WIDTH, osd::HEIGHT),
                gap: 0,
                configured: false,
                bufs: vec![],
                hits: vec![],
                hover: None,
                frac: None,
                fscale: 0.0,
                stamp: None,
                seen: Default::default(),
                drawn: Default::default(),
                hides: vec![],
            });
        }
        self.dirty = true;
    }

    /// Log out, restart or shut down after a countdown (Yggdrasil's own session).
    fn start_confirm(&mut self, act: shell::PowerAct) {
        // (it counts from when it is there to be seen)
        self.at_focus(move |st| {
            st.confirm = Some(confirm::Confirm::new(act));
            st.confirm_at = Instant::now();
            st.add_confirm_surface();
            st.dirty = true;
        });
    }

    /// The screen, when there is one alone.
    fn only_output(&self) -> Option<u32> {
        self.outputs.keys().next().copied().filter(|_| self.outputs.len() == 1)
    }

    /// Does `then` once it is known which screen has the focus (`screen_in_use`): with more than one the compositor is asked.
    fn at_focus(&mut self, then: impl FnOnce(&mut State) + Send + 'static) {
        if let Some(only) = self.only_output() {
            self.in_use = Some(only);
            return then(self);
        }
        self.asks.ask(wm::focused_monitor, |st, name| {
            st.in_use = st.outputs.iter().find(|(_, o)| Some(&o.name) == name.as_ref()).map(|(k, _)| *k);
            then(st);
        });
    }

    /// The screen that had the focus when that was last asked, else the dock's.
    fn screen_in_use(&self) -> Option<u32> {
        self.in_use.filter(|k| self.outputs.contains_key(k)).or_else(|| self.dock_output())
    }

    /// The countdown card: in the middle of the focused screen (the dock's when unknown), above everything, with the keyboard.
    fn add_confirm_surface(&mut self) {
        if self.surfs.iter().any(|s| s.kind == Kind::Confirm) {
            return;
        }
        let Some(output) = self.screen_in_use() else { return };
        let Some(out) = self.outputs.get(&output) else { return };
        let id = self.next_surf;
        self.next_surf += 1;
        let wl = self.compositor.create_surface(&self.qh, ());
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Overlay, "yggdrasil-confirm".into(), &self.qh, id);
        // no anchor: centred on the screen
        let (cw, ch) = self.zoomed(confirm::WIDTH, confirm::HEIGHT);
        layer.set_size(cw, ch);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind: Kind::Confirm,
            output,
            wl,
            layer: Some(layer),
            w: cw,
            h: ch,
            want: (cw, ch),
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
    }

    /// The countdown ended: `go` does it (yggdrasil-logout closes the programs first), else nothing happens.
    fn end_confirm(&mut self, go: bool) {
        let Some(c) = self.confirm.take() else { return };
        if let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Confirm) {
            let s = self.take_surf(i);
            s.destroy();
        }
        if go {
            run(&["yggdrasil-logout", c.verb()]);
        }
        self.dirty = true;
    }

    /// Apps were installed or removed, or icon files added or replaced: read the apps again (the start menu, search and the dock
    /// follow), and draw the icons again from their files.
    fn apps_or_icons_changed(&mut self, c: appwatch::Changed) {
        if c.apps {
            *self.model.apps = apps::load_all(&self.assets.fonts);
            self.model.proton_vpn = vpn::wanted(&self.model.apps, &yggdrasil_conf::bar_hidden::load());
            self.dirty = true;
        }
        if c.icons {
            self.assets.icons.clear();
            self.dirty = true;
        }
    }

    /// Has the start menu's icons drawn before it is opened: once the panel stands, and again when the apps, the menu or its size
    /// are others.
    fn icons_ahead(&mut self) {
        let Some(scale) = self.surfs.iter().find(|s| s.drawn.shown.is_some()).map(|s| self.scale_of(s)) else { return };
        let m = &self.model;
        let key = drawn::Key::new().add((&m.apps, &m.pinned, m.conf.start_theme, scale)).done();
        if std::mem::replace(&mut self.icons_for, key) != key {
            for (name, size) in shell::start_icons(m) {
                self.assets.icons.ahead(name, (size * scale) as u32);
            }
        }
    }

    /// Loads the fonts again when another one was chosen, or a font package was installed or removed, since they were loaded.
    fn fonts_again(&mut self) {
        let sig = yggdrasil_conf::fonts::signature();
        if sig == self.assets.font_sig {
            return;
        }
        if let Some(f) = paint::Fonts::load() {
            self.assets.fonts = f;
            // (another font may have the letters of other names)
            *self.model.apps = apps::load_all(&self.assets.fonts);
            self.assets.font_sig = sig;
            self.model.notifs.unmeasure();
            self.toasts_changed();
            self.dirty = true;
        }
    }

    /// Once a second while the countdown runs: draw the seconds left, or go ahead when they ran out.
    /// A file in the settings folder was written, replaced or removed: take up what it holds now.
    fn config_changed(&mut self, name: &str) {
        if matches!(name, "panel.conf" | "dock" | yggdrasil_conf::wallpapers::FILE) && self.saver.open() {
            // what was changed here a moment ago is not in it yet: read now, it would be taken back until it is
            if !self.saver.changed.iter().any(|n| n == name) {
                self.saver.changed.push(name.to_string());
            }
            return;
        }
        match name {
            // Settings > Appearance and the rest: how the bar and the dock look
            "panel.conf" => {
                let old = self.model.conf;
                self.model.conf = PanelConf::load();
                // Settings > Accessibility: high contrast and reduce motion from now on (the icons' cache keeps each colour apart)
                paint::set_access(&self.model.conf);
                let c = &self.model.conf;
                if c.own_wallpaper != old.own_wallpaper
                    || c.dock_pos != old.dock_pos
                    || c.layout != old.layout
                    || c.taskbar_edge != old.taskbar_edge
                    || c.taskbar_autohide != old.taskbar_autohide
                    || c.dock_autohide != old.dock_autohide
                {
                    // the wallpaper surface comes or goes, the dock or the taskbar moves to another edge, or the bar and the dock
                    // make way for the taskbar (or the other way round)
                    self.built = false;
                }
                // (surfaces that are made anew have the new size: asked for by a taskbar still at its old edge, it would be a mistake)
                if self.built && paint::zoom(&self.model.conf) != paint::zoom(&old) {
                    self.rezoom();
                }
                if self.model.conf.own_wallpaper != old.own_wallpaper {
                    self.slideshow_update(); // the slideshow runs only while the panel draws the wallpaper
                    self.look_goes_by(true);
                }
                // pop-ups switched off: the ones on screen go too, as a question's would stay
                if old.notify_toasts && !self.model.conf.notify_toasts {
                    self.toasts = Default::default();
                    self.toasts_changed();
                }
                // Settings: calm mode with the power saver, wanted now or not any more
                if self.model.conf.calm_with_saver != old.calm_with_saver {
                    self.saver_is(self.power_saver);
                }
                // an end of Do not disturb that has passed, or that Settings' switch left behind, goes
                self.expire_dnd();
                self.model.notifs.dnd = notify::Dnd::of(&self.model.conf);
                self.read_clock(); // 24 or 12 hours
                self.dirty = true;
            }
            // Settings > Appearance > Notifications: an app muted while its pop-up is on screen, quiet hours that are now
            "notifications.conf" => self.hush_toasts(),
            // Settings > Appearance: a picture of one's own on the start button, or the logo again
            yggdrasil_conf::start_picture::NAME => {
                if self.assets.icons.read_start_picture(&yggdrasil_conf::start_picture::path()) {
                    self.dirty = true;
                }
            }
            // Agora pinned or unpinned an app
            "dock" => {
                let pinned = pins::pinned();
                if pinned != self.model.pinned {
                    self.model.pinned = pinned;
                    self.dirty = true;
                }
            }
            // Settings > Appearance: what the bar does not show (the add-ons are read again on their own thread)
            yggdrasil_conf::bar_hidden::FILE => {
                let wanted = vpn::wanted(&self.model.apps, &yggdrasil_conf::bar_hidden::load());
                self.dirty |= std::mem::replace(&mut self.model.proton_vpn, wanted) != wanted;
            }
            // light or dark, the colour scheme, the accent colour, the icon pack
            "appearance.conf" => {
                if paint::refresh_colours() {
                    self.dirty = true;
                }
                // the system font (Settings > Appearance > Font)
                self.fonts_again();
                let dark = system_dark();
                if dark != self.model.dark {
                    self.model.dark = dark;
                    self.dirty = true;
                }
                let pack = paint::selected_icon_theme();
                if pack != self.icon_pack {
                    self.icon_pack = pack.clone();
                    // Minos's icon for the new pack (its own, the pack's file manager's, or our logo)
                    let _ = std::process::Command::new("liki-minos-icon").status();
                    self.assets.icons.set_pack(pack.as_deref());
                    if let Some(w) = &self.appwatch {
                        w.set_icon_themes(self.assets.icons.theme_dirs());
                    }
                    self.dirty = true;
                }
                self.look_goes_by(true);
            }
            // Settings > Displays: another main display (the dock, notifications and menus move there)
            yggdrasil_conf::display::FILE => {
                let c = yggdrasil_conf::display::load();
                if c != self.main_choice {
                    hand_main_display_to_login_screen(c.as_ref());
                    self.main_choice = c;
                    self.built = false;
                }
            }
            // Settings > Displays: the screens that tile
            "tiling" => {
                let tiling = yggdrasil_conf::tiling::outputs();
                if tiling != self.tiling {
                    self.tiling = tiling;
                    self.built = false;
                }
            }
            // the wallpaper chosen (here, in Settings, or by the slideshow)
            "wallpaper" => {
                if yggdrasil_conf::wallpaper() != self.slide_set {
                    self.slideshow_restart(); // chosen by hand: the slideshow counts its time from now
                }
                self.wallpaper_changed();
                self.look_goes_by(yggdrasil_conf::wallpaper() != self.slide_set);
            }
            // folders of my own and the slideshow (here or in Settings)
            yggdrasil_conf::wallpapers::FILE => {
                self.model.fylgja.wall_conf = yggdrasil_conf::wallpapers::Settings::load();
                if matches!(self.popup, Some(Popup { kind: PopupKind::Fylgja(_), .. })) {
                    self.list_wallpapers();
                }
                self.slideshow_update();
                self.look_goes_by(true);
                self.dirty = true;
            }
            // the weather's place, by which the wallpaper's sun goes
            "weather.json" => {
                self.light_tick();
                self.look_at_the_sun();
            }
            // Settings > Displays > Window zones: the mice are watched only while zones are on, and a sheet goes with them
            "zones.conf" => {
                let on = zones::on();
                self.zone_spotter.set_on(on);
                if !on && matches!(self.popup, Some(Popup { kind: PopupKind::Zones(_), .. })) {
                    self.close_popup();
                }
            }
            _ => {}
        }
    }

    /// The pictures the notch's Wallpaper section offers: the built-in folders' and my own folders' (those that are there). It shows
    /// what is known of them, and the folders are read again meanwhile.
    fn list_wallpapers(&mut self) {
        self.offered.look(&self.model.fylgja.wall_conf, false);
        self.offer_wallpapers();
    }

    fn offer_wallpapers(&mut self) {
        let fy = &mut self.model.fylgja;
        (*fy.walls, fy.wall_names) = self.offered.pictures(&fy.wall_conf);
        fy.wall_gone = self.offered.gone(&fy.wall_conf);
        fy.wall_page = if fy.wall_page_goes {
            fylgja::page_of(&fy.walls, fy.wall_current.as_deref())
        } else {
            fy.wall_page.min(fy.walls.len().div_ceil(fylgja::WALL_PAGE).max(1) - 1)
        };
    }

    /// A folder of pictures was read.
    fn folder_news(&mut self, news: offered::Read) {
        if self.offered.hear(news) && matches!(self.popup, Some(Popup { kind: PopupKind::Fylgja(_), .. })) {
            self.offer_wallpapers();
            self.dirty = true;
        }
        if self.slide_waits.is_some() && self.offered.slideshow_is_read(&self.model.fylgja.wall_conf) {
            self.slideshow_change();
        }
    }

    /// Another picture was chosen: the notch marks it and the wallpaper follows (a screen that had no wallpaper, because none was
    /// chosen, gets one, and the other way round). The same one chosen again is tried again if it could not be shown.
    fn wallpaper_changed(&mut self) {
        let cur = yggdrasil_conf::wallpaper().map(std::path::PathBuf::from);
        // (at every choice: the one that could not be shown may be chosen again after another one)
        let again = self.walls.try_again();
        if cur == self.model.fylgja.wall_current {
            self.dirty |= again;
            return;
        }
        let drawn_here = self.model.conf.own_wallpaper || yggdrasil_conf::own_session();
        if drawn_here && cur.is_some() != self.surfs.iter().any(|s| s.kind == Kind::Wallpaper) {
            self.built = false;
        }
        self.model.fylgja.wall_current = cur;
        self.dirty = true;
    }

    /// Changes wallpapers.conf from the notch: the notch shows it at once, the file is written (Settings follows it), and the
    /// slideshow takes it up.
    fn change_wallpapers(&mut self, f: impl FnOnce(&mut yggdrasil_conf::wallpapers::Settings)) {
        let was = self.model.fylgja.wall_conf.clone();
        f(&mut self.model.fylgja.wall_conf);
        let now = self.model.fylgja.wall_conf.clone();
        self.saver.save("the wallpaper settings were", move || now.save(&was));
        self.list_wallpapers();
        self.slideshow_update();
        self.dirty = true;
    }

    /// Starts, moves or stops the wallpaper slideshow's timer after its settings changed (and once at start). Turned on, or
    /// given another time, it counts from now; at start it goes on from where it was, so a picture that came due while the panel
    /// was not running comes at once. Off (or while the panel does not draw the wallpaper) there is no timer.
    fn slideshow_update(&mut self) {
        let c = &self.model.fylgja.wall_conf;
        let on = c.slideshow && (self.model.conf.own_wallpaper || yggdrasil_conf::own_session());
        let seen = (on, c.every);
        let before = self.slide_seen.replace(seen);
        self.slide_waits = None;
        if !on {
            if let Some((_, token)) = self.slide_timer.take() {
                if let Some(h) = &self.handle {
                    h.remove(token);
                }
            }
            return;
        }
        let mut place = slideshow::Place::load();
        if place.last == 0 || before.is_some_and(|b| b != seen) {
            place.last = slideshow::now();
            place.save();
        }
        self.slideshow_arm(slideshow::due(place.last, c.every));
    }

    /// The slideshow counts its time from now (a picture was chosen by hand).
    fn slideshow_restart(&mut self) {
        if self.slide_timer.is_none() {
            return;
        }
        self.slide_waits = None;
        let mut place = slideshow::Place::load();
        place.last = slideshow::now();
        place.save();
        self.slideshow_arm(slideshow::due(place.last, self.model.fylgja.wall_conf.every));
    }

    /// Sets the slideshow's timer for `at` (seconds since 1970), making it the first time.
    fn slideshow_arm(&mut self, at: i64) {
        if self.slide_timer.is_none() {
            self.slide_timer = self.wall_clock_timer(State::slideshow_fire);
        }
        if let Some((t, _)) = &self.slide_timer {
            t.arm(at);
        }
    }

    /// A timer on the wall clock that calls `fire` each time it is up; it is not armed yet.
    fn wall_clock_timer(&self, fire: fn(&mut State)) -> Option<(slideshow::Timer, calloop::RegistrationToken)> {
        let timer = slideshow::Timer::new().ok()?;
        let source = calloop::generic::Generic::new(timer.poll_fd().ok()?, calloop::Interest::READ, calloop::Mode::Level);
        let token = self.handle.as_ref()?.insert_source(source, move |_, fd, st: &mut State| {
            slideshow::take(fd);
            fire(st);
            Ok(calloop::PostAction::Continue)
        });
        Some((timer, token.ok()?))
    }

    /// The slideshow's timer fired: the next picture, unless it is not time yet (the clock was set) or a game runs.
    fn slideshow_fire(&mut self) {
        let c = &self.model.fylgja.wall_conf;
        let now = slideshow::now();
        let due = slideshow::due(slideshow::Place::load().last, c.every);
        let game = now >= due && slideshow::game_running();
        match (slideshow::on_fire(now, due, game), self.slide_waits) {
            (slideshow::Fire::Wait(at), _) => {
                self.slide_waits = None;
                self.slideshow_arm(at);
            }
            // (they have had their time; or the clock was set back since)
            (slideshow::Fire::Change, Some(until)) if now >= until || until > now + slideshow::FOLDERS_WAIT => self.slideshow_change(),
            (slideshow::Fire::Change, Some(until)) => self.slideshow_arm(until),
            // its folders are read again, and it changes when all have answered (folder_news)
            (slideshow::Fire::Change, None) => {
                self.offered.look(c, true);
                self.slide_waits = Some(now + slideshow::FOLDERS_WAIT);
                self.slideshow_arm(now + slideshow::FOLDERS_WAIT);
            }
        }
    }

    /// Puts up the slideshow's next picture, from the folders that have answered.
    fn slideshow_change(&mut self) {
        self.slide_waits = None;
        let (mut place, now) = (slideshow::Place::load(), slideshow::now());
        let pool = self.offered.slideshow(&self.model.fylgja.wall_conf);
        let current = yggdrasil_conf::wallpaper().map(std::path::PathBuf::from);
        if let Some((pick, shown)) = slideshow::next(&pool, &place.shown, current.as_deref(), slideshow::roll()) {
            let pick = pick.display().to_string();
            if yggdrasil_conf::set_wallpaper(&pick).is_ok() {
                self.slide_set = Some(pick);
                place.shown = shown;
            }
        }
        place.last = now;
        place.save();
        self.wallpaper_changed();
        self.slideshow_arm(slideshow::due(now, self.model.fylgja.wall_conf.every));
    }

    fn tick_confirm(&mut self) {
        let Some(c) = self.confirm else { return };
        if c.expired() {
            self.end_confirm(true);
        } else if let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Confirm) {
            self.confirm_at = Instant::now();
            self.relight(i);
            // (it sends only what is news: the time left, every ten seconds)
            self.a11y_sync();
        }
    }

    /// Takes the pop-up away when its timer ran out and nothing newer replaced it.
    fn hide_osd(&mut self, gen: u64) {
        if gen != self.osd_gen {
            return;
        }
        if let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Osd) {
            let s = self.take_surf(i);
            s.destroy();
        }
        self.osd = None;
    }

    /// A notification arrived from an app or from the security monitor (or an app asked to take one away).
    fn on_notif(&mut self, msg: notify::NMsg) {
        match msg {
            notify::NMsg::New(n) => {
                self.take_in(*n);
            }
            notify::NMsg::Alert(n, kept) => {
                if self.take_in(*n) {
                    self.model.notifs.save(Some(kept));
                }
            }
            notify::NMsg::Close(id) => self.remove_notif(id, 3),
            notify::NMsg::Gone(sender) => {
                // its questions are ordinary notifications from now on: a pop-up that had its ordinary time goes at once, another
                // (its program only sent it and ended) when it had
                let rules = NotifyRules::load();
                for id in self.model.notifs.sender_gone(&sender) {
                    if self.toasts.is_up(id) {
                        self.time_toast(id);
                    } else if !self.model.notifs.get(id).is_some_and(|n| self.pops_up(&rules, n)) {
                        self.toasts.remove(id);
                    }
                }
                self.toasts_changed();
            }
        }
    }

    /// Keeps a notification in the list and pops it up; false when the list has no place for this one.
    fn take_in(&mut self, n: notify::Notif) -> bool {
        let (id, asker) = (n.id, n.asks.clone());
        // the app is noted so Settings can offer to mute it
        let key = n.group_key();
        yggdrasil_conf::notifyrules::remember_app(&key, if n.app.is_empty() { &key } else { &n.app });
        let pops = self.model.conf.notify_toasts && n.urgency > 0 && self.pops_up(&NotifyRules::load(), &n);
        self.toasts_stale |= asker.is_some();
        // a question whose text alone changed (a counter does that all the time) keeps its pop-up as it is, unheard, and one
        // that was closed stays closed
        let goes_on = self.model.notifs.get(id).is_some_and(|old| notify::same_question(old, &n));
        self.model.notifs.add(n);
        if self.model.notifs.get(id).is_none() {
            // the list is full of questions, so this one can never be answered: its program is told (4: no reason of the others)
            notify::emit_closed(id, asker.as_ref(), 4);
            self.toasts.remove(id);
        } else if pops {
            if !goes_on {
                self.toasts.add(id);
            }
        } else if self.toasts.is_up(id) {
            // a question on screen that its app changed into something that does not pop up now
            self.time_toast(id);
        } else {
            self.toasts.remove(id);
        }
        self.toasts_changed();
        self.model.notifs.get(id).is_some()
    }

    /// Takes a notification away for good (reason 2: the user did it, 3: the app asked) and tells its app.
    fn remove_notif(&mut self, id: u32, reason: u32) {
        if let Some(n) = self.model.notifs.remove(id) {
            notify::emit_closed(id, n.asks.as_ref(), reason);
        }
        self.toasts.remove(id);
        self.toasts_changed();
    }

    /// The pop-ups changed: the places are given out again, a new one is heard, and the surface follows.
    fn toasts_changed(&mut self) {
        if !self.toasts_pass {
            self.toasts.may_stay();
        }
        let typing = self.reply.as_ref().filter(|r| r.typing).map(|r| r.id);
        let (room, fonts) = (self.toast_room(), &self.assets.fonts);
        let new = self.toasts.fill(&self.model.notifs, typing, room, |n| notify::toast_heights(n, fonts));
        self.hold_toast(self.toast_held.filter(|id| self.toasts.is_up(*id)));
        // one that comes is heard, and several at once as one
        if let Some(n) = new.last().and_then(|id| self.model.notifs.get(*id)).filter(|_| self.model.conf.notify_sound) {
            if let Some(cmd) = notify::sound_command(&n.sound, notify::sound_player()) {
                run(&cmd.iter().map(String::as_str).collect::<Vec<_>>());
            }
        }
        self.sync_toasts();
        self.dirty = true;
    }

    /// How high the pop-ups' surface is, in its own units: as the compositor said, or will say, which keeps it off the bars.
    fn toast_room(&self) -> f32 {
        let is = self.surfs.iter().find(|s| s.kind == Kind::Toast && s.configured).map(|s| s.h);
        let will_be = || {
            let out = self.dock_output()?;
            let bars = self.reserved(out);
            Some(self.area_of(out)?.3.saturating_sub(bars.top + bars.bottom + TOAST_MARGIN as u32))
        };
        is.or_else(will_be).map_or(f32::MAX, |h| h as f32 / paint::zoom(&self.model.conf))
    }

    /// Whether pop-up `id` stays by itself: a question that waits.
    fn toast_stays(&self, id: u32) -> bool {
        !self.toasts_pass && self.model.notifs.get(id).is_some_and(|n| n.asks.is_some())
    }

    /// Starts the timer of pop-up `id` for what is left of its time, if it is on screen and does not stay by itself.
    fn time_toast(&self, id: u32) {
        let Some(n) = self.model.notifs.get(id).filter(|_| !self.toast_stays(id)) else { return };
        let Some(left) = self.toasts.left(id, notify::toast_time(n), Instant::now()) else { return };
        self.hide_toast_in(id, left);
    }

    fn hide_toast_in(&self, id: u32, time: Duration) {
        let tx = self.toast_hide_tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(time);
            let _ = tx.send(id);
        });
    }

    /// The pointer is on this pop-up now, or on none.
    fn hold_toast(&mut self, id: Option<u32>) {
        if std::mem::replace(&mut self.toast_held, id) != id {
            self.let_toasts_go();
        }
    }

    /// The pointer went to another pop-up or typing ended: the ones that had their time go in a moment, unless they are held again.
    fn let_toasts_go(&self) {
        let had_its_time = |n: &&notify::Notif| self.toasts.left(n.id, notify::toast_time(n), Instant::now()) == Some(Duration::ZERO);
        let up = self.toasts.up().into_iter().filter(|id| !self.toast_stays(*id));
        up.filter_map(|id| self.model.notifs.get(id)).filter(had_its_time).for_each(|n| self.hide_toast_in(n.id, Duration::from_secs(1)));
    }

    /// The pop-up's time is up: it goes from the screen, but stays in the Notification Center.
    fn hide_toast(&mut self, id: u32) {
        // a question that may stay again, and an earlier timer of one that came again
        let over = self.model.notifs.get(id).and_then(|n| self.toasts.left(id, notify::toast_time(n), Instant::now()));
        if over != Some(Duration::ZERO) || self.toast_stays(id) {
            return;
        }
        // it stays while a reply is typed into it, or the pointer holds it (`let_toasts_go` then)
        // (nor while the keyboard is on the pop-ups)
        let keys = self.keys_at().is_some_and(|i| self.surfs[i].kind == Kind::Toast);
        if keys || self.reply.as_ref().is_some_and(|r| r.id == id && r.typing) || self.toasts.held(id, self.toast_held) {
            return;
        }
        self.toasts.time_up(id, &self.model.notifs);
        self.toasts_changed();
    }

    /// Makes the pop-up surface match the list: one while there is anything to show, none otherwise.
    fn sync_toasts(&mut self) {
        // a reply field whose pop-up went goes with it, and gives the keyboard back
        if self.reply.as_ref().is_some_and(|r| !self.toasts.is_up(r.id)) {
            self.reply_leave();
            self.reply = None;
        }
        let have = self.surfs.iter().position(|s| s.kind == Kind::Toast);
        if self.toasts.up().is_empty() {
            if let Some(i) = have {
                let s = self.take_surf(i);
                s.destroy();
            }
            return;
        }
        if have.is_none() {
            let Some(output) = self.dock_output() else { return };
            let Some(out) = self.outputs.get(&output) else { return };
            let (w, h) = self.zoomed(notify::TOAST_W, notify::surface_h());
            let id = self.next_surf;
            self.next_surf += 1;
            let wl = self.compositor.create_surface(&self.qh, ());
            let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Overlay, "yggdrasil-toast".into(), &self.qh, id);
            layer.set_anchor(Anchor::Bottom | Anchor::Right);
            layer.set_size(w, h);
            layer.set_exclusive_zone(0);
            layer.set_margin(0, TOAST_MARGIN, TOAST_MARGIN, 0);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            wl.commit();
            self.surfs.push(Surf {
                id,
                kind: Kind::Toast,
                output,
                wl,
                layer: Some(layer),
                w,
                h,
                want: (w, h),
                gap: 0,
                configured: false,
                bufs: vec![],
                hits: vec![],
                hover: None,
                frac: None,
                fscale: 0.0,
                stamp: None,
                seen: Default::default(),
                drawn: Default::default(),
                hides: vec![],
            });
        }
    }

    /// Asks for the keyboard on the pop-ups' surface (`on`), or gives it back. A click on the reply field cannot take it by itself
    /// (the surface asked for none when the click came), so the surface asks for it exclusively, which hands it over at once,
    /// and then on demand: a click on a window takes it back as from any window. Given back, the compositor returns it to the
    /// window that had it.
    fn toast_keyboard(&mut self, on: bool) {
        if let Some(s) = self.surfs.iter().find(|s| s.kind == Kind::Toast) {
            self.surf_keyboard(s, on);
        }
    }

    fn surf_keyboard(&self, s: &Surf, on: bool) {
        let Some(layer) = &s.layer else { return };
        if on {
            layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            s.wl.commit();
            layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
        } else {
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        }
        s.wl.commit();
        let _ = self.conn.flush();
    }

    /// The surface the keyboard is on (barkeys.rs).
    fn keys_at(&self) -> Option<usize> {
        let at = self.keys.as_ref()?;
        self.surfs.iter().position(|s| s.id == at.surf)
    }

    /// The parts the keyboard goes to, in this order: the pop-ups, the dock or taskbar, and the bar, on the screen that is in use
    /// where there are several.
    fn keys_parts(&self) -> Vec<usize> {
        let here = self.screen_in_use();
        let find = |of: fn(Kind) -> bool| {
            let all = || self.surfs.iter().enumerate().filter(|(_, s)| of(s.kind));
            all().find(|(_, s)| Some(s.output) == here).or_else(|| all().next()).map(|(i, _)| i)
        };
        let kinds: [fn(Kind) -> bool; 3] =
            [|k| k == Kind::Toast, |k| matches!(k, Kind::Dock | Kind::Taskbar), |k| matches!(k, Kind::Bar { .. })];
        kinds.into_iter().filter_map(find).collect()
    }

    /// Win + B: the keyboard goes to the first part there is, or from the one it is on to the next.
    fn keys_start(&mut self) {
        if self.keys_at().is_some() {
            self.keys_part(false);
        } else {
            self.at_focus(State::keys_first);
        }
    }

    /// The keyboard goes to the first part there is.
    fn keys_first(&mut self) {
        // (asked for twice before the compositor answered)
        if self.keys_at().is_some() {
            return self.keys_part(false);
        }
        if self.popup.is_some() {
            self.close_popup();
        }
        self.reply_leave();
        // a dock or taskbar that hides comes out, and stays while the keyboard is on it (`check_dock_peek`)
        let there = self.surfs.iter().any(|s| matches!(s.kind, Kind::Dock | Kind::Taskbar));
        let may = |o: &u32| !self.windows_layout() || !self.covered.contains(o);
        if let Some(out) = self.dock_output().filter(|o| !there && may(o)) {
            self.slides_out(Some((out, None)));
            self.build_surfaces();
        }
        if let Some(i) = self.keys_parts().first() {
            self.keys_go(*i);
        }
    }

    fn keys_part(&mut self, back: bool) {
        let parts = self.keys_parts();
        let Some(at) = self.keys_at().and_then(|i| parts.iter().position(|p| *p == i)) else { return };
        self.keys_go(parts[(at + if back { parts.len() - 1 } else { 1 }) % parts.len()]);
        if let Some(k) = self.keys.as_mut().filter(|_| back) {
            k.place = usize::MAX; // from behind: its last one
        }
    }

    fn keys_go(&mut self, i: usize) {
        let old = self.keys_at().filter(|o| *o != i);
        // (first, so that the old surface's leaving is not the end of it)
        self.keys = Some(barkeys::At::new(self.surfs[i].id));
        self.surf_keyboard(&self.surfs[i], true);
        if let Some(o) = old {
            self.surf_keyboard(&self.surfs[o], false);
            self.relight(o);
        }
        self.dirty = true;
    }

    /// The keyboard goes back to the window that had it.
    fn keys_end(&mut self) {
        if let Some(i) = self.keys_at() {
            self.surf_keyboard(&self.surfs[i], false);
            self.relight(i);
        }
        if self.keys.take().is_some() {
            self.dirty = true;
            self.let_toasts_go();
        }
    }

    /// What the keys stop at on surface `i`, in order.
    fn keys_stops(&self, i: usize) -> Vec<Action> {
        use barkeys::Along;
        let c = &self.model.conf;
        let down = match self.surfs[i].kind {
            Kind::Dock => c.dock_pos.vertical(),
            Kind::Taskbar => c.taskbar_edge.vertical(),
            Kind::Toast => return barkeys::stops(&self.surfs[i].hits, Along::Cards),
            _ => false,
        };
        barkeys::stops(&self.surfs[i].hits, if down { Along::Down } else { Along::Across })
    }

    /// After the surfaces were drawn: the keyboard stands on something that is there. Its surface may be new, or what it was on went.
    fn keys_follow(&mut self) {
        let Some(at) = self.keys.clone() else { return };
        let Some(i) = self.keys_at() else {
            self.keys = None;
            return;
        };
        let stops = self.keys_stops(i);
        let place = match at.on.as_ref().and_then(|on| stops.iter().position(|a| a == on)) {
            Some(place) => place,
            None if stops.is_empty() => return,
            None => at.place.min(stops.len() - 1),
        };
        let now = barkeys::At { surf: at.surf, on: Some(stops[place].clone()), place };
        if now != at {
            // (one that has just come out was not on the screen when it asked for the keyboard)
            if at.on.is_none() {
                self.surf_keyboard(&self.surfs[i], true);
            }
            self.keys = Some(now);
            self.relight(i);
            self.dirty = true;
        }
    }

    /// A key (pressed at `at`) with the keyboard on a pop-up, the dock or the bar.
    fn keys_key(&mut self, key: u32, shift: bool, at: Instant) {
        let (Some(i), Some(now)) = (self.keys_at(), self.keys.clone()) else { return };
        let stops = self.keys_stops(i);
        match barkeys::step(key, shift, now.place, stops.len()) {
            barkeys::Step::To(place) => {
                self.keys = stops.get(place).map(|on| barkeys::At { on: Some(on.clone()), place, ..now });
                self.relight(i);
                self.dirty = true;
            }
            barkeys::Step::Part { back } => self.keys_part(back),
            barkeys::Step::Press => self.keys_press(i, now.on, false, at),
            barkeys::Step::Menu => self.keys_press(i, now.on, true, at),
            barkeys::Step::Leave => self.keys_end(),
            barkeys::Step::Nothing => {}
        }
    }

    /// Presses what the keyboard is on, or opens its menu, as the pointer's left and right buttons do.
    fn keys_press(&mut self, i: usize, on: Option<Action>, menu: bool, at: Instant) {
        let Some(h) = on.and_then(|on| self.surfs[i].hits.iter().position(|h| h.action == on)) else { return };
        let hit = self.surfs[i].hits[h].clone();
        let out = self.surfs[i].output;
        // a question takes a key as it takes a click: only once it could be read where it is (and it has no menu)
        if let Some(part) = notify::toast_part(&hit.action) {
            if !menu {
                self.if_taken(i, &part, at, move |st| {
                    st.keys_end();
                    st.click_output = Some(out);
                    st.click(hit.action);
                });
            }
            return;
        }
        let along = (hit.rect.0 + hit.rect.2 / 2.0) / self.scale_of(&self.surfs[i]);
        let app = self.dock_item_at(i, Some(h));
        if menu && app.is_none() && !matches!(hit.action, Action::Workspace(_) | Action::Desktops | Action::Tray(_)) {
            return;
        }
        self.keys_end();
        self.click_output = Some(out);
        match hit.action {
            Action::Tray(key) => self.tray_click(&key, if menu { "ContextMenu" } else { "Activate" }, self.under_bar(along, out)),
            action if !menu => self.click(action),
            action => match (action, app) {
                (_, Some((id, along))) => self.open_dock_menu(&id, along, out),
                (Action::Workspace(w), _) => self.open_workspace_menu(w, along, out),
                _ => self.open_workspace_menu(self.model.status.current, along, out),
            },
        }
    }

    /// The reply field of pop-up `id` was clicked: typing goes there (what was typed before is kept).
    fn reply_start(&mut self, id: u32) {
        if !self.model.notifs.get(id).is_some_and(|n| n.takes_reply()) {
            return;
        }
        let text = self.reply.take().filter(|r| r.id == id).map(|r| r.text).unwrap_or_default();
        self.reply = Some(notify::Reply { id, text, typing: true });
        self.toast_keyboard(true);
        self.dirty = true;
    }

    /// Typing stops going to the reply field (Escape, or the keyboard went elsewhere); the text stays in it.
    fn reply_leave(&mut self) {
        if let Some(r) = self.reply.as_mut().filter(|r| r.typing) {
            r.typing = false;
            self.toast_keyboard(false);
            self.repeat = None;
            self.dirty = true;
            self.let_toasts_go();
        }
    }

    /// Sends what is typed into pop-up `id`'s reply field to its app (NotificationReplied), and the notification is done (closed as
    /// by the user). Nothing happens while the field is empty.
    fn reply_send(&mut self, id: u32) {
        let typed = self.reply.as_ref().filter(|r| r.id == id).map(|r| r.text.clone()).unwrap_or_default();
        let Some(text) = notify::reply_text(&typed) else { return };
        self.reply_leave();
        self.reply = None;
        notify::emit_replied(id, self.model.notifs.get(id).and_then(|n| n.asks.as_ref()), &text);
        self.remove_notif(id, 2);
    }

    /// A key (pressed at `at`) while the reply field has the keyboard: Enter sends, Escape leaves the field, the rest is typed.
    fn reply_key(&mut self, key: u32, at: Instant) {
        let Some(id) = self.reply.as_ref().map(|r| r.id) else { return };
        match key {
            // as a press on a button (`takes`): not to a question that only just became another one, and the text stays
            28 | 96 => {
                let text = self.reply.as_ref().map(|r| r.text.clone());
                if let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Toast) {
                    self.if_taken(i, &notify::NAct::Row(id), at, move |st| {
                        // (not what was typed after the key)
                        if st.reply.as_ref().map(|r| &r.text) == text.as_ref() {
                            st.reply_send(id);
                        }
                    });
                }
            }
            1 => self.reply_leave(),
            _ => {
                let typed = self.xkb.as_ref().map(|x| x.key_get_utf8(xkb::Keycode::new(key + 8))).unwrap_or_default();
                if self.reply.as_mut().is_some_and(|r| r.type_key(key, &typed)) {
                    self.dirty = true;
                }
            }
        }
    }

    /// Whether a held key repeats now: in the start menu, and in a pop-up's reply field.
    fn keys_repeat(&self) -> bool {
        matches!(self.popup, Some(Popup { kind: PopupKind::Start(_), .. }))
            || self.reply.as_ref().is_some_and(|r| r.typing)
            || self.model.notifs.typing().is_some()
            || self.model.fylgja.reminders.typing()
    }

    /// Goes to the app a notification came from: asks it to show what the notification is about (its default
    /// action), then brings its window forward, or starts it. Security alerts open their page in Settings.
    fn open_notification(&mut self, id: u32) {
        let Some(n) = self.model.notifs.get(id).cloned() else { return };
        if n.actions.iter().any(|(k, _)| k == "default") {
            notify::emit_action(id, n.asks.as_ref(), "default");
        }
        if let Some(dev) = n.link.strip_prefix("mount:") {
            run(&open_disk_command(dev));
        } else if reminders::is_one(&n) {
            // it said all there is to it
        } else if updated::is_one(&n) {
            run(&updated::OPEN);
        } else if !n.link.is_empty() {
            run(&["yggdrasil-settings", &n.link]);
        } else if n.app != notify::security_app() {
            self.focus_or_launch(&n);
        }
        self.remove_notif(id, 2);
    }

    fn focus_or_launch(&mut self, n: &notify::Notif) {
        let apps = &self.model.apps;
        let name = n.app.to_lowercase();
        let app = apps::for_app_id(apps, &n.entry)
            .or_else(|| apps.iter().find(|a| [&a.name, &a.plain, &a.id].iter().any(|n| n.to_lowercase() == name)));
        let win = self.model.wins.iter().find(|w| {
            let by_app = app.map(|a| shell::app_of(apps, w).map(|x| x.id == a.id).unwrap_or(false)).unwrap_or(false);
            by_app || (!w.app_id.is_empty() && w.app_id.to_lowercase() == name)
        });
        if let Some(w) = win {
            w.activate(self.seat.as_ref());
        } else if let Some(a) = app {
            apps::launch(a);
        }
    }

    /// Brings Proton VPN's window forward, or starts the app, which then shows it.
    fn show_vpn_app(&self) {
        let apps = &self.model.apps;
        let Some(app) = yggdrasil_conf::proton::VPN_APPS.iter().find_map(|id| apps.iter().find(|a| a.id == *id)) else { return };
        match self.model.wins.iter().find(|w| shell::app_of(apps, w).is_some_and(|a| a.id == app.id)) {
            Some(w) => w.activate(self.seat.as_ref()),
            None => apps::launch(app),
        }
    }

    /// A tray icon was clicked, `at` on the pop-up's surface (`under_bar`): tell its app (the screen position is just under the icon).
    fn tray_click(&mut self, key: &str, kind: &'static str, at: f32) {
        let Some(it) = self.model.tray.iter().find(|t| t.key == key).cloned() else { return };
        let left = self.click_output.or_else(|| self.dock_output()).map_or(0, |o| self.reserved(o).left);
        let (x, y) = ((at * paint::zoom(&self.model.conf)) as i32 + left as i32, shell::bar_h(&self.model.conf) as i32);
        // an item with a dbusmenu gets the desktop's own menu (themed, placed under the bar); the rest are asked to show theirs.
        // A left click opens it too: many apps (Solaar, Sunshine, Vivaldi's background icon) do nothing on Activate, and their
        // menu is what there is to click (as on Windows and in GNOME's tray)
        if (kind == "ContextMenu" || kind == "Activate") && !it.menu_path.is_empty() {
            if let Some(tx) = self.tray_tx.clone() {
                std::thread::spawn(move || match tray::fetch_menu(&it.bus, &it.menu_path) {
                    Some(items) if !items.is_empty() => {
                        let _ = tx.send(tray::TrayMsg::Menu(it.key.clone(), items, at));
                    }
                    _ => tray::call(&it, kind, x, y),
                });
                return;
            }
        }
        tray::call(&it, kind, x, y);
    }

    /// Opens (or replaces) the tray pop-up under the bar.
    fn open_tray_popup(&mut self, pop: trayui::TrayPop) {
        if self.popup.is_some() {
            self.close_popup();
        }
        self.toggle_popup(PopupKind::Tray(pop));
        self.dirty = true;
    }

    /// A row of the tray pop-up was clicked.
    fn tray_row(&mut self, act: trayui::RowAct) {
        use trayui::RowAct;
        match act {
            RowAct::Press(action) => {
                let along = match &self.popup {
                    Some(Popup { kind: PopupKind::Tray(p), .. }) => p.anchor_x,
                    _ => 0.0,
                };
                self.close_popup();
                match action {
                    Action::Tray(key) => self.tray_click(&key, "Activate", along),
                    action => self.click(action),
                }
                // an add-on's card opens at the arrow its pill is behind, not in the corner
                if self.model.hang.is_none() && matches!(self.popup, Some(Popup { kind: PopupKind::Addon(_), .. })) {
                    self.model.hang = Some(taskbar::Hang { edge: TaskbarEdge::Top, along, inset: 0.0 });
                }
            }
            RowAct::Choose(key, id) if key == foldlist::DESKTOPS => {
                self.close_popup();
                self.click(foldlist::desktop_choice(id));
            }
            RowAct::Choose(key, id) if key.starts_with("ws:") => {
                self.close_popup();
                let all = self.model.status.desktops.clone();
                if let Some(d) = key["ws:".len()..].parse::<usize>().ok().and_then(|i| all.get(i)).cloned() {
                    match id {
                        1 => self.asks.tell(move || wm::show_desktop(&d.id)),
                        // its windows move to the desktop before it
                        2 => self.asks.tell(move || wm::remove_desktop(&d.id, &all)),
                        _ => {}
                    }
                }
            }
            RowAct::Choose(key, id) if key == taskbar::MENU => {
                self.close_popup();
                self.taskbar_menu_choose(id);
            }
            RowAct::Choose(key, id) if key.starts_with("dock:") => {
                // where the menu hung: the window list ("Show windows") takes its place
                let anchor = match &self.popup {
                    Some(Popup { kind: PopupKind::Tray(p), .. }) => p.anchor_x,
                    _ => 0.0,
                };
                self.close_popup();
                self.dock_menu_choose(&key["dock:".len()..], id, anchor);
            }
            RowAct::Choose(key, id) => {
                if let Some(it) = self.model.tray.iter().find(|t| t.key == key) {
                    tray::menu_event(&it.bus, &it.menu_path, id);
                }
                self.close_popup();
            }
            RowAct::Sub(id) => {
                if let Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Menu { path, .. }, .. }), .. }) =
                    &mut self.popup
                {
                    path.push(id);
                }
                self.dirty = true;
            }
            RowAct::CloseWin(i) => {
                let only = self.windows_popup_open() && {
                    let items = shell::dock_items(&self.model);
                    items.iter().any(|it| it.wins.contains(&i) && it.wins.len() == 1)
                };
                if let Some(w) = self.model.wins.get(i) {
                    w.proxy.close();
                }
                if only {
                    self.close_popup();
                }
                self.dirty = true;
            }
            RowAct::Window(i) => {
                if let Some(w) = self.model.wins.get(i) {
                    w.activate(self.seat.as_ref());
                }
                self.close_popup();
            }
            RowAct::Back => {
                if let Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Menu { path, .. }, .. }), .. }) =
                    &mut self.popup
                {
                    path.pop();
                }
                self.dirty = true;
            }
        }
    }

    /// Where the pointer is on the open pop-up. Nowhere while it is on the bar: its place there would light a row of the list.
    fn pointer_on_popup(&self) -> (f32, f32) {
        let on = self.pointer_surface.and_then(|i| self.surfs.get(i)).is_some_and(|s| s.kind == Kind::Popup);
        if on {
            self.pointer_pos
        } else {
            (-1.0, -1.0)
        }
    }

    /// A key in the arrow's list or in a menu: to another row, or Enter or Space on the one that is lit.
    fn row_key(&mut self, key: u32, shift: bool) {
        let (pointer, row) = (self.pointer_on_popup(), self.key_row.as_ref());
        let at = self.tray_hits.iter().position(|(rect, act)| trayui::lit(*rect, act, pointer, row));
        if let (28 | 96 | 57, Some(i)) = (key, at) {
            let act = self.tray_hits[i].1.clone();
            self.row_by_key(act);
        } else if let Some(i) = trayui::step(key, shift, at, self.tray_hits.len()) {
            self.key_row = Some(self.tray_hits[i].1.clone());
            self.dirty = true;
        }
    }

    /// A row was chosen by a key or by a screen reader: what opens in the list's place has the keyboard as the list had, for Escape.
    fn row_by_key(&mut self, act: trayui::RowAct) {
        self.tray_row(act);
        self.card_takes_keys();
    }

    /// The card that hangs open has the keyboard, also one that leaves it to the window in front when the pointer opens it.
    fn card_takes_keys(&self) {
        if let Some(s) = self.surfs.iter().find(|s| s.kind == Kind::Popup) {
            s.layer.iter().for_each(|l| l.set_keyboard_interactivity(KeyboardInteractivity::Exclusive));
            s.wl.commit();
        }
    }

    /// A screen reader's click. What it opens has the keyboard, for Escape and for what is typed there: with a real click the
    /// compositor gives it to the card, and here there was none.
    fn reader_click(&mut self, action: Action) {
        let card = |st: &Self| st.surfs.iter().find(|s| s.kind == Kind::Popup).map(|s| s.id);
        let before = card(self);
        let types = matches!(action, Action::Card(shell::CardHit::Field(_)));
        self.click(action);
        if types || card(self) != before {
            self.card_takes_keys();
        }
    }

    /// A place along the bar as one on the pop-up's surface, which starts beside a dock down the left side.
    fn under_bar(&self, along: f32, output: u32) -> f32 {
        along - self.reserved(output).left as f32 / paint::zoom(&self.model.conf)
    }

    /// The list that a button of the bar opens (the arrow, the one desktop where there is no room for all), under that button, or
    /// closed when it is what is open. The button is the one under the pointer, else (a screen reader pressed it) the first there is.
    fn toggle_list(&mut self, button: Action) {
        let at = |i: usize, h: usize| self.surfs[i].hits.get(h).filter(|h| h.action == button).map(|h| (i, h.rect));
        let first = || (0..self.surfs.len()).find_map(|i| (0..self.surfs[i].hits.len()).find_map(|h| at(i, h)));
        let Some((i, rect)) = self.pointer_surface.and_then(|i| at(i, self.surfs[i].hover?)).or_else(first) else { return };
        let bar = &self.surfs[i];
        let mode = match button {
            Action::Fold => trayui::TrayMode::Folded(bar.id),
            _ => {
                let items = foldlist::desktops(&self.model);
                trayui::TrayMode::Menu { key: foldlist::DESKTOPS.into(), items, path: vec![] }
            }
        };
        let anchor_x = self.under_bar((rect.0 + rect.2 / 2.0) / self.scale_of(bar), bar.output);
        self.click_output = Some(bar.output);
        let open = matches!(&self.popup, Some(Popup { kind: PopupKind::Tray(p), .. }) if p.mode.same_list(&mode));
        if open {
            self.close_popup();
        } else {
            self.open_tray_popup(trayui::TrayPop { anchor_x, mode });
        }
    }

    /// Whether the text of an add-on that still counts down is to be seen, on a bar or in the open list.
    fn counts_down(&self) -> bool {
        self.folds.values().any(|f| f.end.counting(self.model.now_secs)) || foldlist::counting(&self.folded_rows(), &self.model)
    }

    /// The rows of the list behind a bar's arrow; none while it is not open.
    fn folded_rows(&self) -> Vec<foldlist::Row> {
        match &self.popup {
            Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Folded(bar), .. }), .. }) => {
                self.rows_behind(*bar)
            }
            _ => vec![],
        }
    }

    fn rows_behind(&self, bar: usize) -> Vec<foldlist::Row> {
        self.folds.get(&bar).map(|f| foldlist::rows(f.end.folded(), &self.model)).unwrap_or_default()
    }

    /// The person cleared these from the list: their apps are told, and their pop-ups go.
    fn cleared(&mut self, gone: Vec<notify::Notif>) {
        for n in gone {
            notify::emit_closed(n.id, n.asks.as_ref(), 2);
            self.toasts.remove(n.id);
        }
        self.toasts_changed();
    }

    /// Something in the notification list was clicked.
    fn notif_act(&mut self, act: notify::NAct) {
        use notify::NAct;
        match act {
            NAct::Toggle(key) => self.model.notifs.toggle_group(&key),
            NAct::Open(id) => {
                self.open_notification(id);
                self.close_popup();
            }
            NAct::Whole(id) => {
                self.model.notifs.toggle_whole(id);
                self.whole_at = Some((Instant::now(), self.pointer_pos));
            }
            NAct::Dismiss(id) => self.remove_notif(id, 2),
            NAct::ClearGroup(key) => {
                let gone = self.model.notifs.clear_group(&key);
                self.cleared(gone);
            }
            NAct::ClearAll => {
                let gone = self.model.notifs.clear_all();
                self.cleared(gone);
            }
            NAct::Button(id, i) => {
                self.click(Action::ToastButton(id, i));
                return;
            }
            NAct::ToggleDnd => {
                // by hand: on until turned off, and off ends a Focus
                let on = !self.model.conf.notify_dnd;
                self.change_dnd(|c| c.set_dnd(on));
            }
            NAct::Focus => self.change_dnd(|c| c.start_focus(notify::now_secs(), c.focus_minutes)),
            NAct::MoveFocus(later) => self.change_dnd(|c| c.move_focus(notify::now_secs(), later)),
            NAct::Reply(id) => {
                if self.model.notifs.type_reply(id) {
                    self.list_keyboard();
                }
            }
            NAct::Send(id) => self.list_send(id),
            NAct::Row(_) => return,
        }
        self.dirty = true;
    }

    /// The open list is typed into: it keeps the keyboard, and the notch, open only as long as the pointer is on it, stays.
    fn list_keyboard(&mut self) {
        if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
            st.pinned = true;
        }
        if let Some(s) = self.surfs.iter().find(|s| s.kind == Kind::Popup) {
            s.layer.iter().for_each(|l| l.set_keyboard_interactivity(KeyboardInteractivity::Exclusive));
            s.wl.commit();
        }
    }

    /// The reminders whose time has come are told of, each once.
    fn remind(&mut self) {
        let now = self.clock_shown;
        let due = self.model.fylgja.reminders.due(now);
        if due.is_empty() {
            return;
        }
        for r in due {
            self.take_in(reminders::notice(&r, now, self.model.conf.clock_24h));
        }
        // (in the list's file before it is out of the reminders': a crash in between would lose it)
        self.saver.flush();
        self.model.fylgja.reminders.told();
        self.dirty = true;
    }

    /// Something of the reminders in Today was clicked.
    fn remind_act(&mut self, act: reminders::Act) {
        use reminders::Act;
        let h24 = self.model.conf.clock_24h;
        let r = &mut self.model.fylgja.reminders;
        match act {
            Act::Field => r.on = Some(reminders::On::Field),
            Act::Keep if r.keep(clock::now(), h24) => {}
            // (it is no reminder yet: typing goes on)
            Act::Keep => r.on = Some(reminders::On::Field),
            Act::Change(id) => r.change(id),
            Act::Remove(id) => r.remove(id),
            Act::Page(by) => r.page = r.page().saturating_add_signed(by as isize).min(r.pages() - 1),
        }
        if r.typing() {
            self.list_keyboard();
        }
        self.dirty = true;
    }

    /// A key while Fylgja shows Today: whether it was the reminders' (`Reminders::key`).
    fn remind_key(&mut self, key: u32) -> bool {
        let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup else { return false };
        if !fylgja::titles(st) || st.section != fylgja::TODAY {
            return false;
        }
        let held = |name| self.xkb.as_ref().is_some_and(|x| x.mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE));
        // (Ctrl + C and the like type nothing)
        let typed = match &self.xkb {
            Some(x) if ![xkb::MOD_NAME_CTRL, xkb::MOD_NAME_ALT, xkb::MOD_NAME_LOGO].into_iter().any(held) => {
                x.key_get_utf8(xkb::Keycode::new(key + 8))
            }
            _ => String::new(),
        };
        let r = &mut self.model.fylgja.reminders;
        match r.key(key, &typed, clock::now(), self.model.conf.clock_24h) {
            reminders::Key::Took => st.focus = None,
            reminders::Key::Title => st.focus = Some(fylgja::TODAY),
            // from a row, the other keys do what they do on the title
            reminders::Key::Not if !r.typing() => {
                r.on = None;
                return false;
            }
            reminders::Key::Not => return true,
        }
        if self.model.fylgja.reminders.typing() {
            self.list_keyboard();
        }
        self.dirty = true;
        true
    }

    /// Sends what is typed into the reply field of `id` in the open list, as `reply_send` does from a pop-up.
    fn list_send(&mut self, id: u32) {
        let typed = self.model.notifs.reply.as_ref().filter(|r| r.id == id).and_then(|r| notify::reply_text(&r.text));
        let Some(text) = typed else { return };
        notify::emit_replied(id, self.model.notifs.get(id).and_then(|n| n.asks.as_ref()), &text);
        self.remove_notif(id, 2);
    }

    /// A key (pressed at `at`) while a reply field in the open list is typed into: Enter sends, Escape stops typing with the keyboard
    /// still on the field, the rest is typed. Whether it was the field's (Tab goes on through the list).
    fn list_reply_key(&mut self, id: u32, key: u32, at: Instant) -> bool {
        match key {
            fylgja::TAB => {
                self.model.notifs.go(id, notify::On::Reply);
                return false;
            }
            1 => self.model.notifs.go(id, notify::On::Reply),
            28 | 96 => {
                let text = self.model.notifs.reply.as_ref().map(|r| r.text.clone());
                let sent = self.if_shown(&notify::NAct::Send(id), at, move |st| {
                    // (not what was typed after the key)
                    if st.model.notifs.reply.as_ref().map(|r| &r.text) == text.as_ref() {
                        st.list_send(id);
                        st.dirty = true;
                    }
                });
                if !sent {
                    // (out of sight: the list shows it first)
                    self.model.notifs.type_reply(id);
                }
            }
            _ => {
                let typed = self.xkb.as_ref().map(|x| x.key_get_utf8(xkb::Keycode::new(key + 8))).unwrap_or_default();
                if let Some(r) = &mut self.model.notifs.reply {
                    r.type_key(key, &typed);
                }
            }
        }
        self.dirty = true;
        true
    }

    /// Starts Fylgja sliding down (`opening`) or back up. Its pictures follow the screen (`step`); it ends by the clock (`end_slide`).
    fn start_anim(&mut self, opening: bool) {
        if paint::reduce_motion() {
            // reduce motion: no slide, it is open or gone at once
            self.fy_anim = None;
            self.fy_pull = None;
            if !opening {
                self.close_popup();
            }
            self.dirty = true;
            return;
        }
        self.fy_anim = Some((Instant::now(), opening));
        self.dirty = true;
    }

    /// The slide has had its time, whether or not a screen showed it: the card hangs, or has gone.
    fn end_slide(&mut self) {
        if let Some((_, false)) = self.fy_anim.take() {
            self.close_popup();
        }
        self.dirty = true;
    }

    /// How far down Fylgja hangs now: 1 when settled, between 0 and 1 while it slides.
    fn fy_slide(&self) -> f32 {
        if let Some((_, f, _)) = self.fy_pull {
            return f;
        }
        match self.fy_anim {
            Some((t, true)) => fylgja::ease(self.now.at.saturating_duration_since(t).as_millis()),
            Some((t, false)) => 1.0 - fylgja::ease(self.now.at.saturating_duration_since(t).as_millis()),
            None => 1.0,
        }
    }

    /// A finger came down on the notch: Fylgja opens under it, hanging as far as the finger pulls (it stays open when the finger
    /// leaves the bar, unlike the pointer's resting open).
    fn start_pull(&mut self, y: f32) {
        self.tab_on = false;
        self.click_output = Some(self.tab_output);
        self.toggle_popup(PopupKind::Fylgja(fylgja::FyState { open: true, pinned: true, ..Default::default() }));
        if matches!(self.popup, Some(Popup { kind: PopupKind::Fylgja(_), .. })) {
            self.fy_anim = None;
            self.fy_pull = Some((y, 0.0, false));
            self.dirty = true;
        }
    }

    /// The pulling finger moved: the card follows it.
    fn pull_moved(&mut self, y: f32) {
        let Some((y0, _, moved)) = self.fy_pull else { return };
        let h = match &self.popup {
            Some(Popup { kind: PopupKind::Fylgja(st), .. }) => fylgja::card_size(&self.model, st).1.max(1.0),
            _ => return,
        };
        self.fy_pull = Some((y0, ((y - y0) / h).clamp(0.0, 1.0), moved || (y - y0).abs() > 8.0));
        self.dirty = true;
    }

    /// The pulling finger lifted: past a third of the card (or a tap) the card settles open, otherwise it goes back up; either
    /// way it carries on from where the finger left it.
    fn pull_released(&mut self) {
        let Some((_, f, moved)) = self.fy_pull.take() else { return };
        if !matches!(self.popup, Some(Popup { kind: PopupKind::Fylgja(_), .. })) {
            return; // closed meanwhile (Escape)
        }
        let ms = |left: f32| Duration::from_millis((fylgja::SLIDE_MS as f32 * (1.0 - left.clamp(0.0, 1.0).cbrt())) as u64);
        let settle = !moved || f >= 0.3;
        if settle {
            self.start_anim(true);
        } else {
            self.retract_fylgja();
        }
        if !paint::reduce_motion() {
            self.fy_anim = Some(if settle {
                // ease(t) = f: t = SLIDE_MS * (1 - cbrt(1 - f))
                (Instant::now().checked_sub(ms(1.0 - f)).unwrap_or_else(Instant::now), true)
            } else {
                // 1 - ease(t) = f: t = SLIDE_MS * (1 - cbrt(f))
                (Instant::now().checked_sub(ms(f)).unwrap_or_else(Instant::now), false)
            });
        }
        self.dirty = true;
    }

    /// The mouse was used: the keyboard's focus ring, on the notch's titles or in the notification list, goes until a key is
    /// pressed again (as desktops show focus).
    fn notch_mouse(&mut self) {
        let title = match &mut self.popup {
            Some(Popup { kind: PopupKind::Fylgja(st), .. }) => st.focus.take().is_some(),
            Some(Popup { kind: PopupKind::Centre(st), .. }) => st.on.take().is_some(),
            _ => false,
        };
        if self.model.notifs.leave() || title {
            self.dirty = true;
        }
    }

    /// Closes Fylgja by sliding it back up into the bar.
    fn retract_fylgja(&mut self) {
        if !matches!(self.popup, Some(Popup { kind: PopupKind::Fylgja(_), .. })) {
            return;
        }
        if matches!(self.fy_anim, Some((_, false))) {
            return;
        }
        self.cancel_voice();
        self.tab_on = false;
        self.start_anim(false);
    }

    /// The bar's black tab widens to the card's width while Fylgja is open (and slides with it).
    fn sync_notch(&mut self) {
        let slide = self.fy_slide();
        let (open, w) = match &self.popup {
            Some(Popup { kind: PopupKind::Fylgja(st), .. }) if fylgja::visible(&self.model, st) => {
                (true, 150.0 + (fylgja::card_size(&self.model, st).0 - 150.0) * slide)
            }
            _ => (false, 0.0),
        };
        let (tab, focus) = match &self.popup {
            Some(Popup { kind: PopupKind::Fylgja(st), .. }) if fylgja::titles(st) => (Some(st.section), st.focus),
            _ => (None, None),
        };
        if tab != Some(fylgja::TODAY) {
            // typing goes to the reminders only while they show
            self.model.fylgja.reminders.on = None;
        }
        // looking at the notification list reads it; one just opened shows a question that waits
        let list = tab == Some(fylgja::NOTIFS)
            || (self.model.conf.notify_pane && matches!(self.popup, Some(Popup { kind: PopupKind::Calendar { .. }, .. })))
            || matches!(self.popup, Some(Popup { kind: PopupKind::Centre(_), .. }));
        if list && !self.list_shown {
            self.model.notifs.opened();
        } else if !list && self.list_shown {
            self.model.notifs.closed();
        }
        self.list_shown = list;
        if list && self.model.notifs.unread_count() > 0 {
            self.model.notifs.mark_read();
            self.dirty = true;
        }
        // the Stats readings are taken only while that section is showing
        self.stats_wanted.store(tab == Some(fylgja::STATS), Ordering::Relaxed);
        if self.model.notch_open != open || self.model.notch_w != w || self.model.notch_tab != tab || self.model.notch_focus != focus {
            self.model.notch_open = open;
            self.model.notch_w = w;
            self.model.notch_tab = tab;
            self.model.notch_focus = focus;
        }
    }

    /// Right click (or a finger held) on a dock app: its menu beside the dock.
    fn open_dock_menu(&mut self, app_id: &str, x: f32, output: u32) {
        if self.popup.is_some() {
            self.close_popup();
        }
        let items = shell::dock_items(&self.model);
        let running = items.iter().find(|i| i.app_id == app_id).map(|i| !i.wins.is_empty()).unwrap_or(false);
        let pinned = self.model.pinned.iter().any(|p| p == app_id);
        let menu = if app_id == shell::TRASH_ID {
            trash_menu_items(self.model.trash_full, self.model.conf.layout.empty_trash_label())
        } else if yggdrasil_conf::guest::of(app_id).is_some() {
            guest_menu_items()
        } else {
            dock_menu_items(running, pinned, self.windows_layout())
        };
        self.click_output = Some(output);
        self.toggle_popup(PopupKind::Tray(trayui::TrayPop {
            anchor_x: x,
            mode: trayui::TrayMode::Menu { key: format!("dock:{app_id}"), items: menu, path: vec![] },
        }));
        self.dirty = true;
    }

    /// Right click on the taskbar's empty part: its menu, where it was clicked.
    fn open_taskbar_menu(&mut self) {
        if self.popup.is_some() {
            self.close_popup();
        }
        let items = taskbar::menu_items(&self.model.conf, taskbar::on_path(taskbar::TASK_MANAGER));
        let anchor_x = self.pointer_pos.0;
        self.toggle_popup(PopupKind::Tray(trayui::TrayPop {
            anchor_x,
            mode: trayui::TrayMode::Menu { key: taskbar::MENU.into(), items, path: vec![] },
        }));
        self.dirty = true;
    }

    /// An entry of the taskbar's menu was chosen (its edges are there only while it is unlocked); the edge and the lock are
    /// remembered in panel.conf, as Settings writes them.
    fn taskbar_menu_choose(&mut self, id: i32) {
        match taskbar::menu_choice(id) {
            Some(taskbar::MenuChoice::TaskManager) => open_task_manager(),
            Some(taskbar::MenuChoice::Settings) => run(&["setsid", "-f", "yggdrasil-settings", "appearance:taskbar"]),
            Some(taskbar::MenuChoice::Edge(e)) => self.change_taskbar(|c| c.taskbar_edge = e),
            Some(taskbar::MenuChoice::Lock) => self.change_taskbar(|c| c.taskbar_locked = !c.taskbar_locked),
            None => {}
        }
    }

    /// The power saver is in use, or is not (`calm::watch`): calm mode follows it.
    fn saver_is(&mut self, on: bool) {
        self.power_saver = on;
        let mut c = self.model.conf;
        c.saver_is(on);
        if c.calm != self.model.conf.calm {
            self.change_conf(|c| c.saver_is(on));
        }
    }

    /// Changes the settings here and in panel.conf (there only what `f` changes, so what Settings wrote meanwhile stays).
    fn change_conf(&mut self, f: impl FnOnce(&mut PanelConf)) {
        let was = self.model.conf;
        f(&mut self.model.conf);
        let now = self.model.conf;
        self.saver.save("the settings were", move || now.save(&was));
    }

    /// A save is done: with the last one, the files that changed meanwhile are read.
    fn saved(&mut self) {
        if !self.saver.open() {
            for name in std::mem::take(&mut self.saver.changed) {
                self.config_changed(&name);
            }
        }
    }

    /// Changes the taskbar's settings; a new edge builds the surfaces again.
    fn change_taskbar(&mut self, f: impl FnOnce(&mut PanelConf)) {
        let before = self.model.conf.taskbar_edge;
        self.change_conf(f);
        if self.model.conf.taskbar_edge != before {
            self.built = false;
        }
        self.dirty = true;
    }

    /// Right click on a desktop in the bar: its menu.
    fn open_workspace_menu(&mut self, index: usize, x: f32, output: u32) {
        if self.popup.is_some() {
            self.close_popup();
        }
        let many = self.model.status.desktops.len() > 1;
        let mk = |id: i32, label: &str, enabled: bool| tray::MenuItem {
            id,
            label: label.into(),
            enabled,
            separator: false,
            checked: None,
            children: vec![],
        };
        let items = vec![mk(1, &format!("Switch to desktop {}", index + 1), true), mk(2, &format!("Remove desktop {}", index + 1), many)];
        self.click_output = Some(output);
        self.toggle_popup(PopupKind::Tray(trayui::TrayPop {
            anchor_x: self.under_bar(x, output),
            mode: trayui::TrayMode::Menu { key: format!("ws:{index}"), items, path: vec![] },
        }));
        self.dirty = true;
    }

    /// An entry of a dock app's menu was chosen; `anchor` is where the menu hung.
    fn dock_menu_choose(&mut self, app_id: &str, choice: i32, anchor: f32) {
        if app_id == shell::TRASH_ID {
            match choice {
                1 => self.click_dock(app_id),
                6 => run(&EMPTY_TRASH_COMMAND),
                _ => {}
            }
            self.dirty = true;
            return;
        }
        match choice {
            5 => {
                if let Some(out) = self.click_output.or_else(|| self.dock_output()) {
                    self.open_windows_popup(app_id, anchor, out);
                }
            }
            1 => {
                if let Some(app) = self.model.apps.iter().find(|a| a.id == app_id) {
                    apps::launch(app);
                }
            }
            2 => {
                let items = shell::dock_items(&self.model);
                if let Some(item) = items.iter().find(|i| i.app_id == app_id) {
                    for &i in &item.wins {
                        self.model.wins[i].proxy.close();
                    }
                }
            }
            4 => {
                let cmd = app_settings_command(app_id);
                run(&cmd.iter().map(String::as_str).collect::<Vec<_>>());
            }
            3 => {
                let on = !self.model.pinned.iter().any(|p| p == app_id);
                self.model.pinned = pins::with(std::mem::take(&mut self.model.pinned), app_id, on);
                let id = app_id.to_string();
                self.saver.save("the dock's list was", move || pins::set_pinned(&id, on).map_err(|e| e.to_string()));
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn windows_popup_open(&self) -> bool {
        matches!(self.popup, Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Windows { .. }, .. }), .. }))
    }

    /// Open the list of a dock app's windows beside the dock.
    fn open_windows_popup(&mut self, app_id: &str, x: f32, output: u32) {
        if self.popup.is_some() {
            return;
        }
        let items = shell::dock_items(&self.model);
        let Some(item) = items.iter().find(|i| i.app_id == app_id) else { return };
        if item.wins.is_empty() {
            return;
        }
        // a picture of each window, in the background (the cards show the app's icon until it arrives): the standard capture
        // protocols, refreshed while the card is open. A minimized window is asked once: it is not drawn, so its last picture
        // stays as it is (the card dims it under its tag)
        // the list grows with the text size: so do its pictures
        let scale = self.outputs.get(&output).map(|o| o.scale).unwrap_or(1).max(1) as f32 * paint::zoom(&self.model.conf);
        let (bw, bh) = previews::thumb_box();
        let (bw, bh) = ((bw * scale.max(1.0)) as u32, (bh * scale.max(1.0)) as u32);
        let wants: Vec<capture::Want> = item
            .wins
            .iter()
            .filter_map(|&i| self.model.wins.get(i))
            .filter(|w| w.uuid.starts_with("wlr-"))
            .map(|w| capture::Want { key: w.uuid.clone(), app_id: w.app_id.clone(), title: w.title.clone(), once: w.minimized() })
            .collect();
        let tx = self.thumb_tx.clone();
        self.click_output = Some(output);
        self.toggle_popup(PopupKind::Tray(trayui::TrayPop { anchor_x: x, mode: trayui::TrayMode::Windows { app_id: app_id.to_string() } }));
        previews::spawn_pictures(wants, bw, bh, move |k, p| {
            let _ = tx.send((k, p));
        });
        self.dirty = true;
    }

    /// Pointer moves while the window list is open: leaving the card (and its margin) closes it.
    fn preview_pointer_moved(&mut self) -> bool {
        if !self.windows_popup_open() {
            return false;
        }
        let on_popup = self.pointer_surface.and_then(|i| self.surfs.get(i)).map(|s| s.kind == Kind::Popup).unwrap_or(false);
        if on_popup {
            if !self.on_the_way(self.pointer_pos) {
                // leaving it closes the list after a moment, not at once
                if self.preview_close.is_none() {
                    self.preview_close = Some(Instant::now() + Duration::from_millis(400));
                }
            } else {
                self.preview_close = None;
            }
        }
        false
    }

    /// Whether a place on the pop-up is safe ground of the open window list: the card and the icon it came from (both widened), and
    /// everything between them, so a diagonal move from the icon to the card never crosses outside it.
    fn on_the_way(&self, at: (f32, f32)) -> bool {
        self.model.hang.is_some_and(|hang| hang.safe(self.popup_card, at, 40.0, 70.0))
    }

    /// Every popup surface goes (there should only ever be one; a second one left behind was invisible and took the clicks).
    fn drop_popup_surfaces(&mut self) {
        while let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Popup) {
            let s = self.take_surf(i);
            s.destroy();
        }
    }

    fn close_popup(&mut self) {
        self.thumbs.clear(); // pictures of windows are not kept
        previews::end_round();
        self.fy_anim = None;
        if matches!(self.popup, Some(Popup { kind: PopupKind::Fylgja(_), .. })) {
            self.cancel_voice();
        }
        self.tab_on = false;
        self.drop_popup_surfaces();
        self.popup = None;
        self.model.notifs.closed();
        self.list_shown = false;
        self.covered_stale = true;
        self.fy_active.store(false, Ordering::Relaxed);
        self.dirty = true;
    }

    /// A window came forward while a list or card was open (Alt+Tab, a program that opens one): it closes. It asks for the keyboard as
    /// long as it is there and would take it back with its next picture, and the window in front would hear nothing. The window
    /// zones and Snap Assist place windows, which changes the one in front: they stay.
    fn leave_popup(&mut self) {
        let left = self.popup_left.take().is_some();
        if left && self.popup.as_ref().is_some_and(|p| !matches!(p.kind, PopupKind::Zones(_) | PopupKind::Assist(_))) {
            self.close_popup();
        }
    }

    /// The wheel: another month in the calendar (+1 is the next), or a few rows down the app list.
    fn step_month(&mut self, by: i32) {
        let max = self.start_max;
        let pointer = self.pointer_pos;
        // turning the wheel while Fylgja is sliding back up means "stay": bring it down again
        if matches!(self.fy_anim, Some((_, false))) && matches!(self.popup, Some(Popup { kind: PopupKind::Fylgja(_), .. })) {
            self.start_anim(true);
        }
        self.notch_mouse();
        match self.popup.as_mut().map(|p| &mut p.kind) {
            Some(PopupKind::Calendar { .. }) if self.model.conf.notify_pane && pointer.1 >= self.pane_top => self.model.notifs.wheel(by),
            Some(PopupKind::Calendar { offset, .. }) => *offset = (*offset + by).clamp(-1200, 1200),
            Some(PopupKind::Fylgja(st)) => {
                if !st.open {
                    st.open = true; // the wheel opens the full notch at its first section
                    st.section = 0;
                } else if st.section == fylgja::NOTIFS && self.pointer_pos.1 > 40.0 {
                    // over the list the wheel scrolls it; over the section titles it changes section
                    self.model.notifs.wheel(by);
                } else {
                    st.section = (st.section as i32 + by).clamp(0, fylgja::SECTIONS.len() as i32 - 1) as usize;
                }
            }
            Some(PopupKind::Start(st)) => {
                let on = self.start_parts.scrolled_at(pointer);
                st.scroll_by(on, if on == startmenu::Scrolls::Pins { by } else { by * 3 }, &self.start_parts, max);
            }
            Some(PopupKind::Assist(a)) => assist::scroll(a, by, self.assist_area),
            // the wheel turns quick settings' pages of tiles
            Some(PopupKind::Quick(st)) => {
                st.tiles = (st.tiles as i32 + by).clamp(0, quick::tile_pages(&self.model) as i32 - 1) as usize;
            }
            // the notification centre: over the month another month, elsewhere the list
            Some(PopupKind::Centre(st)) => {
                if self.centre_month.is_some_and(|c| quick::over(pointer, c)) {
                    st.offset = (st.offset + by).clamp(-1200, 1200);
                } else {
                    self.model.notifs.wheel(by);
                }
            }
            Some(PopupKind::Tray(_)) | Some(PopupKind::Addon(_)) | Some(PopupKind::Zones(_)) | None => return,
        }
        self.dirty = true;
    }

    /// The pointer moved or arrived while Fylgja is open: leaving the card closes it (true then),
    /// unless a shortcut opened it.
    fn fylgja_pointer_moved(&mut self) -> bool {
        let pinned = match &self.popup {
            Some(Popup { kind: PopupKind::Fylgja(st), .. }) => st.pinned,
            _ => return false,
        };
        let on_popup = self.pointer_surface.and_then(|i| self.surfs.get(i)).map(|s| s.kind == Kind::Popup).unwrap_or(false);
        let (cx, cy, cw, ch) = self.popup_card;
        let (px, py) = self.pointer_pos;
        // judged against the settled card: while it slides down its bottom edge is still near the top,
        // and a pointer resting lower in the bar would close it before it ever showed
        let _ = cy;
        // a card with nothing to show (the media stopped while it rested open) is no card: the popover goes at once
        if !pinned && on_popup && cw <= 0.0 {
            self.close_popup();
            return true;
        }
        if !pinned && on_popup && cw > 0.0 && (px < cx - 6.0 || px > cx + cw + 6.0 || py > ch + 6.0) {
            self.retract_fylgja();
            return true;
        }
        false
    }

    /// While a volume slider is held: follow the pointer (no more often than every 30 ms; `force` sends the last one).
    fn drag_apply(&mut self, force: bool) {
        let Some((who, rect)) = self.drag.clone() else { return };
        let percent = (((self.pointer_pos.0 - rect.0) / rect.2) * 100.0).round().clamp(0.0, 100.0) as u32;
        if percent == self.drag_sent.1 || (!force && self.drag_sent.0.elapsed() < Duration::from_millis(30)) {
            return;
        }
        self.drag_sent = (std::time::Instant::now(), percent);
        self.slide_to(&who, percent);
        self.dirty = true;
    }

    /// Night Light's settings were changed in the notch: hand them to its thread, which writes them a moment later.
    fn night_changed(&mut self) {
        let _ = self.night_tx.send(nightlight::Cmd::Set(self.model.fylgja.night.clone()));
        self.dirty = true;
    }

    /// A slider was set to `percent`: a volume, or Night Light's temperature. Shown at once; the next reading confirms it.
    fn slide_to(&mut self, who: &fylgja::Slider, percent: u32) {
        if *who == fylgja::Slider::Night {
            let span = nightlight::MAX_TEMP - nightlight::MIN_TEMP;
            let temp = (nightlight::MIN_TEMP + (span * percent / 100 + 50) / 100 * 100).min(nightlight::MAX_TEMP);
            if temp != self.model.fylgja.night.temp {
                self.model.fylgja.night.temp = temp;
                self.night_changed();
            }
            return;
        }
        fylgja::set_volume(who, percent);
        let snap = &mut self.model.fylgja.snap;
        match *who {
            fylgja::Slider::Night => {}
            fylgja::Slider::Brightness => self.model.fylgja.quick.brightness = Some(percent),
            fylgja::Slider::Master => snap.master = snap.master.map(|(_, m)| (percent, m)),
            fylgja::Slider::App(id) => {
                if let Some(a) = snap.apps.iter_mut().find(|a| a.id == id) {
                    a.percent = percent;
                }
            }
        }
        self.dirty = true;
    }

    /// Something in Fylgja was clicked; `x` is where, for the volume sliders.
    fn fylgja_act(&mut self, hit: fylgja::FHit, x: f32) {
        use fylgja::FAct;
        match hit.act {
            FAct::Expand => {
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.open = true;
                    st.section = 0;
                    self.dirty = true;
                }
            }
            FAct::Prev | FAct::PlayPause | FAct::Next => {
                if let Some(m) = &self.model.fylgja.media {
                    let what = match hit.act {
                        FAct::Prev => "Previous",
                        FAct::Next => "Next",
                        _ => "PlayPause",
                    };
                    self.players.press(&m.bus, what);
                }
            }
            FAct::Slide(who) => {
                let percent = (((x - hit.rect.0) / hit.rect.2) * 100.0).round().clamp(0.0, 100.0) as u32;
                self.slide_to(&who, percent);
                self.dirty = true;
            }
            FAct::Notif(a) => self.notif_act(a),
            FAct::Wall(p) => {
                let _ = yggdrasil_conf::set_wallpaper(&p.display().to_string());
                self.wallpaper_changed();
                // chosen by hand: the slideshow counts its time from now
                self.slideshow_restart();
            }
            FAct::WallPage(by) => {
                let pages = self.model.fylgja.walls.len().div_ceil(fylgja::WALL_PAGE).max(1) as i32;
                self.model.fylgja.wall_page = (self.model.fylgja.wall_page as i32 + by).rem_euclid(pages) as usize;
                self.model.fylgja.wall_page_goes = false;
                self.dirty = true;
            }
            FAct::WallMenu(menu) => {
                self.list_wallpapers(); // (which of my folders are there)
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.wall_menu = if st.wall_menu == Some(menu) { None } else { Some(menu) };
                }
                self.dirty = true;
            }
            FAct::WallMenuClose => {
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.wall_menu = None;
                }
                self.dirty = true;
            }
            FAct::Slideshow => self.change_wallpapers(|c| c.slideshow = !c.slideshow),
            FAct::Every(m) => {
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.wall_menu = None;
                }
                self.change_wallpapers(|c| c.every = m);
            }
            FAct::RemoveFolder(f) => self.change_wallpapers(|c| c.remove_folder(&f)),
            FAct::InSlideshow(f) => self.change_wallpapers(|c| {
                let on = c.in_slideshow(f.as_deref());
                c.set_in_slideshow(f.as_deref(), !on);
            }),
            FAct::AddFolder => {
                // the file chooser is a window of its own: the notch steps aside for it (and gives the keyboard back)
                self.close_popup();
                fylgja::add_folder();
            }
            FAct::TopToggle => {
                self.model.fylgja.top_ram = !self.model.fylgja.top_ram;
                self.dirty = true;
            }
            FAct::TaskManager => {
                self.close_popup();
                open_task_manager();
            }
            FAct::Remind(act) => self.remind_act(act),
            FAct::SpeedTest => {
                stats::run_speedtest(self.model.fylgja.speed.clone());
                self.dirty = true;
            }
            FAct::Wifi => {
                let on = !self.model.fylgja.snap.wifi.as_ref().map(|w| w.0).unwrap_or(false);
                if let Some(w) = &mut self.model.fylgja.snap.wifi {
                    w.0 = on;
                    self.fy_wishes.0 = Some(fylgja::Wish::new(on, std::time::Instant::now()));
                    run(&["nmcli", "radio", "wifi", if on { "on" } else { "off" }]);
                }
                self.dirty = true;
            }
            FAct::Bt => {
                let on = !self.model.fylgja.snap.bt.as_ref().map(|b| b.0).unwrap_or(false);
                if let Some(b) = &mut self.model.fylgja.snap.bt {
                    b.0 = on;
                    self.fy_wishes.1 = Some(fylgja::Wish::new(on, std::time::Instant::now()));
                    run(&["bluetoothctl", "power", if on { "on" } else { "off" }]);
                }
                self.dirty = true;
            }
            FAct::WifiMore | FAct::BtMore => {
                run(&["setsid", "-f", "yggdrasil-settings", if hit.act == FAct::WifiMore { "network" } else { "bluetooth" }]);
                self.close_popup();
            }
            FAct::Mute => {
                run(&["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
                let snap = &mut self.model.fylgja.snap;
                snap.master = snap.master.map(|(p, m)| (p, !m));
                self.dirty = true;
            }
            FAct::Picker => {
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.picker = !st.picker;
                    st.night = false;
                    self.dirty = true;
                }
            }
            FAct::Night => {
                let on = !self.model.fylgja.snap.night;
                let _ = self.night_tx.send(nightlight::Cmd::Toggle(on));
                self.model.fylgja.snap.night = on;
                if !self.model.fylgja.night.schedule {
                    self.model.fylgja.night.light = on;
                }
                self.dirty = true;
            }
            FAct::NightMore | FAct::NightClose => {
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.night = hit.act == FAct::NightMore && !st.night;
                    st.picker = false;
                    self.dirty = true;
                }
                // Settings may have changed them
                if hit.act == FAct::NightMore {
                    self.model.fylgja.night = nightlight::load();
                }
            }
            FAct::NightSettings => {
                run(&["setsid", "-f", "yggdrasil-settings", "displays"]);
                self.close_popup();
            }
            FAct::Dark => {
                let dark = !self.model.dark;
                fylgja::set_dark(dark);
                self.model.dark = dark;
                self.dirty = true;
            }
            FAct::Mixer => {
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.mixer = !st.mixer;
                    self.dirty = true;
                }
            }
            FAct::PickerClose => {
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.picker = false;
                    self.dirty = true;
                }
            }
            FAct::Sink(name) => {
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.picker = false;
                }
                run(&["pactl", "set-default-sink", &name]);
                self.model.fylgja.snap.default_sink = name;
                self.dirty = true;
            }
            FAct::Start(a) => self.start_act(a),
            FAct::Quick(q) => self.quick_act(q),
        }
    }

    /// The Folders theme: a folder opens to the side while the pointer is on it, and closes when it is on something else.
    fn start_hover(&mut self) {
        // (a finger opens one with a tap: on its way over the list it scrolls)
        if self.finger_down() {
            return;
        }
        let (px, py) = self.pointer_pos;
        let over = shell::start_hit_at(&self.start_hits, px, py).cloned();
        let Some(Popup { kind: PopupKind::Start(st), .. }) = &mut self.popup else { return };
        let on_side = self.start_parts.side.is_some_and(|r| quick::over((px, py), r));
        let cat = shell::folder_after_hover(over.as_ref(), st.power_open, st.cat, on_side);
        if cat != st.cat {
            st.cat = cat;
            st.sub_scroll = 0;
            self.dirty = true;
        }
    }

    /// Something in the start menu was chosen.
    fn start_act(&mut self, act: shell::StartAct) {
        use shell::{PowerAct, StartAct};
        match act {
            StartAct::Launch(id) => {
                if let Some(app) = self.model.apps.iter().find(|a| a.id == id) {
                    apps::launch(app);
                }
            }
            StartAct::Folder(i) => {
                if let Some(Popup { kind: PopupKind::Start(st), .. }) = &mut self.popup {
                    st.cat = Some(i);
                    st.sub_scroll = 0;
                }
                self.dirty = true;
                return;
            }
            StartAct::TogglePower => {
                if let Some(Popup { kind: PopupKind::Start(st), .. }) = &mut self.popup {
                    st.power_open = !st.power_open;
                    if st.power_open {
                        // one thing open at a time: a folder that opened on the pointer's way here is put away
                        st.cat = None;
                    }
                }
                self.dirty = true;
                return;
            }
            // the power choices' own edge: nothing behind it is clicked, and the choices stay
            StartAct::Cover => return,
            StartAct::Power(p) => match p {
                PowerAct::Lock => run(&["loginctl", "lock-session"]),
                PowerAct::Sleep => sleep::go("suspend"),
                PowerAct::Hibernate => sleep::go("hibernate"),
                // asks first, with a countdown
                PowerAct::Logout | PowerAct::Restart | PowerAct::Shutdown => self.start_confirm(p),
            },
        }
        self.close_popup();
    }

    /// Window zones: open the sheet for the window in front (a drag reached the notch, or Super+Shift+Z), on the screen it is on.
    fn zones_open(&mut self, mode: zones::Mode) {
        if let Some(Popup { kind: PopupKind::Zones(_), .. }) = self.popup {
            if mode == zones::Mode::Pick {
                self.close_popup();
            }
            return;
        }
        self.asks.ask(
            move || zones::begin(mode),
            |st, sheet| match sheet {
                Some(sess) => st.zones_sheet(sess),
                None => zones::note("no window in front to place"),
            },
        );
    }

    /// The sheet for this window.
    fn zones_sheet(&mut self, sess: zones::Session) {
        let mode = sess.mode;
        // (asked for twice before the compositor answered, or dropped since)
        if matches!(self.popup, Some(Popup { kind: PopupKind::Zones(_), .. })) || mode == zones::Mode::Drag && !self.zone_spotter.held() {
            return;
        }
        zones::note(&format!("sheet open ({mode:?}) for {} on {}", sess.address, sess.monitor.name));
        if self.popup.is_some() {
            self.close_popup();
        }
        self.click_output = self.outputs.iter().find(|(_, o)| o.name == sess.monitor.name).map(|(k, _)| *k);
        self.toggle_popup(PopupKind::Zones(sess));
        self.dirty = true;
    }

    /// While a window is dragged: light the zone under the pointer (one question to the compositor a tick; the drop is the
    /// button's release, `zones_button_seen`). The sheet shows that zone, not the pointer, so it is drawn again only when the
    /// pointer goes to another zone (it was drawn, with the bar and the dock, on every tick the pointer moved).
    fn zones_follow(&mut self) {
        if self.pointer_asked.go() {
            self.asks.ask(zones::cursor, |st, at| {
                st.pointer_asked.back();
                at.into_iter().for_each(|at| st.zones_light(at));
            });
        }
    }

    /// The sheet, while a window is dragged over it.
    fn dragged_over(&self) -> Option<&zones::Session> {
        match &self.popup {
            Some(Popup { kind: PopupKind::Zones(z), .. }) if z.mode == zones::Mode::Drag => Some(z),
            _ => None,
        }
    }

    /// The pointer is there while a window is dragged over the sheet.
    fn zones_light(&mut self, g: (f64, f64)) {
        let Some(Popup { kind: PopupKind::Zones(z), .. }) = &mut self.popup else { return };
        if z.mode != zones::Mode::Drag {
            return;
        }
        let p = zones::to_surface(z, g);
        let hover = zones::hit_at(&self.zone_hits, p);
        if z.pointer != Some(p) {
            z.pointer = Some(p);
            z.moved = Instant::now();
        } else if z.moved.elapsed() > zones::STALE {
            // no drop came (the release went unseen): put the sheet away rather than follow the pointer for ever
            zones::note("no drop seen for 8 s: sheet put away");
            self.close_popup();
            return;
        }
        if hover != z.hover {
            z.hover = hover;
            self.dirty = true;
        }
    }

    /// The mouse's devices said something (a press or a release), or were opened again: once the left button is up while a window
    /// is dragged on the sheet, that is the drop, over the zone under the pointer. The release wakes the panel; nothing asks the
    /// button in between.
    fn zones_button_seen(&mut self) {
        if self.zone_spotter.held() {
            return;
        }
        if self.dragged_over().is_none() {
            return;
        }
        // where the pointer is as the button comes up (the last 30 ms tick may have seen it a zone away)
        self.asks.ask(zones::cursor, |st, at| {
            let Some(z) = st.dragged_over() else { return };
            let hover = at.map(|g| zones::hit_at(&st.zone_hits, zones::to_surface(z, g))).unwrap_or(z.hover);
            zones::note(&format!("drop seen by the panel: the left button came up over {hover:?}"));
            st.zones_dropped(hover);
        });
    }

    /// The drag ended (the button came up): the window goes to the zone it was let go over, if any, then Snap Assist.
    fn zones_dropped(&mut self, hit: Option<(usize, usize)>) {
        zones::note(&format!("dropped on {hit:?}"));
        let Some(Popup { kind: PopupKind::Zones(z), .. }) = &self.popup else { return };
        let z = z.clone();
        self.close_popup();
        if let Some(hit) = hit {
            self.zones_placed(z, hit, Duration::from_millis(60));
        }
    }

    /// A window went into a zone: it is put there (after `wait`: a dropped window is first put down where it was let go), and the
    /// layout's other zones are offered to the other windows on that screen (Snap Assist).
    fn zones_placed(&mut self, z: zones::Session, hit: (usize, usize), wait: Duration) {
        let zz = z.clone();
        self.asks.tell(move || {
            std::thread::sleep(wait);
            zones::apply(&zz, hit);
        });
        if !wait.is_zero() {
            // a drop: Snap Assist covers the screen, so it waits until the pointer has been back on the dragged app for a moment
            // (an app that drags itself, like VS Code, otherwise never hears the drag ended and picks the window up again)
            self.assist_after = Some((z, hit, Instant::now() + Duration::from_millis(350)));
            return;
        }
        self.assist_open(z, hit);
    }

    /// Snap Assist for the zones left in `z`'s layout after `hit`, if there are windows to offer.
    fn assist_open(&mut self, z: zones::Session, hit: (usize, usize)) {
        self.asks.ask(
            move || assist::begin(&z, hit),
            |st, offer| {
                // (not in place of something opened meanwhile)
                if let Some(a) = offer.filter(|_| st.popup.is_none()) {
                    st.click_output = st.outputs.iter().find(|(_, o)| o.name == a.monitor.name).map(|(k, _)| *k);
                    st.toggle_popup(PopupKind::Assist(a));
                    st.dirty = true;
                }
            },
        );
    }

    /// Snap Assist: window `w` goes into the zone whose turn it is; the overlay closes when nothing is left to offer.
    fn assist_take(&mut self, w: usize) {
        let Some(Popup { kind: PopupKind::Assist(a), .. }) = &mut self.popup else { return };
        let Some(((address, rect), more)) = a.take(w) else { return };
        self.asks.tell(move || zones::place(&address, rect));
        if !more {
            self.close_popup();
        }
        self.dirty = true;
    }

    /// Snap Assist's keys: arrows and Tab move between tiles, Enter places, Escape stops (handled before this).
    fn assist_key(&mut self, key: u32) {
        let cols =
            self.assist_hits.first().map(|(r0, _)| self.assist_hits.iter().filter(|(r, _)| r.1 == r0.1).count()).unwrap_or(1).max(1) as i32;
        let Some(Popup { kind: PopupKind::Assist(a), .. }) = &mut self.popup else { return };
        match key {
            28 | 96 => {
                let sel = a.sel;
                self.assist_take(sel);
                return;
            }
            15 | 106 => a.step(1),
            105 => a.step(-1),
            108 => a.step(cols),
            103 => a.step(-cols),
            _ => return,
        }
        // keep the chosen tile in view
        let (sel, shown) = (a.sel as i32, self.assist_hits.len() as i32);
        let first = a.scroll as i32 * cols;
        if sel < first {
            a.scroll = (sel / cols) as usize;
        } else if shown > 0 && sel >= first + shown {
            a.scroll = ((sel - shown) / cols + 1) as usize;
        }
        self.dirty = true;
    }

    /// The add-ons as their thread last read them, with the menu entries of the tray icons they stand in for on their cards.
    fn show_addons(&mut self) {
        let Ok(raw) = self.addons_shared.lock().map(|v| v.clone()) else { return };
        let mut merged = addons::with_tray(raw, &self.model.tray, &self.tray_menus);
        for v in &mut merged {
            v.tab = self.addon_tabs.get(&v.id).copied().unwrap_or(0);
            v.opened = self.addon_opened.as_ref().filter(|(id, _)| id == &v.id).map(|(_, line)| line.clone());
        }
        if merged != self.model.addons {
            self.model.addons = merged;
            self.dirty = true;
        }
        self.read_card_menus(None);
    }

    /// Reads the menus of the tray icons that add-ons stand in for (off the loop; the answer is a TrayMsg::CardMenu): the ones
    /// not read yet, or, for `again`, that add-on's icons once more.
    fn read_card_menus(&mut self, again: Option<usize>) {
        let Some(tx) = self.tray_tx.clone() else { return };
        // a menu of an icon that is gone, or that nothing stands in for any more, is forgotten
        let wanted: Vec<tray::TrayItem> = self
            .model
            .tray
            .iter()
            .filter(|t| !t.menu_path.is_empty() && addons::stands_for(&self.model.addons, &t.id).is_some())
            .cloned()
            .collect();
        self.tray_menus.retain(|key, _| wanted.iter().any(|t| &t.key == key));
        for it in wanted {
            let stood = addons::stands_for(&self.model.addons, &it.id);
            if self.tray_menus.contains_key(&it.key) && (again.is_none() || again != stood) {
                continue;
            }
            self.tray_menus.entry(it.key.clone()).or_default();
            let tx = tx.clone();
            std::thread::spawn(move || {
                if let Some(items) = tray::fetch_menu(&it.bus, &it.menu_path) {
                    let _ = tx.send(tray::TrayMsg::CardMenu(it.key.clone(), items));
                }
            });
        }
    }

    /// A press on an add-on's card: its `act` runs with the id (only an id its card lists), then it is read again. An entry
    /// of a tray icon the add-on stands in for goes to that icon's app instead, as a choice from its menu.
    fn addon_press(&mut self, i: usize, id: &str, text: Option<String>, close: bool) {
        let Some(a) = self.model.addons.get(i) else { return };
        if let (true, Some(entry)) = (a.lists(id), addons::tray_event(id)) {
            if let Some(it) = self.model.tray.iter().find(|t| addons::stands_for(&self.model.addons, &t.id) == Some(i)) {
                tray::menu_event(&it.bus, &it.menu_path, entry);
            }
        } else if let (true, Some(act)) = (a.lists(id), a.act.clone()) {
            addons::press(act, id.to_string(), text, self.addons_now.clone());
        }
        if close {
            self.close_popup();
        }
        self.dirty = true;
    }

    /// A press on something of the add-on's open card.
    fn card_press(&mut self, i: usize, hit: shell::CardHit) {
        match hit {
            shell::CardHit::Press { id, close } => self.addon_press(i, &id, None, close),
            shell::CardHit::Field(id) => {
                if self.addon_field.as_ref().is_none_or(|(f, _)| f != &id) {
                    let value = self.addon_field_value(i, &id);
                    self.addon_field = Some((id, value));
                }
                self.dirty = true;
            }
            shell::CardHit::Tab(t) => {
                // the card shows that tab from now on (also the next time it opens)
                if let Some(id) = self.model.addons.get(i).map(|a| a.id.clone()) {
                    self.addon_tabs.insert(id, t);
                    self.addon_field = None;
                    self.show_addons();
                    self.dirty = true;
                }
            }
            shell::CardHit::Fold(line) => {
                if let Some(id) = self.model.addons.get(i).map(|a| a.id.clone()) {
                    let now = Some((id, line));
                    self.addon_opened = if self.addon_opened == now { None } else { now };
                    self.show_addons();
                }
            }
            shell::CardHit::Settings => {
                if let Some(cmd) = self.model.addons.get(i).and_then(|a| a.settings.clone()) {
                    started::start(std::process::Command::new(&cmd[0]).args(&cmd[1..]).stdin(std::process::Stdio::null()));
                }
                self.close_popup();
            }
        }
    }

    /// What the card's field `id` holds now (as the add-on last printed it).
    fn addon_field_value(&self, i: usize, id: &str) -> String {
        self.model
            .addons
            .get(i)
            .and_then(|a| {
                a.face().1.into_iter().find_map(|b| match b {
                    addons::Block::Field { id: f, value, .. } if f == id => Some(value.clone()),
                    _ => None,
                })
            })
            .unwrap_or_default()
    }

    /// Where the keys are among what can be pressed on the card, which an add-on may have changed since.
    fn card_at(&self) -> Option<usize> {
        let (i, on) = self.card_on.as_ref()?;
        let is = |h: &(shell::Rect, shell::CardHit)| h.1 == *on;
        self.addon_hits.get(*i).filter(|h| is(h)).map(|_| *i).or_else(|| self.addon_hits.iter().position(is))
    }

    /// A key while an add-on's card is open. Tab and the arrows go through what can be pressed, and Enter or Space presses it. Typing
    /// goes to its text field (the first one, if none was clicked); each change is passed to the add-on, Enter presses the field's
    /// `submit`.
    fn addon_key(&mut self, i: usize, key: u32, shift: bool) {
        use shell::CardHit;
        let at = self.card_at();
        if let Some(n) = trayui::step(key, shift, at, self.addon_hits.len()) {
            let hit = self.addon_hits[n].1.clone();
            if let CardHit::Field(_) = hit {
                self.card_press(i, hit.clone());
            }
            self.card_on = Some((n, hit));
            self.dirty = true;
            return;
        }
        if let Some(hit) = at.map(|n| self.addon_hits[n].1.clone()).filter(|h| !matches!(h, CardHit::Field(_))) {
            if let 28 | 96 | 57 = key {
                self.card_press(i, hit);
                return;
            }
        }
        let Some(first) = self.model.addons.get(i).and_then(|a| {
            a.face().1.into_iter().find_map(|b| match b {
                addons::Block::Field { id, .. } => Some(id.clone()),
                _ => None,
            })
        }) else {
            return;
        };
        if self.addon_field.is_none() {
            let value = self.addon_field_value(i, &first);
            self.addon_field = Some((first, value));
        }
        let typed = self.xkb.as_ref().map(|x| x.key_get_utf8(xkb::Keycode::new(key + 8))).unwrap_or_default();
        let Some((id, mut text)) = self.addon_field.clone() else { return };
        match key {
            28 | 96 => {
                let submit = self.model.addons.get(i).and_then(|a| {
                    a.face().1.into_iter().find_map(|b| match b {
                        addons::Block::Field { id: f, submit, .. } if *f == id && !submit.is_empty() => Some(submit.clone()),
                        _ => None,
                    })
                });
                if let Some(sub) = submit {
                    let close = self
                        .model
                        .addons
                        .get(i)
                        .map(|a| a.face().1.into_iter().any(|b| matches!(b, addons::Block::List(rows) if rows.iter().any(|r| r.close))))
                        .unwrap_or(false);
                    self.addon_press(i, &sub, None, close);
                }
                return;
            }
            14 => {
                text.pop();
            }
            _ => {
                let chars: String = typed.chars().filter(|c| !c.is_control()).collect();
                if chars.is_empty() || text.chars().count() >= 80 {
                    return;
                }
                text.push_str(&chars);
            }
        }
        // (the keys were on a button: they are in the field now, or a space in the text would press it)
        if self.card_on.is_some() {
            let field = CardHit::Field(id.clone());
            self.card_on = self.addon_hits.iter().position(|h| h.1 == field).map(|n| (n, field));
        }
        self.addon_field = Some((id.clone(), text.clone()));
        self.addon_press(i, &id, Some(text), false);
    }

    /// A key while the notification list shows (Fylgja's section, the pane, the notification centre): it goes to the carets of its rows
    /// and the buttons of the questions that wait (`notify::Store::key`). From the notch's titles only Down goes there: Tab moves
    /// along the titles. Whether the key, pressed at `at`, was the list's.
    fn list_key(&mut self, key: u32, shift: bool, at: Instant) -> bool {
        use notify::{ListKey, NAct, On};
        let notch = match &self.popup {
            Some(Popup { kind: PopupKind::Fylgja(st), .. }) if fylgja::titles(st) && st.section == fylgja::NOTIFS => true,
            Some(Popup { kind: PopupKind::Calendar { .. }, .. }) if self.model.conf.notify_pane => false,
            Some(Popup { kind: PopupKind::Centre(_), .. }) => false,
            _ => return false,
        };
        // an answer just before this key may not have been drawn yet: what is in the list now counts
        if self.dirty {
            self.redraw();
        }
        if notch && self.model.notifs.focus.is_none() && key != fylgja::DOWN {
            return false;
        }
        let mut title = None;
        match self.model.notifs.key(key, shift) {
            ListKey::Nothing => return false,
            ListKey::Turn(by) => self.model.notifs.turn(by),
            ListKey::Focus(id, on) => self.model.notifs.go(id, on),
            ListKey::Press(id, On::Row) => self.notif_act(NAct::Open(id)),
            ListKey::Press(id, On::Fold) => {
                if let Some(key) = self.model.notifs.get(id).map(|n| n.group_key()) {
                    self.notif_act(NAct::Toggle(key));
                    self.model.notifs.go(id, On::Fold);
                }
            }
            ListKey::Press(id, On::Caret) => self.notif_act(NAct::Whole(id)),
            // a button that is out of sight, or only just came there, is not pressed: the list shows it, with the keyboard on it
            ListKey::Press(id, on @ On::Button(i)) => {
                self.model.notifs.go(id, on);
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.focus = None;
                }
                self.if_shown(&NAct::Button(id, i), at, move |st| {
                    // answered: the keyboard goes back to the title, not on to the next question, so Enter pressed twice answers one
                    st.model.notifs.focus = None;
                    if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut st.popup {
                        st.focus = Some(fylgja::NOTIFS);
                    }
                    st.notif_act(NAct::Button(id, i));
                    st.dirty = true;
                });
                self.dirty = true;
                return true;
            }
            ListKey::Press(id, On::Reply) => self.notif_act(NAct::Reply(id)),
            ListKey::Leave => {
                self.model.notifs.leave();
                title = Some(fylgja::NOTIFS);
            }
        }
        if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
            st.focus = title;
        }
        self.dirty = true;
        true
    }

    /// A key while the notification centre shows: its own buttons and the list between them are gone through as one (`centre::step`,
    /// `notify::Store::key`), and Delete puts away what the keyboard is on in the list. Whether the key, pressed at `at`, was for it.
    fn centre_key(&mut self, key: u32, shift: bool, at: Instant) -> bool {
        use centre::{CAct, Go};
        use fylgja::{DOWN, TAB, UP};
        use notify::ListKey;
        if !matches!(self.popup, Some(Popup { kind: PopupKind::Centre(_), .. })) {
            return false;
        }
        // what is there now counts
        if self.dirty {
            self.redraw();
        }
        let Some(Popup { kind: PopupKind::Centre(st), .. }) = &self.popup else { return false };
        let own = centre::own(&self.centre_hits);
        let on = st.on.as_ref().and_then(|on| centre::still(&own, on));
        let list = self.model.notifs.end(false).is_some();
        let back = shift || key == UP;
        let go = match &on {
            Some(on) => centre::step(&own, on, key, shift, list),
            None => {
                let was = self.model.notifs.focus;
                match self.model.notifs.key(key, shift) {
                    // from nowhere: the list first, from the other end the last button
                    _ if was.is_none() && matches!(key, TAB | UP | DOWN) && (back || !list) => {
                        let first = if back { own.last() } else { own.first() };
                        first.cloned().map_or(Go::Stay, Go::To)
                    }
                    ListKey::Leave => centre::out(&own, back, key == TAB),
                    ListKey::Focus(id, on) if key == DOWN && was == Some((id, on)) => centre::out(&own, false, false),
                    _ if key == fylgja::DELETE && was.is_some() => return self.centre_delete(at),
                    _ => return self.list_key(key, shift, at),
                }
            }
        };
        let on = match go {
            Go::To(act) => {
                self.model.notifs.leave();
                Some(act)
            }
            Go::List { last } => {
                if let Some((id, on)) = self.model.notifs.end(last) {
                    self.model.notifs.go(id, on);
                }
                None
            }
            Go::Press => {
                match on {
                    Some(CAct::N(a)) => _ = self.if_shown(&a.clone(), at, move |st| st.notif_act(a)),
                    Some(act) => self.centre_act(act),
                    None => {}
                }
                return true;
            }
            Go::Stay => return true,
            Go::Not => return false,
        };
        if let Some(Popup { kind: PopupKind::Centre(st), .. }) = &mut self.popup {
            st.on = on;
        }
        self.dirty = true;
        true
    }

    /// Delete in the notification centre's list: the notification the keyboard is on goes, or on "N more notifications" all of that app's.
    /// A question is answered, not put away unread. The keyboard goes on to what is there then.
    fn centre_delete(&mut self, at: Instant) -> bool {
        use notify::{NAct, On};
        let Some((id, on)) = self.model.notifs.focus else { return false };
        let Some(n) = self.model.notifs.get(id) else { return false };
        let act = if on == On::Fold { NAct::ClearGroup(n.group_key()) } else { NAct::Dismiss(id) };
        let list = self.surfs.iter().position(|s| s.kind == Kind::Popup);
        if let Some(i) = list.filter(|_| on == On::Fold || n.asks.is_none()) {
            self.if_taken(i, &act.clone(), at, |st| {
                let row = st.model.notifs.row().unwrap_or(0);
                st.notif_act(act);
                if !st.model.notifs.fall(row) {
                    if let Some(Popup { kind: PopupKind::Centre(st), .. }) = &mut st.popup {
                        st.on = Some(centre::CAct::N(NAct::ToggleDnd));
                    }
                }
                st.dirty = true;
            });
        }
        true
    }

    /// What the keyboard is on in the notification centre, for a screen reader: one of its own buttons, a notification, or what folds a
    /// group.
    fn centre_on(&self) -> Option<Action> {
        use notify::{NAct, On};
        let Some(Popup { kind: PopupKind::Centre(st), .. }) = &self.popup else { return None };
        let own = st.on.as_ref().and_then(|on| centre::still(&centre::own(&self.centre_hits), on));
        let listed = || match self.model.notifs.focus? {
            (id, On::Row) => Some(centre::CAct::N(NAct::Open(id))),
            (id, On::Fold) => Some(centre::CAct::N(NAct::Toggle(self.model.notifs.get(id)?.group_key()))),
            _ => None,
        };
        own.or_else(listed).map(Action::Centre)
    }

    /// A list of the kept notifications is open: the notch, by its key or a click, the notification centre or the calendar's pane.
    fn list_open(&self) -> bool {
        match &self.popup {
            Some(Popup { kind: PopupKind::Fylgja(st) }) => st.pinned,
            Some(Popup { kind: PopupKind::Calendar { .. } }) => self.model.conf.notify_pane,
            Some(Popup { kind: PopupKind::Centre(_) }) => true,
            _ => false,
        }
    }

    /// What can be clicked in the open list of the kept notifications, as it is drawn; empty when none is open.
    fn list_hits(&self) -> Vec<(notify::Rect, notify::NAct)> {
        match &self.popup {
            Some(Popup { kind: PopupKind::Fylgja(_), .. }) => {
                let own = |h: &fylgja::FHit| if let fylgja::FAct::Notif(a) = &h.act { Some((h.rect, a.clone())) } else { None };
                self.fy_hits.iter().filter_map(own).collect()
            }
            Some(Popup { kind: PopupKind::Centre(_), .. }) => {
                let own = |h: &centre::CHit| if let centre::CAct::N(a) = &h.act { Some((h.rect, a.clone())) } else { None };
                self.centre_hits.iter().filter_map(own).collect()
            }
            Some(Popup { kind: PopupKind::Calendar { .. }, .. }) => self.pane_hits.clone(),
            _ => vec![],
        }
    }

    /// Does `then` for a press at `at` on this button of the open list, if the list draws it and the press counts (`if_taken`). None
    /// does while a question that is gone is still in the picture: the next one takes its place, and that picture may wait for the
    /// screen or for a buffer.
    fn if_shown(&mut self, button: &notify::NAct, at: Instant, then: impl FnOnce(&mut State) + Send + 'static) -> bool {
        let list = |st: &State| st.surfs.iter().position(|s| s.kind == Kind::Popup && s.seen.all_wait(&st.model.notifs));
        let drawn = self.list_hits().iter().any(|(_, a)| a == button);
        list(self).filter(|_| drawn).is_some_and(|i| {
            self.if_taken(i, button, at, move |st| {
                // (one pressed before it may have been answered since)
                if list(st).is_some() {
                    then(st);
                }
            })
        })
    }

    /// Does `then` for a press made at `at` on this part of a notification on surface `i`, if it counts (`takes`); false when it is
    /// known at once that it does not. On a question it may depend on how long the screen shows the desktop: then the compositor is
    /// asked, and the press counts or not once it has answered, if that is not too late (`PRESS_WAITS`).
    fn if_taken(&mut self, i: usize, part: &notify::NAct, at: Instant, then: impl FnOnce(&mut State) + Send + 'static) -> bool {
        let asks = std::cell::Cell::new(false);
        let may = self.takes(i, part, at, || {
            asks.set(true);
            None
        });
        if !may || !asks.get() {
            if may {
                then(self);
            }
            return may;
        }
        let (surf, part, there) = (self.surfs[i].id, part.clone(), self.model.notifs.ids().collect::<Vec<_>>());
        let screen = self.outputs.get(&self.surfs[i].output).map(|o| o.name.clone()).unwrap_or_default();
        let on = part.question();
        self.model.notifs.pressed.extend(on);
        self.asks.ask(
            move || wm::shown_since(&screen),
            move |st, since| {
                let pressed = &mut st.model.notifs.pressed;
                pressed.iter().position(|id| Some(*id) == on).map(|i| pressed.remove(i));
                let Some(i) = st.surfs.iter().position(|s| s.id == surf) else { return };
                let same = notify::pressed_on(&part, &there, &st.model.notifs);
                if same && at.elapsed() < PRESS_WAITS && st.takes(i, &part, at, || since) {
                    then(st);
                }
            },
        );
        true
    }

    /// Whether surface `i` takes a press made at `at` on this part of a notification: on a question it does once it has been there to
    /// be read, on a screen that shows it (`notify::Seen`), and while nothing of the panel's own lies over any of it (some of that
    /// takes no clicks: they go through it). `screen`: since when the screen shows the desktop (None: not known).
    fn takes(&self, i: usize, part: &notify::NAct, at: Instant, screen: impl Fn() -> Option<Instant>) -> bool {
        let s = &self.surfs[i];
        if let Some(id) = part.question() {
            let over = |r: &notify::Rect| {
                let r = self.place_from_corner(s, *r);
                self.surfs[i + 1..].iter().any(|o| o.output == s.output && hidden(r, &o.hides))
            };
            if s.seen.places(id).iter().any(over) {
                return false;
            }
        }
        s.seen.takes(&self.model.notifs, part, at, screen)
    }

    /// A key was pressed (at `at`) while a popover has the keyboard.
    fn key_pressed(&mut self, key: u32, at: Instant) {
        // the shortcuts card: any key closes it
        if self.cheat.is_some() {
            self.close_cheat();
            return;
        }
        // the countdown card has the keyboard: Escape stops it, Enter goes ahead now
        if self.confirm.is_some() {
            match key {
                1 => self.end_confirm(false),
                28 | 96 => self.end_confirm(true),
                _ => {}
            }
            return;
        }
        // a pop-up's reply field has the keyboard
        if self.reply.as_ref().is_some_and(|r| r.typing) {
            self.reply_key(key, at);
            return;
        }
        let shift = self.xkb.as_ref().is_some_and(|x| x.mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE));
        // a pop-up, the dock or the bar
        if self.keys.is_some() {
            self.keys_key(key, shift, at);
            return;
        }
        // a reply field in the notification list
        if let Some(id) = self.model.notifs.typing() {
            if self.list_reply_key(id, key, at) {
                return;
            }
        }
        // the notification centre's buttons and its list
        if self.centre_key(key, shift, at) {
            return;
        }
        // the carets, buttons and reply fields in the notification list
        if self.list_key(key, shift, at) {
            return;
        }
        // the field and the rows of the reminders in Fylgja's Today
        if self.remind_key(key) {
            return;
        }
        // Fylgja: the arrows move the focus along the section titles, Enter or Space opens one, Escape closes (fylgja::key_act)
        if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &self.popup {
            let act = if fylgja::titles(st) && fylgja::has_tasks(&self.model, Some(st.section)) {
                fylgja::stats_key(st, key, shift)
            } else {
                fylgja::key_act(st, fylgja::titles(st), key, shift)
            };
            let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup else { return };
            match act {
                fylgja::KeyAct::Focus(i) => {
                    st.focus = Some(i);
                    self.model.notifs.leave();
                }
                fylgja::KeyAct::Open(i) => {
                    st.section = i;
                    st.focus = Some(i);
                    self.model.notifs.leave();
                }
                fylgja::KeyAct::CloseDropDown => {
                    st.picker = false;
                    st.night = false;
                    st.wall_menu = None;
                }
                fylgja::KeyAct::Close => {
                    self.close_popup();
                    return;
                }
                fylgja::KeyAct::TaskManager => {
                    self.close_popup();
                    open_task_manager();
                    return;
                }
                fylgja::KeyAct::Nothing => return,
            }
            self.dirty = true;
            return;
        }
        if key == 1 {
            self.close_popup(); // Escape
            return;
        }
        if matches!(&self.popup, Some(Popup { kind: PopupKind::Tray(p), .. }) if p.mode.has_keys()) {
            self.row_key(key, shift);
            return;
        }
        if let Some(Popup { kind: PopupKind::Addon(i), .. }) = self.popup {
            self.addon_key(i, key, shift);
            return;
        }
        if matches!(self.popup, Some(Popup { kind: PopupKind::Assist(_), .. })) {
            self.assist_key(key);
            return;
        }
        let typed = self.xkb.as_ref().map(|x| x.key_get_utf8(xkb::Keycode::new(key + 8))).unwrap_or_default();
        let ctrl = self.xkb.as_ref().map(|x| x.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE)).unwrap_or(false);
        let shift = self.xkb.as_ref().is_some_and(|x| x.mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE));
        let Some(Popup { kind: PopupKind::Start(st), .. }) = &mut self.popup else { return };
        let act = st.key(&self.model, &self.start_parts, startmenu::Pressed { key, typed: &typed, ctrl, shift });
        if let Some(a) = act {
            self.start_act(a);
            return;
        }
        self.dirty = true;
    }

    /// What is in the dock and where. It has its edge of this screen for itself; the bar takes from the length of a side.
    fn dock_layout(&self, output: u32) -> (Vec<shell::DockItem>, dock::Layout) {
        let (_, _, w, h) = self.area_of(output).unwrap_or((0, 0, 1920, 1080));
        let room = if self.model.conf.dock_pos.vertical() { h.saturating_sub(self.reserved(output).top) } else { w };
        let items = shell::dock_items(&self.model);
        let layout = shell::dock_layout(&self.model, &items, room);
        (items, layout.grown(&self.dock_growth, self.now.at))
    }

    /// The dock's icons grow under a pointer that is on one of them, and go back once it is not. They do not for a finger, which would
    /// hide what grows, nor while an app is dragged.
    fn grow_dock(&mut self) {
        let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Dock) else { return };
        let on_it = self.pointer_surface == Some(i) && !self.finger_down();
        if !on_it && !self.dock_growth.wanted() {
            return;
        }
        let drags = self.model.dock.held.is_some() || self.dock_press.as_ref().is_some_and(|p| p.2);
        let at = (on_it && !drags && self.under_pointer(i).is_some())
            .then(|| self.dock_layout(self.surfs[i].output).1)
            .filter(dock::Layout::grows)
            .map(|layout| layout.along(self.pointer_pos));
        let was = self.dock_growth.wanted();
        if self.dock_growth.follow(at, Instant::now()) {
            self.relight(i);
        }
        if self.dock_growth.wanted() != was {
            self.now = drawn::Moment::now();
            self.resize_dock();
        }
    }

    /// What on this surface is under the pointer, else what the keyboard has reached there.
    fn reached(&self, i: usize) -> Option<&Action> {
        let surf = self.surfs.get(i)?;
        let pointed = surf.hover.filter(|_| self.pointer_surface == Some(i)).and_then(|h| surf.hits.get(h)).map(|h| &h.action);
        pointed.or_else(|| self.keys_on(surf))
    }

    /// Proton VPN's state in words, as the card beside its place on the bar or the taskbar.
    fn vpn_words_wanted(&self) -> Option<dockname::Name> {
        if self.popup.is_some() || self.finger_down() {
            return None;
        }
        let on_bar = |i: &usize| matches!(self.surfs[*i].kind, Kind::Bar { .. } | Kind::Taskbar);
        let i = (0..self.surfs.len()).filter(on_bar).find(|i| self.reached(*i) == Some(&Action::Vpn))?;
        let (text, surf) = (vpn::shown(&self.model)?.words(), &self.surfs[i]);
        let (_, _, sw, sh) = self.area_of(surf.output)?;
        let edge = if surf.kind == Kind::Taskbar { self.model.conf.taskbar_edge } else { TaskbarEdge::Top };
        let (left, top) = taskbar::origin(edge, (sw as f32, sh as f32), (surf.w as f32, surf.h as f32));
        let px = self.buffer_scale_of(surf);
        let (x, y, w, h) = surf.hits.iter().find(|h| h.action == Action::Vpn)?.rect;
        let (x, y) = (left + (x + w / 2.0) / px, top + (y + h / 2.0) / px);
        let beside = match edge {
            TaskbarEdge::Bottom => (x, top),
            TaskbarEdge::Top => (x, top + surf.h as f32),
            TaskbarEdge::Left => (left + surf.w as f32, y),
            TaskbarEdge::Right => (left, y),
        };
        self.name_at(text, surf.output, edge, beside, (sw, sh))
    }

    /// The name that is to stand beside the dock now: of the icon under the pointer, else of the one that the keyboard has reached; none
    /// for a finger, while an app is dragged, and while a menu or card is open.
    fn name_wanted(&self) -> Option<dockname::Name> {
        let i = self.surfs.iter().position(|s| s.kind == Kind::Dock && s.configured)?;
        let drags = self.model.dock.held.is_some() || self.dock_press.as_ref().is_some_and(|p| p.2);
        if self.popup.is_some() || self.finger_down() || drags {
            return None;
        }
        let surf = &self.surfs[i];
        let (Action::Dock(id) | Action::DockWin(id, _)) = self.reached(i)? else { return None };
        let (items, layout) = self.dock_layout(surf.output);
        let item = items.iter().position(|it| it.app_id == *id)?;
        let text = &items[item].name;
        let ((x, y), (w, h)) = (layout.beside(item)?, layout.size());
        // the dock's corner on its screen: at its edge, and in the middle of the room along it
        let (_, _, sw, sh) = self.area_of(surf.output)?;
        let gap = self.model.conf.dock_gap as f32;
        let top = self.reserved(surf.output).top as f32;
        let middle = top + (sh as f32 - top - h as f32) / 2.0;
        let pos = self.model.conf.dock_pos;
        let (dx, dy) = match pos {
            DockPos::Bottom => ((sw as f32 - w as f32) / 2.0, sh as f32 - gap - h as f32),
            DockPos::Left => (gap, middle),
            DockPos::Right => (sw as f32 - gap - w as f32, middle),
        };
        self.name_at(text.clone(), surf.output, pos.edge(), (dx + x, dy + y), (sw, sh))
    }

    /// The card with this text `beside` what it is the name of, on a screen of this size.
    fn name_at(&self, text: String, output: u32, edge: TaskbarEdge, beside: (f32, f32), screen: (u32, u32)) -> Option<dockname::Name> {
        // (its width is worked out once for each name)
        let size = self.zoomed(dockname::WIDTH, dockname::HEIGHT);
        let wide = match &self.dock_name {
            Some(n) if n.text == text && n.size == size => n.wide,
            _ => dockname::width(&self.assets.fonts, &text) * paint::zoom(&self.model.conf),
        };
        let at = dockname::corner(edge, beside, wide, size, screen);
        Some(dockname::Name { text, wide, output, edge, size, at })
    }

    /// Shows, moves or takes away the name beside the dock, or what Proton VPN does beside its place on the bar.
    fn name_dock(&mut self) {
        let want = self.name_wanted().or_else(|| self.vpn_words_wanted());
        let have = self.surfs.iter().position(|s| s.kind == Kind::DockName);
        if have.is_some() == want.is_some() && want == self.dock_name {
            return;
        }
        let was = std::mem::replace(&mut self.dock_name, want);
        let stays = |n: &dockname::Name| was.as_ref().is_some_and(|w| (w.output, w.size) == (n.output, n.size));
        let have = match (have, &self.dock_name) {
            (Some(i), Some(n)) if stays(n) => Some(i),
            (Some(i), _) => {
                self.take_surf(i).destroy();
                None
            }
            (None, _) => None,
        };
        if let Some(name) = self.dock_name.clone() {
            match have {
                Some(i) => {
                    if let Some(layer) = &self.surfs[i].layer {
                        layer.set_margin(name.at.1, 0, 0, name.at.0);
                    }
                    self.surfs[i].wl.commit();
                    self.draw(i);
                }
                None => self.add_dock_name(&name),
            }
        }
        let _ = self.conn.flush();
    }

    fn add_dock_name(&mut self, name: &dockname::Name) {
        let Some(out) = self.outputs.get(&name.output) else { return };
        let id = self.next_surf;
        self.next_surf += 1;
        let wl = self.compositor.create_surface(&self.qh, ());
        let layer = self.layer_shell.get_layer_surface(&wl, Some(&out.wl), Layer::Overlay, "yggdrasil-dock-name".into(), &self.qh, id);
        // from the corner of the whole screen, whatever is reserved there
        layer.set_anchor(Anchor::Top | Anchor::Left);
        layer.set_exclusive_zone(-1);
        layer.set_size(name.size.0, name.size.1);
        layer.set_margin(name.at.1, 0, 0, name.at.0);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let region = self.compositor.create_region(&self.qh, ());
        wl.set_input_region(Some(&region));
        region.destroy();
        wl.commit();
        self.surfs.push(Surf {
            id,
            kind: Kind::DockName,
            output: name.output,
            wl,
            layer: Some(layer),
            w: name.size.0,
            h: name.size.1,
            want: name.size,
            gap: 0,
            configured: false,
            bufs: vec![],
            hits: vec![],
            hover: None,
            frac: None,
            fscale: 0.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        });
    }

    /// Ask for a new dock size if the items changed it. Only the shelf takes the pointer, but for the time that a menu or card is open:
    /// then the dock has all the ground up to it. While icons are grown, their ground does too.
    fn resize_dock(&mut self) {
        let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Dock) else { return };
        let (_, layout) = self.dock_layout(self.surfs[i].output);
        let (want, gap) = (layout.size(), self.model.conf.dock_gap as i32);
        let shelf = if self.popup.is_some() { (0.0, 0.0, want.0 as f32, want.1 as f32) } else { layout.takes() };
        let s = &mut self.surfs[i];
        let takes = Some((s.id, shelf));
        if (s.want, s.gap, self.dock_takes) == (want, gap, takes) {
            return;
        }
        if (s.want, s.gap) != (want, gap) {
            (s.want, s.gap, s.w, s.h) = (want, gap, want.0, want.1);
            if let Some(l) = self.surfs[i].layer.clone() {
                self.configure_layer_dock(&l, want);
            }
        }
        self.dock_takes = takes;
        let region = self.compositor.create_region(&self.qh, ());
        region.add(shelf.0 as i32, shelf.1 as i32, shelf.2 as i32, shelf.3 as i32);
        self.surfs[i].wl.set_input_region(Some(&region));
        region.destroy();
        self.surfs[i].wl.commit();
    }

    /// Looks at every surface again, for whatever happened (`dirty`). One that moves and whose last picture has not reached the screen yet
    /// is looked at when it has (`step`).
    fn redraw(&mut self) {
        self.now = drawn::Moment::now();
        self.sync_notch();
        shell::note_opened(&mut self.model);
        self.resize_dock();
        for i in 0..self.surfs.len() {
            let moves = self.moves(i);
            if self.surfs.get_mut(i).is_some_and(|s| !s.drawn.waits(moves, self.now.at)) {
                self.draw(i);
            }
        }
        let _ = self.conn.flush();
        self.dirty = false;
        // there is room again for all that was behind the arrow, or its app went: the arrow is gone, and its list with it
        if matches!(&self.popup, Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Folded(_), .. }), .. }))
            && self.folded_rows().is_empty()
        {
            self.close_popup();
        }
        self.keys_follow();
        // what a screen reader is told follows what was drawn (it sends only what changed)
        self.a11y_sync();
    }

    /// The next picture of the surfaces that move, now that the screen is ready for it, and of those with something else lit: these alone.
    fn step(&mut self) {
        self.now = drawn::Moment::now();
        self.sync_notch();
        for i in 0..self.surfs.len() {
            if self.surfs.get_mut(i).is_some_and(|s| s.drawn.is_due()) {
                self.draw(i);
            }
        }
        let _ = self.conn.flush();
    }

    /// Whether surface `i` goes on moving by itself: Fylgja's card and the bar it hangs from while it slides, and the spotlight. (The
    /// voice island goes at a pace of its own: `viz_next`.)
    fn steps(&self, i: usize) -> bool {
        match self.surfs[i].kind {
            Kind::Popup | Kind::Bar { slim: false } => self.fy_anim.is_some(),
            Kind::Finder => self.finder.is_some(),
            Kind::Dock => self.dock_growth.moves(self.now.at) || self.glide.is_some(),
            Kind::Taskbar => self.glide.is_some(),
            _ => false,
        }
    }

    /// Whether what surface `i` shows changes from picture to picture, so that each waits for the screen: it goes on by itself, or follows
    /// the pointer or a finger.
    fn moves(&self, i: usize) -> bool {
        let pulled = self.fy_pull.is_some() && matches!(self.surfs[i].kind, Kind::Popup | Kind::Bar { slim: false });
        self.steps(i) || pulled || self.surfs[i].kind == Kind::Voice && self.viz.is_some() || self.pointer_surface == Some(i)
    }

    /// Something else is lit on surface `i`: that one alone is looked at.
    fn relight(&mut self, i: usize) {
        if let Some(s) = self.surfs.get_mut(i) {
            s.drawn.wants(Instant::now());
        }
    }

    /// The pointer moved, came or went: the open pop-up is looked at when something else is lit there now.
    fn relight_popup(&mut self) {
        let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Popup) else { return };
        let pointer = self.pointer_for(i);
        if self.surfs[i].drawn.shown.as_ref().is_none_or(|p| p.other_lit(pointer)) {
            self.relight(i);
        }
    }

    /// The pointer as the painter of surface `i` is told it.
    fn pointer_for(&self, i: usize) -> (f32, f32) {
        match (self.surfs[i].kind, &self.popup) {
            (Kind::Popup, Some(Popup { kind: PopupKind::Tray(_), .. })) => self.pointer_on_popup(),
            _ => self.pointer_pos,
        }
    }

    /// Makes surface `i` show what it is to show now. The key of that picture is worked out first, and a surface that shows it already is
    /// not painted, only what follows a look is done; see drawn.rs. Returns whether it was so, and nothing was committed.
    fn draw(&mut self, i: usize) -> bool {
        let Some((kind, w, h, configured)) = self.surfs.get(i).map(|s| (s.kind, s.w, s.h, s.configured)) else { return false };
        if !configured || w == 0 || h == 0 {
            return false;
        }
        if kind == Kind::Wallpaper {
            self.draw_wallpaper();
            return false;
        }
        // A popup surface with no popover to show would be drawn empty and still take every click over the screen (YGG-79,
        // after touch use on the laptop): it goes instead, and the journal says so.
        if kind == Kind::Popup && self.popup.is_none() {
            eprintln!("yggdrasil-panel: a popup surface was left with nothing to show; removed (YGG-79)");
            self.drop_popup_surfaces();
            self.dirty = true;
            return false;
        }
        self.scale_surface(i);
        self.glides(i);
        // the buffer is `bs` times the surface; what is in it is drawn `s` times its own units (bigger with the text size)
        let bs = self.buffer_scale_of(&self.surfs[i]);
        let s = self.scale_of(&self.surfs[i]);
        let (pw, ph) = ((w as f32 * bs).round() as u32, (h as f32 * bs).round() as u32);
        if kind == Kind::Popup {
            self.ask_pictures(s);
        }
        let meanwhile = self.meanwhile();
        let (key, pointer) = (self.key(i, (pw, ph), (bs, s), &meanwhile), self.pointer_for(i));
        let same = self.surfs[i].drawn.shown.as_ref().is_some_and(|p| p.is(key, pointer));
        if same {
            self.surfs[i].bufs.retain(|b| (b.w, b.h) == (pw, ph) || b.busy.load(Ordering::Acquire));
            #[cfg(debug_assertions)]
            self.net(i, (pw, ph), (bs, s), &meanwhile);
            // the same picture twice in a movement: on to the next one
            if self.steps(i) {
                self.ask_frame(i);
                self.surfs[i].wl.commit();
            }
        } else {
            // the buffer first: without one the old picture stays, and what can be clicked stays that picture's
            let Some(idx) = self.free_buffer(i, pw, ph) else {
                self.surfs[i].drawn.put_off(self.now.at);
                return false;
            };
            let Some(mut pix) = Pixmap::new(pw, ph) else { return false };
            self.assets.icons.missed.clear();
            let (hits, asked) = paint::asking(|| self.paint_surface(i, &mut pix, bs, s));
            // (what is lit is looked for again by these places: in other units, or about another pointer, it would stay lit)
            #[cfg(debug_assertions)]
            if let Some(a) = asked.iter().find(|a| drawn::net() && a.on(pointer) != a.answer) {
                panic!("yggdrasil-panel: the {} was drawn as if the pointer were not at {pointer:?}: {a:?}", self.surface_name(i));
            }
            self.surfs[i].hits = hits;
            self.surfs[i].drawn.missed = std::mem::take(&mut self.assets.icons.missed);
            self.untold |= self.readers_see(kind);
            // (again: the painters keep what they worked out, where a list starts for one)
            let key = self.key(i, (pw, ph), (bs, s), &meanwhile);
            self.takes_input(i, bs);
            let surf = &mut self.surfs[i];
            let b = &mut surf.bufs[idx];
            // tiny-skia is premultiplied RGBA; wl_shm's ARGB8888 (little-endian) is BGRA in memory.
            for (dst, src) in b.map.as_chunks_mut::<4>().0.iter_mut().zip(pix.data().as_chunks::<4>().0) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = src[3];
            }
            b.busy.store(true, Ordering::Release);
            match &surf.frac {
                // the buffer is `s` times the surface; the viewport says how big the surface is
                Some((_, vp)) => vp.set_destination(w as i32, h as i32),
                None => surf.wl.set_buffer_scale(bs.round().max(1.0) as i32),
            }
            surf.wl.attach(Some(&b.buffer), 0, 0);
            surf.wl.damage_buffer(0, 0, pw as i32, ph as i32);
            if self.moves(i) {
                self.ask_frame(i);
            }
            self.surfs[i].wl.commit();
            self.count_picture(i);
            let shown = drawn::Shown {
                key,
                asked,
                #[cfg(debug_assertions)]
                was: (pix, self.gave(i)),
            };
            self.surfs[i].drawn.shown = Some(shown);
        }
        self.looked_at(i);
        same
    }

    /// With its next commit, asks to be told when the screen is ready for surface `i`'s next picture.
    fn ask_frame(&mut self, i: usize) {
        let s = &mut self.surfs[i];
        if s.drawn.asks(self.now.at) {
            s.wl.frame(&self.qh, s.id);
        }
    }

    /// What follows every look at a surface, painted or not: what it shows is in sight from now on.
    fn looked_at(&mut self, i: usize) {
        let kind = self.surfs[i].kind;
        if kind == Kind::Toast {
            // their time starts now, not when they came: at sign-in drawing the desktop can take longer than they stay
            for id in self.toasts.drawn(Instant::now()) {
                self.time_toast(id);
            }
        }
        if matches!(kind, Kind::Toast | Kind::Popup) {
            let cards = self.surfs[i].hits.iter().filter_map(|h| Some((h.rect, notify::toast_part(&h.action)?)));
            let parts: Vec<(notify::Rect, notify::NAct)> = if kind == Kind::Toast { cards.collect() } else { self.list_hits() };
            self.surfs[i].seen.drawn(&self.model.notifs, &parts, Instant::now());
        }
        let hides = self.hides(&self.surfs[i]);
        let mut went = std::mem::replace(&mut self.surfs[i].hides, hides);
        went.retain(|r| !self.surfs[i].hides.contains(r));
        self.uncover(i, &went);
    }

    /// Where a surface takes clicks, for those where that is not all of it. Goes with the picture, by its commit.
    fn takes_input(&self, i: usize, bs: f32) {
        let surf = &self.surfs[i];
        let region = match (surf.kind, &self.popup) {
            // only the cards take clicks: the rest of this surface is see-through, for whatever is under it
            (Kind::Toast, _) => {
                let region = self.compositor.create_region(&self.qh, ());
                for h in &surf.hits {
                    if matches!(h.action, Action::ToastOpen(_) | Action::ToastCard(_)) {
                        region.add(
                            (h.rect.0 / bs) as i32,
                            (h.rect.1 / bs) as i32,
                            (h.rect.2 / bs).ceil() as i32,
                            (h.rect.3 / bs).ceil() as i32,
                        );
                    }
                }
                region
            }
            // during a drag the sheet takes no pointer input: when the button comes up the pointer must land on the
            // dragged app itself, or an app that drags itself (VS Code and other Electron apps) never hears the drag
            // ended and picks the window up again on the next move. The panel asks the compositor where the pointer
            // is (zones_follow).
            (Kind::Popup, Some(Popup { kind: PopupKind::Zones(z), .. })) => {
                let region = self.compositor.create_region(&self.qh, ());
                if z.mode != zones::Mode::Drag {
                    region.add(0, 0, i32::MAX / 2, i32::MAX / 2);
                }
                region
            }
            _ => return,
        };
        surf.wl.set_input_region(Some(&region));
        region.destroy();
    }

    /// Asks for the pictures the open pop-up shows and that another thread makes: the cover of what plays, the small wallpapers.
    fn ask_pictures(&mut self, s: f32) {
        let song = self.song_shows();
        let fy = &mut self.model.fylgja;
        if song {
            self.covers.wants(&mut fy.art, fy.media.as_ref().and_then(|m| m.art.as_deref()), s);
        }
        if matches!(&self.popup, Some(Popup { kind: PopupKind::Fylgja(st), .. }) if st.open && st.section == fylgja::WALLPAPER) {
            let want = fylgja::wall_pages_shown(&fy.walls, fy.wall_page);
            let k = s.ceil().max(1.0) as u32;
            fy.thumbs.ask(&want, (94 * k, 53 * k));
        }
    }

    /// What other threads have put there for the open pop-up.
    fn meanwhile(&self) -> fylgja::Meanwhile {
        match &self.popup {
            Some(Popup { kind: PopupKind::Fylgja(st), .. }) => fylgja::Meanwhile::at(&self.model, st, self.now.at),
            _ => Default::default(),
        }
    }

    /// The key of the picture surface `i` would show now (drawn.rs). What every painter may use first, then what this kind shows. A
    /// painter that uses something new says it in its key, the function beside it.
    fn key(&self, i: usize, size: (u32, u32), scales: (f32, f32), meanwhile: &fylgja::Meanwhile) -> u128 {
        let (surf, m) = (&self.surfs[i], &self.model);
        let mut key = drawn::Key::new();
        let k = &mut key;
        k.add((surf.kind, size, scales, surf.w, surf.h, m.dark, tones::in_use()));
        // (high contrast and reduce motion are among the settings)
        k.add((paint::accent(255), paint::night_accent(255), self.assets.fonts.id, self.assets.icons.id, surf.drawn.icons, &m.conf));
        k.add((self.under(surf), self.keys_on(surf)));
        match surf.kind {
            Kind::Confirm => _ = k.add((self.confirm, self.confirm_at, surf.hover)),
            Kind::Finder => _ = k.add(self.finder.as_ref().map(|f| (f.x, f.y, self.now.at.saturating_duration_since(f.start)))),
            Kind::Cheat => _ = k.add(&self.cheat),
            Kind::Osd => _ = k.add(self.osd),
            Kind::DockName => _ = k.add(self.dock_name.as_ref().map(|n| (&n.text, n.edge))),
            Kind::Voice => _ = k.add(self.viz),
            Kind::Toast => notify::toasts_key(k, &m.notifs, &self.toasts, surf.hover, self.reply.as_ref(), self.now.secs),
            Kind::Popup => self.popup_key(k, meanwhile),
            Kind::Bar { slim } => shell::bar_key(k, m, slim, surf.hover, self.folds.get(&surf.id).unwrap_or(&Default::default())),
            Kind::Taskbar => taskbar::key(k, m, surf.hover, &self.folds.get(&surf.id).unwrap_or(&Default::default()).end),
            Kind::Dock => shell::dock_key(k, m, &self.dock_layout(surf.output).1, surf.hover),
            Kind::Identify(_) | Kind::TaskbarDrop | Kind::AutohideEdge | Kind::Wallpaper => {}
        }
        key.done()
    }

    /// What the keyboard is on, on this surface.
    fn keys_on(&self, surf: &Surf) -> Option<&Action> {
        self.keys.as_ref().filter(|k| k.surf == surf.id)?.on.as_ref()
    }

    fn popup_key(&self, k: &mut drawn::Key, meanwhile: &fylgja::Meanwhile) {
        let m = &self.model;
        match &self.popup {
            Some(Popup { kind: PopupKind::Start(st), .. }) => {
                k.add(st);
                shell::start_key(k, m);
            }
            Some(Popup { kind: PopupKind::Fylgja(st), .. }) => fylgja::key(k, m, st, self.fy_slide(), &self.now, meanwhile),
            Some(Popup { kind: PopupKind::Quick(st), .. }) => quick::key(k, m, st),
            Some(Popup { kind: PopupKind::Centre(st), .. }) => centre::key(k, m, st, &self.now),
            Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Folded(_), anchor_x }), .. }) => {
                foldlist::key(k, *anchor_x, self.key_row.as_ref(), &self.folded_rows(), m)
            }
            Some(Popup { kind: PopupKind::Tray(pop), .. }) => trayui::key(k, pop, m, &self.thumbs, self.key_row.as_ref()),
            Some(Popup { kind: PopupKind::Zones(z), .. }) => zones::key(k, z),
            Some(Popup { kind: PopupKind::Assist(a), .. }) => assist::key(k, a, &m.apps),
            Some(Popup { kind: PopupKind::Addon(i), .. }) => {
                shell::addon_key(k, m, *i, self.addon_field.as_ref().map(|(_, t)| t.as_str()));
                k.add(&self.card_on);
            }
            Some(Popup { kind: PopupKind::Calendar { offset, month }, .. }) => {
                shell::calendar_key(k, m, (*offset, *month));
                if m.conf.notify_pane {
                    notify::list_key(k, &m.notifs, self.now.secs);
                }
            }
            None => {}
        }
    }

    /// The net under the keys (drawn.rs): surface `i` was not drawn again, so what would be drawn now is what it shows.
    #[cfg(debug_assertions)]
    fn net(&mut self, i: usize, (pw, ph): (u32, u32), (bs, s): (f32, f32), meanwhile: &fylgja::Meanwhile) {
        if !drawn::net() {
            return;
        }
        let Some(mut pix) = Pixmap::new(pw, ph) else { return };
        let hits = self.paint_surface(i, &mut pix, bs, s);
        self.surfs[i].hits = hits;
        // another thread put something there in between: that is drawn the next time
        if self.meanwhile() != *meanwhile {
            return;
        }
        let (gave, key) = (self.gave(i), self.key(i, (pw, ph), (bs, s), meanwhile));
        let Some(shown) = &self.surfs[i].drawn.shown else { return };
        let name = self.surface_name(i);
        let wrong = shown.holds(&name, &pix, gave).and_then(|()| {
            (shown.key == key).then_some(()).ok_or_else(|| format!("drawing the {name} again made something else of what it is drawn from"))
        });
        if let Err(e) = wrong {
            panic!("yggdrasil-panel: {e} (drawn.rs says what a key is)");
        }
    }

    /// What the painter of surface `i` gave back with its picture, as a key.
    #[cfg(debug_assertions)]
    fn gave(&self, i: usize) -> u128 {
        let mut k = drawn::Key::new();
        k.add(&self.surfs[i].hits);
        if self.surfs[i].kind == Kind::Popup {
            k.add((
                self.popup_card,
                &self.start_hits,
                self.start_max,
                self.start_parts,
                &self.fy_hits,
                self.centre_list,
                self.centre_month,
            ));
            k.add((&self.centre_hits, &self.tray_hits, &self.zone_hits, self.assist_area, &self.assist_hits));
            k.add((&self.addon_hits, &self.pane_hits, self.pane_top));
        }
        k.done()
    }

    /// What a surface is called where its pictures are counted, and by the net: its kind, and the kind of pop-up.
    fn surface_name(&self, i: usize) -> String {
        let kind = match (self.surfs[i].kind, &self.popup) {
            (Kind::Bar { .. }, _) => "bar",
            (Kind::Dock, _) => "dock",
            (Kind::DockName, _) => "dock-name",
            (Kind::Taskbar, _) => "taskbar",
            (Kind::Popup, Some(p)) => match p.kind {
                PopupKind::Start(_) => "start-menu",
                PopupKind::Fylgja(_) => "notch",
                PopupKind::Quick(_) => "quick-settings",
                PopupKind::Centre(_) => "notification-centre",
                PopupKind::Tray(_) => "menu",
                PopupKind::Zones(_) => "zones",
                PopupKind::Assist(_) => "assist",
                PopupKind::Addon(_) => "add-on",
                PopupKind::Calendar { .. } => "calendar",
            },
            (kind, _) => return format!("{kind:?}").to_lowercase(),
        };
        kind.to_string()
    }

    fn count_picture(&self, i: usize) {
        let Some(count) = &self.pictures else { return };
        let screen = self.outputs.get(&self.surfs[i].output).map(|o| o.name.clone()).unwrap_or_default();
        if let Ok(mut count) = count.lock() {
            *count.entry((self.surface_name(i), screen)).or_default() += 1;
        }
    }

    /// Paints what surface `i` shows, and returns what can be clicked. All that this uses is in `key`, but for the pointer's place, which
    /// the painters ask about with `paint::over`.
    fn paint_surface(&mut self, i: usize, pix: &mut Pixmap, bs: f32, s: f32) -> Vec<Hit> {
        let (kind, hover, slide) = (self.surfs[i].kind, self.surfs[i].hover, self.fy_slide());
        under::set(self.under(&self.surfs[i]));
        let hits = match kind {
            Kind::Confirm => match self.confirm {
                Some(c) => confirm::paint(pix, s, &c, self.confirm_at, hover, &self.assets.fonts),
                None => vec![],
            },
            Kind::Finder => {
                if let Some(spot) = &self.finder {
                    finder::paint(pix, s, spot, self.now.at);
                }
                vec![]
            }
            Kind::Cheat => {
                if let Some(list) = &self.cheat {
                    cheatsheet::paint(pix, s, list, self.model.dark, &self.assets.fonts);
                }
                vec![]
            }
            Kind::Identify(n) => {
                paint_identify(pix, s, n, &self.assets.fonts);
                vec![]
            }
            Kind::Osd => {
                if let Some(st) = self.osd {
                    osd::paint(pix, s, &st, &self.assets.fonts, &mut self.assets.icons);
                }
                vec![]
            }
            Kind::DockName => {
                if let Some(name) = &self.dock_name {
                    dockname::paint(pix, s, name, self.model.dark, &self.assets.fonts);
                }
                vec![]
            }
            Kind::Voice => {
                if let Some(v) = self.viz {
                    voicewave::paint(pix, s, &v, voicewave::palette(self.model.conf.voice_wave));
                }
                vec![]
            }
            Kind::Toast => {
                let (store, toasts, reply, fonts) = (&self.model.notifs, &self.toasts, self.reply.as_ref(), &self.assets.fonts);
                let now = self.now.secs;
                let mut paint = |hover| notify::paint_toasts(pix, s, store, toasts, hover, reply, now, fonts, &mut self.assets.icons);
                let mut hits = paint(hover);
                // the cards moved under a pointer that did not: what is under it now lights up
                if hover.is_some() && self.pointer_surface == Some(i) {
                    let now = hit_at(&hits, self.pointer_pos, s);
                    if now != hover {
                        hits = paint(now);
                        self.surfs[i].hover = now;
                    }
                }
                hits
            }
            Kind::Popup => {
                match &mut self.popup {
                    Some(Popup { kind: PopupKind::Start(st), .. }) => {
                        let paint = match self.model.conf.start_theme {
                            StartTheme::Folders => shell::paint_start_folders,
                            _ => shell::paint_start,
                        };
                        let sp = paint(pix, s, &self.model, st, self.pointer_pos, &self.assets.fonts, &mut self.assets.icons);
                        (st.scroll, st.sub_scroll, st.pin_scroll) = (sp.scroll, sp.sub_scroll, sp.pin_scroll);
                        self.popup_card = sp.card;
                        self.start_hits = sp.hits;
                        self.start_max = sp.max_scroll;
                        self.start_parts = sp.parts;
                    }
                    Some(Popup { kind: PopupKind::Fylgja(st), .. }) => {
                        if st.open && st.section == fylgja::NOTIFS {
                            self.model.notifs.quiet().settle(fylgja::notifs_size(pix.height() as f32 / s), &self.assets.fonts);
                        }
                        let (card, hits) = fylgja::paint(
                            pix,
                            s,
                            &self.model,
                            st,
                            slide,
                            self.pointer_pos,
                            &self.now,
                            &self.assets.fonts,
                            &mut self.assets.icons,
                        );
                        self.popup_card = card;
                        self.fy_hits = hits;
                    }
                    Some(Popup { kind: PopupKind::Quick(st), .. }) => {
                        let (card, hits) =
                            quick::paint(pix, s, &self.model, st, self.pointer_pos, &self.assets.fonts, &mut self.assets.icons);
                        self.popup_card = card;
                        self.fy_hits = hits;
                    }
                    Some(Popup { kind: PopupKind::Centre(st), .. }) => {
                        let (now, fonts) = (self.now, &self.assets.fonts);
                        let out = centre::paint(pix, s, &mut self.model, st, self.pointer_pos, &now, fonts, &mut self.assets.icons);
                        self.popup_card = out.card;
                        self.centre_list = out.list;
                        self.centre_month = out.month;
                        self.centre_hits = out.hits;
                    }
                    Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Folded(_), anchor_x }), .. }) => {
                        let at = (*anchor_x, self.pointer_on_popup(), self.key_row.as_ref());
                        let (rows, icons) = (self.folded_rows(), &mut self.assets.icons);
                        (self.popup_card, self.tray_hits) = foldlist::paint(pix, s, at, &rows, &self.model, &self.assets.fonts, icons);
                    }
                    Some(Popup { kind: PopupKind::Tray(pop), .. }) => {
                        let pop = pop.clone();
                        let (card, hits) = trayui::paint(
                            pix,
                            s,
                            &pop,
                            &self.model,
                            &self.thumbs,
                            (self.pointer_on_popup(), self.key_row.as_ref()),
                            &self.assets.fonts,
                            &mut self.assets.icons,
                        );
                        self.popup_card = card;
                        self.tray_hits = hits;
                    }
                    Some(Popup { kind: PopupKind::Zones(z), .. }) => {
                        let (card, hits) = zones::paint(pix, s, z, &self.assets.fonts, self.model.dark);
                        self.popup_card = card;
                        self.zone_hits = hits;
                    }
                    Some(Popup { kind: PopupKind::Assist(a), .. }) => {
                        // the surface starts under the bar at the screen's left edge
                        let (mx, my, _, _) = a.monitor.logical();
                        let origin = (mx as f32, (my + a.monitor.reserved[1]) as f32);
                        let pointer = Some(self.pointer_pos);
                        self.assist_area = a
                            .empty
                            .first()
                            .and_then(|z| a.zone_rect(*z))
                            .map(|r| (r.0 as f32 - origin.0, r.1 as f32 - origin.1, r.2 as f32, r.3 as f32))
                            .unwrap_or_default();
                        self.assist_hits =
                            assist::paint(pix, s, a, origin, &self.model.apps, pointer, &self.assets.fonts, &mut self.assets.icons);
                        // the whole surface: a click anywhere that is not a tile stops
                        self.popup_card = (0.0, 0.0, pix.width() as f32 / s, pix.height() as f32 / s);
                    }
                    Some(Popup { kind: PopupKind::Addon(i), .. }) => {
                        let field = self.addon_field.as_ref().map(|(_, t)| t.as_str());
                        (self.popup_card, self.addon_hits) = shell::paint_addon(
                            pix,
                            s,
                            &self.model,
                            *i,
                            &self.assets.fonts,
                            &mut self.assets.icons,
                            Some(self.pointer_pos),
                            field,
                        );
                        if let Some(((x, y, w, h), _)) = self.card_at().map(|n| &self.addon_hits[n]) {
                            // (outside it: the card's main button is in the accent itself)
                            let around = ((x - 3.0) * s, (y - 3.0) * s, (w + 6.0) * s, (h + 6.0) * s);
                            barkeys::ring(pix, s, around, 11.0 * s, paint::accent(255));
                        }
                    }
                    Some(Popup { kind: PopupKind::Calendar { offset, month: asked }, .. }) => {
                        let (fonts, pane) = (&self.assets.fonts, self.model.conf.notify_pane);
                        let (w, h) = (pix.width() as f32 / s, pix.height() as f32 / s);
                        // the Notification Center: the list under the calendar, in a pane down the right edge
                        let month = !pane || shell::pane_month(&self.model, w, h, *asked);
                        let card = shell::paint_calendar(pix, s, &self.model, month.then_some(*offset), fonts, pane);
                        if pane {
                            self.popup_card = shell::pane_rect(w, h);
                            let area = shell::pane_list(w, h, month);
                            self.model.notifs.quiet().settle((area.2, area.3), fonts);
                            self.pane_hits = notify::paint_list(
                                pix,
                                s,
                                area,
                                &self.model.notifs,
                                &quick::pal(self.model.dark),
                                self.pointer_pos,
                                self.now.secs,
                                fonts,
                                &mut self.assets.icons,
                            );
                            self.pane_top = if month { area.1 } else { 0.0 };
                        } else {
                            self.popup_card = card;
                            self.pane_hits.clear();
                        }
                    }
                    None => {}
                }
                vec![]
            }
            Kind::Bar { slim } => {
                let fold = self.folds.entry(self.surfs[i].id).or_default();
                shell::paint_bar(pix, s, slim, &self.model, &self.assets.fonts, &mut self.assets.icons, hover, fold)
            }
            Kind::Taskbar => {
                let edge = self.model.conf.taskbar_edge;
                let end = &mut self.folds.entry(self.surfs[i].id).or_default().end;
                taskbar::paint(pix, s, &self.model, edge, &self.assets.fonts, &mut self.assets.icons, hover, end)
            }
            Kind::TaskbarDrop => {
                taskbar::paint_drop(pix, bs);
                vec![]
            }
            // see-through: it only takes the pointer (and the wallpaper is not drawn here)
            Kind::AutohideEdge | Kind::Wallpaper => vec![],
            Kind::Dock => {
                let (items, layout) = self.dock_layout(self.surfs[i].output);
                shell::paint_dock(pix, s, &self.model, &items, &layout, &self.assets.fonts, &mut self.assets.icons, hover)
            }
        };
        if let Some(hit) = self.keys_on(&self.surfs[i]).and_then(|on| hits.iter().find(|h| h.action == *on)) {
            // (the notch is black in both styles)
            let c = if hit.action == Action::Notch { paint::night_accent(255) } else { paint::accent(255) };
            match (&hit.action, kind) {
                // round what is lit under the pointer: an icon at the dock's end takes clicks up to the end
                (Action::Dock(id), Kind::Dock) => {
                    let (items, layout) = self.dock_layout(self.surfs[i].output);
                    let place = layout.places().find(|(_, item)| items[*item].app_id == *id).map(|(place, _)| place);
                    if let Some(place) = place {
                        let (x, y, w, h) = layout.tile(place);
                        barkeys::ring(pix, s, (x * s, y * s, w * s, h * s), 12.0 * s, c);
                    }
                }
                (Action::ToastButton(..), _) => barkeys::ring(pix, s, hit.rect, hit.rect.3 / 2.0, c),
                _ => barkeys::ring(pix, s, hit.rect, 8.0 * s, c),
            }
        }
        hits
    }

    /// A buffer of surface `i` for a picture of this size, as its place among them (`pick_buffer`); None when it cannot be drawn now.
    fn free_buffer(&mut self, i: usize, w: u32, h: u32) -> Option<usize> {
        let surf = &mut self.surfs[i];
        let have: Vec<(u32, u32, bool)> = surf.bufs.iter().map(|b| (b.w, b.h, b.busy.load(Ordering::Acquire))).collect();
        let pick = pick_buffer(&have, w, h);
        // highest first, so the other places stay right (each buffer is destroyed as it goes: Buffer's Drop)
        for &d in pick.drop.iter().rev() {
            surf.bufs.remove(d);
        }
        match pick.then {
            Then::Reuse(i) => Some(i),
            Then::New => {
                surf.bufs.push(new_buffer(&self.shm, &self.qh, w, h)?);
                Some(surf.bufs.len() - 1)
            }
            Then::Wait => {
                // every buffer is still with the compositor (a screen that is off may not let go of them until it draws again):
                // draw once one comes back, instead of making ever more of them
                self.buffers_starved = true;
                None
            }
        }
    }

    // -------------------------------------------------------------- actions

    /// Whether a picture of this surface can hold something new for a screen reader: the surfaces and cards `a11y_sync` reads.
    fn readers_see(&self, kind: Kind) -> bool {
        match kind {
            Kind::Bar { .. } | Kind::Dock | Kind::Taskbar | Kind::Toast => true,
            Kind::Popup => self.popup.as_ref().is_some_and(|p| {
                use PopupKind::{Addon, Calendar, Centre, Fylgja, Quick, Tray};
                matches!(p.kind, Addon(_) | Calendar { .. } | Centre(_) | Fylgja(_) | Quick(_) | Tray(_))
            }),
            _ => false,
        }
    }

    /// Describe the bar, dock and pop-ups to screen readers (only sent when something a reader can see changed).
    fn a11y_sync(&mut self) {
        self.untold = false;
        let rows = self.folded_rows();
        let behind = foldlist::entries(&rows, &self.model);
        let focus = self.key_row.as_ref().and_then(|at| match at {
            trayui::RowAct::Press(act) => rows.iter().find(|r| &r.act == act).map(foldlist::Row::id),
            trayui::RowAct::Choose(_, id) | trayui::RowAct::Sub(id) => Some(*id),
            _ => None,
        });
        // the open menu, at the level shown, named after what it belongs to
        let menu = match &self.popup {
            Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Folded(_), .. }), .. }) => {
                Some(a11y::MenuView { name: "More items".into(), key: foldlist::MENU, items: &behind, focus })
            }
            Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Menu { key, items, path }, .. }), .. }) => {
                let name = if key == taskbar::MENU {
                    "Taskbar menu".to_string()
                } else if key == foldlist::DESKTOPS {
                    "Desktops".to_string()
                } else if let Some(id) = key.strip_prefix("dock:") {
                    let app = self.model.apps.iter().find(|a| a.id == id).map(|a| a.name.clone()).unwrap_or_else(|| id.to_string());
                    format!("{app} menu")
                } else if let Some(i) = key.strip_prefix("ws:").and_then(|i| i.parse::<usize>().ok()) {
                    format!("Desktop {} menu", i + 1)
                } else {
                    let t = self.model.tray.iter().find(|t| &t.key == key);
                    format!("{} menu", t.map(|t| if t.title.is_empty() { t.id.as_str() } else { t.title.as_str() }).unwrap_or("App"))
                };
                Some(a11y::MenuView { name, key, items: trayui::current(items, path), focus })
            }
            _ => None,
        };
        // the arrow of the first bar that has one: the one a reader's press opens
        let arrow = self.surfs.iter().find(|s| s.hits.iter().any(|h| h.action == Action::Fold)).map(|s| {
            let open = menu.as_ref().is_some_and(|m| m.key == foldlist::MENU);
            foldlist::arrow(&self.rows_behind(s.id), &self.model, open)
        });
        let on = self.keys.as_ref().and_then(|k| k.on.clone()).or_else(|| self.centre_on());
        let Some(a) = self.a11y.as_mut() else { return };
        a.on = on;
        let mut parts: Vec<(a11y::Part, Vec<Hit>)> = vec![];
        for s in &self.surfs {
            let part = match s.kind {
                Kind::Bar { .. } => a11y::Part::Bar,
                Kind::Dock => a11y::Part::Dock,
                Kind::Taskbar => a11y::Part::Taskbar,
                Kind::Toast => a11y::Part::Toasts,
                _ => continue,
            };
            parts.push((part, s.hits.clone()));
        }
        // the notification centre's buttons, while it is open
        if matches!(self.popup, Some(Popup { kind: PopupKind::Centre(_), .. })) {
            let hits = self.centre_hits.iter().map(|h| Hit { rect: h.rect, action: Action::Centre(h.act.clone()) }).collect();
            parts.push((a11y::Part::Centre, hits));
        }
        // quick settings' tiles, arrows, sliders and the rows of the page shown, while it is open
        if let Some(Popup { kind: PopupKind::Quick(st), .. }) = &self.popup {
            let hits = self
                .fy_hits
                .iter()
                .map(|h| Hit {
                    rect: h.rect,
                    action: match &h.act {
                        fylgja::FAct::Quick(quick::QAct::Tiles(k)) => Action::QuickPage(*k, *k == st.tiles),
                        a => Action::Quick(a.clone()),
                    },
                })
                .collect();
            parts.push((a11y::Part::Quick, hits));
        }
        let start = match &self.popup {
            Some(Popup { kind: PopupKind::Start(st), .. }) => Some((st, &self.start_parts)),
            _ => None,
        };
        let card = match &self.popup {
            Some(Popup { kind: PopupKind::Calendar { offset, .. }, .. }) => {
                let under = if self.model.conf.notify_pane { &self.pane_hits[..] } else { &[] };
                Some(told::Card::Calendar(*offset, under.iter().map(|(_, a)| a.clone()).collect()))
            }
            Some(Popup { kind: PopupKind::Addon(i), .. }) => {
                Some(told::Card::Addon(*i, self.addon_field.as_ref(), self.card_on.as_ref().map(|(_, on)| on)))
            }
            Some(Popup { kind: PopupKind::Fylgja(st), .. }) => Some(told::Card::Fylgja(st, &self.fy_hits)),
            _ => None,
        };
        let leaving = self.confirm.map(|c| (c.act, c.left(Instant::now())));
        a.sync(&self.model, &parts, menu.as_ref(), arrow, leaving, card, start);
    }

    fn click(&mut self, action: Action) {
        // what is chosen beside an open list or menu that has the keyboard gets it: the list closes
        let beside = matches!(
            action,
            Action::Dock(_)
                | Action::DockWin(..)
                | Action::Workspace(_)
                | Action::NewWorkspace
                | Action::Network
                | Action::Bluetooth
                | Action::Vpn
                | Action::Notch
        );
        if beside && matches!(&self.popup, Some(Popup { kind: PopupKind::Tray(p), .. }) if p.mode.has_keys()) {
            self.close_popup();
        }
        match action {
            Action::ConfirmNow => self.end_confirm(true),
            Action::ConfirmCancel => self.end_confirm(false),
            Action::Logo => self.toggle_start(),
            Action::QuickSettings | Action::QuickBattery(_) => self.toggle_quick(),
            Action::Centre(c) => self.centre_act(c),
            // a screen reader's click in quick settings (a slider moves by SlideBy instead: a click has no place along it)
            Action::Start(a) => self.start_act(a),
            Action::Quick(fylgja::FAct::Slide(_)) => {}
            Action::Quick(act) => self.fylgja_act(fylgja::FHit { rect: (0.0, 0.0, 0.0, 0.0), act }, 0.0),
            Action::QuickPage(k, _) => self.quick_act(quick::QAct::Tiles(k)),
            Action::SlideBy(who, by) => {
                let now = quick::level(&self.model, &who).unwrap_or(0) as i32;
                self.slide_to(&who, (now + by).clamp(0, 100) as u32);
            }
            Action::SlideTo(who, percent) => self.slide_to(&who, percent.min(100)),
            Action::Month(by) => {
                let waits = self.model.notifs.waits();
                if let Some(Popup { kind: PopupKind::Calendar { offset, month }, .. }) = &mut self.popup {
                    // (the date, pressed while this month is there, folds away one that was asked for)
                    *month = !waits && (by != 0 || *offset != 0 || !*month);
                    *offset = if by == 0 { 0 } else { (*offset + by).clamp(-1200, 1200) };
                    self.dirty = true;
                }
            }
            Action::Card(hit) => {
                if let Some(Popup { kind: PopupKind::Addon(i), .. }) = self.popup {
                    self.card_press(i, hit);
                }
            }
            Action::Clock => self.toggle_calendar(),
            Action::Addon(i) => {
                // an add-on with no card but a window of its own opens it; the others show their card (read again, so it is fresh)
                if let Some(cmd) = self.model.addons.get(i).filter(|a| a.card.is_empty() && a.tabs.is_empty()).and_then(|a| a.open.clone())
                {
                    started::start(std::process::Command::new(&cmd[0]).args(&cmd[1..]).stdin(std::process::Stdio::null()));
                } else {
                    self.addons_now.ask();
                    self.addon_field = None;
                    self.card_on = None;
                    self.addon_refreshed = None;
                    // every card opens with its lines closed
                    self.addon_opened = None;
                    self.show_addons();
                    // the entries of a tray icon it stands in for, fresh (an app may change its menu at any time)
                    self.read_card_menus(Some(i));
                    self.toggle_popup(PopupKind::Addon(i));
                }
            }
            Action::Notch => {
                self.open_full_from_tab();
            }
            Action::NotchSection(i) => {
                if let Some(Popup { kind: PopupKind::Fylgja(st), .. }) = &mut self.popup {
                    st.section = i;
                    self.dirty = true;
                }
            }
            Action::Workspace(i) => {
                // the bar draws desktop 1 before it has read the desktops: a click then reads them now, as "+" does (YGG-129)
                let Some(id) = self.model.status.desktops.get(i).map(|d| d.id.clone()) else {
                    return self.asks.tell(move || wm::show_desktop_at(i));
                };
                self.asks.tell(move || wm::show_desktop(&id));
                self.model.status.current = i;
                self.dirty = true;
            }
            // (the desktops are counted now, not from the last refresh, so the new one always goes after the last)
            Action::NewWorkspace => self.asks.tell(wm::new_desktop),
            Action::Network => run(&["yggdrasil-settings", "network"]),
            Action::Bluetooth => run(&["yggdrasil-settings", "bluetooth"]),
            Action::Vpn => self.show_vpn_app(),
            Action::Dock(app_id) => self.click_dock(&app_id),
            Action::DockWin(_, wi) => {
                if let Some(w) = self.model.wins.get(wi) {
                    w.activate(self.seat.as_ref());
                }
            }
            Action::ToastOpen(id) => self.open_notification(id),
            // a question beside its buttons: a near miss answers nothing and puts nothing away
            Action::ToastCard(_) => {}
            Action::ToastButton(id, i) if self.model.notifs.get(id).is_some_and(|n| updated::is_restart(n) || older::is_one(n)) => {
                if updated::restarts(i) {
                    self.start_confirm(shell::PowerAct::Restart);
                }
                self.remove_notif(id, 2);
            }
            Action::ToastButton(id, i) if self.model.notifs.get(id).is_some_and(reminders::is_one) => {
                if let Some(n) = self.model.notifs.get(id).filter(|_| reminders::is_again(i)) {
                    self.model.fylgja.reminders.again(n.summary.clone(), clock::now());
                }
                self.remove_notif(id, 2);
            }
            // one of the panel's own: no app hears of its button, which opens what a click on it opens
            Action::ToastButton(id, _) if self.model.notifs.get(id).is_some_and(|n| !n.link.is_empty()) => self.open_notification(id),
            Action::ToastButton(id, i) => {
                if let Some(n) = self.model.notifs.get(id).cloned() {
                    if let Some((key, _)) = notify::toast_actions(&n).get(i) {
                        notify::emit_action(id, n.asks.as_ref(), key);
                    }
                }
                self.remove_notif(id, 2);
            }
            Action::Tray(key) => {
                let (along, out) = (self.pointer_pos.0, self.click_output.or_else(|| self.dock_output()));
                let at = out.map_or(along, |o| self.under_bar(along, o));
                self.tray_click(&key, "Activate", at);
            }
            Action::Fold | Action::Desktops => self.toggle_list(action),
            Action::Notifications => {
                if self.windows_layout() {
                    self.toggle_centre();
                } else if self.model.conf.notify_pane {
                    self.toggle_calendar();
                } else {
                    self.show_fylgja_section(fylgja::NOTIFS);
                }
            }
            Action::ToastClose(id) => {
                self.toasts.remove(id);
                self.toasts_changed();
            }
            Action::ToastReply(id) => self.reply_start(id),
            Action::ToastSend(id) => self.reply_send(id),
            Action::Wallpaper(p) => self.fylgja_act(fylgja::FHit { rect: (0.0, 0.0, 0.0, 0.0), act: fylgja::FAct::Wall(p) }, 0.0),
            Action::MenuEntry(key, id) if key == foldlist::MENU => {
                if let Some(row) = self.folded_rows().into_iter().find(|r| r.id() == id) {
                    self.row_by_key(trayui::RowAct::Press(row.act));
                }
            }
            Action::MenuEntry(key, id) => {
                // as a click on its row: an entry with entries of its own opens them, the others are chosen
                let opens = match &self.popup {
                    Some(Popup {
                        kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Menu { key: k, items, path }, .. }),
                        ..
                    }) if *k == key => trayui::current(items, path).iter().find(|e| e.id == id).map(|e| !e.children.is_empty()),
                    _ => None,
                };
                match opens {
                    Some(true) => self.tray_row(trayui::RowAct::Sub(id)),
                    Some(false) => self.tray_row(trayui::RowAct::Choose(key, id)),
                    None => {}
                }
            }
        }
    }

    fn click_dock(&mut self, app_id: &str) {
        let items = shell::dock_items(&self.model);
        let Some(item) = items.iter().find(|i| i.app_id == app_id) else { return };
        // The second click of a double click does nothing: it started the app a second time, or put the window away that the first one had
        // brought. (With several windows each click goes to the next.)
        let now = Instant::now();
        let again =
            self.dock_clicked.take().is_some_and(|(id, at)| id == app_id && now.saturating_duration_since(at) <= finder::DOUBLE_TAP);
        if again && item.wins.len() < 2 {
            return;
        }
        self.dock_clicked = Some((app_id.to_string(), now));
        if app_id == shell::TRASH_ID {
            // Minos, on the trash folder.
            if let Some(dir) = shell::trash_dir() {
                let _ = std::fs::create_dir_all(&dir);
                started::start(
                    std::process::Command::new("setsid")
                        .arg("-f")
                        .arg("minos")
                        .arg(dir)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null()),
                );
            }
            return;
        }
        if item.wins.is_empty() {
            if let Some(app) = self.model.apps.iter().find(|a| a.id == app_id) {
                apps::launch(app);
            }
            return;
        }
        // One window: focus it, or minimize it if it already has focus. Several: go to the next. A minimized window is never
        // the one with focus, whatever the compositor's states still say: a click on it brings it back (a minimized window
        // still marked active was minimized again by every click, so the dock seemed dead; the laptop, 2026-11-20).
        let wins = &self.model.wins;
        let active_pos = item.wins.iter().position(|&i| wins[i].active() && !wins[i].minimized());
        let target = match active_pos {
            Some(p) if item.wins.len() == 1 => {
                wins[item.wins[p]].minimize();
                return;
            }
            Some(p) => item.wins[(p + 1) % item.wins.len()],
            None => item.wins[0],
        };
        wins[target].activate(self.seat.as_ref());
    }

    fn surf_index(&self, wl: &WlSurface) -> Option<usize> {
        self.surfs.iter().position(|s| &s.wl == wl)
    }

    fn set_cursor(&self, serial: u32) {
        if let Some(c) = &self.cursor {
            c.set_shape(serial, Shape::Default);
        }
    }

    /// Which dock app the pointer is on, if any.
    fn dock_app_at(&self, i: usize, new: Option<usize>) -> Option<&String> {
        if !matches!(self.surfs[i].kind, Kind::Dock | Kind::Taskbar) {
            return None;
        }
        match &self.surfs[i].hits.get(new?)?.action {
            Action::Dock(id) | Action::DockWin(id, _) => Some(id),
            _ => None,
        }
    }

    /// The same, and where along the pop-up its menu or window list hangs: that is work, not for each movement of the pointer.
    fn dock_item_at(&self, i: usize, new: Option<usize>) -> Option<(String, f32)> {
        let kind = self.surfs[i].kind;
        let id = self.dock_app_at(i, new)?.clone();
        let hit = self.surfs[i].hits.get(new?)?;
        let s = self.scale_of(&self.surfs[i]);
        if kind == Kind::Taskbar {
            // drawn as big as the pop-ups (the text size): its units are theirs, and the card hangs beside it (`hang_for`)
            return Some((id, taskbar::along_of(self.model.conf.taskbar_edge, hit.rect, s)));
        }
        let (items, layout) = self.dock_layout(self.surfs[i].output);
        let along = layout.anchor(items.iter().position(|it| it.app_id == id)?)?;
        // in the pop-up's own units (it grows with the text size; the dock does not)
        Some((id, along / paint::zoom(&self.model.conf)))
    }

    /// The pointer moved with a pinned dock app pressed: once it has gone a few pixels along the dock the app is dragged, and
    /// it takes the place of the pinned app under the pointer as it goes (the others move aside at once).
    fn dock_drag_moved(&mut self) {
        let Some((id, start, dragging)) = self.dock_press.clone() else { return };
        let on_taskbar = self.pointer_surface.and_then(|i| self.surfs.get(i)).is_some_and(|s| s.kind == Kind::Taskbar);
        let vertical = if on_taskbar { self.model.conf.taskbar_edge.vertical() } else { self.model.conf.dock_pos.vertical() };
        let (px, py) = self.pointer_pos;
        if !dragging {
            let moved = if vertical { py - start.1 } else { px - start.0 };
            if moved.abs() < 8.0 {
                return;
            }
            // the window list that was about to open (or is open), and the menu a held finger was about to open, step aside
            // for the drag
            self.dock_hover = None;
            self.dock_hold = None;
            if self.windows_popup_open() {
                self.close_popup();
            }
            self.dock_press = Some((id.clone(), start, true));
        }
        let was = self.model.dock.held.clone();
        self.model.dock.held.get_or_insert(dock::Held { id: id.clone(), slot: None });
        let slot = if on_taskbar {
            let along = if vertical { py } else { px };
            let items = shell::dock_items(&self.model).into_iter();
            let shown: Vec<String> = items.filter(|it| it.part == dock::Part::Pinned).map(|it| it.app_id).collect();
            Some(self.taskbar_slot(&shown, along))
        } else {
            // in the dock as it is on screen, with the app where it was shown last
            let output = self.pointer_surface.and_then(|i| self.surfs.get(i)).map(|s| s.output).unwrap_or_default();
            let layout = self.dock_layout(output).1;
            layout.drop_at(layout.along((px, py)), self.model.pinned.contains(&id))
        };
        let held = Some(dock::Held { id, slot });
        self.dirty |= held != was;
        self.model.dock.held = held;
    }

    /// Which of the shown pinned apps' places on the taskbar is under `along` (its own units): the first whose button ends past
    /// it, else the last.
    fn taskbar_slot(&self, shown: &[String], along: f32) -> usize {
        let Some(bar) = self.surfs.iter().find(|s| s.kind == Kind::Taskbar) else { return 0 };
        let s = self.scale_of(bar);
        let vertical = self.model.conf.taskbar_edge.vertical();
        let ends: Vec<f32> = bar
            .hits
            .iter()
            .filter_map(|h| match &h.action {
                Action::Dock(id) if shown.contains(id) => Some(if vertical { h.rect.1 + h.rect.3 } else { h.rect.0 + h.rect.2 } / s),
                _ => None,
            })
            .collect();
        ends.iter().position(|e| along < *e).unwrap_or(ends.len().saturating_sub(1))
    }

    /// The pointer moved with the taskbar pressed on an empty part: past `taskbar::DRAG_START` it is being dragged, and the edge
    /// the pointer points at shows the drop preview (none while that is the taskbar's own edge). The press keeps the pointer on
    /// the taskbar's surface until the button comes up, so its place on the screen is the taskbar's corner plus the pointer.
    fn taskbar_move_moved(&mut self) {
        let Some((from, to)) = self.bar_move else { return };
        let Some(i) = self.surfs.iter().position(|s| s.kind == Kind::Taskbar) else {
            self.bar_move = None;
            return;
        };
        let z = self.zoom_of(&self.surfs[i]);
        let (px, py) = (self.pointer_pos.0 * z, self.pointer_pos.1 * z);
        if to.is_none() && (px - from.0 * z).hypot(py - from.1 * z) < taskbar::DRAG_START {
            return;
        }
        let Some((_, _, ow, oh)) = self.area_of(self.surfs[i].output) else { return };
        let screen = (ow as f32, oh as f32);
        let corner = taskbar::origin(self.model.conf.taskbar_edge, screen, (self.surfs[i].w as f32, self.surfs[i].h as f32));
        let edge = taskbar::edge_at(screen.0, screen.1, corner.0 + px, corner.1 + py);
        if to != Some(edge) {
            self.bar_move = Some((from, Some(edge)));
            self.show_taskbar_drop((edge != self.model.conf.taskbar_edge).then_some(edge));
            self.dirty = true;
        }
    }

    /// The left button came up after pressing the taskbar's empty part: dragged to another edge, it moves there and the edge is
    /// remembered (panel.conf, as Settings writes it).
    fn taskbar_move_released(&mut self) {
        let Some((_, to)) = self.bar_move.take() else { return };
        self.show_taskbar_drop(None);
        if let Some(edge) = to.filter(|e| *e != self.model.conf.taskbar_edge) {
            self.change_taskbar(|c| c.taskbar_edge = edge);
        }
    }

    /// The left button came up: a dragged dock app stays where it was let go (the order is saved, and one of the middle part that was let
    /// go among the pinned ones is pinned there), an undragged one was a click if it was let go on its icon.
    fn dock_drag_released(&mut self) {
        let Some((id, start, dragging)) = self.dock_press.take() else { return };
        if !dragging {
            // (let go somewhere else, straight up from the dock say, it was not meant; a few pixels off are)
            let near = (self.pointer_pos.0 - start.0).hypot(self.pointer_pos.1 - start.1) <= 8.0;
            let on_it = |i| self.dock_app_at(i, self.under_pointer(i)) == Some(&id);
            if near || self.pointer_surface.is_some_and(on_it) {
                self.click(Action::Dock(id));
            }
            return;
        }
        let order = shell::dragged(&self.model).into_owned();
        self.model.dock.held = None;
        if order != self.model.pinned {
            let was = std::mem::replace(&mut self.model.pinned, order.clone());
            self.saver.save("the dock's order was", move || {
                let saved = if was.contains(&id) { pins::reorder(&order) } else { pins::pin_among(&id, &order) };
                saved.map_err(|e| e.to_string())
            });
        }
        // it lies under the pointer
        if let Some(i) = self.pointer_surface {
            self.surfs[i].hover = self.under_pointer(i);
        }
        self.dirty = true;
    }

    /// A finger held on a dock app moved: once it is off the app it holds it no longer, and no menu opens.
    fn hold_moved(&mut self) {
        let Some((held, ..)) = &self.dock_hold else { return };
        let Some(i) = self.pointer_surface else { return };
        let under = self.under_pointer(i);
        if self.dock_app_at(i, under).is_none_or(|id| id != held) {
            self.dock_hold = None;
        }
    }

    /// Does `then` for a press made at `at` on this part of a notification, under the pointer, if it counts (`if_taken`). The second of
    /// a double click on a caret does not count on what the opened row brought there: that would put the notification away instead.
    fn if_counts(&mut self, part: &notify::NAct, at: Instant, then: impl FnOnce(&mut State) + Send + 'static) -> bool {
        let again = |(pressed, (x, y)): (Instant, (f32, f32))| {
            let there = (self.pointer_pos.0 - x).hypot(self.pointer_pos.1 - y) <= 8.0;
            there && at.saturating_duration_since(pressed) < notify::seen_for()
        };
        let on = self.pointer_surface.filter(|_| !self.whole_at.is_some_and(again));
        on.is_some_and(|i| self.if_taken(i, part, at, then))
    }

    /// Whether the pointer is on the open list of the kept notifications.
    fn on_list(&self) -> bool {
        let at = self.pointer_pos;
        let popup = self.pointer_surface.is_some_and(|i| self.surfs[i].kind == Kind::Popup) && quick::over(at, self.popup_card);
        popup
            && match &self.popup {
                Some(Popup { kind: PopupKind::Fylgja(st), .. }) => st.open && st.section == fylgja::NOTIFS,
                Some(Popup { kind: PopupKind::Calendar { .. }, .. }) => self.model.conf.notify_pane && at.1 >= self.pane_top,
                Some(Popup { kind: PopupKind::Centre(_), .. }) => quick::over(at, self.centre_list),
                _ => false,
            }
    }

    /// What of the open list is under the pointer (the last drawn is on top).
    fn list_part(&self) -> Option<notify::NAct> {
        self.list_hits().into_iter().rev().find(|(r, _)| quick::over(self.pointer_pos, *r)).map(|(_, a)| a)
    }

    /// The finger on the list moved: once it is no tap any more the list scrolls with it, a step at a time.
    fn list_dragged(&mut self) {
        let Some(t) = &mut self.list_touch else { return };
        let y = self.pointer_pos.1;
        if !t.scrolls && (y - t.y).abs() <= 8.0 {
            return;
        }
        t.scrolls = true;
        let by = ((t.y - y) / notify::STEP) as i32;
        t.y -= by as f32 * notify::STEP;
        if by != 0 {
            self.notch_mouse();
            self.model.notifs.wheel(by);
            self.dirty = true;
        }
    }

    /// The finger on the list was lifted: a tap presses what it came down on, if that is still under it.
    fn list_tapped(&mut self, t: ListTouch) {
        let Some(part) = t.part.filter(|p| !t.scrolls && self.list_part().as_ref() == Some(p)) else { return };
        self.notch_mouse();
        self.if_counts(&part.clone(), t.at, |st| st.notif_act(part));
    }

    /// The finger on the start menu moved: once it is no tap any more what it came down on scrolls with it, a row at a time.
    fn start_dragged(&mut self) {
        let (Some(t), Some(Popup { kind: PopupKind::Start(st), .. })) = (&mut self.start_touch, &mut self.popup) else { return };
        let y = self.pointer_pos.1;
        if !t.scrolls && (y - t.y).abs() <= 8.0 {
            return;
        }
        t.scrolls = true;
        // nothing is pointed at by a finger that scrolls
        self.pointer_pos = AWAY;
        let row = if t.on == startmenu::Scrolls::Pins { self.start_parts.pin_row } else { self.start_parts.list_row };
        let by = ((t.y - y) / row) as i32;
        t.y -= by as f32 * row;
        // (with the power choices open there is nothing to scroll)
        if by != 0 && !st.power_open {
            st.scroll_by(t.on, by, &self.start_parts, self.start_max);
            self.dirty = true;
        }
    }

    /// What of surface `i`, where the pointer is, is under it.
    fn under_pointer(&self, i: usize) -> Option<usize> {
        hit_at(&self.surfs[i].hits, self.pointer_pos, self.scale_of(&self.surfs[i]))
    }

    /// The pop-up under the pointer.
    fn toast_under_pointer(&self) -> Option<u32> {
        let i = self.pointer_surface?;
        match self.surfs[i].hits.get(self.under_pointer(i)?)?.action {
            Action::ToastButton(id, _)
            | Action::ToastOpen(id)
            | Action::ToastCard(id)
            | Action::ToastClose(id)
            | Action::ToastReply(id)
            | Action::ToastSend(id) => Some(id),
            _ => None,
        }
    }

    fn hover_at(&mut self) {
        let Some(i) = self.pointer_surface else { return };
        let new = self.under_pointer(i);
        // resting on a dock app starts the second after which its windows are listed
        match self.dock_app_at(i, new).cloned() {
            Some(id) if id != shell::TRASH_ID => {
                let rests = |st: &State| st.dock_item_at(i, new).map(|(id, along)| (id, Instant::now(), along, st.surfs[i].output));
                let open_for = match &self.popup {
                    Some(Popup { kind: PopupKind::Tray(trayui::TrayPop { mode: trayui::TrayMode::Windows { app_id }, .. }), .. }) => {
                        Some(app_id.clone())
                    }
                    _ => None,
                };
                match open_for {
                    // still on the app whose windows are listed: leave everything as it is
                    Some(open) if open == id => {}
                    Some(_) => {
                        // another app: its list comes after its own second
                        self.dock_hover = rests(self);
                        self.close_popup();
                    }
                    None => {
                        if self.dock_hover.as_ref().map(|h| h.0 != id).unwrap_or(true) {
                            self.dock_hover = rests(self);
                        }
                    }
                }
                self.preview_close = None;
            }
            _ => {
                if matches!(self.surfs[i].kind, Kind::Dock | Kind::Taskbar) {
                    self.dock_hover = None;
                    // beside the shelf of a dock whose icons got smaller, between an icon and its list: that is no way out of it (the Trash is)
                    let layout = self.dock_layout(self.surfs[i].output).1;
                    let along = (layout.start() + layout.along(self.pointer_pos)) / paint::zoom(&self.model.conf);
                    let there = match self.model.conf.dock_pos {
                        DockPos::Bottom => (along, f32::MAX),
                        DockPos::Left => (f32::MIN, along),
                        DockPos::Right => (f32::MAX, along),
                    };
                    if self.surfs[i].kind == Kind::Dock && new.is_none() && self.on_the_way(there) {
                        self.preview_close = None;
                    } else if self.preview_close.is_none() && self.windows_popup_open() {
                        self.preview_close = Some(Instant::now() + Duration::from_millis(350));
                    }
                }
            }
        }
        if new != self.surfs[i].hover {
            self.surfs[i].hover = new;
            self.relight(i);
        }
        // Fylgja opens when the pointer has rested on the notch's tab for a moment, and closes when it leaves
        if matches!(self.surfs[i].kind, Kind::Bar { .. }) {
            let on_tab = new
                .and_then(|h| self.surfs[i].hits.get(h))
                .map(|h| h.action == Action::Notch || matches!(h.action, Action::NotchSection(_)))
                .unwrap_or(false);
            let out = self.surfs[i].output;
            self.tab_hover = on_tab;
            if on_tab {
                self.tab_output = out;
                if !self.tab_on && self.popup.is_none() {
                    self.tab_on = true;
                    self.tab_output = out;
                    self.tab_gen += 1;
                    let (g, tx) = (self.tab_gen, self.tab_tx.clone());
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(150));
                        let _ = tx.send(g);
                    });
                }
            } else {
                self.tab_on = false;
                if matches!(&self.popup, Some(Popup { kind: PopupKind::Fylgja(st), .. }) if !st.pinned) {
                    self.retract_fylgja();
                }
            }
        }
    }
}

// ------------------------------------------------------------------ Wayland dispatch

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == "wl_output" => {
                let wl = registry.bind::<WlOutput, _, _>(name, version.min(4), qh, name);
                let xdg = state.xdg_output_mgr.as_ref().map(|m| m.get_xdg_output(&wl, qh, name));
                state.outputs.insert(name, Out::new(wl, xdg));
            }
            wl_registry::Event::GlobalRemove { name } if state.outputs.remove(&name).is_some() => {
                state.built = false; // a screen went away: rebuild
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, u32> for State {
    fn event(state: &mut Self, _: &WlOutput, event: wl_output::Event, key: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let Some(o) = state.outputs.get_mut(key) else { return };
        match event {
            wl_output::Event::Name { name } => o.name = name,
            wl_output::Event::Geometry { make, model, .. } => {
                if o.ready && (o.make != make || o.model != model) {
                    state.built = false; // another monitor behind the same output: it may be the main one now, or no longer
                }
                o.make = make;
                o.model = model;
            }
            wl_output::Event::Scale { factor } => {
                o.scale = factor.max(1);
                state.dirty = true;
            }
            wl_output::Event::Done if !o.ready => {
                o.ready = true;
                state.built = false;
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ZxdgOutputManagerV1);

impl Dispatch<ZxdgOutputV1, u32> for State {
    fn event(state: &mut Self, _: &ZxdgOutputV1, event: zxdg_output_v1::Event, key: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let Some(o) = state.outputs.get_mut(key) else { return };
        let (mut x, mut y, mut w, mut h) = o.logical.unwrap_or((0, 0, 0, 0));
        match event {
            zxdg_output_v1::Event::LogicalPosition { x: nx, y: ny } => {
                x = nx;
                y = ny;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                w = width.max(0) as u32;
                h = height.max(0) as u32;
            }
            zxdg_output_v1::Event::Done if w > 0 && h > 0 => {}
            _ => return,
        }
        let new = Some((x, y, w, h));
        if new != o.logical && w > 0 && h > 0 {
            o.logical = new;
            state.built = false; // the screen's size or place changed: place the dock and the popups again
            state.dirty = true;
        } else if w == 0 || h == 0 {
            o.logical = new;
        }
    }
}

impl Dispatch<WlRegion, ()> for State {
    fn event(_: &mut Self, _: &WlRegion, _: <WlRegion as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlSurface, ()> for State {
    fn event(_: &mut Self, _: &WlSurface, _: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// The screen is ready for a surface's next picture; the loop draws it, if there is one (`step`).
impl Dispatch<WlCallback, usize> for State {
    fn event(state: &mut Self, _: &WlCallback, event: wl_callback::Event, id: &usize, _: &Connection, _: &QueueHandle<Self>) {
        if let (wl_callback::Event::Done { .. }, Some(i)) = (event, state.surfs.iter().position(|s| s.id == *id)) {
            let steps = state.steps(i);
            state.surfs[i].drawn.ready(steps);
        }
    }
}

impl Dispatch<WlBuffer, Arc<AtomicBool>> for State {
    fn event(state: &mut Self, _: &WlBuffer, event: wl_buffer::Event, busy: &Arc<AtomicBool>, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            busy.store(false, Ordering::Release);
            if std::mem::take(&mut state.buffers_starved) {
                state.dirty = true;
            }
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, usize> for State {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        id: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                layer.ack_configure(serial);
                let Some(i) = state.surfs.iter().position(|s| s.id == *id) else { return };
                if std::env::var_os("YGGDRASIL_PANEL_DEBUG").is_some() {
                    eprintln!("configure surface {} ({:?}): {}x{}", id, state.surfs[i].kind, width, height);
                }
                let s = &mut state.surfs[i];
                if width > 0 {
                    s.w = width;
                }
                // (a new surface may have more room than the one before it)
                let other = height > 0 && s.h != height || !s.configured;
                if height > 0 {
                    s.h = height;
                }
                s.configured = true;
                if s.kind == Kind::Toast && other {
                    // more or less room for the pop-ups than was reckoned with (they are drawn after this)
                    state.toasts_changed();
                } else if s.kind == Kind::Wallpaper {
                    // (drawn after this too: a new scale may come with the next event, and the picture is made for both)
                    state.dirty = true;
                } else {
                    state.now = drawn::Moment::now();
                    if state.draw(i) {
                        // what was acknowledged takes a commit
                        state.surfs[i].wl.commit();
                    }
                }
                let _ = state.conn.flush();
            }
            zwlr_layer_surface_v1::Event::Closed => {
                // The screen went away or the compositor revoked the surface; rebuild from scratch. The popover's surface
                // closes the popover with it: removing only the surface left the panel thinking one was open.
                if let Some(i) = state.surfs.iter().position(|s| s.id == *id) {
                    if state.surfs[i].kind == Kind::Popup {
                        state.close_popup();
                    } else {
                        let s = state.take_surf(i);
                        s.destroy();
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = event {
            // A device kind that goes away (the last mouse unplugged, a keyboard asleep) is given back; when it returns a new one is
            // made, since the compositor no longer sends anything to the old one. One of each at a time: the compositor may say
            // the capabilities again with nothing changed.
            let release = seat.version() >= 3;
            if c.contains(wl_seat::Capability::Keyboard) {
                if state.keyboard.is_none() {
                    state.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            } else if let Some(k) = state.keyboard.take() {
                if release {
                    k.release();
                }
                state.repeat = None;
            }
            if c.contains(wl_seat::Capability::Touch) {
                if state.touch.is_none() {
                    state.touch = Some(seat.get_touch(qh, ()));
                }
            } else if let Some(t) = state.touch.take() {
                if release {
                    t.release();
                }
                state.touch_id = None;
            }
            if c.contains(wl_seat::Capability::Pointer) {
                state.seat = Some(seat.clone());
                if state.pointer.is_none() {
                    let p = seat.get_pointer(qh, ());
                    if let Some(m) = &state.cursor_mgr {
                        state.cursor = Some(m.get_pointer(&p, qh, ()));
                    }
                    state.pointer = Some(p);
                }
            } else if let Some(p) = state.pointer.take() {
                if let Some(c) = state.cursor.take() {
                    c.destroy();
                }
                if release {
                    p.release();
                }
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for State {
    fn event(state: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
                // SAFETY: the compositor hands us a read-only descriptor of exactly `size` bytes.
                if let Ok(Some(km)) =
                    unsafe { xkb::Keymap::new_from_fd(&ctx, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) }
                {
                    state.xkb = Some(xkb::State::new(&km));
                }
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if let Some(x) = &mut state.xkb {
                    x.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.repeat_rate = rate.max(0) as u32;
                state.repeat_delay = delay.max(0) as u32;
            }
            wl_keyboard::Event::Key { time, key, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } => {
                state.key_pressed(key, notify::pressed_at(time));
                // holding Backspace, an arrow or a letter in the start menu (or a reply field) repeats it
                let repeats = state.xkb.as_ref().map(|x| x.get_keymap().key_repeats(xkb::Keycode::new(key + 8))).unwrap_or(false);
                state.repeat = if state.keys_repeat() && repeats && state.repeat_rate > 0 {
                    Some((key, Instant::now() + Duration::from_millis(state.repeat_delay as u64)))
                } else {
                    None
                };
            }
            wl_keyboard::Event::Key { key, state: WEnum::Value(wl_keyboard::KeyState::Released), .. }
                if state.repeat.map(|r| r.0) == Some(key) =>
            {
                state.repeat = None;
            }
            // the keyboard went from where Win + B had put it: to a window, or to what was opened there
            wl_keyboard::Event::Leave { surface, .. } if state.surf_index(&surface).is_some_and(|i| state.keys_at() == Some(i)) => {
                state.keys_end();
            }
            // the keyboard went from the pop-ups to a window (a click on it): typing no longer goes to the reply field
            wl_keyboard::Event::Leave { surface, .. } if state.surf_index(&surface).is_some_and(|i| state.surfs[i].kind == Kind::Toast) => {
                state.reply_leave();
            }
            // it went from the open list or card: to a window that came forward (Alt+Tab), unless another surface of the panel has it
            wl_keyboard::Event::Leave { surface, .. } if state.surf_index(&surface).is_some_and(|i| state.surfs[i].kind == Kind::Popup) => {
                state.popup_left = Some(surface);
            }
            // (the list itself gets it back at once when it was just sending a picture: it was left all the same)
            wl_keyboard::Event::Enter { surface, .. }
                if state.surf_index(&surface).is_some() && state.popup_left.as_ref() != Some(&surface) =>
            {
                state.popup_left = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(state: &mut Self, _: &WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match &event {
            wl_pointer::Event::Enter { surface, surface_x, surface_y, .. } => {
                state.mouse_at = state.surf_index(surface).map(|i| (state.surfs[i].id, *surface_x, *surface_y));
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.mouse_at = state.mouse_at.map(|(id, ..)| (id, *surface_x, *surface_y));
            }
            wl_pointer::Event::Leave { .. } => state.mouse_at = None,
            _ => {}
        }
        pointer_event(state, event);
    }
}

/// A finger on the open list of the kept notifications: when it came down, where the list is scrolled from, what it is on, which is
/// pressed when it is lifted, and whether it scrolls the list instead.
struct ListTouch {
    at: Instant,
    y: f32,
    part: Option<notify::NAct>,
    scrolls: bool,
}

/// A finger on the start menu: where it is (`y` moves along as the menu scrolls), what of it scrolls there, what it came down on, and
/// whether it moved too far for a tap.
struct StartTouch {
    y: f32,
    on: startmenu::Scrolls,
    act: Option<shell::StartAct>,
    scrolls: bool,
}

/// Where a pointer is that is on nothing.
const AWAY: (f32, f32) = (-9.0, -9.0);

/// A finger on a touch screen (a tablet or a 2-in-1): a tap is the pointer arriving there, pressing and letting go; a drag moves it. Only the
/// first finger counts. Wayland does not turn touches into clicks by itself, so without this nothing on the bar, dock or menus answered a tap.
impl Dispatch<WlTouch, ()> for State {
    fn event(state: &mut Self, _: &WlTouch, event: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_touch::Event::Down { serial, time, surface, id, x, y } => {
                if state.touch_id.is_some() {
                    // the earlier finger's surface is gone (its `up` never comes): that touch is over
                    if state.touch_surf.is_some_and(|t| state.surfs.iter().any(|s| s.id == t)) {
                        return;
                    }
                    state.touch_lifted();
                }
                state.touch_id = Some(id);
                state.touch_surf = state.surf_index(&surface).map(|i| state.surfs[i].id);
                pointer_event(state, wl_pointer::Event::Enter { serial, surface, surface_x: x, surface_y: y });
                // what is under the finger now decides, not what was under the last touch: Enter can stop early (while Fylgja
                // or the window previews follow the pointer) and leave the notch's flag from before
                state.hover_at();
                // on the notch: the finger pulls Fylgja down (in any mode: laptop, tent or tablet)
                if state.tab_hover && state.popup.is_none() {
                    state.start_pull(state.pointer_pos.1);
                    return;
                }
                // on the list of notifications: it may be a tap or scroll the list
                if state.on_list() {
                    let (at, y, part) = (notify::pressed_at(time), state.pointer_pos.1, state.list_part());
                    state.list_touch = Some(ListTouch { at, y, part, scrolls: false });
                    return;
                }
                // on the start menu: the same (beside it, the press puts it away at once)
                let at = state.pointer_pos;
                if matches!(state.popup, Some(Popup { kind: PopupKind::Start(_), .. }))
                    && state.pointer_surface.is_some_and(|i| state.surfs[i].kind == Kind::Popup)
                    && quick::over(at, state.popup_card)
                {
                    let act = shell::start_hit_at(&state.start_hits, at.0, at.1).cloned();
                    state.start_touch = Some(StartTouch { y: at.1, on: state.start_parts.scrolled_at(at), act, scrolls: false });
                    return;
                }
                pointer_event(
                    state,
                    wl_pointer::Event::Button { serial, time, button: 272, state: WEnum::Value(wl_pointer::ButtonState::Pressed) },
                );
            }
            wl_touch::Event::Motion { time, id, x, y } if state.touch_id == Some(id) => {
                if state.fy_pull.is_some() {
                    state.pull_moved(state.own_units(x, y).1);
                    return;
                }
                pointer_event(state, wl_pointer::Event::Motion { time, surface_x: x, surface_y: y });
                state.list_dragged();
                state.start_dragged();
            }
            wl_touch::Event::Up { serial, time, id } if state.touch_id == Some(id) => {
                state.touch_id = None;
                if state.fy_pull.is_some() {
                    state.pull_released();
                    state.touch_lifted();
                    return;
                }
                if let Some(t) = state.list_touch.take() {
                    state.list_tapped(t);
                }
                if let Some(t) = state.start_touch.take() {
                    let (x, y) = state.pointer_pos;
                    if !t.scrolls && shell::start_hit_at(&state.start_hits, x, y) == t.act.as_ref() {
                        // a tap: the press that was held back
                        let pressed = WEnum::Value(wl_pointer::ButtonState::Pressed);
                        pointer_event(state, wl_pointer::Event::Button { serial, time, button: 272, state: pressed });
                    }
                }
                pointer_event(
                    state,
                    wl_pointer::Event::Button { serial, time, button: 272, state: WEnum::Value(wl_pointer::ButtonState::Released) },
                );
                state.touch_lifted();
            }
            wl_touch::Event::Cancel if state.touch_id.take().is_some() => {
                state.dock_tap = None;
                state.dock_hold = None;
                // it let nothing go: what it is on is not clicked, and an app that it dragged goes back
                (state.dock_press, state.model.dock.held) = (None, None);
                state.dirty = true;
                if state.fy_pull.is_some() {
                    state.pull_released();
                    state.touch_lifted();
                    return;
                }
                pointer_event(
                    state,
                    wl_pointer::Event::Button { serial: 0, time: 0, button: 272, state: WEnum::Value(wl_pointer::ButtonState::Released) },
                );
                state.touch_lifted();
            }
            _ => {}
        }
    }
}

fn overlap(a: notify::Rect, b: notify::Rect) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Whether one of these places reaches into `r`.
fn hidden(r: notify::Rect, places: &[notify::Rect]) -> bool {
    places.iter().any(|p| overlap(r, *p))
}

/// The room along a screen's edges that windows are kept out of, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Reserved {
    top: u32,
    right: u32,
    bottom: u32,
    left: u32,
}

impl Reserved {
    /// Whether the macOS-style layout's dock keeps windows out of its edge: nothing else there is at a side or the bottom.
    fn by_dock(&self) -> bool {
        self.left + self.right + self.bottom > 0
    }
}

/// Where a card that is a surface of its own lies on a screen of this size, from the corner of the free room at the bottom right:
/// the spotlight and the shortcuts over everything, the zones' sheet over the free room, the log-out card and a display's number
/// in the middle of the screen, the voice's pill at the middle of its top, the volume in the middle of the free room `up` from its
/// foot, the taskbar's preview along the edge it is dragged to.
fn card_from_corner(
    kind: Kind,
    (w, h): (u32, u32),
    (sw, sh): (u32, u32),
    taken: Reserved,
    up: i32,
    edge: Option<TaskbarEdge>,
) -> Option<notify::Rect> {
    let (w, h, sw, sh) = (w as f32, h as f32, sw as f32, sh as f32);
    let (right, bottom) = (sw - taken.right as f32, sh - taken.bottom as f32);
    let (x, y) = match kind {
        Kind::Finder | Kind::Cheat => return Some((-right, -bottom, sw, sh)),
        Kind::Popup => (right - w, bottom - h),
        Kind::Confirm | Kind::Identify(_) => ((sw - w) / 2.0, (sh - h) / 2.0),
        Kind::Voice => ((sw - w) / 2.0, 0.0),
        Kind::Osd => ((taken.left as f32 + right - w) / 2.0, bottom - up as f32 - h),
        Kind::TaskbarDrop => taskbar::origin(edge?, (sw, sh), (w, h)),
        _ => return None,
    };
    Some((x - right, y - bottom, w, h))
}

/// Whether one of a screen's open surfaces (what it is, whether it is drawn, what it hides) lies in the pop-ups' corner: the
/// notification centre and the pane, which have a question's buttons themselves, quick settings, a menu or card that reaches
/// there, the shortcuts, the log-out card. None: that is not known yet, as one of them is not drawn.
fn corner_taken<'a>(open: impl Iterator<Item = (Kind, bool, &'a [notify::Rect])>, corner: notify::Rect) -> Option<bool> {
    let mut taken = false;
    for (_, drawn, hides) in open.filter(|o| matches!(o.0, Kind::Popup | Kind::Cheat | Kind::Confirm)) {
        if !drawn {
            return None;
        }
        taken |= hidden(corner, hides);
    }
    Some(taken)
}

/// What a surface drawn at scale `s` has at this place (in its own units): its number among `hits`.
fn hit_at(hits: &[Hit], (x, y): (f32, f32), s: f32) -> Option<usize> {
    hits.iter().position(|h| h.contains(x * s, y * s))
}

/// Where the pointer's surface is in the list once the surface at `removed` is taken out: gone with it, one place down when it
/// came after it, else the same.
fn shifted(pointer: Option<usize>, removed: usize) -> Option<usize> {
    match pointer {
        Some(p) if p == removed => None,
        Some(p) if p > removed => Some(p - 1),
        p => p,
    }
}

impl State {
    /// Takes a surface out of the list, keeping track of the one the pointer is on. Forgetting it whenever any surface went
    /// (a popover closing, the volume pop-up going) left the pointer on the dock or bar unknown: the compositor sends no new
    /// Enter while the pointer stays put, so every click there was ignored until the pointer left and came back (the dock and
    /// the calendar "froze" on the laptop, 2026-11-20). What it hid is in sight from now on. A slider that is held on it is let go:
    /// nobody hears of the release any more.
    fn take_surf(&mut self, i: usize) -> Surf {
        let hid = std::mem::take(&mut self.surfs[i].hides);
        self.uncover(i, &hid);
        self.pointer_surface = shifted(self.pointer_surface, i);
        self.folds.remove(&self.surfs[i].id);
        match self.surfs[i].kind {
            Kind::Popup => self.drag = None,
            Kind::Dock | Kind::Taskbar => (self.dock_press, self.model.dock.held) = (None, None),
            _ => {}
        }
        self.surfs.remove(i)
    }
}

impl State {
    /// A finger is on one of the panel's surfaces. Not just `touch_id`: a finger whose surface went while it was down (a
    /// popover closed under it) gets no `up`, and the pointer is not to be taken for a finger until the next touch.
    fn finger_down(&self) -> bool {
        self.touch_id.is_some() && self.touch_surf.is_some_and(|t| self.surfs.iter().any(|s| s.id == t))
    }

    /// A finger was lifted: unlike a pointer, nothing is under it any more, so nothing stays highlighted (the dock's icon, the
    /// bar's buttons, the notch). Only the highlight: a pointer Leave would also start closing the window previews a tap opened.
    /// Nothing is held any more either (a finger whose `up` never came, its surface gone, ends here too). A mouse that rests on
    /// one of the panel's surfaces is where it was: its next click is for what is under it, not for where the finger was.
    fn touch_lifted(&mut self) {
        self.dock_hold = None;
        self.list_touch = None;
        self.start_touch = None;
        self.hold_toast(None);
        if self.popup.is_none() {
            self.tab_hover = false;
        }
        if self.dock_hover.take().is_some() {
            self.dirty = true;
        }
        if let Some(i) = self.pointer_surface {
            if self.surfs.get_mut(i).map(|s| s.hover.take().is_some()).unwrap_or(false) {
                self.relight(i);
            }
        }
        let mouse = self.mouse_at.and_then(|(id, x, y)| Some((self.surfs.iter().position(|s| s.id == id)?, x, y)));
        if let Some((i, x, y)) = mouse {
            self.pointer_surface = Some(i);
            self.pointer_pos = self.own_units(x, y);
            self.relight_popup();
        }
    }
}

fn pointer_event(state: &mut State, event: wl_pointer::Event) {
    {
        match event {
            wl_pointer::Event::Enter { serial, surface, surface_x, surface_y } => {
                state.pointer_surface = state.surf_index(&surface);
                // the auto-hidden taskbar's or dock's edge: it comes out (and stays while the pointer is near: check_dock_peek)
                if let Some(s) = state.pointer_surface.and_then(|i| state.surfs.get(i)).filter(|s| s.kind == Kind::AutohideEdge) {
                    state.peek(Some((s.output, None)));
                    return;
                }
                state.pointer_pos = state.own_units(surface_x, surface_y);
                state.set_cursor(serial);
                if state.fylgja_pointer_moved() || state.preview_pointer_moved() {
                    return;
                }
                state.relight_popup();
                state.hover_at();
            }
            wl_pointer::Event::Leave { .. } => {
                state.hold_toast(None);
                // a button that is down keeps the pointer where it is: it was taken away (the lock screen), and its release is never
                // heard. The app goes back
                if !state.finger_down() && state.dock_press.take().is_some() {
                    state.model.dock.held = None;
                    state.dirty = true;
                }
                if state.popup.is_none() {
                    state.tab_on = false;
                    state.tab_hover = false;
                }
                if let Some(i) = state.pointer_surface {
                    // (and off the list itself: beside a side dock it can be right under the bar, with no ground between)
                    if state.surfs.get(i).is_some_and(|s| matches!(s.kind, Kind::Dock | Kind::Taskbar | Kind::Popup)) {
                        state.dock_hover = None;
                        if state.windows_popup_open() && state.preview_close.is_none() {
                            state.preview_close = Some(Instant::now() + Duration::from_millis(350));
                        }
                    }
                }
                if let Some(i) = state.pointer_surface.take() {
                    if state.surfs.get_mut(i).map(|s| s.hover.take().is_some()).unwrap_or(false) {
                        state.relight(i);
                    }
                    state.relight_popup();
                }
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.pointer_pos = state.own_units(surface_x, surface_y);
                state.hold_toast(state.toast_under_pointer());
                if state.bar_move.is_some() {
                    state.taskbar_move_moved();
                    return;
                }
                if state.drag.is_some() {
                    state.drag_apply(false);
                    return;
                }
                state.hold_moved();
                if state.dock_press.is_some() {
                    state.dock_drag_moved();
                    return;
                }
                if state.fylgja_pointer_moved() || state.preview_pointer_moved() {
                    return;
                }
                state.start_hover();
                if matches!(&state.popup, Some(Popup { kind: PopupKind::Tray(p), .. }) if p.mode.has_keys()) {
                    // the pointer lights its rows now, not the keys
                    state.dirty |= state.key_row.take().is_some();
                }
                state.relight_popup();
                state.hover_at()
            }
            wl_pointer::Event::AxisSource { axis_source } => {
                state.axis_wheel = matches!(axis_source, WEnum::Value(wl_pointer::AxisSource::Wheel))
            }
            // a wheel click: one step
            wl_pointer::Event::AxisDiscrete { discrete, .. } => {
                if state.popup.is_some() {
                    state.step_month(discrete.signum());
                } else {
                    state.open_full_from_tab();
                }
            }
            // smooth scrolling (a touchpad): a step for each stretch of scrolling
            wl_pointer::Event::Axis { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value, .. } => {
                if state.popup.is_none() && !state.axis_wheel {
                    // a touchpad scroll on the closed tab opens the notch, like the wheel
                    state.axis_acc += value as f32;
                    if state.axis_acc.abs() >= 20.0 {
                        state.axis_acc = 0.0;
                        state.open_full_from_tab();
                    }
                } else if state.popup.is_some() && !state.axis_wheel {
                    state.axis_acc += value as f32;
                    if state.axis_acc.abs() >= 20.0 {
                        let by = state.axis_acc.signum() as i32;
                        state.axis_acc = 0.0;
                        state.step_month(by);
                    }
                }
            }
            wl_pointer::Event::Button { state: WEnum::Value(wl_pointer::ButtonState::Released), .. } => {
                state.taskbar_move_released();
                if state.drag.is_some() {
                    state.drag_apply(true);
                    state.drag = None;
                }
                state.dock_drag_released();
                if let Some(id) = state.dock_tap.take() {
                    state.click(Action::Dock(id));
                }
            }
            wl_pointer::Event::Button { time, state: WEnum::Value(wl_pointer::ButtonState::Pressed), button, .. } => {
                state.notch_mouse();
                // it is for what is under the pointer now: what is there may have changed since the pointer came
                if let Some(i) = state.pointer_surface {
                    state.surfs[i].hover = state.under_pointer(i);
                }
                let at = notify::pressed_at(time);
                // the shortcuts card: a click anywhere closes it
                if state.pointer_surface.and_then(|i| state.surfs.get(i)).map(|s| s.kind == Kind::Cheat).unwrap_or(false) {
                    state.close_cheat();
                    return;
                }
                // 274 = BTN_MIDDLE: a middle click on a window's tile in the dock's window list closes that window (as on Windows)
                if button == 274 && state.windows_popup_open() {
                    let (px, py) = state.pointer_pos;
                    let hit = state
                        .tray_hits
                        .iter()
                        .rev()
                        .find(|(r, _)| px >= r.0 && px < r.0 + r.2 && py >= r.1 && py < r.1 + r.3)
                        .map(|(_, a)| a.clone());
                    if let Some(trayui::RowAct::Window(i)) = hit {
                        state.tray_row(trayui::RowAct::CloseWin(i));
                    }
                    return;
                }
                // 272 = BTN_LEFT
                if button == 272 {
                    // On the popover: the header takes you back to this month; outside the card closes it.
                    if state.pointer_surface.and_then(|i| state.surfs.get(i)).map(|s| s.kind == Kind::Popup).unwrap_or(false) {
                        let (px, py) = state.pointer_pos;
                        let (cx, cy, cw, ch) = state.popup_card;
                        if px < cx || px > cx + cw || py < cy || py > cy + ch {
                            state.close_popup();
                        } else if matches!(state.popup, Some(Popup { kind: PopupKind::Fylgja(_), .. })) {
                            // the last drawn is on top (the buttons over the card)
                            let hit = state
                                .fy_hits
                                .iter()
                                .rev()
                                .find(|h| px >= h.rect.0 && px < h.rect.0 + h.rect.2 && py >= h.rect.1 && py < h.rect.1 + h.rect.3)
                                .cloned();
                            if let Some(hit) = hit {
                                if let fylgja::FAct::Notif(part) = hit.act {
                                    state.if_counts(&part.clone(), at, |st| st.notif_act(part));
                                } else if let fylgja::FAct::Slide(who) = &hit.act {
                                    // pressing on a slider sets the level at once and then follows the pointer
                                    state.drag = Some((who.clone(), hit.rect));
                                    state.drag_sent.1 = 101;
                                    state.drag_apply(true);
                                } else {
                                    state.fylgja_act(hit, px);
                                }
                            }
                        } else if matches!(state.popup, Some(Popup { kind: PopupKind::Quick(_), .. })) {
                            let hit = state.fy_hits.iter().rev().find(|h| fylgja::over((px, py), h.rect)).cloned();
                            if let Some(hit) = hit {
                                if let fylgja::FAct::Slide(who) = &hit.act {
                                    // a slider: the level at once, then it follows the pointer
                                    state.drag = Some((who.clone(), hit.rect));
                                    state.drag_sent.1 = 101;
                                    state.drag_apply(true);
                                } else {
                                    state.fylgja_act(hit, px);
                                }
                            }
                        } else if matches!(state.popup, Some(Popup { kind: PopupKind::Centre(_), .. })) {
                            // the last drawn is on top (a notification's x over the notification)
                            let hit = state.centre_hits.iter().rev().find(|h| quick::over((px, py), h.rect)).map(|h| h.act.clone());
                            match hit {
                                Some(centre::CAct::N(part)) => _ = state.if_counts(&part.clone(), at, |st| st.notif_act(part)),
                                Some(act) => state.centre_act(act),
                                None => {}
                            }
                        } else if matches!(state.popup, Some(Popup { kind: PopupKind::Start(_), .. })) {
                            // the last drawn is on top (the power choices over the list)
                            let hit = shell::start_hit_at(&state.start_hits, px, py).cloned();
                            if let Some(act) = hit {
                                state.start_act(act);
                            } else if let Some(Popup { kind: PopupKind::Start(st), .. }) = &mut state.popup {
                                st.power_open = false; // a click elsewhere puts the power choices away
                                state.dirty = true;
                            }
                        } else if matches!(state.popup, Some(Popup { kind: PopupKind::Tray(_), .. })) {
                            let hit = state
                                .tray_hits
                                .iter()
                                .rev()
                                .find(|(r, _)| px >= r.0 && px < r.0 + r.2 && py >= r.1 && py < r.1 + r.3)
                                .map(|(_, a)| a.clone());
                            if let Some(a) = hit {
                                state.tray_row(a);
                            }
                        } else if let Some(Popup { kind: PopupKind::Zones(z), .. }) = &state.popup {
                            // picked from the keyboard (Super+Shift+Z): a click on a zone puts the window there (a drag's sheet
                            // takes no pointer input: its drop is the button's release)
                            if let Some(hit) = zones::hit_at(&state.zone_hits, (px, py)) {
                                let z = z.clone();
                                state.close_popup();
                                state.zones_placed(z, hit, Duration::ZERO);
                            }
                        } else if matches!(state.popup, Some(Popup { kind: PopupKind::Assist(_), .. })) {
                            // Snap Assist: a tile fills the zone; anywhere else stops
                            match state
                                .assist_hits
                                .iter()
                                .find(|(r, _)| px >= r.0 && px < r.0 + r.2 && py >= r.1 && py < r.1 + r.3)
                                .map(|(_, w)| *w)
                            {
                                Some(w) => state.assist_take(w),
                                None => state.close_popup(),
                            }
                        } else if let Some(Popup { kind: PopupKind::Addon(i), .. }) = state.popup {
                            // the card's controls: a press goes to the add-on, a click in its text field puts typing there
                            let hit = state
                                .addon_hits
                                .iter()
                                .rev()
                                .find(|(r, _)| px >= r.0 && px < r.0 + r.2 && py >= r.1 && py < r.1 + r.3)
                                .map(|(_, h)| h.clone());
                            if let Some(hit) = hit {
                                state.card_on = None;
                                state.card_press(i, hit);
                            }
                        } else if state.model.conf.notify_pane && py >= state.pane_top {
                            let hit = state
                                .pane_hits
                                .iter()
                                .rev()
                                .find(|(r, _)| px >= r.0 && px < r.0 + r.2 && py >= r.1 && py < r.1 + r.3)
                                .map(|(_, a)| a.clone());
                            let counts = hit.is_some_and(|part| state.if_counts(&part.clone(), at, |st| st.notif_act(part)));
                            if !counts && py < shell::pane_list(0.0, 0.0, false).1 {
                                // the date, over a list that the month made way for
                                state.click(Action::Month(0));
                            }
                        } else if py < cy + 62.0 {
                            // the calendar's header: back to this month, or without one where the list needs its room
                            state.click(Action::Month(0));
                        }
                        return;
                    }
                    if let Some(i) = state.pointer_surface {
                        state.click_output = state.surfs.get(i).map(|s| s.output);
                        // the taskbar's empty part, or beside the dock's shelf: an open menu closes, and an unlocked taskbar may be
                        // dragged to another edge
                        let empty = state.surfs.get(i).filter(|s| s.hover.is_none()).map(|s| s.kind);
                        if let Some(kind @ (Kind::Taskbar | Kind::Dock)) = empty {
                            if state.popup.is_some() {
                                state.close_popup();
                            }
                            if kind == Kind::Taskbar && !state.model.conf.taskbar_locked {
                                state.bar_move = Some((state.pointer_pos, None));
                            }
                            return;
                        }
                        if let Some(h) = state.surfs.get(i).and_then(|s| s.hover) {
                            if let Some(hit) = state.surfs[i].hits.get(h).cloned() {
                                // an app in the dock, or a pinned one on the taskbar, may be dragged to another place: its click waits
                                // for the release
                                if let Action::Dock(id) = &hit.action {
                                    // a finger held on it is the right click: its menu opens after HOLD
                                    if state.finger_down() {
                                        let out = state.surfs[i].output;
                                        state.dock_hold =
                                            state.dock_item_at(i, Some(h)).map(|(id, along)| (id, Instant::now(), along, out));
                                    }
                                    let in_dock = state.surfs[i].kind == Kind::Dock && id != shell::TRASH_ID;
                                    if in_dock || state.model.pinned.contains(id) {
                                        // (a finger's drag that the mouse's press ends, or the other way round)
                                        state.dirty |= state.model.dock.held.take().is_some();
                                        state.dock_press = Some((id.clone(), state.pointer_pos, false));
                                        return;
                                    }
                                    if state.touch_id.is_some() {
                                        state.dock_tap = Some(id.clone());
                                        return;
                                    }
                                }
                                match notify::toast_part(&hit.action) {
                                    Some(part) => _ = state.if_counts(&part, at, |st| st.click(hit.action)),
                                    None => state.click(hit.action),
                                }
                            }
                        }
                    }
                } else if button == 273 {
                    // on the status button's battery: the battery's card (its power mode, its charge limit)
                    if let Some(Hit { action: Action::QuickBattery(i), .. }) =
                        state.pointer_surface.and_then(|i| state.surfs.get(i)).and_then(|s| s.hover.and_then(|h| s.hits.get(h)))
                    {
                        let i = *i;
                        if state.popup.is_some() {
                            state.close_popup();
                        }
                        state.click(Action::Addon(i));
                        return;
                    }
                    // on the taskbar's empty part: its menu (the Task Manager, its settings, its edges, the lock)
                    if let Some(i) = state.pointer_surface {
                        if state.surfs.get(i).is_some_and(|s| s.kind == Kind::Taskbar && s.hover.is_none()) {
                            state.click_output = state.surfs.get(i).map(|s| s.output);
                            state.open_taskbar_menu();
                            return;
                        }
                    }
                    // on a desktop in the bar: switch to it or remove it
                    if let Some(i) = state.pointer_surface {
                        let hit = state.surfs.get(i).and_then(|s| s.hover.and_then(|h| s.hits.get(h).cloned().map(|hit| (hit, s.output))));
                        if let Some((hit, out)) = hit {
                            let desktop = match hit.action {
                                Action::Workspace(w) => Some(w),
                                // the one that is shown, where there is no room for all
                                Action::Desktops => Some(state.model.status.current),
                                _ => None,
                            };
                            if let Some(w) = desktop {
                                let s = state.scale_of(&state.surfs[i]);
                                let x = (hit.rect.0 + hit.rect.2 / 2.0) / s;
                                state.open_workspace_menu(w, x, out);
                                return;
                            }
                        }
                    }
                    // on a dock app: its menu (new window, close, keep in dock)
                    if let Some(i) = state.pointer_surface {
                        let hover = state.surfs.get(i).and_then(|s| s.hover);
                        if let Some((id, along)) = state.dock_item_at(i, hover) {
                            let out = state.surfs[i].output;
                            state.dock_hover = None;
                            state.open_dock_menu(&id, along, out);
                            return;
                        }
                    }
                    // 273 = BTN_RIGHT: on a tray icon it asks the app for its menu
                    if let Some(i) = state.pointer_surface {
                        if let Some(h) = state.surfs.get(i).and_then(|s| s.hover) {
                            if let Some(Hit { action: Action::Tray(key), .. }) = state.surfs[i].hits.get(h).cloned() {
                                let out = state.surfs[i].output;
                                state.click_output = Some(out);
                                state.tray_click(&key, "ContextMenu", state.under_bar(state.pointer_pos.0, out));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } = event {
            state.next_key += 1;
            let key = state.next_key;
            state.model.wins.push(Win {
                uuid: format!("wlr-{key}"),
                title: String::new(),
                app_id: String::new(),
                flags: 0,
                ready: false,
                proxy: shell::WinHandle::Wlr(toplevel),
                outputs: vec![],
                steam: None,
                steam_for: String::new(),
            });
            state.new_window = true;
        }
    }

    wayland_client::event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        h: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Event as E;
        let Some(pos) = state.model.wins.iter().position(|w| matches!(&w.proxy, shell::WinHandle::Wlr(x) if x == h)) else { return };
        match event {
            E::Title { title } => state.model.wins[pos].title = title,
            E::AppId { app_id } => state.model.wins[pos].app_id = app_id,
            E::State { state: bytes } => {
                // an array of u32 states: 0 maximized, 1 minimized, 2 activated, 3 fullscreen
                let mut flags = 0;
                for c in bytes.as_chunks::<4>().0 {
                    match u32::from_ne_bytes([c[0], c[1], c[2], c[3]]) {
                        1 => flags |= shell::ST_MINIMIZED,
                        2 => flags |= shell::ST_ACTIVE,
                        3 => flags |= shell::ST_FULLSCREEN,
                        _ => {}
                    }
                }
                state.model.wins[pos].flags = flags;
            }
            E::OutputEnter { output } => {
                if !state.model.wins[pos].outputs.contains(&output) {
                    state.model.wins[pos].outputs.push(output);
                }
            }
            E::OutputLeave { output } => state.model.wins[pos].outputs.retain(|o| *o != output),
            E::Done => {
                let m = &mut state.model;
                if m.wins[pos].may_be_a_game(&m.apps) {
                    let id = m.wins[pos].app_id.clone();
                    state.asks.ask(
                        move || (wm::steam_game_of(&id), id),
                        |st, (game, id)| {
                            // (it is in the dock from now on, and not as something else before)
                            for w in st.model.wins.iter_mut().filter(|w| w.steam_for == id) {
                                (w.ready, w.steam) = (true, game.clone());
                            }
                            st.dirty = true;
                        },
                    );
                }
            }
            // the handle is destroyed with the window (WinHandle's Drop)
            E::Closed => drop(state.model.wins.remove(pos)),
            _ => return,
        }
        if std::env::var_os("YGGDRASIL_PANEL_DEBUG").is_some() {
            if let Some(w) = state.model.wins.get(pos) {
                eprintln!("yggdrasil-panel: window {:?} flags {:#x} on {} screen(s)", w.app_id, w.flags, w.outputs.len());
            }
        }
        state.covered_stale = true;
        state.dirty = true;
    }
}

impl Dispatch<WpFractionalScaleV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        id: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            if let Some(s) = state.surfs.iter_mut().find(|s| s.id == *id) {
                s.fscale = scale as f32 / 120.0;
                state.dirty = true;
            }
        }
    }
}
delegate_noop!(State: WpFractionalScaleManagerV1);
delegate_noop!(State: WpViewporter);
delegate_noop!(State: WpViewport);

impl Dispatch<WpCursorShapeManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpCursorShapeManagerV1,
        _: <WpCursorShapeManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WpCursorShapeDeviceV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpCursorShapeDeviceV1,
        _: <WpCursorShapeDeviceV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(State: WlCompositor);
delegate_noop!(State: ignore WlShm);
delegate_noop!(State: ignore WlShmPool);
delegate_noop!(State: ZwlrLayerShellV1);

// ------------------------------------------------------------------ main

fn bind_outputs(globals: &GlobalList, state: &mut State, qh: &QueueHandle<State>) {
    let existing: Vec<(u32, u32)> =
        globals.contents().clone_list().iter().filter(|g| g.interface == "wl_output").map(|g| (g.name, g.version)).collect();
    for (name, version) in existing {
        let wl = globals.registry().bind::<WlOutput, _, _>(name, version.min(4), qh, name);
        let xdg = state.xdg_output_mgr.as_ref().map(|m| m.get_xdg_output(&wl, qh, name));
        state.outputs.insert(name, Out::new(wl, xdg));
    }
}

/// glibc's allocator maps a block of 1 MB or more on its own, and gives it back when it is freed. By default glibc raises that
/// size to the largest block freed so far (up to 32 MB), and the panel frees a picture the size of its pop-up surface, nearly
/// the whole screen, at every redraw of the window list or Fylgja (about 18 MB at 3440x1440): from then on every big picture
/// below that size (a wallpaper decoded for Fylgja's thumbnails, a window's picture) stayed with the allocator arena of the
/// thread that had it, up to twice that size an arena, and glibc gives threads that run at once arenas of their own (up to eight
/// a core). Fixed at 1 MB the panel is 5 MB smaller after the churn test's warm-up for the same CPU time (docs/COMPOSITOR.md,
/// "Lightness").
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn fix_the_allocators_threshold() {
    // SAFETY: mallopt only sets one of glibc's allocator settings; called first in main, before any thread is started
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20);
    }
}

fn main() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fix_the_allocators_threshold();
    paint::refresh_colours();
    paint::set_access(&PanelConf::load());
    let Some(fonts) = paint::Fonts::load() else {
        eprintln!("yggdrasil-panel: no sans-serif font found (fc-match)");
        std::process::exit(1);
    };
    let conn = Connection::connect_to_env().unwrap_or_else(|e| {
        eprintln!("yggdrasil-panel: cannot connect to Wayland: {e}");
        std::process::exit(1);
    });
    let (globals, mut queue) = registry_queue_init::<State>(&conn).expect("registry");
    let qh = queue.handle();
    if std::env::var_os("YGGDRASIL_PANEL_DEBUG").is_some() {
        globals.contents().with_list(|l| {
            for g in l {
                eprintln!("global {} v{}", g.interface, g.version);
            }
        });
    }

    let compositor: WlCompositor = globals.bind(&qh, 4..=6, ()).expect("wl_compositor");
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).expect("wl_shm");
    let xdg_output_mgr: Option<ZxdgOutputManagerV1> = globals.bind(&qh, 1..=3, ()).ok();
    let frac_mgr: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let layer_shell: ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ()).unwrap_or_else(|_| {
        eprintln!("yggdrasil-panel: the compositor has no wlr-layer-shell");
        std::process::exit(1);
    });
    let _seat: Option<WlSeat> = globals.bind(&qh, 1..=7, ()).ok();
    let cursor_mgr: Option<WpCursorShapeManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    // the window list: the standard protocol (wlr-foreign-toplevel-management)
    let wlr_wm: Option<ZwlrForeignToplevelManagerV1> = globals.bind(&qh, 1..=3, ()).ok();
    if wlr_wm.is_none() {
        eprintln!(
            "yggdrasil-panel: the compositor offers no window list (wlr-foreign-toplevel-management); the dock will only launch apps"
        );
    }

    let (tab_tx, tab_rx) = calloop::channel::channel::<u64>();
    let (thumb_tx, thumb_rx) = calloop::channel::channel::<(String, Pixmap)>();
    let (wall_tx, wall_rx) = calloop::channel::channel::<wallpaper::News>();
    let (folder_tx, folder_rx) = calloop::channel::channel::<offered::Read>();
    let (look_tx, look_rx) = calloop::channel::channel::<follow::Done>();
    let (osd_hide_tx, osd_hide_rx) = calloop::channel::channel::<u64>();
    let (toast_hide_tx, toast_hide_rx) = calloop::channel::channel::<u32>();
    let (voice_tx, voice_rx) = calloop::channel::channel::<Result<String, String>>();
    let (heard_tx, heard_rx) = calloop::channel::channel::<String>();
    let (say_tx, say_rx) = calloop::channel::channel::<String>();
    let (answered, answers) = calloop::channel::channel::<asks::Then<State>>();
    let (to_compositor, asked) = asks::pair(answered);
    let (saved_tx, saved_rx) = calloop::channel::channel::<()>();
    let saver = saver::Saver::start(move || {
        let _ = saved_tx.send(());
    });
    saver.before_a_signal_ends_us();
    let (song_tx, song_rx) = calloop::channel::channel::<Option<media::Song>>();
    let (cover_tx, cover_rx) = calloop::channel::channel::<covers::Cover>();
    let song = quick::fixture_media().map(media::Song::still);
    let players = if song.is_some() {
        media::Players::default()
    } else {
        media::follow(bus::session_async, move |song| {
            let _ = song_tx.send(song);
        })
    };
    let main_choice = yggdrasil_conf::display::load();
    hand_main_display_to_login_screen(main_choice.as_ref());
    let shown_at = clock::now();
    let shown = clock::Shown::at(shown_at, PanelConf::load().clock_24h);
    let (icons_come, icons_came) = calloop::ping::make_ping().expect("an eventfd for the icons");
    let mut icons = paint::Icons::drawn_apart(move || icons_come.ping());
    icons.read_start_picture(&yggdrasil_conf::start_picture::path());
    if let Some(mark) = addons::integration("branding").and_then(|b| b.path("mark")) {
        icons.read_mark(&mark);
    }
    let apps = apps::load_all(&fonts);
    let mut state = State {
        qh: qh.clone(),
        conn: conn.clone(),
        compositor,
        layer_shell,
        xdg_output_mgr,
        frac_mgr,
        viewporter,
        shm,
        model: Model {
            proton_vpn: vpn::wanted(&apps, &yggdrasil_conf::bar_hidden::load()),
            apps: apps.into(),
            pinned: pins::pinned(),
            wins: vec![],
            dock: Default::default(),
            clock: shown.clock,
            clock_secs: shown.secs,
            date: shown.date,
            today: shown.today,
            user: user_name(),
            hibernate: shell::can_hibernate(),
            conf: PanelConf::load(),
            dark: system_dark(),
            status: Default::default(),
            trash_full: shell::trash_has_files(),
            ask_lit: true,
            notch_open: false,
            fylgja: Default::default(),
            notch_w: 0.0,
            notch_tab: None,
            notch_focus: None,
            notifs: notify::Store::load(notify::state_path(), saver.later()).into(),
            tray: Default::default(),
            addons: vec![],
            now_secs: shown_at,
            hang: None,
        },
        a11y: None,
        untold: false,
        assets: Assets { fonts, font_sig: yggdrasil_conf::fonts::signature(), icons },
        surfs: vec![],
        folds: HashMap::new(),
        next_surf: 0,
        outputs: HashMap::new(),
        tiling: yggdrasil_conf::tiling::outputs(),
        asks: to_compositor,
        cover_asked: Default::default(),
        corner_asked: Default::default(),
        pointer_asked: Default::default(),
        in_use: None,
        main_choice,
        built: false,
        pointer_surface: None,
        covered: vec![],
        dock_peek: None,
        glide: None,
        only_peek: false,
        covered_stale: false,
        new_window: false,
        cursor: None,
        cursor_mgr,
        seat: None,
        next_key: 0,
        dirty: false,
        icons_for: 0,
        now: drawn::Moment::now(),
        confirm_at: Instant::now(),
        pictures: std::env::var_os("YGGDRASIL_PANEL_DEBUG").map(|_| Pictures::default()),
        buffers_starved: false,
        popup: None,
        popup_card: (0.0, 0.0, 0.0, 0.0),
        addon_hits: vec![],
        addon_field: None,
        card_on: None,
        addon_refreshed: None,
        dock_hover: None,
        dock_name: None,
        repeat: None,
        repeat_rate: 25,
        repeat_delay: 400,
        preview_close: None,
        start_hits: vec![],
        start_max: 0,
        start_parts: Default::default(),
        fy_hits: vec![],
        zone_hits: vec![],
        assist_after: None,
        zone_spotter: zones::Spotter::new(zones::input_dir(), zones::on()),
        ticks: [None; TICKS.len()],
        deadline: None,
        clock: None,
        clock_armed: None,
        clock_shown: shown_at,
        handle: None,
        assist_hits: vec![],
        assist_area: (0.0, 0.0, 0.0, 0.0),
        fy_active: Arc::new(AtomicBool::new(false)),
        fy_shared: Arc::new(std::sync::Mutex::new(Default::default())),
        quick_shared: Arc::new(std::sync::Mutex::new(Default::default())),
        quick_page: Arc::new(std::sync::atomic::AtomicU8::new(0)),
        quick_rescan: Arc::new(AtomicBool::new(false)),
        fy_wishes: (None, None),
        drag: None,
        drag_sent: (std::time::Instant::now(), 101),
        dock_press: None,
        dock_growth: dock::Growth::none(Instant::now()),
        dock_takes: None,
        bar_move: None,
        dock_tap: None,
        dock_hold: None,
        night_tx: nightlight::spawn(Box::new(|m| yggdrasil_wm::Desk::detect().is_some_and(|d| d.set_tint(m)))),
        players: players.clone(),
        song,
        covers: covers::Covers::new(cover_tx),
        osd: None,
        confirm: None,
        osd_gen: 0,
        identify_until: None,
        osd_hide_tx,
        finder_taps: Default::default(),
        dock_clicked: None,
        finder: None,
        cheat: None,
        pane_hits: vec![],
        pane_top: 0.0,
        centre_hits: vec![],
        centre_list: Default::default(),
        centre_month: None,
        toasts: Default::default(),
        toasts_pass: false,
        toasts_covered: false,
        toasts_stale: false,
        list_shown: false,
        reply: None,
        keys: None,
        popup_left: None,
        tray_hits: vec![],
        key_row: None,
        tray_tx: None,
        tray_menus: HashMap::new(),
        addon_tabs: HashMap::new(),
        addon_opened: None,
        walls: wallpaper::Walls::new(wall_tx),
        follow: follow::Follow::new(look_tx),
        toast_hide_tx,
        toast_held: None,
        icon_stamp: None,
        icon_pack: paint::selected_icon_theme(),
        tab_hover: false,
        stats_shared: Arc::new(std::sync::Mutex::new(Default::default())),
        addons_shared: Arc::new(std::sync::Mutex::new(Vec::new())),
        addons_now: addons::Now::new(),
        stats_wanted: Arc::new(AtomicBool::new(false)),
        tab_tx,
        thumbs: Default::default(),
        thumb_tx,
        tab_gen: 0,
        tab_on: false,
        touch: None,
        touch_id: None,
        touch_surf: None,
        list_touch: None,
        start_touch: None,
        whole_at: None,
        mouse_at: None,
        fy_pull: None,
        tab_output: 0,
        rec: None,
        rec_since: None,
        viz: None,
        saver,
        power_saver: false,
        speech_since: None,
        speaker: None,
        drop_answers: 0,
        streamed: false,
        listen_at: None,
        speech_env: None,
        speech_env_mtime: None,
        speech_seen: false,
        conv: false,
        vad_mode: false,
        vad: convo::Vad::new(),
        conv_last: None,
        conv_id: None,
        conv_misses: 0,
        last_tick: Instant::now(),
        voice_tx,
        heard_tx,
        say_tx,
        slide_timer: None,
        slide_seen: None,
        slide_set: None,
        slide_waits: None,
        offered: offered::Offered::new(folder_tx),
        apps_stamp: apps::stamp(),
        appwatch: None,
        fy_anim: None,
        xkb: None,
        pointer_pos: (0.0, 0.0),
        click_output: None,
        keyboard: None,
        pointer: None,
        axis_wheel: false,
        axis_acc: 0.0,
    };
    bind_outputs(&globals, &mut state, &qh);

    let mut event_loop: EventLoop<State> = EventLoop::try_new().expect("event loop");
    started::collect_in(&event_loop.handle());
    // Learn the outputs' names before drawing anything.
    queue.roundtrip(&mut state).expect("roundtrip");
    queue.roundtrip(&mut state).expect("roundtrip");
    WaylandSource::new(conn.clone(), queue).insert(event_loop.handle()).expect("wayland source");

    // The D-Bus service runs on its own thread and hands requests to the event loop through a channel.
    let (bus_tx, bus_rx) = calloop::channel::channel::<BusMsg>();
    let pictures = state.pictures.clone();
    let from_compositor = bus_tx.clone();
    std::thread::spawn(move || {
        let conn = crate::bus::session()
            .and_then(|b| b.name("org.yggdrasil.Panel"))
            .and_then(|b| b.serve_at("/Panel", PanelBus(bus_tx, players)))
            .and_then(|b| match pictures {
                Some(p) => b.serve_at("/Panel", DebugBus(p)),
                None => Ok(b),
            })
            .and_then(|b| b.build());
        match conn {
            Ok(_conn) => {
                // the connection serves org.yggdrasil.Panel for as long as the panel runs (`yggdrasil-panelctl`; the Super
                // key's tap comes from the compositor itself, status.rs)
                loop {
                    std::thread::park();
                }
            }
            Err(e) => eprintln!("yggdrasil-panel: no D-Bus service ({e}); yggdrasil-panelctl reaches nothing"),
        }
    });
    event_loop
        .handle()
        .insert_source(bus_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(m) = event {
                st.click_output = None; // the main screen
                match m {
                    BusMsg::ToggleStart => st.toggle_start(),
                    BusMsg::StartMenu(open) => st.start_menu(open),
                    BusMsg::Locked if st.popup.is_some() => st.close_popup(),
                    BusMsg::Locked => {}
                    BusMsg::ShowClipboard => st.show_clipboard(),
                    BusMsg::Ask => st.ask_key(),
                    BusMsg::AskKey(down) => {
                        if assistant::get().is_some() {
                            st.voice_key(if down { VoiceKey::Down } else { VoiceKey::Up });
                        }
                    }
                    BusMsg::ToggleCalendar => st.toggle_calendar(),
                    BusMsg::FylgjaSection(n) => st.show_fylgja_section(n as usize),
                    BusMsg::Keys => st.keys_start(),
                    BusMsg::CursorTap => st.cursor_tap(),
                    BusMsg::Identify(list) => st.show_identify(&list),
                    BusMsg::ToggleQuick => st.toggle_quick(),
                    BusMsg::ToggleShortcuts => st.toggle_shortcuts(),
                    BusMsg::Restart if st.confirm.is_some() => {}
                    BusMsg::Restart => st.start_confirm(shell::PowerAct::Restart),
                    BusMsg::ZonesPick => st.zones_open(zones::Mode::Pick),
                }
            }
        })
        .expect("bus channel");
    // the pointer has rested on the notch's tab
    event_loop
        .handle()
        .insert_source(tab_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(g) = event {
                st.show_song();
                // only when it has something to show (the playing media): resting on the notch with nothing playing opened a
                // full-size popover that drew nothing, took the clicks under it and, on a click, the keyboard
                let shows = fylgja::visible(&st.model, &fylgja::FyState::default());
                if g == st.tab_gen && st.tab_on && st.popup.is_none() && shows {
                    let out = st.tab_output;
                    st.open_fylgja(out);
                }
            }
        })
        .expect("tab channel");
    // another song, or it goes on otherwise; a cover was read
    event_loop
        .handle()
        .insert_source(song_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(song) = event {
                st.song = song;
                st.show_song();
            }
        })
        .expect("song channel");
    event_loop
        .handle()
        .insert_source(cover_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(cover) = event {
                st.dirty |= st.covers.came(&mut st.model.fylgja.art, cover);
            }
        })
        .expect("cover channel");
    // the volume or brightness changed: show the pop-up; its timer ran out: put it away
    let (osd_tx, osd_rx) = calloop::channel::channel::<osd::OsdState>();
    osd::spawn_watchers(osd_tx);
    event_loop
        .handle()
        .insert_source(osd_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(o) = event {
                st.show_osd(o);
            }
        })
        .expect("osd channel");
    event_loop
        .handle()
        .insert_source(osd_hide_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(g) = event {
                st.hide_osd(g);
            }
        })
        .expect("osd hide channel");
    // notifications: from apps (D-Bus) and from the security monitor; a pop-up's timer ran out
    let (note_tx, note_rx) = calloop::channel::channel::<notify::NMsg>();
    notify::keep_ids(state.model.notifs.ids());
    state.model.notifs.dnd = notify::Dnd::of(&state.model.conf);
    state.model.fylgja.reminders = reminders::Reminders::load(reminders::file());
    notify::spawn_server(note_tx.clone());
    notify::spawn_security_alerts(note_tx.clone());
    lowspace::spawn(note_tx.clone());
    updated::spawn(note_tx.clone(), state.model.notifs.iter());
    older::spawn(note_tx.clone(), state.model.notifs.iter());
    devices::spawn(note_tx);
    event_loop
        .handle()
        .insert_source(note_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(m) = event {
                st.on_notif(m);
            }
        })
        .expect("notification channel");
    event_loop
        .handle()
        .insert_source(toast_hide_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(id) = event {
                st.hide_toast(id);
            }
        })
        .expect("toast hide channel");
    // the system tray: apps' icons come and go
    let (tray_tx, tray_rx) = calloop::channel::channel::<tray::TrayMsg>();
    // the tray registry first (it waits while another program still serves it), then the panel's tray as a host of it
    snwatcher::spawn();
    // the bar add-ons installed (integrations of kind bar-item): one thread runs them all
    let (addons_tx, addons_rx) = calloop::channel::channel::<()>();
    addons::spawn(state.addons_shared.clone(), state.addons_now.clone(), addons_tx);
    state.model.fylgja.night = nightlight::load();
    state.model.fylgja.wall_current = yggdrasil_conf::wallpaper().map(std::path::PathBuf::from);
    state.model.fylgja.wall_conf = yggdrasil_conf::wallpapers::Settings::load();
    tray::spawn(tray_tx.clone());
    state.tray_tx = Some(tray_tx);
    event_loop
        .handle()
        .insert_source(tray_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(m) = event {
                match m {
                    tray::TrayMsg::Set(it) => {
                        if tray::set(&mut st.model.tray, &mut st.assets.icons, *it) {
                            st.show_addons();
                        }
                    }
                    tray::TrayMsg::Remove(k) => {
                        let gone: Vec<_> = st.model.tray.extract_if(.., |t| t.key == k).collect();
                        tray::forget(&mut st.assets.icons, &gone);
                        st.show_addons();
                    }
                    tray::TrayMsg::Clear => {
                        let gone = std::mem::take(&mut *st.model.tray);
                        tray::forget(&mut st.assets.icons, &gone);
                        st.show_addons();
                    }
                    tray::TrayMsg::CardMenu(key, items) => {
                        st.tray_menus.insert(key, addons::tray_buttons(&items));
                        st.show_addons();
                    }
                    tray::TrayMsg::Menu(key, items, x) => {
                        st.open_tray_popup(trayui::TrayPop { anchor_x: x, mode: trayui::TrayMode::Menu { key, items, path: vec![] } })
                    }
                }
                st.dirty = true;
            }
        })
        .expect("tray channel");
    // screen readers: the bar, dock and pop-ups as an AT-SPI tree, and a reader's "click" back as a real click
    if std::env::var("YGGDRASIL_A11Y").map(|v| v != "off").unwrap_or(true) {
        let (a11y_tx, a11y_rx) = calloop::channel::channel::<Action>();
        state.a11y = Some(a11y::A11y::new(a11y_tx));
        event_loop
            .handle()
            .insert_source(a11y_rx, |event, _, st| {
                if let calloop::channel::Event::Msg(a) = event {
                    st.reader_click(a);
                }
            })
            .expect("accessibility channel");
    }
    // a finished window picture: keep it and redraw the list
    event_loop
        .handle()
        .insert_source(thumb_rx, |event, _, st| {
            // one that comes after its card closed is not kept (the pictures go with the card)
            if let calloop::channel::Event::Msg((uuid, p)) = event {
                if st.windows_popup_open() {
                    st.thumbs.insert(uuid, p);
                    st.dirty = true;
                }
            }
        })
        .expect("window picture channel");
    // a finished wallpaper
    event_loop
        .handle()
        .insert_source(wall_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(news) = event {
                st.wallpaper_news(news);
            }
        })
        .expect("wallpaper channel");
    event_loop
        .handle()
        .insert_source(folder_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(news) = event {
                st.folder_news(news);
            }
        })
        .expect("wallpaper folders channel");
    event_loop
        .handle()
        .insert_source(look_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(done) = event {
                st.look_done(done);
            }
        })
        .expect("look channel");
    // what she understood, while she is still working on the answer
    event_loop
        .handle()
        .insert_source(heard_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(h) = event {
                if matches!(st.model.fylgja.voice, fylgja::Voice::Thinking(_)) {
                    st.model.fylgja.voice = fylgja::Voice::Thinking(h);
                    st.dirty = true;
                }
            }
        })
        .expect("heard channel");
    // each sentence of her answer as it is written: said at once
    event_loop
        .handle()
        .insert_source(say_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(line) = event {
                st.voice_sentence(&line);
            }
        })
        .expect("say channel");
    // the assistant's answer (or why there is none): said aloud or shown as a notification, never a card
    event_loop
        .handle()
        .insert_source(voice_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(r) = event {
                if st.drop_answers > 0 {
                    st.drop_answers -= 1; // closed with the talk key while she was thinking
                    return;
                }
                match r {
                    Ok(t) if !t.is_empty() => st.voice_answer(&t),
                    Ok(_) => st.voice_failed(&format!("No answer from {}.", assistant::name())),
                    Err(e) => st.voice_failed(&e),
                }
                st.dirty = true;
            }
        })
        .expect("voice channel");
    event_loop
        .handle()
        .insert_source(saved_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(()) = event {
                st.saved();
            }
        })
        .expect("saves channel");

    // Desktops, network, VPN and Bluetooth are read on other threads when they change; they send what they read
    let (status_tx, status_rx) = calloop::channel::channel::<status::News>();
    status::spawn(status_tx, asked, move |word| {
        _ = match word {
            yggdrasil_wm::PanelWord::Start => from_compositor.send(BusMsg::ToggleStart),
            yggdrasil_wm::PanelWord::StartOpen => from_compositor.send(BusMsg::StartMenu(true)),
            yggdrasil_wm::PanelWord::StartClose => from_compositor.send(BusMsg::StartMenu(false)),
            yggdrasil_wm::PanelWord::Locked => from_compositor.send(BusMsg::Locked),
            yggdrasil_wm::PanelWord::Unlocked => Ok(()),
        };
    });
    event_loop
        .handle()
        .insert_source(status_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(news) = event {
                st.toasts_stale |= matches!(news, status::News::Desktops(_));
                st.dirty |= st.model.status.take(news);
            }
        })
        .expect("status channel");
    // what the compositor answered
    event_loop
        .handle()
        .insert_source(answers, |event, _, st| {
            if let calloop::channel::Event::Msg(then) = event {
                then(st);
            }
        })
        .expect("answers channel");
    // the power saver comes into use, or goes: calm mode with it
    let (calm_tx, calm_rx) = calloop::channel::channel::<bool>();
    calm::watch(move |on| calm_tx.send(on).is_ok());
    event_loop
        .handle()
        .insert_source(calm_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(on) = event {
                st.saver_is(on);
            }
        })
        .expect("calm mode's channel");
    // the bar add-ons' thread says when what they show changed
    event_loop
        .handle()
        .insert_source(addons_rx, |event, _, st| {
            if let calloop::channel::Event::Msg(()) = event {
                st.show_addons();
            }
        })
        .expect("add-ons channel");
    // the clock: once a minute on the minute, every second while something shows seconds; a new time zone at once
    let clock = clock::Clock::new().expect("a timer for the clock");
    event_loop
        .handle()
        .insert_source(
            calloop::generic::Generic::new(clock.poll_fd().expect("the clock's timer"), calloop::Interest::READ, calloop::Mode::Level),
            |_, _, st| {
                if let Some(c) = &st.clock {
                    c.read();
                }
                st.clock_armed = None; // armed again for the next one after this pass
                st.clock_tick();
                Ok(calloop::PostAction::Continue)
            },
        )
        .expect("clock");
    state.clock = Some(clock);
    match clock::zone_watch() {
        Ok(fd) => {
            event_loop
                .handle()
                .insert_source(calloop::generic::Generic::new(fd, calloop::Interest::READ, calloop::Mode::Level), |_, fd, st| {
                    if changed_files(&fd).iter().any(|n| n == "localtime") {
                        st.clock_tick();
                        st.light_tick();
                        st.look_at_the_sun();
                    }
                    Ok(calloop::PostAction::Continue)
                })
                .expect("time zone watch");
        }
        Err(e) => eprintln!("yggdrasil-panel: /etc cannot be watched ({e}); a new time zone shows on the next minute"),
    }
    // the trash: its folder is watched (made later, it is waited for), so the dock's trash fills and empties as files come and go
    use rustix::fs::inotify::WatchFlags as W;
    let trash = shell::trash_dir().map(|d| vec![d]).unwrap_or_default();
    match folders::FolderWatch::new(trash, W::CREATE | W::DELETE | W::MOVED_FROM | W::MOVED_TO) {
        Ok(mut w) => {
            let fd = w.poll_fd().expect("the trash watch");
            event_loop
                .handle()
                .insert_source(calloop::generic::Generic::new(fd, calloop::Interest::READ, calloop::Mode::Level), move |_, _, st| {
                    w.changed();
                    let full = shell::trash_has_files();
                    if full != st.model.trash_full {
                        st.model.trash_full = full;
                        st.dirty = true;
                    }
                    Ok(calloop::PostAction::Continue)
                })
                .expect("trash watch");
        }
        Err(e) => eprintln!("yggdrasil-panel: the trash cannot be watched ({e}); the dock's trash shows what it held at the start"),
    }
    // the mouse's left button (a window dragged to the notch, and its drop): its presses and releases while window zones are on,
    // and mice plugged in or out
    event_loop
        .handle()
        .insert_source(
            calloop::generic::Generic::new(
                state.zone_spotter.events.poll_fd().expect("the mouse buttons' epoll"),
                calloop::Interest::READ,
                calloop::Mode::Level,
            ),
            |_, _, st| {
                st.zone_spotter.read();
                st.zones_button_seen();
                Ok(calloop::PostAction::Continue)
            },
        )
        .expect("mouse buttons");
    match input_watch() {
        Ok(fd) => {
            event_loop
                .handle()
                .insert_source(calloop::generic::Generic::new(fd, calloop::Interest::READ, calloop::Mode::Level), |_, fd, st| {
                    if changed_files(&fd).iter().any(|n| n.starts_with("event")) {
                        // the mouse that held the button may be the one that went
                        st.zone_spotter.devices_changed();
                        st.zones_button_seen();
                    }
                    Ok(calloop::PostAction::Continue)
                })
                .expect("input devices watch");
        }
        Err(e) => eprintln!("yggdrasil-panel: /dev/input cannot be watched ({e}); a mouse plugged in later is not seen at the notch"),
    }
    // Settings writes ~/.config/yggdrasil (panel.conf, appearance.conf, display.conf, tiling, zones.conf) and Agora pins apps in
    // its dock file: the folder is watched, and a change is taken up as it is written. Screens are Wayland events.
    match config_watch() {
        Ok(fd) => {
            event_loop
                .handle()
                .insert_source(calloop::generic::Generic::new(fd, calloop::Interest::READ, calloop::Mode::Level), |_, fd, st| {
                    for name in changed_files(&fd) {
                        st.config_changed(&name);
                    }
                    Ok(calloop::PostAction::Continue)
                })
                .expect("config watch");
        }
        Err(e) => eprintln!("yggdrasil-panel: the settings folder cannot be watched ({e}); changes show after a restart"),
    }
    // a font installed or removed: names in its script are drawn with it at once. fontconfig writes its list file by file; it is
    // read half a second after the first of them, and again while more come
    match watch_dir(yggdrasil_conf::fonts::INSTALLED.as_ref()) {
        Ok(fd) => {
            let handle = event_loop.handle();
            let waits = std::rc::Rc::new(std::cell::Cell::new(false));
            event_loop
                .handle()
                .insert_source(calloop::generic::Generic::new(fd, calloop::Interest::READ, calloop::Mode::Level), move |_, fd, _| {
                    if !changed_files(&fd).is_empty() && !waits.replace(true) {
                        let waits = waits.clone();
                        let settled = calloop::timer::Timer::from_duration(std::time::Duration::from_millis(500));
                        let _ = handle.insert_source(settled, move |_, _, st| {
                            waits.set(false);
                            st.fonts_again();
                            calloop::timer::TimeoutAction::Drop
                        });
                    }
                    Ok(calloop::PostAction::Continue)
                })
                .expect("fonts watch");
        }
        Err(e) => eprintln!("yggdrasil-panel: the installed fonts cannot be watched ({e}); a new font shows after a restart"),
    }
    // apps installed or removed, and icon files added or replaced: their folders are watched, and a package's burst of files is
    // taken up once it has settled
    // (and the X11 programs' own icons Yggdrasil's compositor keeps: one appears a moment after its window)
    let loose = std::iter::once(std::path::PathBuf::from(paint::LOOSE_ICONS)).chain(yggdrasil_conf::dirs::window_icons()).collect();
    let places = appwatch::Places { apps: apps::app_dirs(), themes: state.assets.icons.theme_dirs(), icons: loose };
    let h = event_loop.handle();
    state.appwatch =
        appwatch::start(&event_loop.handle(), places, |st: &mut State, c| st.apps_or_icons_changed(c), move |e| look_every_4s(&h, e));

    // icons that their threads drew since a picture was drawn without them
    let come = |(): (), _: &mut (), st: &mut State| {
        let came = st.assets.icons.arrived();
        for s in &mut st.surfs {
            st.dirty |= s.drawn.icons_came(&came);
        }
    };
    event_loop.handle().insert_source(icons_came, come).expect("icons");
    state.handle = Some(event_loop.handle());
    state.slideshow_update();
    state.look_goes_by(false);
    state.arm_timers();
    let stop = event_loop.get_signal();
    let ran = event_loop.run(None, &mut state, |st| {
        // ended by the compositor for a mistake in the protocol: the Wayland source tells the loop only of the socket's errors
        if conn.protocol_error().is_some() {
            return stop.stop();
        }
        st.leave_popup();
        st.arm_timers();
        // after a window changed, or the screens did (their names may come after the windows)
        if st.covered_stale || !st.built && st.screens_known() {
            st.covered_stale = false;
            st.toasts_stale = true;
            st.check_covered();
            st.light_windows(false);
            st.look_after_the_game();
        }
        st.check_toasts();
        if !st.built {
            st.build_surfaces();
        }
        st.grow_dock();
        if st.dirty || st.surfs.iter().any(|s| s.drawn.has_due()) {
            if st.dirty {
                st.redraw();
            } else {
                st.step();
            }
            // where an open card reaches is known once it is drawn, and whether a countdown is to be seen
            st.check_toasts();
            st.arm_timers();
        }
        if st.dirty {
            st.redraw();
            st.arm_timers();
        }
        st.name_dock();
        st.icons_ahead();
        // what was drawn on its own, once the screen was ready for it or as its surface came
        if st.untold {
            st.a11y_sync();
        }
        if std::mem::take(&mut st.new_window) {
            st.light_windows(true);
            assistant::rest_for_a_game(false);
        }
    });
    if let Err(e) = ran {
        if !gone_compositor(&format!("{e:?}")) {
            panic!("event loop run: {e:?}");
        }
        // the compositor went away (a log-out): end quietly instead of a crash report every time
        if !compositor_answers() {
            return;
        }
    }
    drop(state.saver); // exit drops nothing: the saves that wait are done first
                       // thrown out by a compositor that goes on (the loop is stopped for nothing else): a failure, so the panel's unit starts it again
    std::process::exit(1);
}

/// The panel's short timers: each runs only while what it is for goes on, and is dropped when that ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tick {
    /// A window dragged over the zones sheet: the sheet follows the pointer.
    Follow,
    /// The left button is held (window zones are on: with them off no mouse is open): is a window being dragged to the notch?
    Spot,
    /// A full-screen window is in front of the dock's screen: is the pointer pushed against the dock's edge?
    Peek,
    /// A window that asks (the password box) is open: the dock blinks behind its icon.
    Ask,
}

const TICKS: [(Tick, Duration); 4] = [
    (Tick::Follow, Duration::from_millis(30)),
    (Tick::Spot, Duration::from_millis(60)),
    (Tick::Peek, Duration::from_millis(100)),
    (Tick::Ask, Duration::from_millis(550)),
];

/// How far the pop-ups stay from the screen's edges.
const TOAST_MARGIN: i32 = 16;
/// How far the menu and the window list of an app in the dock are from the room that the dock reserves.
const DOCK_CARD_GAP: f32 = 4.0;
/// Resting on a dock app this long (as Windows does) lists its windows.
const HOVER: Duration = Duration::from_millis(400);
/// A finger held on a dock app this long is a long press: the app's menu opens, as with a right click.
const HOLD: Duration = Duration::from_millis(500);
/// So long a press on a question waits for the compositor to say whether the question was in sight. After that it is forgotten.
const PRESS_WAITS: Duration = Duration::from_secs(10);
const SLIDE: Duration = Duration::from_millis(fylgja::SLIDE_MS as u64);
/// How often the voice island's wave takes a step.
const VIZ_STEP: Duration = Duration::from_millis(33);

impl State {
    fn tick_wanted(&self, t: Tick) -> bool {
        match t {
            Tick::Follow => self.dragged_over().is_some(),
            // only while the compositor says a window is being moved: a held button alone wakes nothing (YGG-145)
            Tick::Spot => self.popup.is_none() && self.zone_spotter.held() && self.model.status.moving,
            // the dock's peek over a full-screen window; the auto-hidden taskbar or dock only while it is out
            Tick::Peek => self.dock_peek.is_some() || !self.windows_layout() && !self.covered.is_empty(),
            Tick::Ask => self.model.wins.iter().any(|w| w.listed() && shell::asks(&w.app_id)),
        }
    }

    fn tick_run(&mut self, t: Tick) {
        match t {
            Tick::Follow => self.zones_follow(),
            Tick::Spot => {
                let Some((press, mut drag)) = self.zone_spotter.look() else { return };
                self.asks.ask(
                    move || (drag.look(), drag),
                    move |st, (notch, drag)| {
                        if st.zone_spotter.seen(press, drag, notch) && st.popup.is_none() {
                            zones::note("drag reached the notch (seen by the panel)");
                            st.zones_open(zones::Mode::Drag);
                        }
                    },
                );
            }
            Tick::Peek => self.check_dock_peek(),
            Tick::Ask => {
                self.model.ask_lit = !self.model.ask_lit;
                self.dirty = true;
            }
        }
    }

    /// The next moment something waits for: a held key's next repeat (start menu, a pop-up's reply field), Snap Assist after a drop,
    /// listening again in a conversation, the dock's window list after the pointer rested on an app, that list closing after the
    /// pointer left it, a dock app's menu after a finger was held on it, and the steps and the ends of what moves.
    fn next_deadline(&mut self) -> Option<Instant> {
        if self.repeat.is_some() && !self.keys_repeat() {
            self.repeat = None;
        }
        // a finger does not rest the way a pointer does: held, it opens the app's menu instead (dock_hold)
        let hover = self.dock_hover.as_ref().filter(|_| self.popup.is_none() && !self.finger_down()).map(|(_, since, _, _)| *since + HOVER);
        let hold = self.dock_hold.as_ref().map(|(_, since, _, _)| *since + HOLD);
        // what moves: its next picture when the screen says nothing, and its end, which waits for no screen
        let pictures = (0..self.surfs.len()).filter_map(|i| self.surfs[i].drawn.deadline(self.steps(i))).min();
        let slide = self.fy_anim.map(|(t, _)| t + SLIDE);
        let finder = self.finder.as_ref().map(|f| f.start + finder::LENGTH);
        let glide = self.glide.and_then(|g| g.end());
        [
            self.repeat.map(|(_, at)| at),
            self.assist_after.as_ref().map(|(_, _, at)| *at),
            self.listen_at,
            hover,
            self.preview_close,
            hold,
            pictures,
            slide,
            finder,
            glide,
            self.viz_next(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// What was waited for, when its moment has come.
    fn run_deadlines(&mut self) {
        let now = Instant::now();
        if let Some((key, next)) = self.repeat {
            if !self.keys_repeat() {
                self.repeat = None;
            } else if now >= next {
                self.repeat = Some((key, next + Duration::from_millis(1000 / self.repeat_rate.max(1) as u64)));
                self.key_pressed(key, now);
            }
        }
        // Snap Assist waiting for a drop to settle
        if self.assist_after.as_ref().is_some_and(|(_, _, at)| now >= *at) {
            if let Some((z, hit, _)) = self.assist_after.take() {
                if self.popup.is_none() {
                    self.assist_open(z, hit);
                }
            }
        }
        // a conversation listens again a breath after she has finished speaking
        if self.listen_at.is_some_and(|t| now >= t) {
            self.listen_at = None;
            self.after_speech();
        }
        if self.popup.is_none() && !self.finger_down() {
            if let Some((id, at, x, out)) = self.dock_hover.clone() {
                if now >= at + HOVER {
                    self.dock_hover = None;
                    self.open_windows_popup(&id, x, out);
                }
            }
        }
        // a finger held on a dock app: its menu, as a right click opens it (its "Show windows" is the window list). Lifting
        // the finger is not also a tap on the app (that minimized or raised it as the menu opened).
        if let Some((id, since, x, out)) = self.dock_hold.clone() {
            if now >= since + HOLD {
                self.dock_hold = None;
                self.dock_press = None;
                self.dock_tap = None;
                self.dock_hover = None;
                self.open_dock_menu(&id, x, out);
            }
        }
        if self.preview_close.is_some_and(|t| now >= t) {
            self.preview_close = None;
            if self.windows_popup_open() {
                self.close_popup();
            }
        }
        if self.fy_anim.is_some_and(|(t, _)| now >= t + SLIDE) {
            self.end_slide();
        }
        if self.glide.is_some_and(|g| g.done(now)) {
            self.end_glide();
        }
        if self.finder.as_ref().is_some_and(|f| f.done(now)) {
            self.end_finder();
        }
        if self.viz_next().is_some_and(|t| now >= t) {
            self.viz_tick();
        }
        for i in 0..self.surfs.len() {
            let steps = self.steps(i);
            self.surfs[i].drawn.run_late(steps, now);
        }
    }

    /// Something on screen shows seconds or counts them down: the clock wakes every second instead of every minute.
    fn needs_seconds(&self) -> bool {
        self.confirm.is_some()
            || self.identify_until.is_some()
            || self.rec_since.is_some()
            || matches!(
                self.popup,
                Some(Popup { kind: PopupKind::Calendar { .. }, .. })
                    | Some(Popup { kind: PopupKind::Fylgja(_), .. })
                    | Some(Popup { kind: PopupKind::Quick(_), .. })
                    | Some(Popup { kind: PopupKind::Addon(_), .. })
            )
            || self.counts_down()
    }

    /// After every pass of the event loop: the short timers that should run are armed, the ones whose interaction has ended are
    /// dropped, the next deadline is set, and the clock ticks every minute or every second as needed.
    fn arm_timers(&mut self) {
        let Some(h) = self.handle.clone() else { return };
        for (i, &(t, every)) in TICKS.iter().enumerate() {
            match (self.tick_wanted(t), self.ticks[i]) {
                (true, None) => {
                    self.ticks[i] = h
                        .insert_source(Timer::from_duration(every), move |_, _, st: &mut State| {
                            if st.tick_wanted(t) {
                                st.tick_run(t);
                            }
                            if st.tick_wanted(t) {
                                TimeoutAction::ToDuration(every)
                            } else {
                                st.ticks[i] = None;
                                // the next asking window starts lit
                                st.model.ask_lit = true;
                                TimeoutAction::Drop
                            }
                        })
                        .ok();
                }
                (false, Some(token)) => {
                    h.remove(token);
                    self.ticks[i] = None;
                }
                _ => {}
            }
        }
        let due = self.next_deadline();
        if let Some((token, at)) = self.deadline {
            if due.is_none_or(|d| d < at) {
                h.remove(token);
                self.deadline = None;
            }
        }
        if let (Some(d), None) = (due, self.deadline) {
            let token = h
                .insert_source(Timer::from_deadline(d), |_, _, st: &mut State| {
                    st.deadline = None;
                    st.run_deadlines();
                    TimeoutAction::Drop
                })
                .ok();
            self.deadline = token.map(|t| (t, d));
        }
        let secs = self.needs_seconds();
        if secs && matches!(self.clock_armed, Some((false, _))) {
            // seconds from now on (the calendar opened): the time shown must be this second's, not the minute's
            self.clock_tick();
        }
        if clock::now() < self.clock_shown {
            // the clock was set back after the time on screen was read and before the timer was armed for it (at the start, or in
            // this pass), which the timer does not notice: read it again, or it would wait as long as the clock went back
            self.clock_tick();
        }
        // the first minute (or second) after the time on screen, from the wall clock each time: one that passed while this pass
        // ran fires at once
        let at = {
            let focus = self.focus_wake(notify::now_secs());
            let also = focus.into_iter().chain(self.model.fylgja.reminders.next()).min();
            clock::next_wake(self.clock_shown, secs, also)
        };
        if self.clock_armed != Some((secs, at)) {
            if let Some(c) = &self.clock {
                c.arm(at);
            }
            self.clock_armed = Some((secs, at));
        }
    }

    /// The wall clock read once (the timer's own clock, `clock::now`), and the bar's time and date and the calendar's seconds
    /// made from that reading; `clock_shown` keeps it, for the timer to fire at the first minute after it. Whether the bar's time
    /// or date changed, and whether the seconds did.
    fn read_clock(&mut self) -> (bool, bool) {
        let t = clock::now();
        let shown = clock::Shown::at(t, self.model.conf.clock_24h);
        self.clock_shown = t;
        self.model.now_secs = t;
        let bar = shown.clock != self.model.clock || shown.date != self.model.date || shown.today != self.model.today;
        let secs = shown.secs != self.model.clock_secs;
        self.model.clock = shown.clock;
        self.model.clock_secs = shown.secs;
        self.model.date = shown.date;
        self.model.today = shown.today;
        (bar, secs)
    }

    /// The clock's tick (each minute, or each second while something shows seconds): the time and date, and what counts seconds.
    fn clock_tick(&mut self) {
        // (asked before the new time is read: the second a countdown ends in is drawn too, and then no more)
        let counted = self.counts_down();
        // first: the time (a new time zone noticed with it: glibc keeps the one it read first), which what follows then uses
        let (bar, secs) = self.read_clock();
        if bar {
            self.dirty = true;
            self.light_tick();
            self.look_after_the_game();
        }
        // the calendar shows seconds: redraw it each second while it is open
        if secs
            && matches!(self.popup, Some(Popup { kind: PopupKind::Calendar { .. }, .. }) | Some(Popup { kind: PopupKind::Fylgja(_), .. }))
        {
            self.dirty = true;
        }
        // my folders come and go with their drives, and nothing tells of it: while they are listed they are looked at each second
        let folders = Some(fylgja::WallMenu::Folders);
        if secs && matches!(&self.popup, Some(Popup { kind: PopupKind::Fylgja(st), .. }) if st.wall_menu == folders) {
            self.list_wallpapers();
        }
        self.tick_confirm();
        // Focus: Do not disturb ends when its time has come; the notification centre's countdown is drawn again
        self.expire_dnd();
        self.remind();
        if self.model.conf.notify_dnd_until != 0 && matches!(self.popup, Some(Popup { kind: PopupKind::Centre(_), .. })) {
            self.dirty = true;
        }
        if self.identify_until.is_some_and(|t| Instant::now() >= t) {
            self.close_identify();
        }
        // add-on countdowns tick by themselves (`model.now_secs`, read with the time)
        if counted {
            self.dirty = true;
        }
        // an open card is redrawn each second (its clock, its bar) and read again when it asked to be (codes rolling over)
        if let Some(Popup { kind: PopupKind::Addon(i), .. }) = self.popup {
            self.dirty = true;
            let at = self.model.addons.get(i).and_then(|a| a.refresh_at);
            if let Some(at) = at.filter(|at| *at <= self.model.now_secs && self.addon_refreshed != Some(*at)) {
                self.addon_refreshed = Some(at);
                self.addons_now.ask();
            }
        }
        // a question being recorded: the seconds, and a recording that stopped by itself (no microphone)
        if let Some(since) = self.rec_since {
            let ended = self.rec.as_mut().map(|(c, _)| c.try_wait().map(|r| r.is_some()).unwrap_or(false)).unwrap_or(false);
            if ended {
                if let Some((_, path)) = self.rec.take() {
                    let _ = std::fs::remove_file(path);
                }
                self.rec_since = None;
                self.voice_failed(
                    "Couldn't record from the microphone. Make sure one is plugged in and not muted, and that this app is allowed to use it.",
                );
            } else if !self.vad_mode && since.elapsed().as_secs() >= 90 {
                // a held question no longer than 90 s: past that the key-up was missed, so what was said is sent rather than recorded for ever
                self.send_recording();
            } else {
                self.model.fylgja.voice = fylgja::Voice::Listening(since.elapsed().as_secs());
            }
            self.dirty = true;
        }
        if matches!(self.popup, Some(Popup { kind: PopupKind::Quick(_), .. })) {
            let q = self.quick_shared.lock().map(|g| g.clone()).unwrap_or_default();
            if q != self.model.fylgja.quick && self.drag.is_none() {
                self.model.fylgja.quick = q;
                self.dirty = true;
            }
        }
        if matches!(self.popup, Some(Popup { kind: PopupKind::Fylgja(_) | PopupKind::Quick(_), .. })) {
            let mut snap = self.fy_shared.lock().map(|g| g.clone()).unwrap_or_default();
            let now = std::time::Instant::now();
            fylgja::hold(&mut self.fy_wishes.0, &mut snap.wifi, now);
            fylgja::hold(&mut self.fy_wishes.1, &mut snap.bt, now);
            if snap != self.model.fylgja.snap && self.drag.is_none() {
                self.model.fylgja.snap = snap;
                self.dirty = true;
            }
            self.show_song();
            self.dirty |= self.covers.late(&mut self.model.fylgja.art, now);
            if self.model.notch_tab == Some(fylgja::STATS) {
                let stats = self.stats_shared.lock().map(|g| g.clone()).unwrap_or_default();
                if stats != self.model.fylgja.stats {
                    self.model.fylgja.stats = stats;
                }
                self.dirty = true; // the speed test's progress shows on the next draw
            }
        }
    }
}

/// Past the inotify watch limit: the app folders and icon packs are looked at every 4 s instead of watched.
fn look_every_4s(handle: &calloop::LoopHandle<'static, State>, e: std::io::Error) {
    eprintln!("yggdrasil-panel: the app and icon folders cannot be watched ({e}); looking at them every 4 s instead");
    let _ = handle.insert_source(Timer::from_duration(Duration::from_secs(4)), |_, _, st| {
        // an app installed or removed since: read the apps again (the start menu, search and the dock's icons follow)
        let stamp = apps::stamp();
        if stamp != st.apps_stamp {
            st.apps_stamp = stamp;
            st.apps_or_icons_changed(appwatch::Changed { apps: true, icons: false });
        }
        // Minos's icon is redrawn in the new accent colour: take it up when its file changes
        let stamp = std::env::var_os("HOME").and_then(|h| {
            std::fs::metadata(std::path::PathBuf::from(h).join(".local/share/icons/Liki/apps/scalable/minos.svg")).ok()?.modified().ok()
        });
        if stamp != st.icon_stamp {
            st.icon_stamp = stamp;
            st.apps_or_icons_changed(appwatch::Changed { apps: false, icons: true });
        }
        // any icon file added or replaced in the pack in use (a rebuilt pack, a new app icon)
        if st.assets.icons.refresh_if_changed() {
            st.dirty = true;
        }
        TimeoutAction::ToDuration(Duration::from_secs(4))
    });
}

/// An event-loop error that only means the Wayland connection closed.
fn gone_compositor(err: &str) -> bool {
    err.contains("BrokenPipe") || err.contains("ConnectionReset") || err.contains("Connection reset")
}

/// Whether the compositor still answers a program that starts now. It tells the end of the session from an end of this program's
/// connection alone: thrown out while it writes, the panel only sees a broken pipe and never reads the error that says why.
fn compositor_answers() -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(Connection::connect_to_env().is_ok_and(|c| c.roundtrip().is_ok())));
    // (one on its way out may take the connection and not answer any more)
    rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

#[cfg(test)]
mod layout_tests {
    #[test]
    fn the_trash_menu_offers_empty_only_while_it_holds_something() {
        let labels = |full| super::trash_menu_items(full, "Empty Trash").into_iter().map(|i| (i.id, i.label)).collect::<Vec<_>>();
        assert_eq!(labels(false), vec![(1, "Open".to_string())], "hidden, not greyed, while it is empty");
        assert_eq!(labels(true), vec![(1, "Open".to_string()), (6, "Empty Trash".to_string())]);
        assert_eq!(super::EMPTY_TRASH_COMMAND.last(), Some(&"--empty-trash"));
    }

    /// Whether a disk may be opened is asked in one place only, Minos: the panel mounts nothing itself (YGG-560).
    #[test]
    fn a_click_on_drive_connected_opens_the_drive_in_minos() {
        assert_eq!(super::open_disk_command("/dev/sdb1"), ["setsid", "-f", "minos", "--open-disk", "/dev/sdb1"]);
    }

    #[test]
    fn a_dock_apps_menu_opens_its_page_in_settings() {
        let labels = |m: Vec<super::tray::MenuItem>| m.iter().filter(|i| !i.separator).map(|i| (i.id, i.label.clone())).collect::<Vec<_>>();
        let running = labels(super::dock_menu_items(true, true, false));
        assert_eq!(
            running,
            [
                (5, "Show windows".to_string()),
                (1, "New window".into()),
                (2, "Close".into()),
                (4, "App settings".into()),
                (3, "Remove from dock".into())
            ]
        );
        assert!(labels(super::dock_menu_items(false, false, false)).contains(&(4, "App settings".into())));
        assert_eq!(super::app_settings_command("org.example.Mail"), ["setsid", "-f", "yggdrasil-settings", "apps:org.example.Mail"]);
    }

    /// A finger cannot rest on a dock app to list its windows (YGG-147): a long press opens the app's menu, as a right click
    /// does, so the list is the menu's first entry while the app runs; an app that does not run has no windows to show.
    #[test]
    fn a_dock_apps_menu_shows_its_windows_while_it_runs() {
        let ids = |m: Vec<super::tray::MenuItem>| m.iter().filter(|i| !i.separator).map(|i| i.id).collect::<Vec<_>>();
        for pinned in [true, false] {
            assert_eq!(ids(super::dock_menu_items(true, pinned, false)).first(), Some(&5));
            assert!(!ids(super::dock_menu_items(false, pinned, false)).contains(&5));
        }
        assert_eq!(ids(super::guest_menu_items()), [5, 2], "a guest: its windows, and Close");
        let shut = super::dock_menu_items(false, true, false);
        assert_eq!(
            shut.iter().filter(|i| !i.separator).map(|i| i.label.as_str()).collect::<Vec<_>>(),
            ["Open", "App settings", "Remove from dock"]
        );
        let on_taskbar = |pinned| super::dock_menu_items(false, pinned, true).last().map(|i| i.label.clone());
        assert_eq!((on_taskbar(true), on_taskbar(false)), (Some("Unpin from taskbar".into()), Some("Pin to taskbar".into())));
    }

    #[test]
    fn identify_takes_screen_names_and_small_numbers() {
        assert_eq!(super::identify_list("DP-1=1, HDMI-A-1=2"), [("DP-1".to_string(), 1), ("HDMI-A-1".to_string(), 2)]);
        assert!(super::identify_list("../x=1,DP-1=0,DP-2=100,=3,DP-3=x,a b=1").is_empty(), "nothing odd gets through");
    }

    #[test]
    fn the_settings_folder_is_watched() {
        let d = std::env::temp_dir().join(format!("ygg-panel-watch-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let fd = super::watch_dir(&d).unwrap();
        assert!(super::changed_files(&fd).is_empty(), "nothing yet, and reading does not wait");
        // as Settings saves (beside, then renamed), as Agora writes the dock, twice
        std::fs::write(d.join("display.conf.tmp"), "main_connector = DP-3\n").unwrap();
        std::fs::rename(d.join("display.conf.tmp"), d.join("display.conf")).unwrap();
        std::fs::write(d.join("dock"), "minos\n").unwrap();
        std::fs::write(d.join("dock"), "minos\ncode\n").unwrap();
        let names = super::changed_files(&fd);
        assert!(names.contains(&"display.conf".to_string()) && names.contains(&"dock".to_string()), "{names:?}");
        assert_eq!(names.iter().filter(|n| *n == "dock").count(), 1, "each name once");
        std::fs::remove_file(d.join("display.conf")).unwrap();
        assert_eq!(super::changed_files(&fd), ["display.conf"], "a removed choice is a change too");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_closed_compositor_is_a_quiet_end() {
        assert!(super::gone_compositor(r#"OtherError(IoError(Os { code: 32, kind: BrokenPipe, message: "Broken pipe" }))"#));
        assert!(!super::gone_compositor("OtherError(IoError(Os { code: 22, kind: InvalidInput }))"));
    }
}

/// Wayland objects are destroyed when the panel lets go of them, in the order the protocols ask for. No compositor: the panel's side
/// of a socket pair, and what it wrote read back from the other side.
#[cfg(test)]
mod cleanup_tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    // the tests bind globals by hand, without the registry's list
    delegate_noop!(State: ignore WlRegistry);

    pub struct Wire {
        conn: Connection,
        peer: UnixStream,
        pub qh: QueueHandle<State>,
        pub registry: WlRegistry,
        _queue: wayland_client::EventQueue<State>,
    }

    pub fn wire() -> Wire {
        let (ours, peer) = UnixStream::pair().unwrap();
        let conn = Connection::from_socket(ours).unwrap();
        let queue = conn.new_event_queue::<State>();
        let qh = queue.handle();
        let registry = conn.display().get_registry(&qh, ());
        Wire { conn, peer, qh, registry, _queue: queue }
    }

    impl Wire {
        /// Every request sent so far, as (object id, opcode).
        pub fn sent(&mut self) -> Vec<(u32, u16)> {
            self.conn.flush().unwrap();
            self.peer.set_nonblocking(true).unwrap();
            let mut bytes = vec![];
            let mut chunk = [0u8; 4096];
            while let Ok(n) = self.peer.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..n]);
            }
            let mut out = vec![];
            let mut at = 0;
            while at + 8 <= bytes.len() {
                let id = u32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap());
                let word = u32::from_ne_bytes(bytes[at + 4..at + 8].try_into().unwrap());
                out.push((id, (word & 0xffff) as u16));
                at += ((word >> 16) as usize).max(8);
            }
            out
        }
    }

    /// Where in `sent` the request `name` on `p` is (it must be there).
    pub fn at(sent: &[(u32, u16)], p: &impl Proxy, name: &str) -> usize {
        let op = p.id().interface().requests.iter().position(|m| m.name == name).unwrap() as u16;
        sent.iter().position(|r| *r == (p.id().protocol_id(), op)).unwrap_or_else(|| panic!("{} {name} was not sent", p.id()))
    }

    #[test]
    fn a_dropped_buffer_is_destroyed() {
        let mut w = wire();
        let shm: WlShm = w.registry.bind(1, 1, &w.qh, ());
        let b = new_buffer(&shm, &w.qh, 4, 2).unwrap();
        let wl = b.buffer.clone();
        drop(b);
        let sent = w.sent();
        at(&sent, &wl, "destroy");
        assert!(!wl.is_alive());
    }

    #[test]
    fn a_surface_goes_with_its_role_its_scale_and_its_buffers() {
        let mut w = wire();
        let compositor: WlCompositor = w.registry.bind(1, 4, &w.qh, ());
        let shm: WlShm = w.registry.bind(2, 1, &w.qh, ());
        let layer_shell: ZwlrLayerShellV1 = w.registry.bind(3, 4, &w.qh, ());
        let frac_mgr: WpFractionalScaleManagerV1 = w.registry.bind(4, 1, &w.qh, ());
        let viewporter: WpViewporter = w.registry.bind(5, 1, &w.qh, ());
        let wl = compositor.create_surface(&w.qh, ());
        let layer = layer_shell.get_layer_surface(&wl, None, Layer::Top, "test".into(), &w.qh, 0);
        let frac = frac_mgr.get_fractional_scale(&wl, &w.qh, 0);
        let viewport = viewporter.get_viewport(&wl, &w.qh, ());
        let bufs = vec![new_buffer(&shm, &w.qh, 4, 4).unwrap(), new_buffer(&shm, &w.qh, 8, 8).unwrap()];
        let buf_proxies: Vec<WlBuffer> = bufs.iter().map(|b| b.buffer.clone()).collect();
        let s = Surf {
            id: 0,
            kind: Kind::Toast,
            output: 0,
            wl: wl.clone(),
            layer: Some(layer.clone()),
            w: 4,
            h: 4,
            want: (4, 4),
            gap: 0,
            configured: true,
            bufs,
            hits: vec![],
            hover: None,
            frac: Some((frac.clone(), viewport.clone())),
            fscale: 1.0,
            stamp: None,
            seen: Default::default(),
            drawn: Default::default(),
            hides: vec![],
        };
        // taken out of the list without destroy(): the Drop does it all the same
        let mut list = vec![s];
        list.clear();
        let sent = w.sent();
        let surface = at(&sent, &wl, "destroy");
        for (role, what) in [
            (at(&sent, &frac, "destroy"), "fractional scale"),
            (at(&sent, &viewport, "destroy"), "viewport"),
            (at(&sent, &layer, "destroy"), "layer surface"),
        ] {
            assert!(role < surface, "the {what} goes before its surface");
        }
        for b in &buf_proxies {
            at(&sent, b, "destroy");
        }
    }

    #[test]
    fn a_screen_that_goes_releases_its_output() {
        let mut w = wire();
        let mgr: ZxdgOutputManagerV1 = w.registry.bind(1, 3, &w.qh, ());
        let new = w.registry.bind::<WlOutput, _, _>(2, 4, &w.qh, 2);
        let old = w.registry.bind::<WlOutput, _, _>(3, 2, &w.qh, 3);
        let xdg_new = mgr.get_xdg_output(&new, &w.qh, 2);
        let xdg_old = mgr.get_xdg_output(&old, &w.qh, 3);
        let mut outputs: HashMap<u32, Out> = HashMap::new();
        outputs.insert(
            2,
            Out {
                wl: new.clone(),
                name: "DP-1".into(),
                make: String::new(),
                model: String::new(),
                scale: 1,
                ready: true,
                logical: None,
                xdg: Some(xdg_new.clone()),
            },
        );
        outputs.insert(
            3,
            Out {
                wl: old.clone(),
                name: "DP-2".into(),
                make: String::new(),
                model: String::new(),
                scale: 1,
                ready: true,
                logical: None,
                xdg: Some(xdg_old.clone()),
            },
        );
        outputs.remove(&2);
        outputs.remove(&3);
        let sent = w.sent();
        at(&sent, &xdg_new, "destroy");
        at(&sent, &xdg_old, "destroy");
        at(&sent, &new, "release");
        // wl_output before version 3 has no release request: nothing more may be sent for it (that would be a protocol error)
        let old_id = old.id().protocol_id();
        assert_eq!(sent.iter().filter(|r| r.0 == old_id).count(), 0, "nothing sent on a version 2 output");
    }

    #[test]
    fn buffers_are_reused_replaced_and_kept_within_bounds() {
        let pick = |b: &[(u32, u32, bool)]| pick_buffer(b, 10, 10);
        assert_eq!(pick(&[]), Pick { drop: vec![], then: Then::New });
        assert_eq!(pick(&[(10, 10, false)]), Pick { drop: vec![], then: Then::Reuse(0) });
        assert_eq!(pick(&[(10, 10, true)]), Pick { drop: vec![], then: Then::New }, "the one on the screen is not drawn over");
        // a size change: free buffers of the old size go, the one still on the screen stays until it comes back
        assert_eq!(pick(&[(5, 5, false), (5, 5, true)]), Pick { drop: vec![0], then: Then::New });
        assert_eq!(
            pick(&[(5, 5, false), (10, 10, true), (10, 10, false)]),
            Pick { drop: vec![0], then: Then::Reuse(1) },
            "counted after the drop"
        );
        assert_eq!(
            pick(&[(10, 10, false), (5, 5, false)]),
            Pick { drop: vec![1], then: Then::Reuse(0) },
            "an old size goes even when one is free"
        );
        // a compositor that holds every buffer: no fifth one, wait for one to come back
        assert_eq!(pick(&[(10, 10, true); MAX_BUFS]), Pick { drop: vec![], then: Then::Wait });
        assert_eq!(pick(&[(5, 5, true), (5, 5, true), (5, 5, true), (5, 5, false)]), Pick { drop: vec![3], then: Then::New });
        assert_eq!(
            pick(&[(5, 5, true), (5, 5, true), (10, 10, true), (10, 10, true)]),
            Pick { drop: vec![], then: Then::Wait },
            "held ones are never let go"
        );
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;

    /// Where the panel's own cards lie, from the corner of the free room the pop-ups are in: here under a bar of 28 px and above
    /// a dock of 80. The log-out card, in the middle, reaches the pop-ups on a small screen and not on a large one.
    #[test]
    fn what_lies_over_the_pop_ups_corner() {
        let taken = Reserved { top: 28, bottom: 80, ..Default::default() };
        let lies = |kind, size, screen| card_from_corner(kind, size, screen, taken, 14, Some(TaskbarEdge::Left)).unwrap();
        let small = (1000, 600);
        assert_eq!(lies(Kind::Cheat, (0, 0), small), (-1000.0, -520.0, 1000.0, 600.0));
        assert_eq!(lies(Kind::Popup, (1000, 492), small), (-1000.0, -492.0, 1000.0, 492.0));
        assert_eq!(lies(Kind::Identify(1), (180, 180), small), (-590.0, -310.0, 180.0, 180.0));
        assert_eq!(lies(Kind::Osd, (280, 52), small), (-640.0, -66.0, 280.0, 52.0));
        assert_eq!(lies(Kind::Voice, (420, 104), small), (-710.0, -520.0, 420.0, 104.0));
        assert_eq!(lies(Kind::TaskbarDrop, (48, 600), small), (-1000.0, -520.0, 48.0, 600.0));
        assert_eq!(card_from_corner(Kind::Bar { slim: false }, (1000, 28), small, taken, 14, None), None);

        let (w, h) = (notify::TOAST_W as f32, notify::CORNER_H);
        let over = |kind, drawn, hides| corner_taken([(kind, drawn, &[hides][..])].into_iter(), (-16.0 - w, -16.0 - h, w, h));
        let log_out = |screen| lies(Kind::Confirm, (confirm::WIDTH, confirm::HEIGHT), screen);
        assert_eq!(over(Kind::Confirm, true, log_out(small)), Some(true));
        assert_eq!(over(Kind::Confirm, true, log_out((2560, 1440))), Some(false));
        // (a start menu at the left, and an open card before it is drawn)
        assert_eq!(over(Kind::Popup, true, (-990.0, -490.0, 320.0, 480.0)), Some(false));
        assert_eq!(over(Kind::Popup, false, (0.0, 0.0, 0.0, 0.0)), None);
        assert_eq!(over(Kind::Osd, true, lies(Kind::Osd, (980, 52), small)), Some(false), "it is gone in a moment");
    }
}

#[cfg(test)]
mod pointer_surface_tests {
    use super::shifted;

    #[test]
    fn the_pointer_surface_follows_a_removal() {
        assert_eq!(shifted(Some(2), 2), None, "the pointer's own surface went");
        assert_eq!(shifted(Some(3), 1), Some(2), "one before it went");
        assert_eq!(shifted(Some(1), 3), Some(1), "one after it went");
        assert_eq!(shifted(None, 0), None);
    }
}
