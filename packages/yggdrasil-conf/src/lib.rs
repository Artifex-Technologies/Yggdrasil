//! ~/.config/yggdrasil/panel.conf: how the top bar and the dock look. Settings, Minos and the panel
//! write it (each the settings it changed, `PanelConf::save`), and the panel, which watches the
//! folder, reads it again as it is written. Plain `key = value` lines; unknown keys are ignored (and
//! kept) and values are clamped to what makes sense, so a hand-edited file can never break the panel.

// The apps' look (yggdrasil-ui) is also built for Windows, for a program of mine that runs there. It gets the built-in settings: there
// are no files of the desktop's to read (conffile.rs, integrations.rs), and the modules that need its system are left out.

#[cfg(unix)]
pub mod account_number;
#[cfg(unix)]
pub mod account_record;
pub mod appearance;
pub mod apps;
pub mod bar_hidden;
pub mod base64;
pub mod bootscreen;
pub mod conffile;
pub mod contrast;
pub mod dates;

/// Yggdrasil's own session (XDG_CURRENT_DESKTOP names Yggdrasil), rather than another desktop's with Yggdrasil's panel in it:
/// then nothing else draws the wallpaper, locks the screen or answers the shortcuts.
pub fn own_session() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|x| x == "Yggdrasil"))
}
pub mod dirs;
#[cfg(unix)]
pub mod display;
pub mod dock;
pub mod encryption;
pub mod fonts;
#[cfg(unix)]
pub mod greeter;
pub mod guest;
#[cfg(unix)]
pub mod hold;
pub mod integrations;
pub mod keep_running;
pub mod keyboard;
pub mod lighting;
pub mod lock;
pub mod needs;
#[cfg(unix)]
pub mod nightlight;
#[cfg(unix)]
pub mod notifyrules;
#[cfg(target_os = "linux")]
pub mod older;
pub mod osk;
pub mod pale;
pub mod password_icon;
pub mod people;
pub mod power_supply;
pub mod proton;
#[cfg(unix)]
pub mod restart;
#[cfg(unix)]
pub mod scaler;
pub mod scheme;
pub mod secure_boot;
pub mod shortcuts;
pub mod signs;
pub mod size;
#[cfg(unix)]
pub mod start_once;
pub mod start_picture;
pub mod tiling;
pub mod timezone;
pub mod tools;
#[cfg(unix)]
pub mod wallcolours;
#[cfg(unix)]
pub mod wallfacts;
#[cfg(unix)]
pub mod wallpapers;
pub mod x11;
pub mod zones;

use std::path::PathBuf;

/// How a panel's colour is chosen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorMode {
    /// Tinted with the accent (follows the dark/light style too). The default.
    Theme,
    /// Plain dark or light, following the system style only.
    Neutral,
}

/// How the start menu looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartTheme {
    /// Search, pinned apps in a grid, every app A to Z (like Windows 11). The default.
    Windows,
    /// Narrow: favourites, then your apps in folders by kind, and a power button.
    Folders,
}

/// Which screen edge the dock sits on (left and right are vertical).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DockPos {
    Bottom,
    Left,
    Right,
}

impl DockPos {
    pub fn vertical(self) -> bool {
        self != DockPos::Bottom
    }

    /// The same edge as the taskbar names it.
    pub fn edge(self) -> TaskbarEdge {
        match self {
            DockPos::Bottom => TaskbarEdge::Bottom,
            DockPos::Left => TaskbarEdge::Left,
            DockPos::Right => TaskbarEdge::Right,
        }
    }
}

/// The side of a window its buttons are on (Settings > Appearance > Layout > Window buttons).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonSide {
    /// From the corner on: close, minimize, maximize.
    Left,
    /// Up to the corner: minimize, maximize, close.
    Right,
}

impl ButtonSide {
    pub fn as_str(self) -> &'static str {
        match self {
            ButtonSide::Left => "left",
            ButtonSide::Right => "right",
        }
    }

    pub fn parse(v: &str) -> Option<ButtonSide> {
        [ButtonSide::Left, ButtonSide::Right].into_iter().find(|s| s.as_str() == v)
    }
}

/// How the desktop is arranged (Settings > Appearance > Layout).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DesktopLayout {
    /// The top bar with the notch, and the dock (the default).
    MacOs,
    /// No top bar: one taskbar on any edge, with the start button, the apps, quick settings and the notification centre.
    Windows,
}

impl DesktopLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            DesktopLayout::MacOs => "macos",
            DesktopLayout::Windows => "windows",
        }
    }

    pub fn parse(v: &str) -> Option<DesktopLayout> {
        Some(match v {
            "macos" => DesktopLayout::MacOs,
            "windows" => DesktopLayout::Windows,
            _ => return None,
        })
    }

    /// Where the layout has a window's buttons when nothing else is chosen: left as on a Mac, right as in Windows.
    pub fn buttons(self) -> ButtonSide {
        match self {
            DesktopLayout::MacOs => ButtonSide::Left,
            DesktopLayout::Windows => ButtonSide::Right,
        }
    }

    /// What the layout calls the place deleted files wait in: a Mac's Trash, Windows' Recycle Bin.
    pub fn trash_name(self) -> &'static str {
        match self {
            DesktopLayout::MacOs => "Trash",
            DesktopLayout::Windows => "Recycle Bin",
        }
    }

    /// The command that empties it, in the layout's words.
    pub fn empty_trash_label(self) -> &'static str {
        match self {
            DesktopLayout::MacOs => "Empty Trash",
            DesktopLayout::Windows => "Empty Recycle Bin",
        }
    }
}

/// The screen edge the Windows-style taskbar sits on (dragged there, or chosen in Settings).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskbarEdge {
    Bottom,
    Left,
    Right,
    Top,
}

impl TaskbarEdge {
    pub const ALL: [TaskbarEdge; 4] = [TaskbarEdge::Bottom, TaskbarEdge::Left, TaskbarEdge::Right, TaskbarEdge::Top];

    /// Left and right: the taskbar runs down the screen.
    pub fn vertical(self) -> bool {
        matches!(self, TaskbarEdge::Left | TaskbarEdge::Right)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            TaskbarEdge::Bottom => "bottom",
            TaskbarEdge::Left => "left",
            TaskbarEdge::Right => "right",
            TaskbarEdge::Top => "top",
        }
    }

    pub fn parse(v: &str) -> Option<TaskbarEdge> {
        TaskbarEdge::ALL.into_iter().find(|e| e.as_str() == v)
    }
}

