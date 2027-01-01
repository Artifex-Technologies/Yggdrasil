//! X11 programs (Steam's client, games through Proton or Wine, older programs) through XWayland: an X server that is itself a
//! client of this compositor. XWayland gives each X11 window a Wayland surface; the window manager here (Smithay's X11Wm) hears
//! about the windows and the compositor treats them like Wayland windows: the same placement, tiling, window controls, window
//! list and keyboard rules. Menus and tooltips (override-redirect windows) are drawn where they ask, on top, without focus.

use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Stdio;

use smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement;
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement, UnderlyingStorage};
use smithay::backend::renderer::gles::{GlesError, GlesFrame, GlesRenderer, GlesTexProgram};
use smithay::backend::renderer::utils::{CommitCounter, DamageSet, OpaqueRegions};
use smithay::backend::renderer::PresentationMode;
use smithay::desktop::Window;
use smithay::output::Output;
use smithay::reexports::calloop::LoopHandle;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge;
use smithay::reexports::wayland_server::protocol::wl_output;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource as _;
use smithay::utils::{Buffer as BufferCoords, IsAlive, Logical, Physical, Point, Rectangle, Scale, Size, Transform, SERIAL_COUNTER};
use smithay::wayland::compositor::with_states;
use smithay::wayland::selection::data_device::{
    clear_data_device_selection, current_data_device_selection_userdata, request_data_device_client_selection, set_data_device_selection,
};
use smithay::wayland::selection::primary_selection::{
    clear_primary_selection, current_primary_selection_userdata, request_primary_client_selection, set_primary_selection,
};
use smithay::wayland::selection::SelectionTarget;
use smithay::wayland::viewporter::ViewportCachedState;
use smithay::wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState};
use smithay::xwayland::xwm::settings::Value;
use smithay::xwayland::xwm::{Reorder, ResizeEdge as X11Edge, WmWindowProperty, XwmId};
use smithay::xwayland::{X11Sockets, X11Surface, X11Wm, XWayland, XWaylandClientData, XWaylandEvent, XwmHandler};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Family, HostMode, InputFocus, PropMode};
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb::wrapper::ConnectionExt as _;

use crate::state::{self, App, KbFocus, Press, PtrFocus};

/// Make X11 programs possible: XWayland starts when the first X11 program connects, not with the compositor (about 23 MB and
/// its start-up saved while none runs). The display's sockets are bound now, so DISPLAY is known at once (printed as
/// DISPLAY=:n, given to the programs started here) and `then` runs at once (the --run programs). When a program connects, a
/// socket becomes readable: XWayland starts on the sockets, its window manager starts when it answers, and the program waiting
/// is accepted then (XWayland accepts no X11 program before the window manager holds WM_S0, so its windows are managed from
/// the first).
pub fn start(app: &mut App, handle: LoopHandle<'static, App>, then: Box<dyn FnOnce(&mut App)>) -> Result<(), Box<dyn std::error::Error>> {
    let display_number = watch(app, &handle, None)?;
    println!("DISPLAY=:{display_number}");
    use std::io::Write;
    let _ = std::io::stdout().flush();
    then(app);
    Ok(())
}

/// Bind the X11 display's sockets (display `display`, else the first free one) and wait for an X11 program on them: the
/// first connection starts XWayland. At the start, and again after XWayland went away (the same display, so the programs
/// already told DISPLAY reach the next one). The display's number.
fn watch(app: &mut App, handle: &LoopHandle<'static, App>, display: Option<u32>) -> Result<u32, Box<dyn std::error::Error>> {
    use smithay::reexports::calloop::generic::Generic;
    use smithay::reexports::calloop::{Interest, Mode, PostAction};
    let sockets = X11Sockets::bind(display, true)?;
    let display_number = sockets.display_number();
    let fds = sockets.poll_fds().into_iter().map(|f| f.try_clone_to_owned()).collect::<Result<Vec<OwnedFd>, _>>()?;
    for fd in fds {
        let h = handle.clone();
        // the first connection on either socket (the file one or the abstract one) starts XWayland, which listens on both from
        // then on: every watch goes then, this one too, and its copy of the socket with it (a copy kept here would hold the
        // abstract socket's name after XWayland went away, and the display could not be bound again)
        let token = handle
            .insert_source(Generic::new(fd, Interest::READ, Mode::Level), move |_, _, app| {
                for t in std::mem::take(&mut app.x11_watches) {
                    h.remove(t);
                }
                if let Some(sockets) = app.x11_sockets.take() {
                    if let Err(e) = spawn(app, h.clone(), sockets) {
                        eprintln!("yggdrasil-compositor: XWayland could not start ({e}); X11 programs will not run");
                    }
                }
                Ok(PostAction::Remove)
            })
            .map_err(|e| e.error)?;
        app.x11_watches.push(token);
    }
    app.x11_sockets = Some(sockets);
    app.x11_display = Some(display_number);
    Ok(display_number)
}

/// The X11 display's lock and socket files (/tmp/.X11-unix/Xn, /tmp/.Xn-lock), removed when the compositor ends: Smithay
/// removes them when its XWayland is dropped, which never happens to the event loop's sources.
pub fn remove_display_files(app: &App) {
    if let Some(n) = app.x11_display {
        let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{n}"));
        let _ = std::fs::remove_file(format!("/tmp/.X{n}-lock"));
    }
}

