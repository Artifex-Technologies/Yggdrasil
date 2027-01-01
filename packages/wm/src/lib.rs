//! What Yggdrasil's own tools ask of the compositor and tell it to do: the windows, the workspaces (the panel's desktops), the
//! screens, the pointer, and moving, minimizing, placing and closing windows.
//!
//! The compositor is Yggdrasil's own (packages/compositor), found by `Desk::detect`: its control socket,
//! `$XDG_RUNTIME_DIR/yggdrasil-compositor-$WAYLAND_DISPLAY.ctl`, the one that belongs to the display this program is on. Its
//! window list for the panel is the standard wlr-foreign-toplevel protocol (the panel's own code); the rest goes through the
//! socket (own.rs). A field that is None is one that it does not tell (a screen's number).
//!
//! Every exchange is bounded in time and size (sock.rs), and a socket is only spoken to when it is this user's own.

pub mod acting;
pub mod input;
pub mod keys;
pub mod nextkeys;
pub mod own;
pub mod sock;

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

pub use own::Own;

/// Whether a line from `Desk::events` says the desktops the panel shows changed (which numbered workspaces hold a window or
/// are shown, and which is in front): the compositor's "desktops".
pub fn moves_desktops(line: &str) -> bool {
    line.trim() == "desktops"
}

/// Whether a line from `Desk::events` says a window started (Some(true), "move") or stopped (Some(false), "moved") being moved
/// by the pointer or a finger; None for any other line (YGG-145).
pub fn window_move(line: &str) -> Option<bool> {
    match line.trim() {
        "move" => Some(true),
        "moved" => Some(false),
        _ => None,
    }
}

/// What the compositor tells the panel alone (`Desk::panel_events`, YGG-627).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelWord {
    /// Super was tapped: the start menu opens, or closes.
    Start,
    /// Three fingers up on a touchpad: it opens, if it is not open. Down: it closes, if it is.
    StartOpen,
    StartClose,
    Locked,
    Unlocked,
}

pub fn panel_word(line: &str) -> Option<PanelWord> {
    match line.trim() {
        "start" => Some(PanelWord::Start),
        "start-open" => Some(PanelWord::StartOpen),
        "start-close" => Some(PanelWord::StartClose),
        "locked" => Some(PanelWord::Locked),
        "unlocked" => Some(PanelWord::Unlocked),
        _ => None,
    }
}

/// A rectangle in logical pixels: x, y, width, height.
pub type Rect = (i32, i32, i32, i32);

/// The session's lock, and whether a lock screen is there to unlock it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockState {
    Unlocked,
    /// Locked, and its lock screen has gone: nobody can unlock it before another starts.
    Missing,
    /// A lock screen asked for the lock, and not every screen has shown it yet.
    Waiting,
    /// Locked: every screen shows nothing but the lock.
    Locked,
}

/// The compositor that runs: Yggdrasil's own, through its control socket.
#[derive(Clone, Debug, PartialEq)]
pub struct Desk(pub Own);

/// A window, as the compositor lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// The number the compositor gives it (`clients`).
    pub id: String,
    /// The app id (Wayland) or class (X11).
    pub class: String,
    pub initial_class: String,
    pub title: String,
    pub workspace: Option<i64>,
    /// Minimized.
    pub minimized: bool,
    /// Not on any desktop: minimized.
    pub special: bool,
    pub at: Option<(f64, f64)>,
    pub size: Option<(f64, f64)>,
    pub floating: Option<bool>,
    /// The compositor laid it out: maximized, or snapped to a half of the screen (a tile is not `floating`).
    pub laid_out: bool,
    pub fullscreen: bool,
    pub mapped: bool,
    pub hidden: bool,
    /// The screen it is on, by name.
    pub monitor: Option<String>,
    pub pid: Option<u32>,
}