/// Where the taskbar's start button and apps sit along it: at its start (the left of a bottom or top taskbar, the top of a side
/// one) or in its middle. Settings names the start Left or Top by the taskbar's edge.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskbarAlign {
    Start,
    Center,
}

impl TaskbarAlign {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskbarAlign::Start => "start",
            TaskbarAlign::Center => "center",
        }
    }

    /// "start" (or the edge's own word, "left" or "top"), "center" or "centre".
    pub fn parse(v: &str) -> Option<TaskbarAlign> {
        Some(match v {
            "start" | "left" | "top" => TaskbarAlign::Start,
            "center" | "centre" => TaskbarAlign::Center,
            _ => return None,
        })
    }

    /// The word for the start on a taskbar along `edge`: Left on a bottom or top one, Top on a side one.
    pub fn start_name(edge: TaskbarEdge) -> &'static str {
        if edge.vertical() {
            "Top"
        } else {
            "Left"
        }
    }
}

/// Where Minos opens a new window or tab.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartIn {
    /// The home folder.
    Home,
    /// Where the last window was left (first window only).
    Last,
    /// A copy of where you are now (the open window's folder, or the current tab's).
    Here,
}

impl StartIn {
    pub fn as_str(self) -> &'static str {
        match self {
            StartIn::Home => "home",
            StartIn::Last => "last",
            StartIn::Here => "here",
        }
    }

    pub fn parse(v: &str) -> Option<StartIn> {
        Some(match v {
            "home" => StartIn::Home,
            "last" => StartIn::Last,
            "here" => StartIn::Here,
            _ => return None,
        })
    }
}

/// Which of the security monitor's alerts become notifications.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AlertLevel {
    Off,
    Critical,
    /// Warnings and critical alerts.
    Warning,
    /// Everything (every new connection destination too).
    Info,
}

impl AlertLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            AlertLevel::Off => "off",
            AlertLevel::Critical => "critical",
            AlertLevel::Warning => "warning",
            AlertLevel::Info => "info",
        }
    }

    pub fn parse(v: &str) -> Option<AlertLevel> {
        Some(match v {
            "off" => AlertLevel::Off,
            "critical" => AlertLevel::Critical,
            "warning" => AlertLevel::Warning,
            "info" => AlertLevel::Info,
            _ => return None,
        })
    }
}

/// A colour filter the compositor draws every screen through (Settings > Accessibility).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorFilter {
    None,
    /// Shades of grey only.
    Greyscale,
    /// For red-blindness: what reds lose moved into colours a protanope sees.
    Protanopia,
    /// For green-blindness.
    Deuteranopia,
    /// For blue-yellow blindness.
    Tritanopia,
}

impl ColorFilter {
    pub const ALL: [ColorFilter; 5] =
        [ColorFilter::None, ColorFilter::Greyscale, ColorFilter::Protanopia, ColorFilter::Deuteranopia, ColorFilter::Tritanopia];

    pub fn as_str(self) -> &'static str {
        match self {
            ColorFilter::None => "none",
            ColorFilter::Greyscale => "greyscale",
            ColorFilter::Protanopia => "protanopia",
            ColorFilter::Deuteranopia => "deuteranopia",
            ColorFilter::Tritanopia => "tritanopia",
        }
    }

    pub fn parse(v: &str) -> Option<ColorFilter> {
        ColorFilter::ALL.into_iter().find(|f| f.as_str() == v)
    }
}

/// Calm mode: every decoration that moves stands still.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Calm {
    Off,
    /// Turned on by hand.
    On,
    /// Turned on by the panel while the power saver is in use; it turns it off again.
    Saver,
}

impl Calm {
    pub fn as_str(self) -> &'static str {
        match self {
            Calm::Off => "off",
            Calm::On => "on",
            Calm::Saver => "saver",
        }
    }

    pub fn parse(v: &str) -> Option<Calm> {
        [Calm::Off, Calm::On, Calm::Saver].into_iter().find(|c| c.as_str() == v)
    }
}

/// The top bar's height and that of its pills, which stand in its middle, at the usual text size.
pub const BAR_H: u32 = 28;
pub const BAR_PILL_H: u32 = 22;
/// The most the panel grows with Settings > Accessibility's text size: past it the bar's pills no longer fit beside the notch
/// on a small screen (the egui apps go on to 2.5 times).
pub const PANEL_ZOOM_MAX: f32 = 1.75;

impl PanelConf {
    /// How much bigger the panel draws its text and the controls around it (1 to `PANEL_ZOOM_MAX`).
    pub fn panel_zoom(&self) -> f32 {
        (f32::from(self.text_scale) / 100.0).clamp(1.0, PANEL_ZOOM_MAX)
    }

    /// From the screen's top edge to the top bar's pills, and from the pills to a maximized window: the compositor leaves as much
    /// between that window and the dock (YGG-702).
    pub fn bar_gap(&self) -> i32 {
        ((BAR_H - BAR_PILL_H) as f32 / 2.0 * self.panel_zoom()).round() as i32
    }
}

/// The least opaque Minos may be made, so it stays readable.
pub const MINOS_OPACITY_MIN: u32 = 30;