/// A socket for XWayland's `-initfd` and our connection to it. XWayland takes programs from the display's own sockets only once
/// the window manager holds WM_S0, from this one at once: what has to hold when the first program comes in is set through it
/// (`before_programs`). XWayland inherits the socket, so it is made right before that starts and dropped after.
fn early_connection() -> std::io::Result<(UnixListener, UnixStream)> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(|| std::io::Error::other("XDG_RUNTIME_DIR is not set"))?;
    // a socket needs a name to be connected to; it loses it at once, so nothing else ever comes in there
    let path = std::path::Path::new(&dir).join(format!("yggdrasil-x11-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let theirs = UnixListener::bind(&path)?;
    let ours = UnixStream::connect(&path);
    let _ = std::fs::remove_file(&path);
    rustix::io::fcntl_setfd(&theirs, rustix::io::FdFlags::empty())?;
    Ok((theirs, ours?))
}

/// Set what has to hold before XWayland lets the first X11 program in. The connection is to be kept until the window manager
/// runs, also when a request failed: XWayland ends with its last one.
fn before_programs(ours: UnixStream) -> Result<RustConnection, Box<dyn std::error::Error>> {
    let conn = RustConnection::connect_to_stream(DefaultStream::from_unix_stream(ours)?.0, 0)?;
    // root is let in beside this account (as `xhost +si:localuser:root` does), for programs started as root with a password
    // (pkexec, YGG-223); root can do anything to the session anyway, and no other account gets in
    let root = conn.change_hosts(HostMode::INSERT, Family::SERVER_INTERPRETED, b"localuser\0root")?;
    // no window has the keyboard, as whenever a Wayland window has it. The X server starts with it on whatever is under the
    // pointer, and the end of that is a lost focus to the first program (a full screen GLFW window minimizes itself then)
    let focus = conn.set_input_focus(InputFocus::NONE, x11rb::NONE, x11rb::CURRENT_TIME)?;
    if let Err(e) = root.check() {
        eprintln!("yggdrasil-compositor: XWayland does not let programs started as root in: {e}");
    }
    if let Err(e) = focus.check() {
        eprintln!("yggdrasil-compositor: XWayland's focus could not be set: {e}");
    }
    Ok(conn)
}

/// Start XWayland on the display's sockets (an X11 program is waiting on them). It answers a moment later; then its window
/// manager starts.
fn spawn(app: &mut App, handle: LoopHandle<'static, App>, sockets: X11Sockets) -> Result<(), Box<dyn std::error::Error>> {
    // XWayland's own messages are rarely useful; YGGDRASIL_COMPOSITOR_DEBUG shows them
    let out = || if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() { Stdio::inherit() } else { Stdio::null() };
    // without it X11 programs still run, but for those started as root
    let (theirs, mut ours) =
        early_connection().inspect_err(|e| eprintln!("yggdrasil-compositor: no early connection to XWayland: {e}")).ok().unzip();
    let (xwayland, client) = XWayland::spawn_with_sockets(
        &app.display_handle,
        sockets,
        // WAYLAND_DEBUG reaches XWayland when the compositor has it (Smithay starts XWayland with nothing else)
        std::env::vars().filter(|(k, _)| k == "WAYLAND_DEBUG"),
        theirs.iter().flat_map(|l| ["-initfd".to_string(), l.as_raw_fd().to_string()]),
        out(),
        out(),
        |_| (),
    )?;
    drop(theirs);
    // X11 programs at the screens' own resolution from the start (follow_scale), before XWayland reads the screens
    app.xwayland_client = Some(client.clone());
    app.follow_scale();
    let wm_handle = handle.clone();
    let token = handle
        .insert_source(xwayland, move |event, _, app| {
            match event {
                XWaylandEvent::Ready { x11_socket, display_number } => {
                    let _early = ours.take().and_then(|s| {
                        before_programs(s)
                            .inspect_err(|e| eprintln!("yggdrasil-compositor: the early connection to XWayland failed: {e}"))
                            .ok()
                    });
                    match X11Wm::start_wm(wm_handle.clone(), &app.display_handle, x11_socket, client.clone()) {
                        Ok(mut wm) => {
                            // games ask for the primary monitor to know where to go full screen
                            let _ = wm.set_randr_primary_output(Some(&app.output));
                            app.xwm = Some(wm);
                            app.x11_display = Some(display_number);
                            app.x11_reader = crate::x11asked::Reader::start(display_number);
                            app.x11_resources(true);
                        }
                        Err(e) => {
                            eprintln!("yggdrasil-compositor: the X11 window manager could not start, X11 programs will not show: {e}")
                        }
                    }
                }
                XWaylandEvent::Error => eprintln!("yggdrasil-compositor: XWayland stopped while starting; X11 programs will not run"),
            }
        })
        .map_err(|e| e.error)?;
    // kept to let this XWayland go when it has gone away (its display's lock with it: see disconnected)
    app.xwayland_source = Some(token);
    Ok(())
}

/// A menu, tooltip, notification or splash screen that still goes through the window manager: shown like an override-redirect
/// one (where it asks, on top, without the keyboard, not in the window list).
fn is_helper(x: &X11Surface) -> bool {
    use smithay::xwayland::xwm::WmWindowType as T;
    matches!(x.window_type(), Some(T::Menu | T::DropdownMenu | T::PopupMenu | T::Tooltip | T::Notification | T::Splash))
}

/// A helper window, drawn but kept out of the way (YGG-156): no dock, window list or switcher entry, no decorations, and it does
/// not take the keyboard from a window that has it when it is shown (a click on it still gives it the keyboard). Wine marks its
/// tool windows (WS_EX_TOOLWINDOW) and windows that must not be activated (WS_EX_NOACTIVATE) skip-taskbar and skip-pager, and
/// makes 1x1 windows for its own use; a window whose input hint is False and that does not take part in WM_TAKE_FOCUS wants
/// no keyboard at all (ICCCM's "no input"). A full screen window is never one (a game may say skip-taskbar).
pub fn is_quiet(size: (i32, i32), skip_taskbar: bool, skip_pager: bool, fullscreen: bool, no_input: bool) -> bool {
    !fullscreen && ((size.0 <= 1 && size.1 <= 1) || (skip_taskbar && skip_pager) || no_input)
}

/// Marks a window found quiet when it was shown: decided once, so it is never listed after it was not, or the other way round.
struct Quiet;

/// Was this window a helper window (`is_quiet`) when it was shown?
pub fn is_quiet_window(w: &Window) -> bool {
    w.user_data().get::<Quiet>().is_some()
}

/// The same X11 window? (compared by id: an X11Surface stops comparing equal to itself once its window is destroyed)
fn same(a: &X11Surface, b: &X11Surface) -> bool {
    a.xwm_id() == b.xwm_id() && a.window_id() == b.window_id()
}

/// The button held, or the pen's tip, when it went down on this X11 window. Only such a press may become its move or resize: not
/// another program's press, a press on the desktop, nor the compositor's own Super+drag.
fn pressed_on(app: &App, window: &X11Surface) -> Option<Press> {
    let on_it = |focus: &Option<(PtrFocus, _)>| matches!(focus, Some((PtrFocus::X11(x, _), _)) if same(x, window));
    if let Some(start) = app.pointer.grab_start_data().filter(|s| on_it(&s.focus)) {
        return Some(Press::Button(start));
    }
    let tool = app.pen.tool.clone()?;
    let start = tool.grab_start_data().filter(|s| on_it(&s.focus))?;
    Some(Press::Pen(tool, start))
}

/// `want` made to fit in `zone`: no bigger than it, and moved so that all of it is on it.
pub fn fit_in(zone: Rectangle<i32, Logical>, want: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let w = want.size.w.min(zone.size.w).max(1);
    let h = want.size.h.min(zone.size.h).max(1);
    let x = want.loc.x.min(zone.loc.x + zone.size.w - w).max(zone.loc.x);
    let y = want.loc.y.min(zone.loc.y + zone.size.h - h).max(zone.loc.y);
    Rectangle::new((x, y).into(), (w, h).into())
}

/// How XWayland stretches an X11 window at a resolution its program picked (YGG-481).
#[derive(Clone, Debug, PartialEq)]
pub enum Stretch {
    /// From this place and size on the X screen, as XWayland works with it: known before the game's next picture.
    Window(Rectangle<f64, Logical>),
    /// The picture's part and its size: old games' override-redirect windows, which XWayland stretches without the window manager.
    Picture(Option<Rectangle<f64, Logical>>, Size<i32, Logical>),
}

impl Stretch {
    pub fn of(focus: &PtrFocus) -> Option<Stretch> {
        let PtrFocus::X11(x, s) = focus else { return None };
        x.scaled_from().map(Stretch::Window).or_else(|| {
            let v = s.alive().then(|| with_states(s, |st| *st.cached_state.get::<ViewportCachedState>().current()))?;
            Some(Stretch::Picture(v.src, v.dst?))
        })
    }
}

/// Where an X11 window made full screen or maximized as it was shown (it asked before) would have gone, or was (it asked right
/// after, `fit_window`): where it goes back to. Kept with the window until XWayland has made its surface (state.rs, `adopt`
/// moves it to the places kept by surface), or taken by a restore that comes before that (`restore_window`: a program that
/// leaves the state at once, YGG-473). Taken once.
pub struct PlaceBefore(pub std::cell::Cell<Option<Rectangle<i32, Logical>>>);

/// An X11 window that asked to start minimized (WM_HINTS' initial state Iconic): minimized once XWayland has made its surface.
struct StartsMinimized;

/// A game, recognised by its X11 class: a Steam game (`steam_app_<id>`) or a Windows program through Wine or Proton (`<name>.exe`).
/// Games are drawn opaque whatever their alpha channel holds.
pub fn is_game(x: &X11Surface) -> bool {
    is_game_class(&x.class()) || is_game_class(&x.instance())
}

pub fn is_game_class(c: &str) -> bool {
    let c = c.to_ascii_lowercase();
    c.starts_with("steam_app_") || c.ends_with(".exe")
}

/// The X11 class of a Windows program's window: the program's file name (an installer often runs as `<name>.tmp`), or what Valve's
/// Wine gives it: the Steam game's, or `steam_proton` for a program that is none.
fn is_wine_class(c: &str) -> bool {
    let c = c.to_ascii_lowercase();
    is_game_class(&c) || c == "steam_proton" || [".tmp", ".com", ".scr"].iter().any(|end| c.ends_with(end))
}

/// Has the program disabled this window, because a dialog of its must be answered first? Wine says so by what the window may have
/// done to it (_MOTIF_WM_HINTS): it can be closed, always, unless it is disabled (YGG-398). Asked only of Windows programs
/// (`is_wine_class`): a window of another that cannot be closed says no more than that.
pub fn is_disabled(x: &X11Surface) -> bool {
    use smithay::xwayland::xwm::MwmFunctionsHint as F;
    (is_wine_class(&x.class()) || is_wine_class(&x.instance()))
        && x.motif_hints().functions.is_some_and(|f| !f.intersects(F::ALL | F::CLOSE))
}

/// `~/.config/yggdrasil/opaque.conf`: programs always drawn opaque, one app id (X11 class) per line; # starts a comment.
pub fn opaque_path() -> std::path::PathBuf {
    yggdrasil_conf::dirs::config().join("opaque.conf")
}

pub fn parse_opaque(text: &str) -> Vec<String> {
    text.lines().map(|l| l.split('#').next().unwrap_or("").trim().to_ascii_lowercase()).filter(|l| !l.is_empty()).collect()
}

/// The scale X11 programs draw at (XWayland's client scale): the largest of the screens' that are on, so XWayland is told each
/// screen's size in pixels and a game offers, and draws, the screen's own resolution (1920x1200 on a 1920x1200 screen at 125%,
/// not 1536x960 stretched). As KDE's "apply scaling themselves". Never below 1 (Smithay 0.7
/// divides by its whole part), and 1 with `stretch`.
pub fn x11_scale(scales: impl Iterator<Item = f64>, stretch: bool) -> f64 {
    if stretch {
        return 1.0;
    }
    scales.fold(1.0, f64::max)
}

/// `x11_scale` for screens of these scales (those that are on), with `stretch` as xwayland.conf says now.
pub fn x11_scale_now(scales: impl Iterator<Item = f64>) -> f64 {
    x11_scale(scales, yggdrasil_conf::x11::stretch())
}

/// The resolution XWayland is told a screen has (its wl_output mode): the screen's own, unless X11 programs draw below the
/// screen's scale (`stretch`); then the size they draw the screen at, the size XWayland is told the screen has in its pixels
/// (xdg_output's, worked out as Smithay does, so the two are equal). Xwayland 26.1 makes the X screen as large as each screen's
/// mode and offers that mode to games: told the screen's own, a 1920x1200 screen at 125 % stretched was a 1920x1200 X screen
/// around a 1536x960 monitor, and a game was offered 1920x1200 and 2048x1152. Xwayland 24.1 does not use the mode's size.
pub fn x11_mode(size: Size<i32, Physical>, scale: f64, client_scale: f64) -> Size<i32, Physical> {
    if client_scale >= scale {
        return size;
    }
    let drawn = |n: i32| (n as f64 / scale * client_scale).round() as i32;
    (drawn(size.w), drawn(size.h)).into()
}

/// X resources with each of `set` (name, value) set, any earlier line of that name replaced.
pub fn with_resources(old: &str, set: &[(&str, String)]) -> String {
    let named = |l: &str, n: &str| l.trim_start().strip_prefix(n).is_some_and(|r| r.starts_with(':'));
    let mut s: String = old.lines().filter(|l| !set.iter().any(|(n, _)| named(l, n))).map(|l| format!("{l}\n")).collect();
    for (n, v) in set {
        s.push_str(&format!("{n}:\t{v}\n"));
    }
    s
}

/// A value in XSETTINGS.
#[derive(Clone, Debug, PartialEq)]
pub enum XVal {
    Int(i32),
    Str(String),
}

impl From<XVal> for Value {
    fn from(v: XVal) -> Value {
        match v {
            XVal::Int(i) => Value::Integer(i),
            XVal::Str(s) => Value::String(s),
        }
    }
}

/// GTK's own settings file (settings.ini, which ygg-theme and Settings write).
pub fn gtk_ini_path() -> std::path::PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    config.join("gtk-3.0/settings.ini")
}