/// A screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub id: Option<i64>,
    pub name: String,
    /// The monitor's maker and model, as it reports them (empty when the compositor does not say): Settings > Displays' main
    /// display is chosen by them (yggdrasil_conf::display).
    pub make: String,
    pub model: String,
    /// The top-left corner in the space of all screens (logical pixels).
    pub x: i32,
    pub y: i32,
    /// The mode's size (physical pixels, before the transform).
    pub width: u32,
    pub height: u32,
    /// None when the compositor did not say (each caller has its default).
    pub scale: Option<f64>,
    pub transform: u32,
    /// The strips panels reserve: left, top, right, bottom (logical pixels).
    pub reserved: [i32; 4],
    pub focused: bool,
    /// It is no part of the desktop: switched off, or showing a copy of another one (`copy_of`).
    pub disabled: bool,
    /// The screen it shows a copy of.
    pub copy_of: Option<String>,
    /// It can vary its refresh rate (FreeSync, G-Sync).
    pub varies: bool,
    /// The workspace it shows.
    pub active_workspace: Option<i64>,
    /// The refresh rate (Hz) and the modes the screen offers ("2560x1440@59.95Hz"), when the compositor says.
    pub refresh: Option<f64>,
    pub modes: Vec<String>,
}

impl Screen {
    /// As window zones see it (yggdrasil_conf::zones).
    pub fn monitor(&self) -> yggdrasil_conf::zones::Monitor {
        yggdrasil_conf::zones::Monitor {
            name: self.name.clone(),
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
            scale: self.scale.unwrap_or(1.0) as f32,
            transform: self.transform,
            reserved: self.reserved,
        }
    }
}

/// The desktops (numbered workspaces that hold a window or are shown), in order, and the position of the one shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desktops {
    pub ids: Vec<i64>,
    pub at: usize,
}

impl Desktops {
    /// The desktop shown, when there is one.
    pub fn current(&self) -> Option<i64> {
        self.ids.get(self.at).copied()
    }
}

/// A name that may be part of a path: no folder separator, not "." or "..".
fn plain(name: &OsString) -> Option<String> {
    let s = name.to_str()?;
    (!s.is_empty() && s != "." && s != ".." && !s.contains('/') && !s.contains('\0')).then(|| s.to_string())
}

/// Whether the compositor of this program's session has ended: nobody listens on its Wayland socket any more. False too when that
/// cannot be told (no session), and for one that only hangs.
pub fn ended() -> bool {
    let var = |k| std::env::var_os(k);
    let (Some(run), Some(display)) = (var("XDG_RUNTIME_DIR"), var("WAYLAND_DISPLAY").as_ref().and_then(plain)) else { return false };
    sock::nobody(&PathBuf::from(run).join(display))
}

impl Desk {
    /// The compositor this program runs on, from its environment; None when it is not Yggdrasil's (another desktop, or none).
    pub fn detect() -> Option<Desk> {
        Desk::from_env(|k| std::env::var_os(k))
    }

    /// As `detect`, from the variables `var` gives: the control socket that belongs to the Wayland display this program is
    /// on, so a program inside a compositor never acts on another one it was started from.
    pub fn from_env(var: impl Fn(&str) -> Option<OsString>) -> Option<Desk> {
        let run = PathBuf::from(var("XDG_RUNTIME_DIR")?);
        let display = var("WAYLAND_DISPLAY").as_ref().and_then(plain)?;
        let ctl = run.join(format!("yggdrasil-compositor-{display}.ctl"));
        sock::ours(&ctl).then_some(Desk(Own { ctl }))
    }

    /// The windows, and none when that cannot be told: not for what ends or changes something because there is none (`try_windows`).
    pub fn windows(&self) -> Vec<Window> {
        self.0.windows()
    }

    /// The windows, or None when that cannot be told (the compositor did not answer, or not readably).
    pub fn try_windows(&self) -> Option<Vec<Window>> {
        self.0.try_windows()
    }

    /// The window in front.
    pub fn active_window(&self) -> Option<Window> {
        self.0.active_window()
    }

    pub fn screens(&self) -> Vec<Screen> {
        self.0.screens()
    }

    /// The screen that has the focus.
    pub fn focused_screen(&self) -> Option<Screen> {
        self.screens().into_iter().find(|s| s.focused)
    }

    /// Its name alone: one question, where all there is to know of the screens takes three.
    pub fn focused_screen_name(&self) -> Option<String> {
        self.0.focused_screen_name()
    }