pub const TEXT_SCALE_MIN: u16 = 100;
pub const TEXT_SCALE_MAX: u16 = 250;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PanelConf {
    /// The macOS-style top bar and dock, or the Windows-style taskbar.
    pub layout: DesktopLayout,
    /// The side chosen for the window buttons; None: the layout's own (`buttons`).
    pub window_buttons: Option<ButtonSide>,
    /// The edge the taskbar sits on (the Windows-style layout).
    pub taskbar_edge: TaskbarEdge,
    /// The start button and the apps at the taskbar's start or in its middle.
    pub taskbar_align: TaskbarAlign,
    /// The taskbar cannot be moved: no drag, and its menu has no edges (Settings still moves it).
    pub taskbar_locked: bool,
    /// The taskbar reserves no room and stays away until the pointer reaches its edge, as the dock comes back over a full-screen
    /// window.
    pub taskbar_autohide: bool,
    /// The Recycle Bin has its place on the taskbar (the macOS-style dock always has its Trash).
    pub taskbar_bin: bool,
    /// The screen edge the dock sits on.
    pub dock_pos: DockPos,
    /// Dock icon size in pixels (the dock grows around it).
    pub dock_icon: u32,
    /// How far the dock floats off the screen edge, in pixels (0 = right on the edge).
    pub dock_gap: u32,
    /// How large the dock's icon under the pointer gets, in percent of its size at rest; its neighbours fall away from it (100 =
    /// nothing grows).
    pub dock_grow: u32,
    /// The dock reserves no room and stays away until the pointer reaches its edge (the macOS-style layout's `taskbar_autohide`).
    pub dock_autohide: bool,
    pub start_theme: StartTheme,
    /// Super on its own opens the start menu over a full screen window too (the compositor reads it, YGG-643).
    pub start_over_fullscreen: bool,
    /// Three fingers up on a touchpad open the start menu, three down close it (the compositor reads it, YGG-644).
    pub start_swipe: bool,
    /// The clock shows 24 hours (with seconds in the calendar); off shows AM/PM.
    pub clock_24h: bool,
    /// Dock background opacity in percent; 0 hides the shelf and leaves just the icons.
    pub dock_opacity: u32,
    pub dock_color: ColorMode,
    pub bar_opacity: u32,
    pub bar_color: ColorMode,
    /// Fylgja (the notch) keeps what was copied, in memory only, so it can be pasted again.
    pub clipboard_history: bool,
    /// Minos's search looks inside the folders below the one you are in, not just that folder.
    pub search_subfolders: bool,
    /// Minos remembers the folders one was in, for its "Go to folder".
    pub minos_visited: bool,
    /// Minos lists hidden files and folders (the ones starting with a dot).
    pub show_hidden: bool,
    /// Minos marks Proton Drive files as kept on this computer or only in the cloud.
    pub drive_status: bool,
    /// Developer options are on (Settings > About, the logo clicked five times): extra, more technical settings show.
    pub developer: bool,
    /// A new notification pops up at the bottom right for a few seconds, a question until it is answered.
    pub notify_toasts: bool,
    /// The Notification Center is a pane on the right edge (opened with the calendar) instead of a section of Fylgja.
    pub notify_pane: bool,
    /// Do not disturb: no pop-ups (critical ones and questions still show); everything is still kept in the list.
    pub notify_dnd: bool,
    /// When Do not disturb ends by itself, in seconds since 1970 (Focus, in the notification centre and Fylgja's Notifications);
    /// 0: it stays on until turned off. Kept here so a Focus outlasts a restart of the panel; it counts only while `notify_dnd`
    /// is on, and turning Do not disturb on or off by hand clears it (`set_dnd`).
    pub notify_dnd_until: u64,
    /// How many minutes the next Focus lasts, `FOCUS_MIN` to `FOCUS_MAX`.
    pub focus_minutes: u32,
    /// The Windows-style layout's notification centre shows the month under the date.
    pub centre_month: bool,
    /// A short sound with each pop-up (none while Do not disturb, quiet hours or a full-screen window keep it from popping up).
    pub notify_sound: bool,
    /// Yggdrasil draws the wallpaper itself; the picture's path is in ~/.config/yggdrasil/wallpaper.
    pub own_wallpaper: bool,
    /// Size of text and controls in the desktop's own apps, in percent (100 to 250); the panel grows up to 175, the lock screen
    /// as far as its sign-in fits.
    pub text_scale: u16,
    /// No animations (the apps' fades and slides). What moves asks `still`, which knows calm mode too.
    pub reduce_motion: bool,
    /// Calm mode (quick settings, Settings > Accessibility).
    pub calm: Calm,
    /// Calm mode comes on by itself while the power saver is in use.
    pub calm_with_saver: bool,
    /// The desktop's own apps, the panel and the lock screen in black and white with strong lines (Settings > Accessibility).
    pub high_contrast: bool,
    /// The colour filter the compositor draws the screens through (Settings > Accessibility; the compositor reads it as the
    /// file is written).
    pub color_filter: ColorFilter,
    /// The assistant says its answer aloud after a spoken question (Super+S).
    pub assistant_speaks: bool,
    /// The colours of the voice island wave: 0 copper, 1 Siri, 2 the accent (the default).
    pub voice_wave: u8,
    /// Which security alerts become notifications: "off", "critical", "warning" (and critical) or "info" (all).
    pub security_alerts: AlertLevel,
    /// The first Minos window: Home, or Last (where it was left).
    pub minos_first_window: StartIn,
    /// A Minos window opened while another is open: Home, or Here (the open window's folder).
    pub minos_more_windows: StartIn,
    /// A new Minos tab: Home, or Here (the current tab's folder).
    pub minos_new_tab: StartIn,
    /// Minos's window lets the desktop show through.
    pub minos_transparent: bool,
    /// How opaque it is then, in percent (MINOS_OPACITY_MIN to 100).
    pub minos_opacity: u32,
}

impl Default for PanelConf {
    fn default() -> Self {
        PanelConf {
            layout: DesktopLayout::MacOs,
            window_buttons: None,
            taskbar_edge: TaskbarEdge::Bottom,
            taskbar_align: TaskbarAlign::Center,
            taskbar_locked: true,
            taskbar_autohide: false,
            taskbar_bin: true,
            dock_pos: DockPos::Bottom,
            dock_icon: 44,
            dock_gap: 4,
            dock_grow: 150,
            dock_autohide: false,
            start_theme: StartTheme::Windows,
            start_over_fullscreen: true,
            start_swipe: true,
            clock_24h: true,
            dock_opacity: 69,
            dock_color: ColorMode::Theme,
            bar_opacity: 69,
            bar_color: ColorMode::Theme,
            clipboard_history: true,
            search_subfolders: true,
            minos_visited: true,
            show_hidden: false,
            drive_status: true,
            developer: false,
            notify_toasts: true,
            notify_pane: false,
            notify_dnd: false,
            notify_dnd_until: 0,
            focus_minutes: 30,
            centre_month: true,
            notify_sound: true,
            own_wallpaper: false,
            text_scale: 100,
            reduce_motion: false,
            calm: Calm::Off,
            calm_with_saver: true,
            high_contrast: false,
            color_filter: ColorFilter::None,
            assistant_speaks: true,
            voice_wave: 2,
            security_alerts: AlertLevel::Warning,
            minos_first_window: StartIn::Last,
            minos_more_windows: StartIn::Here,
            minos_new_tab: StartIn::Here,
            minos_transparent: false,
            minos_opacity: 85,
        }
    }
}