/// The settings.ini keys GTK also reads from XSETTINGS: the key, its XSETTINGS name, a number (true/false or digits) rather
/// than text.
const GTK_XSETTINGS: [(&str, &str, bool); 10] = [
    ("gtk-theme-name", "Net/ThemeName", false),
    ("gtk-icon-theme-name", "Net/IconThemeName", false),
    ("gtk-font-name", "Gtk/FontName", false),
    ("gtk-sound-theme-name", "Net/SoundThemeName", false),
    ("gtk-decoration-layout", "Gtk/DecorationLayout", false),
    ("gtk-xft-hintstyle", "Xft/HintStyle", false),
    ("gtk-xft-rgba", "Xft/RGBA", false),
    ("gtk-xft-antialias", "Xft/Antialias", true),
    ("gtk-xft-hinting", "Xft/Hinting", true),
    ("gtk-enable-animations", "Gtk/EnableAnimations", true),
];

/// GTK's settings from settings.ini's [Settings] group, under the names XSETTINGS gives them (only the ones the file sets).
pub fn gtk_xsettings(ini: &str) -> Vec<(String, XVal)> {
    let mut in_settings = false;
    let mut out = vec![];
    for l in ini.lines().map(str::trim) {
        if l.starts_with('[') {
            in_settings = l == "[Settings]";
            continue;
        }
        let Some((k, v)) = l.split_once('=').filter(|_| in_settings) else { continue };
        let (k, v) = (k.trim(), v.trim().trim_matches('"'));
        let Some((_, name, number)) = GTK_XSETTINGS.iter().find(|(key, _, _)| *key == k) else { continue };
        let value = if *number {
            match v {
                "true" => XVal::Int(1),
                "false" => XVal::Int(0),
                n => match n.parse() {
                    Ok(i) => XVal::Int(i),
                    Err(_) => continue,
                },
            }
        } else {
            XVal::Str(v.to_string())
        };
        out.retain(|(n, _): &(String, XVal)| n != name);
        out.push((name.to_string(), value));
    }
    out
}

/// Set X resources on XWayland's root window (RESOURCE_MANAGER, as xrdb does), the other lines kept. On a thread of its own:
/// the X server is a client of this compositor and may be waiting on it.
fn set_x_resources(display: u32, set: Vec<(&'static str, String)>) {
    let _ = std::thread::Builder::new().name("x-resources".into()).spawn(move || {
        let Ok((conn, screen)) = RustConnection::connect(Some(&format!(":{display}"))) else { return };
        let root = conn.setup().roots[screen].root;
        let old = conn
            .get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, 1 << 20)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).into_owned())
            .unwrap_or_default();
        let _ = conn.change_property8(
            PropMode::REPLACE,
            root,
            AtomEnum::RESOURCE_MANAGER,
            AtomEnum::STRING,
            with_resources(&old, &set).as_bytes(),
        );
        // an answered request: everything before it has reached the server
        let _ = conn.get_input_focus().map(|c| c.reply());
    });
}

/// The picture an X11 menu has is as large as the X server's, in the screen's pixels, also at another scale: XWayland draws none anew
/// for that. Smithay works a picture's size out as it comes, so this gives it the size the same one would have coming now; what
/// XWayland says with the next one takes its place.
fn recount_picture(x: &X11Surface, scale: f64) {
    use smithay::backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state};
    let Some(s) = x.wl_surface() else { return };
    let Some(size) = with_renderer_surface_state(&s, |r| r.buffer_size()).flatten() else { return };
    let stretched = with_states(&s, |st| {
        let mut viewport = st.cached_state.get::<ViewportCachedState>();
        // (not one that XWayland stretches itself, an old game's)
        let stretched = viewport.pending().dst.is_some();
        if !stretched {
            viewport.current().dst = Some(size.to_f64().downscale(scale).to_i32_round());
        }
        stretched
    });
    if !stretched {
        on_commit_buffer_handler::<App>(&s);
    }
}

/// Is this window's program in opaque.conf?
pub fn listed(x: &X11Surface, apps: &[String]) -> bool {
    let (c, i) = (x.class().to_ascii_lowercase(), x.instance().to_ascii_lowercase());
    apps.iter().any(|a| *a == c || *a == i)
}

impl App {
    /// What X11 programs read from X resources: the pointer's theme and size (Xcursor.theme, Xcursor.size: libXcursor's, so
    /// X11 programs show the desktop's pointer, at X11's scale) and, with `dpi`, the DPI for the scale (Xft.dpi, 96 for each
    /// 1.0, as KDE does for programs that scale themselves: the fonts of GTK and Qt programs, and Chromium-based ones (Steam's
    /// window) whole, grow back to the desktop's size). Set when the window manager starts, when the scale changes and when
    /// the pointer's theme does.
    pub fn x11_resources(&mut self, dpi: bool) {
        // only once XWayland runs: a connection to the display before then would start it
        let (Some(d), true) = (self.x11_display, self.xwm.is_some()) else { return };
        let scale = self.x11_client_scale();
        let (theme, size) = self.pointer_theme();
        let mut set = vec![("Xcursor.theme", theme.clone()), ("Xcursor.size", ((size as f64 * scale).round() as u32).to_string())];
        if dpi {
            set.push(("Xft.dpi", ((96.0 * scale).round() as u32).to_string()));
        }
        // XSETTINGS too (GTK programs under X11 read their DPI, pointer, theme and font there, and follow changes at once), kept
        // by Smithay's window manager, which owns _XSETTINGS_S0 from its start. A setting settings.ini no longer has is taken out.
        let ini = std::fs::read_to_string(gtk_ini_path()).unwrap_or_default();
        let mut items = gtk_xsettings(&ini);
        items.push(("Gtk/CursorThemeName".into(), XVal::Str(theme)));
        items.push(("Gtk/CursorThemeSize".into(), XVal::Int((size as f64 * scale).round() as i32)));
        items.push(("Xft/DPI".into(), XVal::Int((96.0 * scale * 1024.0).round() as i32)));
        let gone: Vec<String> =
            GTK_XSETTINGS.iter().map(|(_, n, _)| n.to_string()).filter(|n| !items.iter().any(|(i, _)| i == n)).collect();
        if let Some(wm) = &mut self.xwm {
            let _ = wm.set_xsettings(items.into_iter().map(|(n, v)| (n, v.into())));
            let _ = wm.remove_xsettings(gone.into_iter());
        }
        // Smithay only queues them on its window manager's X connection: they are sent once it has handled its next X event.
        // Changing the root's RESOURCE_MANAGER (set_x_resources) brings it one at once.
        set_x_resources(d, set);
    }