    /// How long this screen has shown the desktop: no time while it is off, or covered by the lock screen, the idle watch (dimmed or
    /// black), the splash, the screensaver, the frozen picture of a screenshot or something the compositor draws over the panels (its
    /// window switcher for one), and when no answer comes. None: the compositor cannot tell.
    pub fn shown_for(&self, screen: &str) -> Option<Duration> {
        self.0.shown_for(screen)
    }

    /// Where the pointer is (global logical pixels).
    pub fn cursor(&self) -> Option<(f64, f64)> {
        self.0.cursor()
    }

    pub fn desktops(&self) -> Desktops {
        self.0.desktops()
    }

    /// A connection that gets a line whenever something happens that can change the desktops: the compositor's `watch` (a
    /// line "desktops" when they changed, and one at once; `moves_desktops` tells which lines matter). Read it and wait:
    /// nothing comes while nothing happens. None when it cannot be opened.
    pub fn events(&self) -> Option<std::os::unix::net::UnixStream> {
        self.watch(b"watch\n")
    }

    /// The same for the panel: it hears `panel_word`'s lines as well, and the compositor no longer runs its command for Super. A
    /// compositor from before 2026-12-28 answers "error: ..." and closes: then `events`.
    pub fn panel_events(&self) -> Option<std::os::unix::net::UnixStream> {
        self.watch(b"watch panel\n")
    }

    fn watch(&self, command: &[u8]) -> Option<std::os::unix::net::UnixStream> {
        use std::io::Write;
        let mut s = std::os::unix::net::UnixStream::connect(&self.0.ctl).ok()?;
        s.write_all(command).ok()?;
        Some(s)
    }

    /// The most desktops there can be (yggdrasil-compositor's `tiling::WORKSPACES`: 1 to 4 always, up to 9 made when shown).
    pub fn max_desktops(&self) -> usize {
        9
    }

    /// Shows desktop `id` (a number).
    pub fn show_desktop(&self, id: &str) {
        self.0.show_desktop(id)
    }

    /// Moves a window to desktop `to`, staying where one is.
    pub fn send_to_desktop(&self, window: &str, to: &str) {
        self.0.send_to_desktop(window, to)
    }

    /// The window the panel's window list means (wlr-foreign-toplevel gives an app id and a title): the same class and title, or
    /// the class alone when only one window has it.
    pub fn find(&self, app_id: &str, title: &str) -> Option<Window> {
        find_in(self.windows(), app_id, title)
    }

    /// Puts a window at a rectangle (global logical pixels) as a floating window. Each request with the compositor's answer.
    pub fn place(&self, window: &str, rect: Rect) -> Vec<(String, Option<String>)> {
        self.0.place(window, rect)
    }

    /// The window follows the finger down on it until that finger lifts, as if its program had asked for a move with it. False
    /// when no finger is down on it, or it is full screen.
    pub fn move_with_finger(&self, window: &str) -> bool {
        self.0.move_with_finger(window)
    }

    /// Whether a Super key is held now.
    pub fn super_held(&self) -> Option<bool> {
        self.0.super_held()
    }

    /// How long the pointer may rest before it is hidden (seconds; 0 = never).
    pub fn pointer_timeout(&self) -> Option<f32> {
        self.0.pointer_timeout()
    }

    pub fn set_pointer_timeout(&self, secs: f32) {
        self.0.set_pointer_timeout(secs)
    }

    /// Night Light's tint for every screen (a colour matrix, row by row; None: no tint). False when the compositor did not take it.
    pub fn set_tint(&self, m: Option<[f64; 9]>) -> bool {
        self.0.set_tint(m)
    }

    /// The magnifier: how many times larger the screen is drawn about the pointer (1: off).
    pub fn zoom(&self) -> Option<f32> {
        self.0.zoom()
    }

    /// Sets the magnifier's zoom (1 to 8; 1 is off).
    pub fn set_zoom(&self, z: f32) {
        self.0.set_zoom(z)
    }

    /// The window is asked to close, as its close button would (the program may ask to save first): the Task Manager's close
    /// and yggdrasil-logout's of each window.
    pub fn close_window(&self, window: &str) -> bool {
        self.0.close_window(window)
    }

    /// Brings a window to the front.
    pub fn focus_window(&self, window: &str) -> bool {
        self.0.focus_window(window)
    }