pub const DOCK_ICON_MIN: u32 = 32;
pub const DOCK_ICON_MAX: u32 = 72;
pub const DOCK_GAP_MAX: u32 = 40;
/// The shortest and the longest Focus, and how far its end is moved at once while it runs (minutes).
pub const FOCUS_MIN: u32 = 5;
pub const FOCUS_MAX: u32 = 240;
const FOCUS_STEP: u32 = 15;
/// How large the icon under the pointer can get, in percent.
pub const DOCK_GROW_MAX: u32 = 200;

fn mode(v: &str) -> Option<ColorMode> {
    match v {
        "theme" => Some(ColorMode::Theme),
        "neutral" => Some(ColorMode::Neutral),
        _ => None,
    }
}

fn mode_name(m: ColorMode) -> &'static str {
    match m {
        ColorMode::Theme => "theme",
        ColorMode::Neutral => "neutral",
    }
}

const HEAD: &str = "# How the top bar and dock look. Edited by Settings (Appearance).";

/// A key's present name: three had another one at first, and a file may still have them.
fn key_now(k: &str) -> &str {
    match k {
        "sarina_wave" => "voice_wave",
        "sarina_speaks" => "assistant_speaks",
        "heimdall_alerts" => "security_alerts",
        _ => k,
    }
}