    /// The window (shown, minimized or on another workspace) of an X11 window, if the compositor manages it.
    fn x11_window(&self, x: &X11Surface) -> Option<Window> {
        self.all_windows().into_iter().map(|(w, _)| w).find(|w| w.x11_surface().is_some_and(|s| same(s, x)))
    }

    /// The X server's stacking order is the one drawn, from the back: the windows on show, then the menus and tooltips. XWayland
    /// gives the pointer, the wheel and a finger to the topmost window of its own order, whatever surface they were sent to, and
    /// X11 programs read that order too. A window out of sight (minimized, on another workspace, not drawn yet) is at the bottom,
    /// and XWayland passes over it: its frame takes no input. Its program is told nothing of that and may go on drawing.
    ///
    /// This is the one place that says the order, and it looks at what is drawn, not at what was done: after every turn of the
    /// loop, and before a press is judged (state/waiting.rs). The X server is sent only what differs, one change at a time, and
    /// never waited for. Returns whether it has the order.
    ///
    /// Menus and tooltips stack themselves: they are drawn as the X server has them, and the windows go below them again. A program
    /// that answers that by stacking its menu once more would go round and round with the compositor, so it is done once in a frame of
    /// a screen at most.
    pub fn x11_stack(&mut self) -> bool {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        const FRAME: std::time::Duration = std::time::Duration::from_millis(16);
        let Some(wm) = &mut self.xwm else { return true };
        let restacked = wm.is_restacked_by_client();
        if restacked && self.overlays_rest {
            return false;
        }
        if std::mem::take(&mut self.overlays_came) || restacked {
            wm.sort_by_stacking_order(&mut self.overlays);
        }
        let windows = self.space.elements().filter_map(|w| w.x11_surface()).chain(&self.overlays);
        let stacked = wm.set_stacking_order(windows.filter(|x| x.is_mapped())).unwrap_or(true);
        if restacked && !wm.is_restacked_by_client() {
            // (what was held back goes out in the pass of the loop that ends it, and is drawn then)
            let rest = self.loop_handle.insert_source(Timer::from_duration(FRAME), |_, _, app| {
                app.overlays_rest = false;
                if app.xwm.as_ref().is_some_and(|wm| wm.is_restacked_by_client()) {
                    app.wake();
                }
                TimeoutAction::Drop
            });
            self.overlays_rest = rest.is_ok();
        }
        stacked
    }

    /// The scale X11 programs draw at now (XWayland's client scale; 1 before XWayland runs).
    pub fn x11_client_scale(&self) -> f64 {
        self.xwayland_client
            .as_ref()
            .and_then(|c| c.get_data::<XWaylandClientData>())
            .map(|d| d.compositor_state.client_scale())
            .unwrap_or(1.0)
    }

    /// Tell XWayland a screen's resolution in its pixels at `scale` with X11 programs drawing at `client_scale` (`x11_mode`, as
    /// the current mode on its wl_outputs of the screen) when that is not the screen's own, which Smithay tells every client,
    /// or `always` (to take back one told before). XWayland takes it at its next `done`; with `done`, at once.
    pub fn tell_x11_mode(&self, output: &Output, scale: f64, client_scale: f64, always: bool, done: bool) {
        let (Some(client), Some(mode)) = (&self.xwayland_client, output.current_mode()) else { return };
        let size = x11_mode(mode.size, scale, client_scale);
        if size == mode.size && !always {
            return;
        }
        for o in output.client_outputs(client) {
            o.mode(wl_output::Mode::Current, size.w, size.h, mode.refresh);
            if done && o.version() >= 2 {
                o.done();
            }
        }
    }

    /// Set the scale X11 programs draw at to the screens' (`x11_scale`): at XWayland's start, when the screens change and when
    /// xwayland.conf does. XWayland is told the screens again (their size and resolution in its pixels), every X11 window its
    /// place and size in those pixels, and the programs their DPI.
    pub fn follow_scale(&mut self) {
        let Some(client) = self.xwayland_client.clone() else { return };
        let Some(data) = client.get_data::<XWaylandClientData>() else { return };
        let want = x11_scale_now(self.heads.list.iter().filter(|h| h.enabled).map(|h| h.output.current_scale().fractional_scale()));
        let changed = data.compositor_state.client_scale() != want;
        if changed {
            data.compositor_state.set_client_scale(want);
        }
        for h in self.heads.list.iter().filter(|h| h.enabled) {
            // with a new scale the resolution goes first, so XWayland takes it with the screen's new size at the same `done`;
            // else it is told again, as a screen's new mode has Smithay tell it the screen's own
            self.tell_x11_mode(&h.output, h.output.current_scale().fractional_scale(), want, changed, !changed);
            if changed {
                h.output.change_current_state(None, None, None, None);
            }
        }
        if !changed {
            return;
        }
        // (a client-side shadow is counted in those pixels too: the window keeps its place and size, the X window is placed
        // around it)
        for (w, _) in self.all_windows() {
            if let Some(x) = w.x11_surface() {
                let r = state::x11_rect(x);
                state::x11_place(&w, r.loc, r.size);
            }
        }
        // (as is a menu or a splash screen the window manager placed; one that places itself does so again)
        for x in self.overlays.iter().filter(|x| !x.is_override_redirect()) {
            let _ = x.configure(x.last_configure());
        }
        // (one that places itself stays where it is on the X screen, with the picture it has)
        for x in self.overlays.iter().filter(|x| x.is_override_redirect()) {
            recount_picture(x, want);
        }
        // where the pointer is was counted at the old scale
        self.pointed_early = matches!(self.has_pointer(), Some(state::PtrFocus::X11(..)));
        self.x11_resources(true);
    }

    /// Where an X11 menu or tooltip is on the screen. One that places itself (override-redirect) keeps its place and size on the X
    /// screen when the scale X11 programs draw at changes, and the X server says nothing of it: its last word is counted anew.
    pub fn overlay_rect(&self, x: &X11Surface) -> Rectangle<i32, Logical> {
        match self.x11_last_had(x).filter(|_| x.is_override_redirect()) {
            Some((place, scale)) => place.to_f64().upscale(scale / self.x11_client_scale()).to_i32_round(),
            None => x.last_configure(),
        }
    }

    /// The X11 menu or tooltip under the point: its window, its surface and where that surface's origin is on screen.
    pub fn overlay_under(&self, pos: Point<f64, Logical>) -> Option<(X11Surface, WlSurface, Point<f64, Logical>)> {
        use smithay::desktop::{utils::under_from_surface_tree, WindowSurfaceType};
        if self.overlays.is_empty() {
            return None;
        }
        // While an X11 program drags, the icon it moves under the pointer (a window like these) is passed over (Smithay's
        // surface_under), so the window beneath it is where the drag goes. Only while a button, a finger or the tip is held:
        // Smithay can think a drag still goes on after the program gave it up (XdndLeave), and then every menu would let the pointer
        // through. (is_grabbed takes the grab's lock: no grab looks up what is under the pointer.)
        let held = self.pointer.is_grabbed()
            || self.seat.get_touch().is_some_and(|t| t.is_grabbed())
            || self.pen.tool.as_ref().is_some_and(|t| t.is_grabbed());
        for x in self.overlays.iter().rev() {
            // the X window's place (its surface starts there, a shadow it draws included)
            let loc = self.overlay_rect(x).loc;
            let at = pos - loc.to_f64();
            let hit = if held {
                x.surface_under(at, (0, 0), WindowSurfaceType::ALL)
            } else {
                x.wl_surface().and_then(|s| under_from_surface_tree(&s, at, (0, 0), WindowSurfaceType::ALL))
            };
            if let Some((s, p)) = hit {
                return Some((x.clone(), s, (p + loc).to_f64()));
            }
        }
        None
    }