    /// Whether the session is locked and a lock screen is there to unlock it; None from a compositor that does not answer or
    /// does not know the question.
    pub fn locker(&self) -> Option<LockState> {
        self.0.locker()
    }

    /// Ends the session: the compositor exits.
    pub fn exit(&self) -> bool {
        self.0.exit()
    }

    /// Focuses the open window of a program by its class (app id).
    pub fn focus_class(&self, class: &str) -> bool {
        self.0.focus_class(class)
    }

    /// Paste into the window in front: the compositor presses Ctrl+V there (Ctrl+Shift+V with `shift`, for terminals).
    pub fn paste(&self, shift: bool) -> bool {
        self.0.paste(shift)
    }

    /// Every screen, switched-off ones too, with the modes they offer where the compositor says.
    pub fn screens_all(&self) -> Vec<Screen> {
        self.0.screens_all()
    }

    /// The compositor reads its settings files again.
    pub fn reload(&self) -> Result<(), String> {
        self.0.reload()
    }

    /// The key bindings the compositor has now (None: it did not answer).
    pub fn binds(&self) -> Option<Vec<yggdrasil_conf::shortcuts::Bind>> {
        self.0.binds()
    }

    /// The same as they can be changed (None: it did not answer, or is from before it could say).
    pub fn shortcuts(&self) -> Option<Vec<yggdrasil_conf::shortcuts::Line>> {
        self.0.shortcuts()
    }

    /// What each of these keys (the kernel's numbers) types on the layout in use: "A", "Ö", else its symbol's name (None as above).
    pub fn key_names(&self, keys: &[u32]) -> Option<Vec<(u32, String)>> {
        self.0.key_names(keys)
    }

    /// The next keys pressed while this program's window has the keyboard (`nextkeys::NextKeys`).
    pub fn next_keys(&self, plain: bool, heard: impl FnOnce() + Send + 'static) -> Result<nextkeys::NextKeys, String> {
        nextkeys::NextKeys::ask(&self.0.ctl, plain, heard)
    }

    /// The pointer's theme and size, from now on.
    pub fn set_cursor(&self, theme: &str, size: u32) -> bool {
        self.0.set_cursor(theme, size)
    }

    /// Whether a panel or background of this namespace is shown (None: the compositor did not answer).
    pub fn has_layer(&self, namespace: &str) -> Option<bool> {
        self.0.has_layer(namespace)
    }

    /// Whether a touchpad is there.
    pub fn has_touchpad(&self) -> bool {
        self.0.has_touchpad()
    }

    /// The keyboard layout (and variant) the session types with from now on.
    pub fn set_keyboard(&self, layout: &str, variant: &str) -> bool {
        self.0.set_keyboard(layout, variant)
    }

    /// The mice and keyboards the compositor has (None: it did not answer).
    pub fn input_devices(&self) -> Option<Vec<input::InputDevice>> {
        self.0.input_devices()
    }

    /// Maximize the window in front, or bring it back from maximized.
    pub fn maximize_active(&self) -> bool {
        self.0.maximize_active()
    }

    pub fn minimize_active(&self) -> bool {
        self.0.minimize_active()
    }

    pub fn close_active(&self) -> bool {
        self.0.close_active()
    }

    /// Puts the window in front at a rectangle (a half of its screen).
    pub fn snap_active(&self, rect: Rect) -> bool {
        self.0.snap_active(rect)
    }
}