impl PanelConf {
    pub fn parse(text: &str) -> PanelConf {
        let mut c = PanelConf::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (key_now(k.trim()), v.trim());
            let num = v.trim_end_matches('%').trim().parse::<u32>().ok();
            match k {
                "layout" => c.layout = DesktopLayout::parse(v).unwrap_or(c.layout),
                "window_buttons" => c.window_buttons = ButtonSide::parse(v),
                "taskbar_edge" => c.taskbar_edge = TaskbarEdge::parse(v).unwrap_or(c.taskbar_edge),
                "taskbar_align" => c.taskbar_align = TaskbarAlign::parse(v).unwrap_or(c.taskbar_align),
                "taskbar_locked" => c.taskbar_locked = !matches!(v, "no" | "false" | "off" | "0"),
                "taskbar_autohide" => c.taskbar_autohide = matches!(v, "yes" | "true" | "on" | "1"),
                "taskbar_bin" => c.taskbar_bin = !matches!(v, "no" | "false" | "off" | "0"),
                "dock_pos" => {
                    c.dock_pos = match v {
                        "left" => DockPos::Left,
                        "right" => DockPos::Right,
                        "bottom" => DockPos::Bottom,
                        _ => c.dock_pos,
                    }
                }
                "dock_icon" => c.dock_icon = num.unwrap_or(c.dock_icon).clamp(DOCK_ICON_MIN, DOCK_ICON_MAX),
                "start_theme" => {
                    c.start_theme = if v == "folders" {
                        StartTheme::Folders
                    } else if v == "windows" {
                        StartTheme::Windows
                    } else {
                        c.start_theme
                    }
                }
                "start_over_fullscreen" => c.start_over_fullscreen = !matches!(v, "no" | "false" | "off" | "0"),
                "start_swipe" => c.start_swipe = !matches!(v, "no" | "false" | "off" | "0"),
                "clock_24h" => c.clock_24h = !matches!(v, "no" | "false" | "off" | "0"),
                "dock_grow" => c.dock_grow = num.unwrap_or(c.dock_grow).clamp(100, DOCK_GROW_MAX),
                "dock_autohide" => c.dock_autohide = matches!(v, "yes" | "true" | "on" | "1"),
                "dock_gap" => c.dock_gap = num.unwrap_or(c.dock_gap).min(DOCK_GAP_MAX),
                "dock_opacity" => c.dock_opacity = num.unwrap_or(c.dock_opacity).min(100),
                "dock_color" => c.dock_color = mode(v).unwrap_or(c.dock_color),
                "bar_opacity" => c.bar_opacity = num.unwrap_or(c.bar_opacity).min(100),
                "bar_color" => c.bar_color = mode(v).unwrap_or(c.bar_color),
                "clipboard_history" => c.clipboard_history = !matches!(v, "no" | "false" | "off" | "0"),
                "search_subfolders" => c.search_subfolders = !matches!(v, "no" | "false" | "off" | "0"),
                "minos_visited" => c.minos_visited = !matches!(v, "no" | "false" | "off" | "0"),
                "drive_status" => c.drive_status = !matches!(v, "no" | "false" | "off" | "0"),
                "show_hidden" => c.show_hidden = matches!(v, "yes" | "true" | "on" | "1"),
                "developer" => c.developer = matches!(v, "yes" | "true" | "on" | "1"),
                "notify_toasts" => c.notify_toasts = !matches!(v, "no" | "false" | "off" | "0"),
                "notify_pane" => c.notify_pane = matches!(v, "yes" | "true" | "on" | "1"),
                "notify_dnd" => c.notify_dnd = matches!(v, "yes" | "true" | "on" | "1"),
                "notify_dnd_until" => c.notify_dnd_until = v.parse::<u64>().unwrap_or(0),
                "focus_minutes" => c.focus_minutes = num.unwrap_or(c.focus_minutes).clamp(FOCUS_MIN, FOCUS_MAX),
                "centre_month" => c.centre_month = !matches!(v, "no" | "false" | "off" | "0"),
                "notify_sound" => c.notify_sound = matches!(v, "yes" | "true" | "on" | "1"),
                "text_scale" => {
                    c.text_scale =
                        v.trim_end_matches('%').parse::<u16>().map(|n| n.clamp(TEXT_SCALE_MIN, TEXT_SCALE_MAX)).unwrap_or(c.text_scale)
                }
                "voice_wave" => c.voice_wave = v.parse::<u8>().map(|n| n.min(2)).unwrap_or(c.voice_wave),
                "assistant_speaks" => c.assistant_speaks = !matches!(v, "no" | "false" | "off" | "0"),
                "reduce_motion" => c.reduce_motion = matches!(v, "yes" | "true" | "on" | "1"),
                "calm" => c.calm = Calm::parse(v).unwrap_or(c.calm),
                "calm_with_saver" => c.calm_with_saver = !matches!(v, "no" | "false" | "off" | "0"),
                "high_contrast" => c.high_contrast = matches!(v, "yes" | "true" | "on" | "1"),
                "color_filter" => c.color_filter = ColorFilter::parse(v).unwrap_or(c.color_filter),
                "own_wallpaper" => c.own_wallpaper = matches!(v, "yes" | "true" | "on" | "1"),
                "minos_first_window" => {
                    c.minos_first_window = StartIn::parse(v).filter(|x| *x != StartIn::Here).unwrap_or(c.minos_first_window)
                }
                "minos_more_windows" => {
                    c.minos_more_windows = StartIn::parse(v).filter(|x| *x != StartIn::Last).unwrap_or(c.minos_more_windows)
                }
                "minos_transparent" => c.minos_transparent = matches!(v, "yes" | "true" | "on" | "1"),
                "minos_opacity" => {
                    c.minos_opacity =
                        v.trim_end_matches('%').parse::<u32>().map(|n| n.clamp(MINOS_OPACITY_MIN, 100)).unwrap_or(c.minos_opacity)
                }
                "minos_new_tab" => {
                    c.minos_new_tab = StartIn::parse(v).filter(|x| *x == StartIn::Home || *x == StartIn::Here).unwrap_or(c.minos_new_tab)
                }
                "security_alerts" => c.security_alerts = AlertLevel::parse(v).unwrap_or(c.security_alerts),
                _ => {}
            }
        }
        c
    }

    /// Every setting as the file has it: its key and its value.
    fn keys(&self) -> [(&'static str, String); 48] {
        let yes_no = |on: bool| if on { "yes".to_string() } else { "no".to_string() };
        [
            ("layout", self.layout.as_str().into()),
            ("window_buttons", self.window_buttons.map_or("auto", ButtonSide::as_str).into()),
            ("taskbar_edge", self.taskbar_edge.as_str().into()),
            ("taskbar_align", self.taskbar_align.as_str().into()),
            ("taskbar_locked", yes_no(self.taskbar_locked)),
            ("taskbar_autohide", yes_no(self.taskbar_autohide)),
            ("taskbar_bin", yes_no(self.taskbar_bin)),
            ("dock_pos", self.dock_pos.edge().as_str().into()),
            ("dock_icon", self.dock_icon.to_string()),
            ("dock_gap", self.dock_gap.to_string()),
            ("dock_grow", self.dock_grow.to_string()),
            ("dock_autohide", yes_no(self.dock_autohide)),
            ("clock_24h", yes_no(self.clock_24h)),
            ("start_theme", if self.start_theme == StartTheme::Folders { "folders".into() } else { "windows".into() }),
            ("start_over_fullscreen", yes_no(self.start_over_fullscreen)),
            ("start_swipe", yes_no(self.start_swipe)),
            ("dock_opacity", self.dock_opacity.to_string()),
            ("dock_color", mode_name(self.dock_color).into()),
            ("bar_opacity", self.bar_opacity.to_string()),
            ("bar_color", mode_name(self.bar_color).into()),
            ("clipboard_history", yes_no(self.clipboard_history)),
            ("search_subfolders", yes_no(self.search_subfolders)),
            ("minos_visited", yes_no(self.minos_visited)),
            ("show_hidden", yes_no(self.show_hidden)),
            ("drive_status", yes_no(self.drive_status)),
            ("developer", yes_no(self.developer)),
            ("notify_toasts", yes_no(self.notify_toasts)),
            ("notify_pane", yes_no(self.notify_pane)),
            ("notify_dnd", yes_no(self.notify_dnd)),
            ("notify_dnd_until", self.notify_dnd_until.to_string()),
            ("focus_minutes", self.focus_minutes.to_string()),
            ("centre_month", yes_no(self.centre_month)),
            ("notify_sound", yes_no(self.notify_sound)),
            ("own_wallpaper", yes_no(self.own_wallpaper)),
            ("text_scale", self.text_scale.to_string()),
            ("reduce_motion", yes_no(self.reduce_motion)),
            ("calm", self.calm.as_str().into()),
            ("calm_with_saver", yes_no(self.calm_with_saver)),
            ("high_contrast", yes_no(self.high_contrast)),
            ("color_filter", self.color_filter.as_str().into()),
            ("assistant_speaks", yes_no(self.assistant_speaks)),
            ("voice_wave", self.voice_wave.to_string()),
            ("security_alerts", self.security_alerts.as_str().into()),
            ("minos_first_window", self.minos_first_window.as_str().into()),
            ("minos_more_windows", self.minos_more_windows.as_str().into()),
            ("minos_new_tab", self.minos_new_tab.as_str().into()),
            ("minos_transparent", yes_no(self.minos_transparent)),
            ("minos_opacity", self.minos_opacity.to_string()),
        ]
    }

    /// The side of a window its buttons are on.
    pub fn buttons(&self) -> ButtonSide {
        self.window_buttons.unwrap_or(self.layout.buttons())
    }

    /// The buttons go to `side`. The layout's own side is not kept as a choice, so another layout still brings its own.
    pub fn set_buttons(&mut self, side: ButtonSide) {
        self.window_buttons = (side != self.layout.buttons()).then_some(side);
    }

    /// A whole file with every setting in it, for a place that has none (a new account's). To change a file, `save`.
    pub fn to_text(&self) -> String {
        String::from_utf8_lossy(&conffile::set(b"", HEAD, &self.keys(), key_now)).into_owned()
    }

    pub fn path() -> Option<PathBuf> {
        Some(dirs::config().join("panel.conf"))
    }

    pub fn load() -> PanelConf {
        Self::path().map(|p| Self::parse(&conffile::text(&p))).unwrap_or_default()
    }

    /// Writes what changed since `was`, the settings as this program read them, into the file as it is now. All else in it stays:
    /// what other programs changed meanwhile, and keys and words that only a newer version knows. A word this version does not
    /// know goes only when its key is given another value than the one that was read in its place.
    pub fn save(&self, was: &PanelConf) -> Result<(), String> {
        self.save_to(&Self::path().ok_or("no config folder")?, was).map_err(|e| e.to_string())
    }

    fn save_to(&self, p: &std::path::Path, was: &PanelConf) -> std::io::Result<()> {
        let changed: Vec<_> = self.keys().into_iter().zip(was.keys()).filter(|(new, old)| new != old).map(|(new, _)| new).collect();
        if changed.is_empty() {
            return Ok(());
        }
        conffile::change(p, |old| conffile::set(old, HEAD, &changed, key_now))
    }

    /// Nothing moves that need not: Reduce motion or calm mode is on. Everything that slides, grows, fades or plays as a
    /// decoration asks this.
    pub fn still(&self) -> bool {
        self.reduce_motion || self.calm != Calm::Off
    }

    /// The power saver came into use, or is no longer: calm mode with it, where that is wanted. What a person turned on or off
    /// by hand stays until the next change.
    pub fn saver_is(&mut self, on: bool) {
        self.calm = match self.calm {
            Calm::Off if on && self.calm_with_saver => Calm::Saver,
            Calm::Saver if !on || !self.calm_with_saver => Calm::Off,
            c => c,
        };
    }

    /// Do not disturb turned on until turned off, or off (ending a Focus with it).
    pub fn set_dnd(&mut self, on: bool) {
        self.notify_dnd = on;
        self.notify_dnd_until = 0;
    }

    /// Focus: Do not disturb for `minutes` from `now` (seconds since 1970); it ends by itself then.
    pub fn start_focus(&mut self, now: u64, minutes: u32) {
        self.notify_dnd = true;
        self.notify_dnd_until = now + u64::from(minutes.max(1)) * 60;
    }

    /// The Focus that runs at `now` ends `FOCUS_STEP` minutes later, or earlier: at once when it has no more than that left. The
    /// next one lasts that much longer or shorter too.
    pub fn move_focus(&mut self, now: u64, later: bool) {
        let Some(left) = self.focus_left(now) else { return };
        let step = u64::from(FOCUS_STEP) * 60;
        if later {
            self.notify_dnd_until = now + (left + step).min(u64::from(FOCUS_MAX) * 60);
            self.focus_minutes = (self.focus_minutes + FOCUS_STEP).min(FOCUS_MAX);
        } else if left > step {
            self.notify_dnd_until -= step;
            self.focus_minutes = self.focus_minutes.saturating_sub(FOCUS_STEP).max(FOCUS_MIN);
        } else {
            self.set_dnd(false);
        }
    }

    /// The seconds a Focus has left at `now`: Do not disturb is on and its end is still ahead.
    pub fn focus_left(&self, now: u64) -> Option<u64> {
        (self.notify_dnd && self.notify_dnd_until > now).then(|| self.notify_dnd_until - now)
    }

    /// At `now`: a Do not disturb whose end has come is turned off, and an end left over after it was turned off (Settings'
    /// switch) is forgotten. True when something changed (to be saved).
    pub fn dnd_expire(&mut self, now: u64) -> bool {
        if self.notify_dnd_until == 0 || (self.notify_dnd && self.notify_dnd_until > now) {
            return false;
        }
        self.set_dnd(false);
        true
    }
}