    /// Is this X11 window one of the XWayland that runs now? One can outlive its XWayland as a drag's target (XWayland crashed,
    /// or was killed): Smithay's window manager code for it would then ask for a window manager that is gone (and panic), or
    /// after a restart for the new one, where its window number means another window.
    pub fn has_x11(&self, x: &X11Surface) -> bool {
        self.xwm.as_ref().is_some_and(|wm| x.xwm_id() == Some(wm.id()))
    }

    /// Did the compositor give this window its place and size (tiled, maximized, full screen, snapped)? Then it keeps them.
    fn placed_by_layout(&self, w: &Window) -> bool {
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State as S;
        // (the state first: XWayland may not have made the surface of a window that asks as it is shown)
        state::win_has(w, S::Maximized)
            || state::win_has(w, S::Fullscreen)
            || state::surface_of(w).is_some_and(|s| self.x11_snapped_has(&s) || self.is_tiled(w, &s))
    }
}

/// With YGGDRASIL_COMPOSITOR_DEBUG set, an X11 window's steps go to the log: a menu that is never drawn (seen in CI only,
/// YGG-115) then shows which step did not come.
/// What a press (the pointer's grab, or the pen's) is on, for the debug log: an X11 window's id, a Wayland surface, nothing, or
/// no press.
fn press_of(app: &App) -> String {
    let pen = || app.pen.tool.as_ref().and_then(|t| t.grab_start_data()).map(|s| s.focus);
    match app.pointer.grab_start_data().map(|s| s.focus).or_else(pen) {
        None => "none".into(),
        Some(Some((PtrFocus::X11(x, _), _))) => format!("on X11 window {}", x.window_id()),
        Some(Some((PtrFocus::Wl(w), _))) => format!("on Wayland surface {w:?}"),
        Some(None) => "on nothing".into(),
    }
}

fn debug(what: impl FnOnce() -> String) {
    if std::env::var_os("YGGDRASIL_COMPOSITOR_DEBUG").is_some() {
        eprintln!("x11: {}", what());
    }
}

impl XWaylandShellHandler for App {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xwayland_shell_state
    }

    /// XWayland has made the surface of an X11 window: from now on it is a window like any other (listed for the panel, tiled,
    /// given the keyboard). Menus and tooltips are not windows here; they are drawn from `overlays`.
    fn surface_associated(&mut self, _xwm: XwmId, surface: WlSurface, window: X11Surface) {
        debug(|| format!("window {} has its surface", window.window_id()));
        self.wake();
        let Some(w) = self.x11_window(&window) else { return };
        // window controls for an X11 window that does not draw its own (Steam and most games say they draw their own, or none)
        let decorate = (self.decorates_all() || !window.is_decorated()) && !is_quiet_window(&w);
        // one that asked to start minimized goes out of sight before it is listed, so it never has the keyboard, which stays where it is
        if w.user_data().get::<StartsMinimized>().is_some() {
            self.put_away(&w);
        }
        let quiet_behind = is_quiet_window(&w) && self.focused_surface().is_some();
        self.adopt(&w, &surface, decorate);
        if !self.is_minimized(&w) && !quiet_behind {
            self.mark_active(&w);
        }
    }
}