/// The window for an app id and title: the same class (or first class) and title; else the class alone when only one window
/// has it.
pub fn find_in(windows: Vec<Window>, app_id: &str, title: &str) -> Option<Window> {
    let class = |w: &Window| w.class == app_id || w.initial_class == app_id;
    if let Some(w) = windows.iter().find(|w| class(w) && w.title == title) {
        return Some(w.clone());
    }
    let mut same = windows.into_iter().filter(class);
    let first = same.next()?;
    same.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_moves_the_desktops_wakes_the_panel() {
        for l in ["desktops", "desktops\n", " desktops "] {
            assert!(moves_desktops(l), "{l:?}");
        }
        for l in ["", "desktop", "desktops 2", "workspace>>2", "openwindow>>80a1,1,foot,~"] {
            assert!(!moves_desktops(l), "{l:?}");
        }
    }

    fn win(id: &str, class: &str, title: &str) -> Window {
        Window {
            id: id.into(),
            class: class.into(),
            initial_class: class.into(),
            title: title.into(),
            workspace: Some(1),
            minimized: false,
            special: false,
            at: None,
            size: None,
            floating: None,
            laid_out: false,
            fullscreen: false,
            mapped: true,
            hidden: false,
            monitor: None,
            pid: None,
        }
    }

    #[test]
    fn the_window_of_a_list_entry_is_found() {
        let list = vec![win("0x1", "term", "one"), win("0x2", "term", "two"), win("0x3", "editor", "notes")];
        assert_eq!(find_in(list.clone(), "term", "two").map(|w| w.id), Some("0x2".into()));
        assert_eq!(find_in(list.clone(), "editor", "renamed").map(|w| w.id), Some("0x3".into()), "the only one of its class");
        assert_eq!(find_in(list, "term", "renamed"), None, "two of that class: which one is not known");
    }

    #[test]
    fn nothing_is_found_without_a_socket_of_this_users() {
        let d = std::env::temp_dir().join(format!("ygg-wm-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let env = |wl: Option<&str>| {
            let d = d.clone();
            let wl = wl.map(OsString::from);
            move |k: &str| match k {
                "XDG_RUNTIME_DIR" => Some(d.clone().into_os_string()),
                "WAYLAND_DISPLAY" => wl.clone(),
                _ => None,
            }
        };
        assert_eq!(Desk::from_env(env(Some("wayland-1"))), None, "no socket");
        assert_eq!(Desk::from_env(env(None)), None, "no display");
        // a plain file where the socket should be is not spoken to
        std::fs::write(d.join("yggdrasil-compositor-wayland-1.ctl"), "").unwrap();
        assert_eq!(Desk::from_env(env(Some("wayland-1"))), None);
        std::fs::remove_file(d.join("yggdrasil-compositor-wayland-1.ctl")).unwrap();
        let _o = std::os::unix::net::UnixListener::bind(d.join("yggdrasil-compositor-wayland-1.ctl")).unwrap();
        assert!(Desk::from_env(env(Some("wayland-1"))).is_some());
        assert_eq!(Desk::from_env(env(Some("wayland-2"))), None, "another display's is not ours");
        assert_eq!(Desk::from_env(env(Some("../wayland-1"))), None, "a display is a name, not a path");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// YGG-145: the compositor's "move" and "moved" lines, and nothing else, say a window is being moved.
    #[test]
    fn a_window_move_is_read_from_the_watch() {
        assert_eq!(window_move("move\n"), Some(true));
        assert_eq!(window_move("moved"), Some(false));
        assert_eq!(window_move("desktops"), None);
        assert_eq!(window_move("mover"), None);
        assert_eq!(
            ["start\n", "locked", "unlocked", "desktops"].map(panel_word),
            [Some(PanelWord::Start), Some(PanelWord::Locked), Some(PanelWord::Unlocked), None]
        );
    }

    /// YGG-829: a compositor that does not answer is not asked again for it.
    #[test]
    fn the_screen_in_use_is_one_question() {
        use std::io::{BufRead, Write};
        let d = std::env::temp_dir().join(format!("yggdrasil-wm-focus-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(d.join("yggdrasil-compositor-wayland-1.ctl")).unwrap();
        let (run, answers) = (d.clone(), ["", "A\t0,0\t1600x900\t1\t0,0,0,0\t-\nB\t1600,0\t1600x900\t1\t0,0,0,0\tfocused\nok\n"]);
        let asks = std::thread::spawn(move || {
            let env = |k: &str| Some(if k == "XDG_RUNTIME_DIR" { run.clone().into() } else { "wayland-1".into() });
            let desk = Desk::from_env(env).unwrap();
            [desk.focused_screen_name(), desk.focused_screen_name()]
        });
        for answer in answers {
            let mut s = listener.accept().unwrap().0;
            let mut line = String::new();
            std::io::BufReader::new(&s).read_line(&mut line).unwrap();
            assert_eq!(line, "screens\n");
            s.write_all(answer.as_bytes()).unwrap();
        }
        assert_eq!(asks.join().unwrap(), [None, Some("B".into())]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