/// Where the picture Yggdrasil draws as the wallpaper is named (one line: a path).
pub fn wallpaper_path_file() -> Option<std::path::PathBuf> {
    Some(dirs::config().join("wallpaper"))
}

/// The wallpaper picture's path: the one chosen, else the operating system's default (its branding), so a new account's
/// desktop is not black before anyone picks one (found in a VM install test, 2026-11-08).
pub fn wallpaper() -> Option<String> {
    chosen_wallpaper().or_else(|| integrations::default_wallpaper().map(|p| p.display().to_string()))
}

fn chosen_wallpaper() -> Option<String> {
    let t = conffile::text(&wallpaper_path_file()?);
    let p = t.lines().next()?.trim().to_string();
    (!p.is_empty()).then_some(p)
}

/// Remember the wallpaper picture's path (written beside and renamed, so the panel never reads half a file).
pub fn set_wallpaper(path: &str) -> Result<(), String> {
    let p = wallpaper_path_file().ok_or("no config folder")?;
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, format!("{path}\n")).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_when_empty_or_missing() {
        assert_eq!(PanelConf::parse(""), PanelConf::default());
        assert_eq!(PanelConf::default().dock_icon, 44);
    }

    #[test]
    fn round_trips() {
        let c = PanelConf {
            layout: DesktopLayout::Windows,
            window_buttons: Some(ButtonSide::Left),
            taskbar_edge: TaskbarEdge::Left,
            taskbar_align: TaskbarAlign::Start,
            taskbar_locked: false,
            taskbar_autohide: true,
            taskbar_bin: false,
            dock_pos: DockPos::Right,
            dock_icon: 60,
            dock_gap: 0,
            dock_grow: 175,
            dock_autohide: true,
            start_theme: StartTheme::Folders,
            start_over_fullscreen: false,
            start_swipe: false,
            clock_24h: false,
            dock_opacity: 0,
            dock_color: ColorMode::Neutral,
            bar_opacity: 100,
            bar_color: ColorMode::Neutral,
            clipboard_history: false,
            search_subfolders: false,
            minos_visited: false,
            show_hidden: true,
            drive_status: false,
            developer: true,
            notify_toasts: false,
            notify_pane: true,
            notify_dnd: true,
            notify_dnd_until: 1_796_000_000,
            focus_minutes: 45,
            centre_month: false,
            notify_sound: false,
            own_wallpaper: true,
            text_scale: 150,
            reduce_motion: true,
            calm: Calm::Saver,
            calm_with_saver: false,
            high_contrast: true,
            color_filter: ColorFilter::Deuteranopia,
            assistant_speaks: false,
            voice_wave: 2,
            security_alerts: AlertLevel::Critical,
            minos_first_window: StartIn::Home,
            minos_more_windows: StartIn::Home,
            minos_new_tab: StartIn::Home,
            minos_transparent: true,
            minos_opacity: 60,
        };
        assert_eq!(PanelConf::parse(&c.to_text()), c);
    }

    #[test]
    fn calm_mode_follows_the_power_saver_and_a_hand_goes_before() {
        let mut c = PanelConf::default();
        assert!(!c.still() && c.calm_with_saver);
        c.saver_is(true);
        assert_eq!((c.calm, c.still()), (Calm::Saver, true));
        c.saver_is(false);
        assert_eq!((c.calm, c.still()), (Calm::Off, false));
        // on by hand stays on after the saver
        c.calm = Calm::On;
        c.saver_is(true);
        c.saver_is(false);
        assert_eq!(c.calm, Calm::On);
        // not wanted with the saver: not turned on, and what the saver had turned on goes
        c = PanelConf { calm_with_saver: false, ..PanelConf::default() };
        c.saver_is(true);
        assert_eq!(c.calm, Calm::Off);
        c.calm = Calm::Saver;
        c.saver_is(true);
        assert_eq!(c.calm, Calm::Off);
        // what was set before is not touched
        c = PanelConf { reduce_motion: true, ..PanelConf::default() };
        c.saver_is(true);
        c.saver_is(false);
        assert!(c.reduce_motion && c.still());
    }

    /// A file with a key, a word and a remark that this version does not know, two programs that read it, and each saves something
    /// else: both changes are in it, and all that they do not know is as it was, to the byte.
    #[test]
    fn a_save_leaves_what_the_program_does_not_know_or_did_not_change() {
        let d = conffile::tests::Folder::new("panel");
        let old = b"# my bar, caf\xe9\r\nstart_theme = tiles-2\r\n\r\ndock_shape = round\r\ndock_icon = 50\r\nsarina_wave = 1\r\nlayout = macos\r\nodd line";
        let p = d.file("panel.conf", old);
        let settings = PanelConf::parse(&conffile::text(&p));
        let panel = settings;
        assert_eq!((settings.dock_icon, settings.voice_wave, settings.start_theme), (50, 1, StartTheme::Windows));

        PanelConf { dock_icon: 60, ..settings }.save_to(&p, &settings).unwrap();
        let mut dnd = panel;
        dnd.start_focus(1_796_000_000, 1);
        dnd.save_to(&p, &panel).unwrap(); // the panel has not seen the new size yet
        let new = [
            &String::from_utf8_lossy(old).replace("dock_icon = 50", "dock_icon = 60"),
            "\r\nnotify_dnd = yes\r\nnotify_dnd_until = 1796000060\r\n",
        ]
        .concat();
        assert_eq!(conffile::text(&p), new);
        assert_eq!(std::fs::read(&p).unwrap()[..old.len()].iter().filter(|b| **b == 0xe9).count(), 1, "nor is it made UTF-8");

        // changed on purpose: the new choice counts, also for a key that is there twice or by its old name
        let now = PanelConf::parse(&(new.clone() + "voice_wave = 0\nsarina_wave = 9\n"));
        std::fs::write(&p, new + "voice_wave = 0\nsarina_wave = 9\n").unwrap();
        PanelConf { start_theme: StartTheme::Folders, voice_wave: 1, ..now }.save_to(&p, &now).unwrap();
        let text = conffile::text(&p);
        assert!(!text.contains("tiles-2") && !text.contains("sarina_wave"), "{text}");
        assert_eq!(text.matches("voice_wave").count(), 1);
        assert_eq!(PanelConf::parse(&text), PanelConf { start_theme: StartTheme::Folders, voice_wave: 1, ..now });
    }

    #[test]
    fn a_first_save_writes_only_what_was_chosen() {
        let d = conffile::tests::Folder::new("first");
        let p = d.0.join("panel.conf");
        let was = PanelConf::default();
        was.save_to(&p, &was).unwrap();
        assert!(!p.exists(), "nothing changed, nothing written");
        for there in [false, true] {
            if there {
                std::fs::write(&p, "").unwrap(); // an empty file is as none
            }
            PanelConf { clock_24h: false, ..was }.save_to(&p, &was).unwrap();
            assert_eq!(conffile::text(&p), format!("{HEAD}\nclock_24h = no\n"));
        }
    }

    #[test]
    fn values_are_clamped_and_junk_is_ignored() {
        let c = PanelConf::parse(
            "dock_icon = 500\ndock_opacity = 250\nbar_opacity = 12%\ndock_color = rainbow\nnonsense\nfoo = bar\n# dock_icon = 40\n",
        );
        assert_eq!(c.dock_icon, DOCK_ICON_MAX);
        assert_eq!(c.dock_opacity, 100);
        assert_eq!(c.bar_opacity, 12);
        assert_eq!(c.dock_color, ColorMode::Theme);
        assert_eq!(PanelConf::parse("dock_icon = 4").dock_icon, DOCK_ICON_MIN);
        assert_eq!(PanelConf::parse("dock_icon = abc").dock_icon, 44);
        assert_eq!(PanelConf::parse("dock_gap = 900").dock_gap, DOCK_GAP_MAX);
        assert_eq!(PanelConf::parse("dock_gap = 0").dock_gap, 0);
        assert_eq!(PanelConf::parse("start_theme = folders").start_theme, StartTheme::Folders);
        assert_eq!(PanelConf::parse("start_theme = nonsense").start_theme, StartTheme::Windows);
        assert!(PanelConf::parse("").clock_24h && !PanelConf::parse("clock_24h = no").clock_24h);
        assert!(PanelConf::parse("").clipboard_history && !PanelConf::parse("clipboard_history = no").clipboard_history);
        assert!(PanelConf::parse("").search_subfolders && !PanelConf::parse("search_subfolders = no").search_subfolders);
        assert_eq!(PanelConf::parse("dock_pos = left").dock_pos, DockPos::Left);
        assert_eq!(PanelConf::parse("dock_pos = sideways").dock_pos, DockPos::Bottom);
        assert_eq!(PanelConf::parse("color_filter = tritanopia").color_filter, ColorFilter::Tritanopia);
        assert_eq!(PanelConf::parse("color_filter = ../x").color_filter, ColorFilter::None, "only the filters there are");
        assert!(ColorFilter::ALL.iter().all(|f| ColorFilter::parse(f.as_str()) == Some(*f)));
    }

    #[test]
    fn each_layout_names_its_trash_in_its_own_words() {
        assert_eq!((DesktopLayout::MacOs.trash_name(), DesktopLayout::MacOs.empty_trash_label()), ("Trash", "Empty Trash"));
        assert_eq!((DesktopLayout::Windows.trash_name(), DesktopLayout::Windows.empty_trash_label()), ("Recycle Bin", "Empty Recycle Bin"));
    }

    /// YGG-749: left in the macOS-style layout and right in the Windows-style one, on a computer whose file has no such key too,
    /// until a side is chosen.
    #[test]
    fn the_window_buttons_are_on_the_layouts_side_until_one_is_chosen() {
        use ButtonSide::{Left, Right};
        let side = |text: &str| PanelConf::parse(text).buttons();
        assert_eq!((side(""), side("layout = macos\n"), side("layout = windows\n")), (Left, Left, Right));
        assert_eq!((side("window_buttons = right\n"), side("layout = windows\nwindow_buttons = left\n")), (Right, Left));
        assert_eq!((side("window_buttons = auto\n"), side("layout = windows\nwindow_buttons = top\n")), (Left, Right));
        let mut c = PanelConf::default();
        c.set_buttons(Right);
        assert_eq!(c.window_buttons, Some(Right));
        assert_eq!(PanelConf::parse(&c.to_text()), c);
        c.set_buttons(Left);
        assert_eq!(c.window_buttons, None, "the layout's own side is no choice");
        c.layout = DesktopLayout::Windows;
        assert_eq!(c.buttons(), Right);
        assert_eq!(PanelConf::parse(&c.to_text()), c);
    }

    #[test]
    fn the_layout_and_the_taskbar_read_back_and_fall_back_to_the_defaults() {
        let d = PanelConf::default();
        assert_eq!((d.layout, d.taskbar_edge, d.taskbar_align), (DesktopLayout::MacOs, TaskbarEdge::Bottom, TaskbarAlign::Center));
        assert!(d.taskbar_locked && !d.taskbar_autohide, "locked until unlocked, shown until auto-hidden");
        assert!(PanelConf::parse("taskbar_autohide = yes").taskbar_autohide);
        assert!(d.taskbar_bin && !PanelConf::parse("taskbar_bin = no").taskbar_bin, "there until it is switched off");
        assert!(!d.dock_autohide && PanelConf::parse("dock_autohide = yes").dock_autohide);
        assert_eq!(DockPos::Left.edge(), TaskbarEdge::Left);
        let c = PanelConf::parse("layout = windows\ntaskbar_edge = top\ntaskbar_align = start\ntaskbar_locked = no\n");
        assert_eq!((c.layout, c.taskbar_edge, c.taskbar_align), (DesktopLayout::Windows, TaskbarEdge::Top, TaskbarAlign::Start));
        assert!(!c.taskbar_locked);
        assert_eq!(PanelConf::parse("taskbar_align = top").taskbar_align, TaskbarAlign::Start, "the edge's own word");
        let junk = PanelConf::parse("layout = amiga\ntaskbar_edge = middle\ntaskbar_align = right\n");
        assert_eq!((junk.layout, junk.taskbar_edge, junk.taskbar_align), (d.layout, d.taskbar_edge, d.taskbar_align));
        assert_eq!((TaskbarAlign::start_name(TaskbarEdge::Bottom), TaskbarAlign::start_name(TaskbarEdge::Right)), ("Left", "Top"));
        assert!(TaskbarEdge::ALL.iter().all(|e| TaskbarEdge::parse(e.as_str()) == Some(*e)));
        assert!(TaskbarEdge::Left.vertical() && TaskbarEdge::Right.vertical() && !TaskbarEdge::Top.vertical());
        for e in TaskbarEdge::ALL {
            let c = PanelConf { layout: DesktopLayout::Windows, taskbar_edge: e, ..PanelConf::default() };
            assert_eq!(PanelConf::parse(&c.to_text()), c);
        }
    }
    /// Focus is Do not disturb with an end: it counts down, ends by itself when its time has come (also read back after a
    /// restart), and Do not disturb turned on or off by hand has no end. An end left over once Do not disturb is off is forgotten.
    #[test]
    fn focus_is_do_not_disturb_that_ends_by_itself() {
        let now = 1_796_000_000;
        let mut c = PanelConf::default();
        assert_eq!(c.focus_left(now), None);
        assert!(!c.dnd_expire(now), "nothing to end");
        c.start_focus(now, 25);
        assert!(c.notify_dnd);
        assert_eq!(c.focus_left(now), Some(25 * 60));
        assert_eq!(c.focus_left(now + 60), Some(24 * 60));
        let back = PanelConf::parse(&c.to_text());
        assert_eq!((back.notify_dnd, back.notify_dnd_until), (true, now + 25 * 60), "read back after a restart");
        assert!(!c.dnd_expire(now + 24 * 60 + 59), "a second to go");
        assert!(c.notify_dnd);
        assert!(c.dnd_expire(now + 25 * 60), "its time has come");
        assert_eq!((c.notify_dnd, c.notify_dnd_until, c.focus_left(now + 25 * 60)), (false, 0, None));
        assert!(!c.dnd_expire(now + 26 * 60), "ended once");
        // a restart long after the end: off at once
        let mut late = back;
        assert!(late.dnd_expire(now + 3600) && !late.notify_dnd);
        // by hand: no end
        c.start_focus(now, 0);
        assert_eq!(c.focus_left(now), Some(60), "a minute at least");
        c.set_dnd(true);
        assert_eq!((c.notify_dnd, c.notify_dnd_until, c.focus_left(now)), (true, 0, None));
        assert!(!c.dnd_expire(now + 86_400), "on until turned off");
        // moved while it runs; the next one lasts as long as this one was made
        let end = |c: &PanelConf| (c.focus_left(now).map(|l| l / 60), c.focus_minutes);
        c.move_focus(now, true);
        assert_eq!(end(&c), (None, 30), "none runs");
        c.start_focus(now, c.focus_minutes);
        c.move_focus(now, true);
        c.move_focus(now, true);
        assert_eq!(end(&c), (Some(60), 60));
        c.move_focus(now + 50 * 60, false);
        assert_eq!((c.notify_dnd, c.notify_dnd_until, c.focus_minutes), (false, 0, 60), "ten minutes left: it is over");
        c.start_focus(now, 30);
        c.move_focus(now, false);
        assert_eq!(end(&c), (Some(15), 45));
        (0..20).for_each(|_| c.move_focus(now, true));
        assert_eq!(end(&c), (Some(u64::from(FOCUS_MAX)), FOCUS_MAX));
        assert_eq!(PanelConf::parse("focus_minutes = 0").focus_minutes, FOCUS_MIN);
        assert_eq!(PanelConf::parse("focus_minutes = soon").focus_minutes, 30);
        // Settings' switch turned it off during a Focus: the end left over is forgotten, so turning it on again has none
        c.start_focus(now, 30);
        c.notify_dnd = false;
        assert_eq!(c.focus_left(now), None);
        assert!(c.dnd_expire(now) && c.notify_dnd_until == 0);
        assert_eq!(PanelConf::parse("notify_dnd_until = soon").notify_dnd_until, 0);
    }
}