impl XwmHandler for App {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwm.as_mut().expect("an X11 window manager event without the window manager")
    }

    // a new window or menu is placed when it is shown (map_window_request, mapped_override_redirect_window); Smithay converts
    // its first geometry at the client scale as it is (0.7.0 rounded 1.25 down to 1)
    fn new_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.x11_took(&window, window.last_configure());
    }

    fn new_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.x11_took(&window, window.last_configure());
        debug(|| format!("menu or tooltip {} made", window.window_id()));
    }

    /// A program shows a window: it is placed like a Wayland window (one after another, a little offset; tiled on a tiling
    /// workspace once its surface exists), or full screen or maximized when it asked for that before it was shown.
    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        self.wake();
        // A window that asks to start minimized (WM_HINTS' initial state Iconic, which Smithay marks hidden before this) is
        // placed as any other and minimized as soon as XWayland has made its surface (surface_associated): it is never drawn
        // and never takes the keyboard, and the program is told Iconic from the start (set_mapped writes WM_STATE Iconic for a
        // hidden window). It must not be told Normal first: Wine restores a minimized window when WM_STATE says Normal.
        // A menu or tooltip that asked so is drawn all the same (they are not windows here).
        let helper = is_helper(&window);
        if helper && window.is_hidden() {
            let _ = window.set_hidden(false);
        }
        let start_minimized = window.is_hidden();
        if window.set_mapped(true).is_err() {
            return;
        }
        // the X window as the program made it (with the shadow it draws, if any)
        let geo = window.last_configure();
        self.x11_took(&window, geo);
        if helper {
            let _ = window.configure(geo);
            if !self.overlays.iter().any(|x| same(x, &window)) {
                self.overlays.push(window);
            }
            return;
        }
        // never bigger than the space the panels leave free, and wholly on it: Steam asks for 1373x1080 on a 1280x800 screen, and a
        // question it centres on that window landed off the edge, where nobody could answer it (found 2026-11-05)
        // on the screen the pointer is on, as a Wayland window
        let o = self.output_at(self.pointer_location);
        let zone = self.free_area(&o);
        let screen = crate::state::logical_size(&o);
        let game_full = is_game(&window) && screen.w > 0 && geo.size.w >= screen.w && geo.size.h >= screen.h;
        let start = o.current_location() + self.cascade();
        let w = Window::new_x11_window(window.clone());
        if start_minimized {
            w.user_data().insert_if_missing(|| StartsMinimized);
        }
        let no_input = window.input_model() == smithay::xwayland::xwm::WmInputModel::None;
        // a tool window that belongs to a disabled one is what must be answered, no helper, when no other dialog is there for that
        let owner = self.parent_window(&w).filter(|p| p.x11_surface().is_some_and(is_disabled));
        let asks = !is_disabled(&window) && owner.is_some_and(|p| self.keyboard_owner(&p) == p);
        let skip_taskbar = window.is_skip_taskbar() && !asks;
        if is_quiet((geo.size.w, geo.size.h), skip_taskbar, window.is_skip_pager(), window.is_fullscreen(), no_input) {
            w.user_data().insert_if_missing(|| Quiet);
        }
        // The X window goes where any would, its client-side shadow (_GTK_FRAME_EXTENTS) inside; the compositor keeps the window
        // less that shadow, as a Wayland window's geometry. Or back where the program's last window closed (places.rs).
        let shadow = state::shadow(&window);
        let place = if game_full {
            Rectangle::new(start, geo.size) - shadow
        } else {
            self.remembered_place(&w).unwrap_or_else(|| fit_in(zone, Rectangle::new(start, geo.size)) - shadow)
        };
        // One that asked to be full screen or maximized is laid out by that state from the start, as place_new leaves a Wayland
        // window whose state is still pending (YGG-164): it is told only that place (fit_window, below), never this floating one
        // first; `place` is kept as where it goes back to.
        let full = game_full || window.is_fullscreen();
        let maximized = !full && window.is_maximized();
        if !full && !maximized {
            state::x11_place(&w, place.loc, place.size);
        }
        // not active yet: it becomes the active window with the keyboard (`adopt`), and one that opens minimized or takes no keyboard
        // never does. Until then the one in use stays it (YGG-184)
        self.space.map_element(w.clone(), place.loc, false);
        // its own icon, for the dock (x11asked.rs)
        if let Some(r) = &self.x11_reader {
            r.shown(window.window_id());
            r.icon(window.window_id(), &window.class());
        }
        // What it asked for before it was shown (`_NET_WM_STATE`, which Smithay reads before this), from its first frame: full
        // screen or maximized. A game the size of the screen that did not say so is taken as going full screen (a guess, so only
        // for games). Leaving full screen or maximized, it goes back to `place` (adopt keeps it for that, once XWayland has made the
        // surface the compositor keeps places by).
        if full || maximized {
            w.user_data().insert_if_missing(|| PlaceBefore(std::cell::Cell::new(Some(place))));
            if full {
                self.fullscreen(&w);
            } else {
                self.maximize(&w);
            }
        }
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        debug(|| format!("menu or tooltip {} shown at {:?}", window.window_id(), window.last_configure()));
        // (a window hidden, moved and shown again as a menu: Smithay asks for its place then, no ConfigureNotify tells it. One that
        // is where it was last heard to be keeps the scale of then)
        let place = window.last_configure();
        if self.x11_last_had(&window).is_none_or(|(had, _)| had != place) {
            self.x11_took(&window, place);
        }
        self.wake();
        if !self.overlays.iter().any(|x| same(x, &window)) {
            self.overlays.push(window);
            self.overlays_came = true;
        }
    }

    /// The window was hidden: for the compositor it closed (the same clean-up as a closed Wayland window). Shown again, it
    /// opens anew with a new surface.
    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.wake();
        self.overlays.retain(|x| !same(x, &window));
        if let Some(r) = &self.x11_reader {
            r.gone(window.window_id());
        }
        if self.x11_window(&window).is_some() {
            let surface = window.wl_surface();
            self.window_gone(surface.as_ref(), |w| w.x11_surface().is_some_and(|x| same(x, &window)));
        }
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.wake();
        // normally it was unmapped first and is already forgotten
        self.overlays.retain(|x| !same(x, &window));
        if let Some(r) = &self.x11_reader {
            r.gone(window.window_id());
        }
        if self.x11_window(&window).is_some() {
            // its surface too, when it still has one: what is kept by surface (the dock's handle, the capture sessions, its place
            // in the focus order, ...) goes with it
            let surface = window.wl_surface();
            self.window_gone(surface.as_ref(), |w| w.x11_surface().is_some_and(|x| same(x, &window)));
        }
    }

    /// A program asks for another size or place. A window the compositor placed (tiled, maximized, full screen, snapped) is told
    /// its place again; any other may change its size but not move itself (the compositor places windows). Before it is shown,
    /// anything goes (its place is chosen when it is shown).
    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        self.wake();
        let mut geo = window.last_configure();
        let shown = self.x11_window(&window);
        match &shown {
            Some(win) if self.placed_by_layout(win) => {
                let _ = window.configure(None);
                return;
            }
            Some(_) => {}
            None => {
                geo.loc.x = x.unwrap_or(geo.loc.x);
                geo.loc.y = y.unwrap_or(geo.loc.y);
            }
        }
        if let Some(w) = w {
            geo.size.w = w as i32;
        }
        if let Some(h) = h {
            geo.size.h = h as i32;
        }
        // a shown window may grow only as far as the free space (a full screen one was answered above)
        if shown.is_some() {
            let zone = smithay::desktop::layer_map_for_output(&self.output).non_exclusive_zone();
            geo.size.w = geo.size.w.min(zone.size.w.max(1));
            geo.size.h = geo.size.h.min(zone.size.h.max(1));
        }
        let at = state::x11_rect(&window).loc;
        let _ = window.configure(geo);
        // The shadow is taken again for the new size: an X window made smaller than its shadow is all window (a shadow that
        // leaves nothing of it is not believed), one made big enough for it has it again. Either way the window keeps its
        // place, and its X window is placed around it anew.
        if let Some(win) = shown {
            let s = state::shadow(&window);
            if s != state::placed_shadow(&window) {
                state::x11_place(&win, at, (geo - s).size);
            }
        }
    }

    /// Something moved or changed size in the X server. Managed windows are placed by the compositor and already known (what is
    /// new is that the X server has them there); menus and tooltips are drawn from their own geometry (Smithay's), so only a new
    /// frame is needed.
    fn configure_notify(&mut self, _xwm: XwmId, window: X11Surface, geometry: Rectangle<i32, Logical>, _above: Option<u32>) {
        debug(|| {
            let (at, size) = (geometry.loc, geometry.size);
            format!("window {} is at {},{} {}x{}", window.window_id(), at.x, at.y, size.w, size.h)
        });
        self.x11_took(&window, geometry);
        self.wake();
        if window.scaled_from().is_some() {
            // (XWayland did not stretch it for a moment: what the pointer was told then is told again, `renew_pointer`)
            self.pointed_stretch = None;
        }
    }

    fn property_notify(&mut self, _xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        // a new title or class reaches the panel with the next frame
        self.wake();
        // a program that sets its icon after its window shows has usually set it by its first new title
        if property == WmWindowProperty::Title && window.is_mapped() {
            if let Some(r) = &self.x11_reader {
                r.icon(window.window_id(), &window.class());
            }
        }
        if property == WmWindowProperty::MotifHints && !self.decorates_all() {
            if let Some(s) = window.wl_surface() {
                self.set_decorated(&s, !window.is_decorated());
            }
        }
        // its client-side shadow changed (GTK and Chromium drop it when maximized, draw it again when restored): the window keeps
        // its place and size, the X window is placed around it anew, so the picture stays where the X server has it. Only on a
        // change: GTK sets the same shadow again each time it lays its window out.
        if property == WmWindowProperty::FrameExtents && state::placed_shadow(&window) != state::shadow(&window) {
            if let Some(w) = self.x11_window(&window) {
                let r = state::x11_rect(&window);
                state::x11_place(&w, r.loc, r.size);
            }
        }
    }

    fn maximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(w) = self.x11_window(&window) {
            self.maximize(&w);
        }
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(w) = self.x11_window(&window) {
            self.restore_window(&w);
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(w) = self.x11_window(&window) {
            self.fullscreen(&w);
        }
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(w) = self.x11_window(&window) {
            self.restore_window(&w);
        }
    }

    /// A program asks for one of its windows to be the active one (`_NET_ACTIVE_WINDOW`: Wine 10 and later bring a window to
    /// the foreground so). Granted when it comes from the window that has the keyboard: the request names it as the one active
    /// now, or the window is itself, or of the same program (_NET_WM_PID, unless the X server knows the two as different processes: two
    /// programs in sandboxes can both be number 2). Anything else may not take the keyboard from what the person uses: the window is
    /// marked as wanting attention instead.
    fn active_window_request(&mut self, _xwm: XwmId, window: X11Surface, _timestamp: u32, currently_active: Option<X11Surface>) {
        let Some(s) = window.wl_surface() else { return };
        let focused = match self.keyboard.current_focus() {
            Some(KbFocus::X11(x)) => Some(x),
            _ => None,
        };
        let known = |x: &X11Surface| self.x11_reader.as_ref().and_then(|r| r.pid(x.window_id()));
        let one_program =
            |a: &X11Surface, b: &X11Surface| a.pid().is_some() && a.pid() == b.pid() && known(a).zip(known(b)).is_none_or(|(a, b)| a == b);
        let granted = focused
            .as_ref()
            .is_some_and(|f| same(f, &window) || currently_active.as_ref().is_some_and(|c| same(c, f)) || one_program(f, &window));
        debug(|| format!("activation asked for {}: {}", window.window_id(), if granted { "granted" } else { "refused" }));
        if granted {
            self.activate_surface(&s);
        } else {
            let _ = window.set_demands_attention(true);
        }
    }

    fn minimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(s) = window.wl_surface() {
            self.minimize_surface(&s);
        }
    }

    fn unminimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(s) = window.wl_surface() {
            self.activate_surface(&s);
        }
    }

    /// The program's own title bar or edge is dragged (it holds the button or the pen's tip down on that window): the same grabs
    /// as for Wayland windows. Any X11 program may ask this for any window at any time; without a press on the window it is ignored.
    fn move_request(&mut self, _xwm: XwmId, window: X11Surface, _button: u32) {
        debug(|| format!("move asked by {}, the press {}", window.window_id(), press_of(self)));
        let (Some(press), Some(w)) = (pressed_on(self, &window), self.x11_window(&window)) else {
            return;
        };
        let Some(what) = self.move_of(w, press.at()) else { return };
        self.follow_press(press, SERIAL_COUNTER.next_serial(), what);
    }

    fn resize_request(&mut self, _xwm: XwmId, window: X11Surface, _button: u32, edge: X11Edge) {
        debug(|| format!("resize {edge:?} asked by {}, the press {}", window.window_id(), press_of(self)));
        let (Some(press), Some(w)) = (pressed_on(self, &window), self.x11_window(&window)) else {
            return;
        };
        let edges = match edge {
            X11Edge::Top => ResizeEdge::Top,
            X11Edge::Bottom => ResizeEdge::Bottom,
            X11Edge::Left => ResizeEdge::Left,
            X11Edge::Right => ResizeEdge::Right,
            X11Edge::TopLeft => ResizeEdge::TopLeft,
            X11Edge::TopRight => ResizeEdge::TopRight,
            X11Edge::BottomLeft => ResizeEdge::BottomLeft,
            X11Edge::BottomRight => ResizeEdge::BottomRight,
        };
        let Some(what) = self.resize_of(w, edges) else { return };
        self.follow_press(press, SERIAL_COUNTER.next_serial(), what);
    }

    // The clipboard and the middle-click selection between X11 and Wayland programs. An X11 program may read them only while
    // one of its windows has the keyboard (as with Wayland programs), so a program in the background cannot watch the clipboard.

    fn allow_selection_access(&mut self, xwm: XwmId, _selection: SelectionTarget) -> bool {
        matches!(self.keyboard.current_focus(), Some(KbFocus::X11(x)) if x.xwm_id() == Some(xwm))
    }

    /// An X11 program pastes what a Wayland program copied.
    fn send_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_type: String, fd: OwnedFd) {
        let r = match selection {
            SelectionTarget::Clipboard => request_data_device_client_selection(&self.seat, mime_type, fd).map_err(|e| e.to_string()),
            SelectionTarget::Primary => request_primary_client_selection(&self.seat, mime_type, fd).map_err(|e| e.to_string()),
        };
        if let Err(e) = r {
            eprintln!("yggdrasil-compositor: an X11 program could not paste: {e}");
        }
    }

    /// An X11 program copied something: Wayland programs are offered it.
    fn new_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        match selection {
            SelectionTarget::Clipboard => set_data_device_selection(&self.display_handle, &self.seat, mime_types, ()),
            SelectionTarget::Primary => set_primary_selection(&self.display_handle, &self.seat, mime_types, ()),
        }
    }

    /// What an X11 program had copied is gone (only cleared when it was the X11 one: a Wayland program's stays).
    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        match selection {
            SelectionTarget::Clipboard => {
                if current_data_device_selection_userdata(&self.seat).is_some() {
                    clear_data_device_selection(&self.display_handle, &self.seat);
                }
            }
            SelectionTarget::Primary => {
                if current_primary_selection_userdata(&self.seat).is_some() {
                    clear_primary_selection(&self.display_handle, &self.seat);
                }
            }
        }
    }

    /// XWayland went away (it crashed or was killed): its windows are gone too, and the next X11 program starts a new one on
    /// the same display (the programs already told DISPLAY find it there).
    fn disconnected(&mut self, _xwm: XwmId) {
        self.xwm = None;
        self.x11_reader = None;
        self.x11_active = None;
        self.xwayland_client = None;
        self.overlays.clear();
        let x11: Vec<Window> = self.all_windows().into_iter().map(|(w, _)| w).filter(|w| w.x11_surface().is_some()).collect();
        for w in x11 {
            let s = state::surface_of(&w);
            self.window_gone(s.as_ref(), |x| *x == w);
        }
        // what is under the pointer now has it: a drag over an X11 window leaves it (a drop there would wait for ever for
        // the X11 program to finish it), and an X11 program's own drag ends
        self.pointer_moved_to(self.pointer_location);
        // the old XWayland let go: its display's lock and socket files go with it, so the display can be bound again
        if let Some(t) = self.xwayland_source.take() {
            self.loop_handle.remove(t);
        }
        let was = self.x11_display.take();
        rebind(self, was, std::time::Instant::now() + REBIND_WAIT);
    }
}

/// How long the display XWayland had is waited for once it went away. Its connection to the window manager can close a
/// moment before the dying XWayland lets go of the display's listening sockets (its other files close one after another as it
/// ends): binding them again at once then failed with "address in use", and X11 programs were moved to another display, one
/// the programs already told DISPLAY do not know (seen in 1 of 4 runs of tests/x11.rs under load, 2026-12-08).
const REBIND_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const REBIND_EVERY: std::time::Duration = std::time::Duration::from_millis(50);

/// Watch the display `was` again for the next X11 program, tried again every REBIND_EVERY until `until`; then any free one.
fn rebind(app: &mut App, was: Option<u32>, until: std::time::Instant) {
    use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
    let handle = app.loop_handle.clone();
    let again = match watch(app, &handle, was) {
        Err(_) if was.is_some() && std::time::Instant::now() < until => {
            let retry = handle.insert_source(Timer::from_duration(REBIND_EVERY), move |_, _, app| {
                rebind(app, was, until);
                TimeoutAction::Drop
            });
            if retry.is_ok() {
                return;
            }
            watch(app, &handle, None)
        }
        Err(_) => watch(app, &handle, None),
        ok => ok,
    };
    match again {
        Ok(n) if Some(n) == was => {
            eprintln!("yggdrasil-compositor: XWayland went away; it starts again with the next X11 program (DISPLAY=:{n})")
        }
        Ok(n) => {
            eprintln!("yggdrasil-compositor: XWayland went away; X11 programs now use DISPLAY=:{n} (the old display was not free)")
        }
        Err(e) => eprintln!("yggdrasil-compositor: XWayland went away and X11 programs cannot start again ({e})"),
    }
}

/// Draws the picture with its alpha channel ignored (a texture shader that sets alpha to 1).
///
/// Games often fill the alpha channel with leftovers: shown as it is, the desktop shows through in patches. An X11 window whose
/// visual has no alpha (most) already gets an XRGB buffer from XWayland, which the renderer draws opaque by itself; what is left
/// is a window with an ARGB visual, and a full screen one never means to be see-through, so full screen X11 windows are drawn
/// with this. It also tells the damage tracker the window covers its whole area, so nothing behind it is drawn.
pub const OPAQUE_SHADER: &str = r#"#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

precision mediump float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

void main() {
    vec4 color = vec4(texture2D(tex, v_coords).rgb, 1.0) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
"#;

/// A program's picture drawn opaque (see OPAQUE_SHADER): never clipped, only stretched where its window is (an animation, the
/// magnifier), as every other window's picture is.
pub struct OpaqueElement {
    pub inner: crate::look::Clipped<GlesRenderer>,
    pub program: GlesTexProgram,
}

impl Element for OpaqueElement {
    fn id(&self) -> &Id {
        self.inner.id()
    }
    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }
    fn location(&self, scale: Scale<f64>) -> Point<i32, Physical> {
        self.inner.location(scale)
    }
    fn src(&self) -> Rectangle<f64, BufferCoords> {
        self.inner.src()
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.inner.geometry(scale)
    }
    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.inner.damage_since(scale, commit)
    }
    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        // (all of it, also stretched; what a fading picture lies over still shows through it)
        if self.alpha() < 1.0 {
            return OpaqueRegions::default();
        }
        OpaqueRegions::from_slice(&[Rectangle::from_size(self.geometry(scale).size)])
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    // never a scanout candidate: an overlay plane would show the buffer's alpha channel (see underlying_storage)
    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
    // the game's wish for tearing (XWayland's wp_tearing_control for it) while it is drawn as it is (tearing.rs)
    fn presentation_mode(&self) -> PresentationMode {
        self.inner.presentation_mode()
    }
}

impl OpaqueElement {
    /// The program's picture for a window drawn as `shape` says, without its clip: a game's corners are not rounded.
    pub fn new(inner: WaylandSurfaceRenderElement<GlesRenderer>, program: GlesTexProgram, shape: crate::look::Shape) -> Self {
        OpaqueElement { inner: crate::look::Clipped::new(inner, crate::look::Shape { clip: None, ..shape }), program }
    }

    /// How the compositor changes the picture beyond ignoring its alpha channel: stretched or faded, never rounded or cut.
    pub fn change(&self) -> Option<crate::look::Change> {
        self.inner.change()
    }
}

impl RenderElement<GlesRenderer> for OpaqueElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        cache: Option<&smithay::utils::user_data::UserDataMap>,
    ) -> Result<(), GlesError> {
        frame.override_default_tex_program(self.program.clone(), vec![]);
        let r = RenderElement::<GlesRenderer>::draw(&self.inner, frame, src, dst, damage, opaque_regions, cache);
        frame.clear_tex_program_override();
        r
    }

    // The program's buffer, for direct scanout of a full screen game: Smithay puts a buffer on the primary plane only as its
    // twin without alpha (Argb8888 as Xrgb8888), which ignores the alpha channel as OPAQUE_SHADER does, and the kind keeps it
    // off the overlay planes, which would show the alpha channel. Not while it is stretched or faded (Clipped hides it then).
    fn underlying_storage(&self, renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        self.inner.underlying_storage(renderer)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn x11_programs_draw_at_the_screens_resolution() {
        use super::{with_resources, x11_mode, x11_scale};
        // the largest scale of the screens that are on; never below 1; 1 when xwayland.conf says stretch
        assert_eq!(x11_scale([1.25].into_iter(), false), 1.25);
        assert_eq!(x11_scale([1.0, 2.0].into_iter(), false), 2.0);
        assert_eq!(x11_scale([0.75].into_iter(), false), 1.0);
        assert_eq!(x11_scale(std::iter::empty(), false), 1.0);
        assert_eq!(x11_scale([1.25].into_iter(), true), 1.0);
        // the resolution XWayland is told: the screen's own, or with stretch the size X11 programs draw it at
        let mode = |w: i32, h: i32| Size::<i32, Physical>::from((w, h));
        assert_eq!(x11_mode(mode(1920, 1200), 1.25, 1.25), mode(1920, 1200));
        assert_eq!(x11_mode(mode(1920, 1200), 1.25, 1.0), mode(1536, 960));
        assert_eq!(x11_mode(mode(1920, 1080), 1.0, 2.0), mode(1920, 1080));
        assert_eq!(x11_mode(mode(1920, 1080), 1.0, 1.0), mode(1920, 1080));
        // rounded as Smithay rounds the size it tells XWayland (910.67 is 911)
        assert_eq!(x11_mode(mode(1366, 768), 1.5, 1.0), mode(911, 512));
        assert_eq!(x11_mode(mode(3840, 2160), 2.0, 1.0), mode(1920, 1080));
        // the programs' DPI, the other resources kept
        let dpi = |d: u32| [("Xft.dpi", d.to_string())];
        assert_eq!(with_resources("Xcursor.size:\t24\nXft.dpi:\t96\n", &dpi(120)), "Xcursor.size:\t24\nXft.dpi:\t120\n");
        assert_eq!(with_resources("", &dpi(96)), "Xft.dpi:\t96\n");
        // a name is the whole name before its colon: Xcursor.size does not take Xcursor.sizeX's line
        let cur = [("Xcursor.theme", "Adwaita".to_string()), ("Xcursor.size", "48".to_string())];
        assert_eq!(
            with_resources("Xcursor.theme: old\nXcursor.sizeX: 1\nXft.dpi:\t96\n", &cur),
            "Xcursor.sizeX: 1\nXft.dpi:\t96\nXcursor.theme:\tAdwaita\nXcursor.size:\t48\n"
        );
    }

    use super::*;

    #[test]
    fn gtks_settings_become_xsettings() {
        let ini = "[Other]\ngtk-theme-name=Wrong\n[Settings]\ngtk-theme-name=Yggdrasil-dark\ngtk-icon-theme-name = Liki\n\
                   gtk-font-name=\"Inter 11\"\ngtk-xft-antialias=1\ngtk-enable-animations=false\ngtk-xft-hinting=maybe\nunknown=1\n";
        assert_eq!(
            gtk_xsettings(ini),
            vec![
                ("Net/ThemeName".to_string(), XVal::Str("Yggdrasil-dark".into())),
                ("Net/IconThemeName".to_string(), XVal::Str("Liki".into())),
                ("Gtk/FontName".to_string(), XVal::Str("Inter 11".into())),
                ("Xft/Antialias".to_string(), XVal::Int(1)),
                ("Gtk/EnableAnimations".to_string(), XVal::Int(0)),
            ]
        );
        assert!(gtk_xsettings("").is_empty());
    }

    #[test]
    fn a_big_window_is_fitted_into_the_free_space() {
        let zone = Rectangle::new((0, 40).into(), (1280, 680).into());
        let r = |x, y, w, h| Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into());
        assert_eq!(fit_in(zone, r(132, 132, 1373, 1080)), r(0, 40, 1280, 680), "Steam's window, shrunk and moved on");
        assert_eq!(fit_in(zone, r(100, 100, 400, 300)), r(100, 100, 400, 300), "a window that fits is left alone");
        assert_eq!(fit_in(zone, r(1100, 600, 400, 300)), r(880, 420, 400, 300), "moved back on at the edge");
    }

    #[test]
    fn helper_windows_are_told_apart_from_windows() {
        // (size, skip-taskbar, skip-pager, full screen, no input)
        assert!(!is_quiet((640, 480), false, false, false, false), "a window");
        assert!(!is_quiet((300, 120), true, false, false, false), "a Wine message box: skip-taskbar only");
        assert!(is_quiet((200, 300), true, true, false, false), "a tool window: skip-taskbar and skip-pager");
        assert!(is_quiet((1, 1), false, false, false, false), "a 1x1 helper");
        assert!(is_quiet((300, 200), false, false, false, true), "a window that takes no keyboard");
        assert!(!is_quiet((1920, 1080), true, true, true, false), "a full screen game that says skip-taskbar");
        assert!(!is_quiet((1, 1), true, true, true, true), "full screen is never a helper");
    }

    #[test]
    fn games_are_known_by_their_class() {
        assert!(is_game_class("steam_app_242760"));
        assert!(is_game_class("TheForest.exe"));
        assert!(is_game_class("STEAM_APP_1"));
        assert!(!is_game_class("steam"), "Steam's own client is not a game");
        assert!(!is_game_class("xterm"));
        assert!(!is_game_class("exe"));
    }

    /// Every full screen X11 window (each Proton game) is drawn through OpaqueElement. It offers the program's buffer to Smithay's
    /// DrmCompositor (the primary plane, direct scanout) while it draws it as it is, hides it while an animation fades it, and is
    /// never a scanout candidate, whatever its surface's element was made as (an overlay plane would show the alpha channel the
    /// opaque shader ignores). A real surface element from the Wayland program of look::storage, imported and the opaque shader
    /// built by Mesa's software OpenGL ES; skipped where there is none.
    #[test]
    fn a_full_screen_x11_windows_element_offers_its_buffer_only_while_drawn_as_it_is() {
        use smithay::backend::renderer::element::surface::render_elements_from_surface_tree;

        let Some(mut r) = crate::look::storage::software_gles() else { return };
        let (_display, _server, surface, _conn) = crate::look::storage::one_picture((640, 400));
        let program = r.compile_custom_texture_shader(OPAQUE_SHADER, &[]).expect("the opaque shader builds on OpenGL ES 2");
        let opaque = |r: &mut GlesRenderer, alpha: f32, kind: Kind, zoom: f64| {
            let mut els: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                render_elements_from_surface_tree(r, &surface, (0, 0), 1.0, alpha, kind);
            assert_eq!(els.len(), 1);
            let clip = Some((Rectangle::from_size((640, 400).into()), 10));
            let shape = crate::look::Shape { scale: 1.0.into(), clip, origin: (0, 0).into(), rescale: zoom.into() };
            OpaqueElement::new(els.remove(0), program.clone(), shape)
        };
        let full = opaque(&mut r, 1.0, Kind::Unspecified, 1.0);
        assert_eq!(full.change(), None, "never rounded");
        assert!(matches!(full.underlying_storage(&mut r), Some(UnderlyingStorage::Wayland(_))), "a game's buffer goes on");
        let fading = opaque(&mut r, 0.4, Kind::Unspecified, 1.0);
        assert_eq!(fading.change(), Some(crate::look::Change::Faded));
        assert!(fading.underlying_storage(&mut r).is_none(), "a faded game stays composited");
        assert!(fading.opaque_regions(1.0.into()).is_empty(), "what is behind a fading game is drawn");
        let zoomed = opaque(&mut r, 1.0, Kind::Unspecified, 2.0);
        assert_eq!(zoomed.change(), Some(crate::look::Change::Stretched));
        assert!(zoomed.underlying_storage(&mut r).is_none(), "under the magnifier a game stays composited");
        let whole = Rectangle::from_size((1280, 800).into());
        assert_eq!(zoomed.geometry(1.0.into()), whole);
        assert_eq!(zoomed.opaque_regions(1.0.into()).to_vec(), [whole]);
        for kind in [Kind::Unspecified, Kind::ScanoutCandidate, Kind::Cursor] {
            assert_eq!(opaque(&mut r, 1.0, kind, 1.0).kind(), Kind::Unspecified, "{kind:?}: no overlay plane");
        }
    }

    #[test]
    fn the_opaque_list_reads() {
        assert_eq!(
            parse_opaque("# games that leave junk in alpha\nMyGame\n  other  # comment\n\n"),
            vec!["mygame".to_string(), "other".to_string()]
        );
        assert!(parse_opaque("").is_empty());
    }
}
