//! What the bar and the dock show and where things are: pure layout and drawing, no Wayland.

use std::borrow::Cow;

use resvg::tiny_skia::Pixmap;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1;

use crate::apps::{self, App};
use crate::barplan::{self, Fold, Item, Show, Which};
use crate::dock::{self, Held, Layout, Part};
use crate::drawn::{Counted, Key};
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::pills;
use crate::startmenu::StartState;
use crate::tones;
use yggdrasil_conf::{ColorMode, PanelConf, TaskbarEdge};

// Window state flags (as the panel keeps them; set from wlr-foreign-toplevel's states).
pub const ST_ACTIVE: u32 = 0x1;
pub const ST_MINIMIZED: u32 = 0x2;
/// Full screen (from wlr-foreign-toplevel's "fullscreen" state).
pub const ST_FULLSCREEN: u32 = 0x8;
pub const ST_SKIPTASKBAR: u32 = 0x1000;

/// The colours a bar or the dock is drawn with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub bg: Rgba,
    pub border: Rgba,
    pub text: Rgba,
    pub dim: Rgba,
    pub hover: Rgba,
    /// Between two parts of the dock.
    pub line: Rgba,
}

/// Dark or light, tinted with the accent ("theme") or plain ("neutral"), at an opacity
/// from 0 (nothing but the content) to 100. The default is Minos's near-black over the wallpaper. With high contrast (Settings >
/// Accessibility): opaque black whatever the style and opacity (text over a wallpaper has no contrast to count on), white
/// text, the dim text and lines light enough to meet the levels of `yggdrasil_conf::contrast`.
pub fn look(mode: ColorMode, opacity: u32, dark: bool) -> Look {
    if paint::high_contrast() {
        return Look {
            bg: tones::BLACK,
            border: paint::HC_LINE,
            text: paint::HC_TEXT,
            dim: paint::HC_DIM,
            hover: paint::HC_HOVER,
            line: paint::HC_LINE,
        };
    }
    let t = tones::of(dark);
    let ground = match mode {
        ColorMode::Theme => t.shelf_tinted,
        ColorMode::Neutral => t.shelf_plain,
    };
    let alpha = (opacity.min(100) as f32 * 2.55).round() as u8;
    let (text, dim, alpha, on_dark) = read_over(crate::under::get(), ground, alpha, dark);
    // The edge line fades with the shelf, and is gone when the shelf is.
    let edge = alpha.min(40) / 2 + if alpha > 0 { 6 } else { 0 };
    Look {
        bg: tones::at(ground, alpha),
        border: tones::veil(on_dark, edge, edge),
        text,
        dim,
        hover: tones::veil(on_dark, 34, 30),
        line: tones::at(dim, 110),
    }
}

/// The text and the dim text of a shelf in the colour `ground` over a picture as dark and as bright as `under`, how much of the picture
/// the shelf hides (`alpha`, 0 to 255), and whether the text is the one for a dark ground. Both are to have 4.5:1 on the darkest and on
/// the brightest. First the style's own text gets as much lighter (darker in the light style) as that takes; then it is the other
/// style's; and only when neither gets there, over a picture with both in it, the shelf lets less through. One that is off (0) stays
/// off: its text takes the better of the two.
fn read_over(under: crate::under::Under, ground: Rgba, alpha: u8, dark: bool) -> (Rgba, Rgba, u8, bool) {
    use yggdrasil_conf::contrast::{luminance, mixed_to, ratio, STATUS};
    let light = |c: Rgba| luminance([c.0, c.1, c.2]);
    let mut a = alpha;
    loop {
        let backs = under.behind(tones::at(ground, a));
        let way = |on_dark: bool| {
            let (t, to) = (tones::of(on_dark), if on_dark { tones::WHITE } else { tones::BLACK });
            let read = |c: Rgba| mixed_to([c.0, c.1, c.2], [to.0, to.1, to.2], &backs, STATUS).map(|[r, g, b]| (r, g, b, 255));
            let (text, dim) = (read(t.shelf_text)?, read(t.shelf_dim)?);
            // (the dim one, moved further, can come out as the stronger of the two)
            let past = (light(dim) > light(text)) == on_dark;
            Some((text, if past { text } else { dim }, a, on_dark))
        };
        if let Some(found) = way(dark).or_else(|| way(!dark)) {
            return found;
        }
        if a == 0 || a == 255 {
            let least = |c: Rgba| backs.iter().map(|b| ratio([c.0, c.1, c.2], *b)).fold(f32::MAX, f32::min);
            let on_dark = least(tones::WHITE) > least(tones::BLACK);
            let best = if on_dark { tones::WHITE } else { tones::BLACK };
            return (best, best, a, on_dark);
        }
        a = a.saturating_add(4);
    }
}

pub use yggdrasil_conf::BAR_H;
/// How wide the closed notch is.
pub const NOTCH_W: f32 = 150.0;

/// The bar's height for `c`: `BAR_H`, grown with the text size (Settings > Accessibility; the bar is drawn `paint::zoom` times
/// bigger, pills, text and icons alike).
pub fn bar_h(c: &PanelConf) -> u32 {
    (BAR_H as f32 * paint::zoom(c)).round() as u32
}

pub struct Win {
    pub uuid: String,
    pub title: String,
    pub app_id: String,
    pub flags: u32,
    pub ready: bool,
    pub proxy: WinHandle,
    /// The screens it is on (wlr-foreign-toplevel only).
    pub outputs: Vec<WlOutput>,
    /// The Steam game its program belongs to, for an app id no desktop entry matches (a native game names its window after
    /// itself): looked up once per app id (`steam_for`), see `wm::steam_game_of`.
    pub steam: Option<String>,
    pub steam_for: String,
}

/// A window as the compositor lets the panel handle it, through the standard wlr-foreign-toplevel-management protocol.
/// Everything the panel does to a window goes through these methods.
pub enum WinHandle {
    Wlr(ZwlrForeignToplevelHandleV1),
}

impl WinHandle {
    /// Bring the window forward (and out of the minimized state).
    pub fn activate(&self, seat: Option<&WlSeat>) {
        match self {
            WinHandle::Wlr(h) => {
                h.unset_minimized();
                if let Some(seat) = seat {
                    h.activate(seat);
                }
            }
        }
    }

    pub fn minimize(&self) {
        match self {
            WinHandle::Wlr(h) => h.set_minimized(),
        }
    }

    /// Ask the window to close (the app may still ask to save first).
    pub fn close(&self) {
        match self {
            WinHandle::Wlr(h) => h.close(),
        }
    }
}

impl Drop for WinHandle {
    /// The handle goes in the compositor too when the window leaves the list (dropping the proxy alone sends nothing).
    fn drop(&mut self) {
        match self {
            WinHandle::Wlr(h) => h.destroy(),
        }
    }
}

/// Whether a window with these states is full screen for all to see: a minimized one keeps the state, for when it comes back.
fn full_screen(flags: u32) -> bool {
    flags & (ST_FULLSCREEN | ST_MINIMIZED) == ST_FULLSCREEN
}

impl Win {
    /// Bring the window forward, from minimized too.
    pub fn activate(&self, seat: Option<&WlSeat>) {
        self.proxy.activate(seat);
    }

    pub fn minimize(&self) {
        self.proxy.minimize();
    }

    pub fn active(&self) -> bool {
        self.flags & ST_ACTIVE != 0
    }
    pub fn minimized(&self) -> bool {
        self.flags & ST_MINIMIZED != 0
    }
    pub fn full_screen(&self) -> bool {
        full_screen(self.flags)
    }
    /// A full-screen window that has the focus: a game, a video.
    pub fn fills_the_screen(&self) -> bool {
        self.active() && self.full_screen()
    }
    pub fn listed(&self) -> bool {
        self.ready && self.flags & ST_SKIPTASKBAR == 0 && !self.app_id.is_empty()
    }

    /// The id its desktop entry and icon are found by: the app id, or `steam_app_<n>` for a Steam game whose window is named
    /// after the game itself.
    pub fn match_id(&self) -> String {
        match &self.steam {
            Some(n) => format!("steam_app_{n}"),
            None => self.app_id.clone(),
        }
    }

    /// The guest of Limbo's it belongs to, and the guest's colour.
    pub fn guest(&self) -> Option<(&str, [u8; 3])> {
        yggdrasil_conf::guest::of(&self.app_id)
    }

    /// Whether to ask which Steam game the window's program is: once per app id, when no desktop entry matches it. Without that
    /// question it is ready to be shown.
    pub fn may_be_a_game(&mut self, apps_list: &[App]) -> bool {
        if self.app_id.is_empty() || self.steam_for == self.app_id {
            return false;
        }
        self.steam_for = self.app_id.clone();
        self.steam = None;
        let ask = self.guest().is_none() && apps::for_app_id(apps_list, &self.app_id).is_none() && apps::steam_game(&self.app_id).is_none();
        self.ready |= !ask;
        ask
    }
}

/// Whether a window is one of ours. Those that only ask or tell something are in no app list ("Authentication required", the keyring's),
/// nor is the installer where the operating system brings no entry for it: they go by their title, never by the program's name.
fn is_ours(app_id: &str) -> bool {
    app_id.starts_with("yggdrasil-") || app_id.starts_with("minos-")
}

/// What a window that belongs to no app here is called: its guest's name, the title of one of ours, else its app id.
pub fn name_of(w: &Win) -> String {
    w.guest().map_or_else(|| without_app(&w.app_id, &w.title), |(name, _)| name).to_string()
}

fn without_app<'a>(app_id: &'a str, title: &'a str) -> &'a str {
    if is_ours(app_id) && !title.is_empty() {
        title
    } else {
        app_id
    }
}

/// A window's desktop entry: by its app id, else by the Steam game its program is.
pub fn app_of<'a>(apps_list: &'a [App], w: &Win) -> Option<&'a App> {
    apps::for_app_id(apps_list, &w.app_id).or_else(|| w.steam.as_ref().and_then(|_| apps::for_app_id(apps_list, &w.match_id())))
}

pub struct Model {
    pub apps: Counted<Vec<App>>,
    pub pinned: Vec<String>,
    pub wins: Vec<Win>,
    pub dock: dock::Memory,
    /// The time (24 hours) and the date ("Sat Dec 19").
    pub clock: String,
    /// The time for the calendar: seconds too in 24-hour mode ("16:41:23").
    pub clock_secs: String,
    pub date: String,
    /// Today as (year, month, day), for the calendar.
    pub today: (i32, u32, u32),
    /// The signed-in user's name, for the start menu.
    pub user: String,
    /// This machine can hibernate (the Folders theme lists it then).
    pub hibernate: bool,
    pub conf: PanelConf,
    /// The system style is dark (Settings > Appearance); light flips the panels' text colours.
    pub dark: bool,
    /// Desktops, network, VPN and Bluetooth, read in the background.
    pub status: crate::status::Status,
    /// Proton VPN's app is installed and its place on the bar is not hidden in Settings.
    pub proton_vpn: bool,
    /// The trash has files in it (its dock icon shows full).
    pub trash_full: bool,
    /// The lit half of the blink behind an asking window's icon (the panel turns it over while such a window is open).
    pub ask_lit: bool,
    /// Fylgja (the notch) is open: its tab in the bar reaches down to meet the card.
    pub notch_open: bool,
    /// What Fylgja shows, read while it is open.
    pub fylgja: crate::fylgja::FyData,
    /// How wide Fylgja's card is while open; the bar's black tab widens to meet it.
    pub notch_w: f32,
    /// The section Fylgja's full notch is on; its titles are drawn in the bar's black band.
    pub notch_tab: Option<usize>,
    /// The section title the keyboard focus is on, ringed in the accent (only once a key was used in the notch), or the button in
    /// Stats (`fylgja::TASKS`), which the card rings.
    pub notch_focus: Option<usize>,
    /// The notifications kept until opened or cleared, and how the list is opened out.
    pub notifs: Counted<crate::notify::Store>,
    /// Apps' notification-area icons (the tray), as the StatusNotifierWatcher lists them.
    pub tray: Counted<Vec<crate::tray::TrayItem>>,
    /// What the bar add-ons last printed (an add-on with no text has no pill).
    pub addons: Vec<crate::addons::View>,
    /// Seconds since 1970, for add-on countdowns (updated each second).
    pub now_secs: i64,
    /// The Windows-style layout: where the open menu or card hangs beside the taskbar (None: the macOS-style places).
    pub hang: Option<crate::taskbar::Hang>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Logo,
    Clock,
    /// A desktop (workspace) pill, by index.
    Workspace(usize),
    /// The "+" that adds a desktop.
    NewWorkspace,
    /// The one desktop that is shown, where the bar has no room for all of them: the list of them.
    Desktops,
    Notch,
    /// One of Fylgja's section titles in the bar, by index.
    NotchSection(usize),
    Network,
    /// The log-out / restart / shut-down countdown: do it now, or not at all.
    ConfirmNow,
    ConfirmCancel,
    Bluetooth,
    /// Proton VPN's state: to its app.
    Vpn,
    /// A dock icon: the app id of its group.
    Dock(String),
    /// One window of a dock app (an index into Model::wins), from its dot.
    DockWin(String, usize),
    /// A notification pop-up: open it (go to the app), or put the pop-up away.
    ToastOpen(u32),
    /// A question's pop-up beside its buttons, where a click does nothing.
    ToastCard(u32),
    ToastClose(u32),
    /// One of a pop-up's buttons: the notification's id and which button.
    ToastButton(u32, usize),
    /// A pop-up's reply field (a notification that takes a typed reply): typing goes there.
    ToastReply(u32),
    /// The Send button beside it: the reply goes to the app.
    ToastSend(u32),
    /// The unread badge in the bar: open the list.
    Notifications,
    /// A tray icon, by its registration key: left click activates it, right click opens its menu.
    Tray(String),
    /// The arrow beside the tray icons: the list of what the bar has no room for (`barplan::Fold` knows it), or away with it.
    Fold,
    /// A bar add-on's pill: its card, by index into Model::addons.
    Addon(usize),
    /// One of the notch's wallpapers (a screen reader's click on it in the Wallpaper section): make it the wallpaper.
    Wallpaper(std::path::PathBuf),
    /// An entry of the open menu (a screen reader's click on it): the menu's key and the entry's id.
    MenuEntry(String, i32),
    /// The taskbar's status button (network, sound, battery): quick settings.
    QuickSettings,
    /// The battery on it, an add-on by its index: a click opens quick settings too, a right click the battery's card.
    QuickBattery(usize),
    /// Something in the notification centre (the Windows-style layout's date and time button opens it; centre.rs).
    Centre(crate::centre::CAct),
    /// Something in quick settings (quick.rs), for a screen reader: a tile, an arrow, a slider, a row of a page behind.
    Quick(crate::fylgja::FAct),
    /// Something in the open start menu, for a screen reader.
    Start(StartAct),
    /// One of quick settings' dots: the page of tiles, and whether it is the one shown.
    QuickPage(usize, bool),
    /// A screen reader moved one of quick settings' sliders up or down by this many percent, or set it to a level.
    SlideBy(crate::fylgja::Slider, i32),
    SlideTo(crate::fylgja::Slider, u32),
    /// The calendar, for a screen reader: this many months on, or back to the present one (0).
    Month(i32),
    /// Something on an add-on's open card, for a screen reader.
    Card(CardHit),
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub rect: (f32, f32, f32, f32),
    pub action: Action,
}

impl Hit {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let (rx, ry, rw, rh) = self.rect;
        x >= rx && x < rx + rw && y >= ry && y < ry + rh
    }
}

/// Windows that wait for an answer only the person at the computer can give: the password box (authentication, Bluetooth
/// pairing and network passwords are the same program). The dock blinks behind their icon so they are not lost among the others.
const ASKING: &[&str] = &["yggdrasil-polkit"];

/// Whether a window with this app id asks.
pub fn asks(app_id: &str) -> bool {
    ASKING.contains(&app_id)
}

/// The colour an asking window blinks in: the highlight (what is picked on a map: the time zone picker's chosen zone), which is
/// the colour scheme's, or in the usual one the operating system's (`os`) or Yggdrasil's orange, a little deeper on the light style.
pub fn ask_colour(dark: bool, os: Option<[u8; 3]>) -> paint::Rgba {
    match os {
        Some([r, g, b]) if tones::usual() => (r, g, b, 255),
        _ => tones::of(dark).highlight,
    }
}

/// The blink behind an asking window's icon: `rect` (the icon's own highlight area) filled, rounded.
pub fn paint_ask(pix: &mut Pixmap, rect: (f32, f32, f32, f32), s: f32, colour: paint::Rgba) {
    paint::fill_rounded(pix, rect.0, rect.1, rect.2, rect.3, 12.0 * s, colour);
}

#[derive(Clone, Debug, PartialEq)]
pub struct DockItem {
    pub app_id: String,
    pub name: String,
    pub icon: String,
    /// The colour of the guest of Limbo's whose windows these are: it has a picture of its own in place of an icon (`paint_guest`).
    pub guest: Option<[u8; 3]>,
    /// Indices into Model::wins.
    pub wins: Vec<usize>,
    pub part: Part,
    pub active: bool,
}

/// The id of a window's app in the dock.
fn dock_id(m: &Model, w: &Win) -> String {
    app_of(&m.apps, w).map(|a| a.id.clone()).unwrap_or_else(|| w.match_id())
}

/// The apps with a window go into the order of opening, or out of it.
pub fn note_opened(m: &mut Model) {
    let now: Vec<_> = m.wins.iter().filter(|w| w.listed()).map(|w| (w.uuid.clone(), dock_id(m, w))).collect();
    m.dock.open(&now);
}

/// The pinned list with the app that is being dragged where it would go. One that is not installed cannot be pinned: the dock would
/// not show it there.
pub fn dragged(m: &Model) -> Cow<'_, [String]> {
    let app = |id: &String| m.apps.iter().any(|a| a.id == *id);
    match &m.dock.held {
        Some(Held { id, slot: Some(slot) }) if app(id) => {
            let shown: Vec<String> = m.pinned.iter().filter(|id| app(id)).cloned().collect();
            dock::with_at(&m.pinned, &shown, id, *slot).into()
        }
        _ => (&m.pinned[..]).into(),
    }
}

/// The pinned apps in their order, then the other open apps in the order in which they were opened, one icon per app, then the Trash.
pub fn dock_items(m: &Model) -> Vec<DockItem> {
    let mut items: Vec<DockItem> = vec![];
    for id in dragged(m).iter() {
        let app = m.apps.iter().find(|a| &a.id == id);
        let Some(app) = app else { continue };
        items.push(DockItem {
            app_id: app.id.clone(),
            name: app.name.clone(),
            icon: app.icon.clone(),
            guest: None,
            wins: vec![],
            part: Part::Pinned,
            active: false,
        });
    }
    let pinned = items.len();
    for (i, w) in m.wins.iter().enumerate().filter(|(_, w)| w.listed()) {
        let app = app_of(&m.apps, w);
        let id = dock_id(m, w);
        let pos = items.iter().position(|it| it.app_id == id).unwrap_or_else(|| {
            items.push(DockItem {
                app_id: id.clone(),
                name: app.map(|a| a.name.clone()).unwrap_or_else(|| name_of(w)),
                icon: app.map(|a| a.icon.clone()).unwrap_or_else(|| apps::fallback_icon(&w.match_id())),
                guest: w.guest().map(|(_, colour)| colour),
                wins: vec![],
                part: Part::Open,
                active: false,
            });
            items.len() - 1
        });
        items[pos].wins.push(i);
        if w.active() {
            items[pos].active = true;
        }
    }
    items[pinned..].sort_by_key(|it| m.dock.since(&it.app_id));
    // The trash sits at the dock's right end, like on a Mac; on the taskbar it is the Recycle Bin, beside the far end's things.
    items.push(DockItem {
        app_id: TRASH_ID.into(),
        name: m.conf.layout.trash_name().into(),
        icon: if m.trash_full { "user-trash-full" } else { "user-trash" }.into(),
        guest: None,
        wins: vec![],
        part: Part::Trash,
        active: false,
    });
    items
}

/// Where the items are in a dock with this much `room` along its edge.
pub fn dock_layout(m: &Model, items: &[DockItem], room: u32) -> Layout {
    let parts: Vec<Part> = items.iter().map(|it| it.part).collect();
    let lifted = m.dock.held.as_ref().is_some_and(|h| !m.pinned.contains(&h.id));
    Layout::new(&parts, lifted, m.conf.dock_icon, dock_grow(&m.conf), m.conf.dock_pos, room)
}

/// How much larger the dock's icon under the pointer gets: 0.5 is one and a half times, 0 with Reduce motion or calm mode.
pub fn dock_grow(c: &PanelConf) -> f32 {
    if c.still() {
        0.0
    } else {
        c.dock_grow.saturating_sub(100) as f32 / 100.0
    }
}

/// The battery's bar add-on (yggdrasil-battery.conf, installed with Settings): its pill goes beside the clock.
pub const BATTERY_ADDON: &str = "yggdrasil-battery";

/// The battery pill's level (0 to 100) and whether it is charging; None when there is nothing to draw: the add-on said "off"
/// (no battery) or has not written its file yet (a desktop between an update and the next login showed an empty "0%" battery).
pub fn battery_pill(a: &crate::addons::View) -> Option<(f32, bool)> {
    if a.off {
        return None;
    }
    let pct = a.lines.first().and_then(|l| l.percent)?.clamp(0.0, 100.0);
    Some((pct, a.icon.contains("charging")))
}

/// Dock id of the trash, which is not an app.
pub const TRASH_ID: &str = "yggdrasil:trash";

/// The freedesktop trash folder that holds the files.
pub fn trash_dir() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")))?;
    Some(base.join("Trash/files"))
}

pub fn trash_has_files() -> bool {
    trash_dir().and_then(|d| std::fs::read_dir(d).ok()).map(|mut r| r.next().is_some()).unwrap_or(false)
}

/// Whether the dock should show over a full-screen window: the pointer (global logical pixels) pushed against the dock's
/// edge of the screen `out` (x, y, width, height) brings it; while it shows, it stays as long as the pointer is within
/// `reach` of that edge.
pub fn dock_peeks(edge: TaskbarEdge, out: (f32, f32, f32, f32), reach: f32, (px, py): (f32, f32), showing: bool) -> bool {
    let (x, y, w, h) = out;
    if px < x || px >= x + w || py < y || py >= y + h {
        return false;
    }
    let from_edge = match edge {
        TaskbarEdge::Bottom => y + h - 1.0 - py,
        TaskbarEdge::Left => px - x,
        TaskbarEdge::Right => x + w - 1.0 - px,
        TaskbarEdge::Top => py - y,
    };
    if showing {
        from_edge <= reach
    } else {
        from_edge <= 2.0
    }
}

pub fn app_name_for_bar(m: &Model) -> String {
    match m.wins.iter().find(|w| w.listed() && w.active()) {
        Some(w) => app_of(&m.apps, w).map(|a| a.name.clone()).unwrap_or_else(|| name_of(w)),
        None => "Desktop".to_string(),
    }
}

/// Paints the notch's tab (or the open notch with Fylgja's section titles) and returns its click areas; `first` is the index
/// its first click area will have (for the hover highlight).
#[allow(clippy::too_many_arguments)]
fn paint_notch(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    fonts: &Fonts,
    hover: Option<usize>,
    first: usize,
    h: f32,
    py: f32,
    ph: f32,
) -> Vec<Hit> {
    let w = pix.width() as f32;
    let mut hits: Vec<Hit> = vec![];
    let base = first;
    let nw = if m.notch_open { m.notch_w } else { NOTCH_W } * s;
    let nx = (w - nw) / 2.0;
    let cy_tab = h / 2.0;
    // drawn from above the edge so the top corners are square and the bottom ones round
    let th = if m.notch_open { h } else { py + ph };
    paint::fill_rounded(pix, nx, -12.0 * s, nw, 12.0 * s + th, if m.notch_open { 0.0 } else { 10.0 * s }, tones::BLACK);
    // Fylgja's section titles, always shown while the full notch is open; the current one is lit
    if let Some(sel) = m.notch_tab {
        let names = crate::fylgja::SECTIONS;
        let widths: Vec<f32> = names.iter().map(|n| paint::text_width(&fonts.bold, 11.5 * s, n)).collect();
        let total: f32 = widths.iter().sum();
        let side = 22.0 * s;
        let gap = ((nw - 2.0 * side - total) / (names.len() as f32 - 1.0)).max(6.0 * s);
        let mut x = nx + side;
        for (i, n) in names.iter().enumerate() {
            let rect = (x - gap / 2.0, 0.0, widths[i] + gap, h);
            if i == sel {
                paint::fill_rounded(pix, x - 9.0 * s, cy_tab - 10.0 * s, widths[i] + 18.0 * s, 20.0 * s, 10.0 * s, tones::white(30));
            } else if hover == Some(base + hits.len()) {
                paint::fill_rounded(pix, x - 9.0 * s, cy_tab - 10.0 * s, widths[i] + 18.0 * s, 20.0 * s, 10.0 * s, tones::white(14));
            }
            // the keyboard's focus: a ring in the accent round the title's pill, as the start menu rings its focused button
            if m.notch_focus == Some(i) {
                let (x0, y0, w0, h0) = (x - 9.0 * s, cy_tab - 10.0 * s, widths[i] + 18.0 * s, 20.0 * s);
                let line = 1.5 * s;
                paint::stroke_rounded(
                    pix,
                    x0 + line / 2.0,
                    y0 + line / 2.0,
                    w0 - line,
                    h0 - line,
                    10.0 * s - line / 2.0,
                    line,
                    paint::night_accent(255),
                );
            }
            let col = if i == sel { tones::WHITE } else { paint::hc_or(tones::night().dim, paint::HC_DIM) };
            paint::draw_text(pix, &fonts.bold, 11.5 * s, x, cy_tab, col, n);
            hits.push(Hit { rect, action: Action::NotchSection(i) });
            x += widths[i] + gap;
        }
    }
    hits.push(Hit { rect: (nx, 0.0, nw, h), action: Action::Notch });
    hits
}

/// What `paint_bar` draws from.
pub fn bar_key(k: &mut Key, m: &Model, slim: bool, hover: Option<usize>, fold: &Fold) {
    k.add((slim, hover, fold, app_name_for_bar(m)));
    if !slim {
        k.add((m.status.desktops.len(), m.status.current, m.notch_open, m.notch_w, m.notch_tab, m.notch_focus));
    }
    pills::key(k, m);
}

/// The top bar: no strip of its own, just pills over the wallpaper (their backdrop is the bar's
/// opacity setting; 0 leaves floating text), a black tab in the middle where the notch will open. What there is no room for on
/// either side of the notch gives way as `fold` says, which keeps what this bar showed last.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap and scale, then what to draw, with what, and how it was
pub fn paint_bar(
    pix: &mut Pixmap,
    s: f32,
    slim: bool,
    m: &Model,
    fonts: &Fonts,
    icons: &mut Icons,
    hover: Option<usize>,
    fold: &mut Fold,
) -> Vec<Hit> {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    pix.fill(paint::color((0, 0, 0, 0)));
    let lk = look(m.conf.bar_color, m.conf.bar_opacity, m.dark);
    let cy = h / 2.0;
    let ph = yggdrasil_conf::BAR_PILL_H as f32 * s;
    let py = (h - ph) / 2.0;
    let r = 7.0 * s;
    let mut hits: Vec<Hit> = vec![];
    let pill = |pix: &mut Pixmap, x: f32, wd: f32| {
        if lk.bg.3 > 0 {
            paint::fill_rounded(pix, x, py, wd, ph, r, lk.bg);
        }
    };
    let lit = |hits: &Vec<Hit>| hover == Some(hits.len());

    // The notch's closed tab, hanging from the top edge in the middle of the main screen. Its click areas come first (so a
    // click on it never reaches an icon under it); it is painted again over everything at the end, so the open notch (Fylgja)
    // covers the bar's icons instead of sitting behind them.
    let notch_first_hit = hits.len();
    if !slim {
        hits.extend(paint_notch(pix, s, m, fonts, hover, notch_first_hit, h, py, ph));
    }

    if slim {
        // The tiling screen's bar: the focused app on the left, the clock in the middle and the signs on the right.
        let name = app_name_for_bar(m);
        let nw = paint::text_width(&fonts.bold, 12.0 * s, &name) + 20.0 * s;
        pill(pix, 8.0 * s, nw);
        paint::draw_text(pix, &fonts.bold, 12.0 * s, 18.0 * s, cy, lk.text, &name);
        let stamp = format!("{}  {}", m.date, m.clock);
        let cw = paint::text_width(&fonts.regular, 12.0 * s, &stamp) + 20.0 * s;
        let cx = (w - cw) / 2.0;
        pill(pix, cx, cw);
        if lit(&hits) {
            paint::fill_rounded(pix, cx, py, cw, ph, r, lk.hover);
        }
        paint::draw_text(pix, &fonts.regular, 12.0 * s, cx + 10.0 * s, cy, lk.text, &stamp);
        hits.push(Hit { rect: (cx, 0.0, cw, h), action: Action::Clock });
        let mut bar = pills::Bar { pix, s, m, lk, fonts, icons, hover, hits: &mut hits };
        fold.end = bar.draw_signs(cx / s - 2.0 * pills::END, &fold.end);
        return hits;
    }

    // ---- left: the start button, the desktops, the focused app's name
    let n = m.status.desktops.len().max(1);
    let slot = 22.0 * s;
    let can_add = n < crate::status::MAX_DESKTOPS;
    let name = app_name_for_bar(m);
    let left = [
        Item::new(Which::Start, 30.0),
        Item { small: Some(30.0), ..Item::new(Which::Desktops, 4.0 * 2.0 + 22.0 * (n + usize::from(can_add)) as f32) },
        Item::new(Which::Name, paint::text_width(&fonts.bold, 12.5, &name) + 20.0),
    ];
    let room = pills::half(w / s);
    fold.start = barplan::plan(&left, room, room, pills::GAP, &fold.start);
    for part in fold.start.shown() {
        let (x, wd) = ((pills::END + part.at) * s, part.len * s);
        pill(pix, x, wd);
        match part.which {
            Which::Start => {
                if lit(&hits) {
                    paint::fill_rounded(pix, x, py, wd, ph, r, lk.hover);
                }
                let isz = (15.0 * s) as u32;
                if let Some(ic) = icons.start_mark(isz, lk.text) {
                    paint::draw_pixmap(pix, ic, (x + (wd - isz as f32) / 2.0) as i32, (cy - isz as f32 / 2.0).round() as i32);
                }
                hits.push(Hit { rect: (x, 0.0, wd, h), action: Action::Logo });
            }
            Which::Desktops => {
                let shown = m.status.current.min(n - 1);
                let small = part.show == Show::Small;
                let mut sx = x + 4.0 * s;
                for i in if small { shown..shown + 1 } else { 0..n } {
                    if i == shown {
                        paint::fill_rounded(pix, sx + 1.0 * s, py + 2.0 * s, slot - 2.0 * s, ph - 4.0 * s, 5.0 * s, paint::accent(255));
                    } else if lit(&hits) {
                        paint::fill_rounded(pix, sx + 1.0 * s, py + 2.0 * s, slot - 2.0 * s, ph - 4.0 * s, 5.0 * s, lk.hover);
                    }
                    let label = (i + 1).to_string();
                    let tw = paint::text_width(&fonts.bold, 12.0 * s, &label);
                    let ink = if i == shown { paint::on_accent() } else { lk.dim };
                    paint::draw_text(pix, &fonts.bold, 12.0 * s, sx + (slot - tw) / 2.0, cy, ink, &label);
                    if small {
                        hits.push(Hit { rect: (x, 0.0, wd, h), action: Action::Desktops });
                    } else {
                        hits.push(Hit { rect: (sx, 0.0, slot, h), action: Action::Workspace(i) });
                    }
                    sx += slot;
                }
                if can_add && !small {
                    if lit(&hits) {
                        paint::fill_rounded(pix, sx + 1.0 * s, py + 2.0 * s, slot - 2.0 * s, ph - 4.0 * s, 5.0 * s, lk.hover);
                    }
                    let tw = paint::text_width(&fonts.bold, 14.0 * s, "+");
                    paint::draw_text(pix, &fonts.bold, 14.0 * s, sx + (slot - tw) / 2.0, cy, lk.dim, "+");
                    hits.push(Hit { rect: (sx, 0.0, slot, h), action: Action::NewWorkspace });
                }
            }
            _ => {
                paint::draw_text(pix, &fonts.bold, 12.5 * s, x + 10.0 * s, cy, lk.text, &name);
            }
        }
    }

    // ---- right: the clock, the battery, the unread count, the tray, the add-ons, Bluetooth and the network
    fold.end = pills::Bar { pix, s, m, lk, fonts, icons, hover, hits: &mut hits }.draw_end(&fold.end);
    // the notch over everything (its click areas are already in, at the front)
    paint_notch(pix, s, m, fonts, hover, notch_first_hit, h, py, ph);
    hits
}

/// A battery as a Mac draws it: an outline that fills to `pct` (green with a bolt while charging, amber and red when low),
/// 23 x 11.5 units with its nub, its left side at `bx` and its middle at `cy` (units; `s` pixels to one), its outline in `ink`; `dark`:
/// the style of what it stands on.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap and scale, where, and what it shows
pub fn draw_battery(
    pix: &mut Pixmap,
    s: f32,
    bx: f32,
    cy: f32,
    pct: f32,
    charging: bool,
    level: crate::addons::Level,
    (ink, dark): (Rgba, bool),
) {
    let (bw, bh, nub) = (23.0 * s, 11.5 * s, 2.0 * s);
    let (bx, cy) = (bx * s, cy * s);
    let by = cy - bh / 2.0;
    let (outline, cr) = ((ink.0, ink.1, ink.2, 150), 3.0 * s);
    paint::stroke_rounded(pix, bx, by, bw, bh, cr, 1.1 * s, outline);
    paint::fill_rounded(pix, bx + bw + 0.6 * s, cy - 2.5 * s, nub, 5.0 * s, 1.0 * s, outline);
    let fill = match level {
        _ if charging => tones::signals(dark).charging,
        level => level.colour(ink, dark),
    };
    let inset = 2.0 * s;
    let fw = (bw - inset * 2.0) * pct.clamp(0.0, 100.0) / 100.0;
    if fw > 0.5 {
        paint::fill_rounded(pix, bx + inset, by + inset, fw.max(1.5 * s), bh - inset * 2.0, 1.5 * s, fill);
    }
    if charging {
        // a bolt across the middle, dark or light over the green
        let (mx, my, u) = (bx + bw / 2.0, cy, s);
        let bolt = [
            (mx + 1.2 * u, my - 4.6 * u),
            (mx - 2.6 * u, my + 0.6 * u),
            (mx - 0.2 * u, my + 0.6 * u),
            (mx - 1.2 * u, my + 4.6 * u),
            (mx + 2.6 * u, my - 0.6 * u),
            (mx + 0.2 * u, my - 0.6 * u),
        ];
        let light = !dark && !paint::high_contrast();
        paint::fill_polygon(pix, &bolt, if light { tones::status().bolt_light } else { tones::status().bolt });
    }
}

/// What a click on an add-on's card does.
#[derive(Clone, Debug, PartialEq)]
pub enum CardHit {
    /// Run the add-on's `act` with this id (then close the card when `close`).
    Press { id: String, close: bool },
    /// Typing goes to this field.
    Field(String),
    /// The old-style Settings button (`settings =`).
    Settings,
    /// Show this tab of the card.
    Tab(usize),
    /// Open or close the rows of the line with this title.
    Fold(String),
}

pub type Rect = (f32, f32, f32, f32);

fn wrap(text: &str, chars: usize) -> Vec<String> {
    let mut out = vec![];
    let mut line = String::new();
    for word in text.split_whitespace() {
        if line.chars().count() + word.chars().count() + 1 > chars && !line.is_empty() {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

/// The height of one row of an opened line, and of `n` of them with the room after them.
const ROW_H: f32 = 20.0;
fn rows_h(n: usize) -> f32 {
    if n == 0 {
        0.0
    } else {
        n as f32 * ROW_H + 8.0
    }
}

/// Each block's height in the card (logical pixels), and whether a rule is drawn above it.
fn block_height(b: &crate::addons::Block, first: bool) -> f32 {
    use crate::addons::Block;
    match b {
        Block::Big { .. } => 108.0,
        Block::Section(_) => {
            if first {
                24.0
            } else {
                40.0
            }
        }
        Block::Buttons { items, columns } => {
            let rows = items.len().div_ceil(*columns);
            rows as f32 * 34.0 + (rows.saturating_sub(1)) as f32 * 8.0 + 10.0
        }
        Block::Stepper { .. } | Block::Field { .. } => 44.0,
        Block::List(rows) => rows.iter().map(|r| if r.note.is_empty() { 36.0 } else { 46.0 }).sum::<f32>() + 6.0,
        Block::Text { text, .. } => wrap(text, 46).len() as f32 * 16.0 + 8.0,
    }
}

/// A countdown in fixed-width cells, so the digits do not shift as they change. Returns its width.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
fn draw_clock(pix: &mut Pixmap, font: &paint::Face, size: f32, cx: f32, cy: f32, c: Rgba, text: &str, s: f32) {
    let cell = "0123456789".chars().map(|d| paint::text_width(font, size * s, &d.to_string())).fold(0.0, f32::max);
    let colon = paint::text_width(font, size * s, ":");
    let total: f32 = text
        .chars()
        .map(|ch| {
            if ch.is_ascii_digit() {
                cell
            } else if ch == ':' {
                colon
            } else {
                paint::text_width(font, size * s, &ch.to_string())
            }
        })
        .sum();
    let mut x = cx * s - total / 2.0;
    for ch in text.chars() {
        let w = if ch.is_ascii_digit() {
            cell
        } else if ch == ':' {
            colon
        } else {
            paint::text_width(font, size * s, &ch.to_string())
        };
        let gw = paint::text_width(font, size * s, &ch.to_string());
        paint::draw_text(pix, font, size * s, x + (w - gw) / 2.0, cy * s, c, &ch.to_string());
        x += w;
    }
}

/// What `paint_addon` draws from.
pub fn addon_key(k: &mut Key, m: &Model, idx: usize, field: Option<&str>) {
    let a = m.addons.get(idx);
    // only a big clock and the bar under it follow the seconds
    let big = a.is_some_and(|a| a.face().1.iter().any(|b| matches!(b, crate::addons::Block::Big { .. })));
    k.add((a, field, &m.hang, big.then_some(m.now_secs)));
}

/// A bar add-on's card, at the top right under the bar: its title (left out when the card opens with a big clock), its tabs when
/// it has some, each line (title, value, a meter when it has a percent, a note), the card's controls, then its help sentence. Returns the card's rectangle in
/// logical pixels and what each control does.
#[allow(clippy::too_many_arguments)]
pub fn paint_addon(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    idx: usize,
    fonts: &Fonts,
    icons: &mut Icons,
    pointer: Option<(f32, f32)>,
    field: Option<&str>,
) -> (Rect, Vec<(Rect, CardHit)>) {
    use crate::addons::Block;
    let w = pix.width() as f32 / s;
    pix.fill(paint::color((0, 0, 0, 0)));
    let mut hits: Vec<(Rect, CardHit)> = vec![];
    let Some(a) = m.addons.get(idx) else { return ((0.0, 0.0, 0.0, 0.0), hits) };
    let cw = 340.0;
    let pad = 16.0;
    // with tabs: the chosen tab's lines and controls, then the add-on's own
    let (lines, card) = a.face();
    let titled = !matches!(card.first(), Some(Block::Big { .. })) || !lines.is_empty() || !a.tabs.is_empty();
    let tabs_h = if a.tabs.is_empty() { 0.0 } else { 38.0 };
    let line_h =
        |l: &crate::addons::Line| 22.0 + if l.percent.is_some() { 12.0 } else { 0.0 } + if l.note.is_empty() { 0.0 } else { 16.0 } + 8.0;
    let mut help = wrap(&a.help, 46);
    let button_h = if a.settings.is_some() { 42.0 } else { 0.0 };
    let blocks_h: f32 = card.iter().enumerate().map(|(i, b)| block_height(b, i == 0 && lines.is_empty())).sum();
    let mut ch = pad
        + if titled { 26.0 } else { 0.0 }
        + tabs_h
        + lines.iter().map(|l| line_h(l)).sum::<f32>()
        + blocks_h
        + help.len() as f32 * 16.0
        + button_h
        + pad;
    // an opened line's rows; on a screen too low for all, the help sentence goes, then the last rows
    let opened = lines.iter().map(|l| a.rows(l).len()).sum::<usize>();
    let mut shown = opened;
    if opened > 0 {
        let room = pix.height() as f32 / s - 16.0;
        if ch + rows_h(opened) > room {
            ch -= help.len() as f32 * 16.0;
            help.clear();
        }
        while shown > 1 && ch + rows_h(shown) > room {
            shown -= 1;
        }
        ch += rows_h(shown);
    }
    // under its pill at the top right, or (the Windows-style layout) beside the taskbar at its button
    let (cx, cy) = match &m.hang {
        Some(hang) => hang.place((w, pix.height() as f32 / s), (cw, ch)),
        None => (w - cw - 8.0, 8.0),
    };
    let dark = m.dark;
    let hc = paint::high_contrast();
    let t = tones::of(dark);
    let (bg, text, dim) = if hc { (tones::BLACK, paint::HC_TEXT, paint::HC_DIM) } else { (tones::at(t.card, 245), t.text, t.dim_note) };
    let (soft, edge, hover_fill) = if hc {
        (paint::HC_TILE, paint::HC_LINE, paint::HC_HOVER)
    } else {
        (tones::veil(dark, 12, 10), tones::veil(dark, 34, 30), tones::veil(dark, 34, 22))
    };
    let over = |r: Rect| pointer.is_some_and(|p| paint::over(p, r));
    paint::fill_rounded(pix, cx * s, cy * s, cw * s, ch * s, 14.0 * s, bg);
    let (x0, iw) = (cx + pad, cw - 2.0 * pad);
    let mut y = cy + pad;
    if titled {
        paint::draw_text(pix, &fonts.bold, 13.5 * s, x0 * s, (y + 8.0) * s, text, a.card_title());
        y += 26.0;
    }
    // the tabs: one row of equal parts, the chosen one filled in the accent colour
    if !a.tabs.is_empty() {
        let (n, chosen) = (a.tabs.len() as f32, a.tab.min(a.tabs.len() - 1));
        let row = (x0, y, iw, 28.0);
        paint::fill_rounded(pix, row.0 * s, row.1 * s, row.2 * s, row.3 * s, 9.0 * s, soft);
        let part = (iw - 6.0) / n;
        for (i, t) in a.tabs.iter().enumerate() {
            let r = (x0 + 3.0 + i as f32 * part, y + 3.0, part, 22.0);
            let on = i == chosen;
            if on {
                paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 7.0 * s, paint::accent(255));
            } else if over(r) {
                paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 7.0 * s, hover_fill);
            }
            let font = if on { &fonts.bold } else { &fonts.regular };
            let tw = paint::text_width(font, 12.0 * s, &t.label) / s;
            let fg = if on { paint::on_accent() } else { text };
            paint::draw_text(pix, font, 12.0 * s, (r.0 + (r.2 - tw) / 2.0) * s, (r.1 + r.3 / 2.0) * s, fg, &t.label);
            hits.push((r, CardHit::Tab(i)));
        }
        y += tabs_h;
    }
    for l in &lines {
        let col = if l.alert { tones::signals(dark).alert } else { text };
        let mut end = cx + cw - pad;
        if !l.more.is_empty() {
            // a click anywhere on it opens its rows; the chevron says so
            let r = (x0 - 6.0, y - 7.0, iw + 12.0, line_h(l) - 6.0);
            if over(r) {
                paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, soft);
            }
            hits.push((r, CardHit::Fold(l.title.clone())));
            let up = if a.rows(l).is_empty() { 1.0 } else { -1.0 };
            let (px, py) = (end - 5.0, y + 6.0);
            let pts = [(px - 4.0, py - 2.0 * up), (px, py + 2.0 * up), (px + 4.0, py - 2.0 * up)];
            paint::stroke_lines(pix, &pts.map(|(x, y)| (x * s, y * s)), 1.5 * s, dim);
            end -= 17.0;
        }
        paint::draw_text(pix, &fonts.regular, 12.5 * s, x0 * s, (y + 6.0) * s, text, &l.title);
        let vw = paint::text_width(&fonts.bold, 12.5 * s, &l.value);
        paint::draw_text(pix, &fonts.bold, 12.5 * s, end * s - vw, (y + 6.0) * s, col, &l.value);
        y += 14.0;
        if let Some(p) = l.percent {
            paint::fill_rounded(pix, x0 * s, (y + 6.0) * s, iw * s, 6.0 * s, 3.0 * s, tones::veil(dark, 30, 25));
            let fill = if l.alert { tones::signals(dark).alert } else { paint::accent(255) };
            if p > 0.0 {
                paint::fill_rounded(pix, x0 * s, (y + 6.0) * s, (iw * p / 100.0).max(6.0) * s, 6.0 * s, 3.0 * s, fill);
            }
            y += 12.0;
        }
        if !l.note.is_empty() {
            y += 4.0;
            paint::draw_text(pix, &fonts.regular, 11.0 * s, x0 * s, (y + 6.0) * s, dim, &l.note);
            y += 12.0;
        }
        y += 16.0;
        let rows = a.rows(l);
        let rows = &rows[..rows.len().min(shown)];
        // the meters stand between the widest title and the widest value
        let widest = |font: &paint::Face, of: &dyn Fn(&crate::addons::Small) -> &str| {
            rows.iter().map(|r| paint::text_width(font, 11.5 * s, of(r)) / s).fold(0.0, f32::max)
        };
        let from = x0 + widest(&fonts.regular, &|r| &r.title) + 12.0;
        let to = x0 + iw - widest(&fonts.bold, &|r| &r.value) - 12.0;
        for (i, r) in rows.iter().enumerate() {
            let middle = (y + ROW_H * (i as f32 + 0.5) - 4.0) * s;
            paint::draw_text(pix, &fonts.regular, 11.5 * s, x0 * s, middle, dim, &r.title);
            if let Some(p) = r.percent.filter(|_| to > from) {
                paint::fill_rounded(pix, from * s, middle - 2.0 * s, (to - from) * s, 4.0 * s, 2.0 * s, tones::veil(dark, 30, 25));
                if p > 0.0 {
                    let w = ((to - from) * p / 100.0).max(4.0);
                    paint::fill_rounded(pix, from * s, middle - 2.0 * s, w * s, 4.0 * s, 2.0 * s, paint::accent(255));
                }
            }
            let vw = paint::text_width(&fonts.bold, 11.5 * s, &r.value);
            paint::draw_text(pix, &fonts.bold, 11.5 * s, (x0 + iw) * s - vw, middle, text, &r.value);
        }
        y += rows_h(rows.len());
    }
    // a button: rounded, a faint edge, lighter under the pointer; accent ones filled
    let button = |pix: &mut Pixmap, icons: &mut Icons, r: Rect, label: &str, icon: &str, accent: bool| {
        let hov = over(r);
        let fill = if accent {
            if hc {
                paint::accent(255)
            } else {
                paint::button(hov)
            }
        } else if hov {
            hover_fill
        } else {
            soft
        };
        paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, fill);
        if !accent {
            paint::stroke_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, 1.0 * s, edge);
        }
        let fg = if accent { paint::on_accent() } else { text };
        let isz = (14.0 * s) as u32;
        let iw_ = if icon.is_empty() { 0.0 } else { 14.0 + 6.0 };
        let tw = paint::text_width(&fonts.regular, 12.5 * s, label) / s;
        let start = r.0 + (r.2 - tw - iw_) / 2.0;
        if !icon.is_empty() {
            if let Some(ic) = icons.get_tinted(icon, isz, fg) {
                paint::draw_pixmap(pix, ic, (start * s) as i32, ((r.1 + r.3 / 2.0) * s - isz as f32 / 2.0).round() as i32);
            }
        }
        paint::draw_text(pix, &fonts.regular, 12.5 * s, (start + iw_) * s, (r.1 + r.3 / 2.0) * s, fg, label);
    };
    for (bi, b) in card.iter().copied().enumerate() {
        let first = bi == 0 && lines.is_empty();
        match b {
            Block::Big { text: t, caption, progress } => {
                let r = (x0, y, iw, 98.0);
                paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 10.0 * s, soft);
                draw_clock(pix, &fonts.bold, 40.0, cx + cw / 2.0, y + 38.0, text, &a.fill(t, m.now_secs), s);
                let cap_w = paint::text_width(&fonts.regular, 11.5 * s, caption);
                paint::draw_text(pix, &fonts.regular, 11.5 * s, (cx + cw / 2.0) * s - cap_w / 2.0, (y + 70.0) * s, dim, caption);
                if let Some((from, to)) = progress {
                    let frac = match to {
                        Some(to) if to > from => ((m.now_secs as f64 - from) / (to - from)).clamp(0.0, 1.0) as f32,
                        Some(_) => 1.0,
                        None => (*from as f32 / 100.0).clamp(0.0, 1.0),
                    };
                    let (bx, bw) = (x0 + 14.0, iw - 28.0);
                    paint::fill_rounded(pix, bx * s, (y + 84.0) * s, bw * s, 4.0 * s, 2.0 * s, tones::veil(dark, 30, 25));
                    if frac > 0.0 {
                        paint::fill_rounded(pix, bx * s, (y + 84.0) * s, (bw * frac).max(4.0) * s, 4.0 * s, 2.0 * s, paint::accent(255));
                    }
                }
            }
            Block::Section(label) => {
                let mut ly = y + 8.0;
                if !first {
                    paint::fill_rounded(pix, x0 * s, (y + 8.0) * s, iw * s, 1.0 * s, 0.0, edge);
                    ly = y + 24.0;
                }
                paint::draw_text(pix, &fonts.bold, 10.5 * s, x0 * s, ly * s, dim, &label.to_uppercase());
            }
            Block::Buttons { items, columns } => {
                let gap = 8.0;
                let bw = (iw - gap * (*columns as f32 - 1.0)) / *columns as f32;
                for (i, it) in items.iter().enumerate() {
                    let (col, row) = (i % columns, i / columns);
                    let r = (x0 + col as f32 * (bw + gap), y + row as f32 * (34.0 + gap), bw, 34.0);
                    button(pix, icons, r, &it.label, &it.icon, it.accent);
                    if !it.id.is_empty() {
                        hits.push((r, CardHit::Press { id: it.id.clone(), close: it.close }));
                    }
                }
            }
            Block::Stepper { label, value, minus, plus } => {
                paint::draw_text(pix, &fonts.regular, 12.5 * s, x0 * s, (y + 17.0) * s, text, label);
                let bsz = 28.0;
                let rp = (cx + cw - pad - bsz, y + 3.0, bsz, bsz);
                let vw = paint::text_width(&fonts.bold, 12.5 * s, value) / s;
                let vbox = vw.max(36.0) + 8.0;
                let rm = (rp.0 - vbox - bsz, y + 3.0, bsz, bsz);
                button(pix, icons, rm, "−", "", false);
                button(pix, icons, rp, "+", "", false);
                paint::draw_text(pix, &fonts.bold, 12.5 * s, (rm.0 + bsz + (vbox - vw) / 2.0) * s, (y + 17.0) * s, text, value);
                if !minus.is_empty() {
                    hits.push((rm, CardHit::Press { id: minus.clone(), close: false }));
                }
                if !plus.is_empty() {
                    hits.push((rp, CardHit::Press { id: plus.clone(), close: false }));
                }
            }
            Block::Field { id, hint, value, .. } => {
                let r = (x0, y, iw, 34.0);
                let typed = field.unwrap_or(value);
                paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, soft);
                paint::stroke_rounded(
                    pix,
                    r.0 * s,
                    r.1 * s,
                    r.2 * s,
                    r.3 * s,
                    8.0 * s,
                    1.0 * s,
                    if field.is_some() { paint::accent(255) } else { edge },
                );
                let tx = (x0 + 10.0) * s;
                let end = if typed.is_empty() {
                    paint::draw_text(pix, &fonts.regular, 12.5 * s, tx, (y + 17.0) * s, dim, hint);
                    tx
                } else {
                    paint::draw_text(pix, &fonts.regular, 12.5 * s, tx, (y + 17.0) * s, text, typed)
                };
                if field.is_some() {
                    paint::fill_rounded(pix, end + 1.0 * s, (y + 9.0) * s, 1.5 * s, 16.0 * s, 0.0, text);
                }
                if !id.is_empty() {
                    hits.push((r, CardHit::Field(id.clone())));
                }
            }
            Block::List(rows) => {
                let mut ry = y;
                for row in rows {
                    let h = if row.note.is_empty() { 32.0 } else { 42.0 };
                    let r = (x0 - 6.0, ry, iw + 12.0, h);
                    if over(r) && !row.id.is_empty() {
                        paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, soft);
                    }
                    let mut tx = x0;
                    if row.on {
                        paint::fill_circle(pix, (x0 + 5.0) * s, (ry + 16.0) * s, 4.0 * s, paint::accent(255));
                        tx += 16.0;
                    }
                    paint::draw_text(pix, &fonts.regular, 12.5 * s, tx * s, (ry + 16.0) * s, text, &row.title);
                    if !row.note.is_empty() {
                        paint::draw_text(pix, &fonts.regular, 11.0 * s, tx * s, (ry + 31.0) * s, dim, &row.note);
                    }
                    if !row.value.is_empty() {
                        let vw = paint::text_width(&fonts.bold, 14.0 * s, &row.value);
                        paint::draw_text(pix, &fonts.bold, 14.0 * s, (x0 + iw) * s - vw, (ry + h / 2.0) * s, text, &row.value);
                    }
                    if !row.id.is_empty() {
                        hits.push((r, CardHit::Press { id: row.id.clone(), close: row.close }));
                    }
                    ry += h + 4.0;
                }
            }
            Block::Text { text: t, dim: d } => {
                for (i, l) in wrap(t, 46).iter().enumerate() {
                    paint::draw_text(
                        pix,
                        &fonts.regular,
                        12.0 * s,
                        x0 * s,
                        (y + 8.0 + i as f32 * 16.0) * s,
                        if *d { dim } else { text },
                        l,
                    );
                }
            }
        }
        y += block_height(b, first);
    }
    for l in &help {
        paint::draw_text(pix, &fonts.regular, 11.0 * s, x0 * s, (y + 6.0) * s, dim, l);
        y += 16.0;
    }
    if a.settings.is_some() {
        let r = (x0, cy + ch - pad - 32.0, iw, 32.0);
        button(pix, icons, r, "Settings", "", false);
        hits.push((r, CardHit::Settings));
    }
    ((cx, cy, cw, ch), hits)
}

/// The date popover: today's date and the time, then a month you can scroll through. `offset` is
/// how many months from this one. Returns the card's rectangle (x, y, w, h) in logical pixels.
/// The Notification Center pane: as wide as the calendar card plus its margins, from the top of the free area to the bottom.
pub fn pane_rect(w: f32, h: f32) -> (f32, f32, f32, f32) {
    (w - 388.0, 0.0, 388.0, h)
}

/// The calendar card's width and its height, with a month or without.
const CAL_W: f32 = 372.0;
fn cal_card_h(month: bool) -> f32 {
    if month {
        82.0 + MONTH_H + 12.0
    } else {
        46.0
    }
}

/// Where the pane's list goes on a surface of `w` by `h`: under the calendar card, down to the pane's foot.
pub fn pane_list(w: f32, h: f32, month: bool) -> (f32, f32, f32, f32) {
    let top = 3.0 + cal_card_h(month) + 10.0;
    (w - CAL_W - 8.0, top, CAL_W, h - top - 10.0)
}

/// Whether the pane on a surface of `w` by `h` has the month. It makes way where no notification would have room under it, unless it
/// was `asked` for (a click on the date); for a question that waits it does in any case.
pub fn pane_month(m: &Model, w: f32, h: f32, asked: bool) -> bool {
    let n = &m.notifs;
    n.is_empty() || asked && !n.waits() || pane_list(w, h, true).3 >= n.needs()
}

/// What `paint_calendar` draws from (the list in the pane has its own, `notify::list_key`).
pub fn calendar_key(k: &mut Key, m: &Model, (offset, asked): (i32, bool)) {
    k.add((offset, asked, m.today, &m.clock_secs, &m.hang));
}

/// With `pane` the calendar sits at the top of a pane that runs the full height of the right edge (the
/// Notification Center draws its list below the calendar, `pane_list`); the pane's own rectangle is `pane_rect`. `offset` None:
/// the date alone, without a month. The date has a caret where a click on it brings the month over the list, and folds it away again.
pub fn paint_calendar(pix: &mut Pixmap, s: f32, m: &Model, offset: Option<i32>, fonts: &Fonts, pane: bool) -> (f32, f32, f32, f32) {
    use crate::calendar;
    pix.fill(paint::color((0, 0, 0, 0)));
    let w = pix.width() as f32 / s;
    let dark = m.dark;
    let (bg, border, text, dim, faint): (Rgba, Rgba, Rgba, Rgba, Rgba) = if paint::high_contrast() {
        (tones::BLACK, paint::HC_LINE, paint::HC_TEXT, paint::HC_DIM, paint::HC_DIM)
    } else {
        let t = tones::of(dark);
        (tones::at(t.pane, if dark { 240 } else { 244 }), tones::veil(dark, 36, 30), t.text, t.dim_month, t.faint)
    };
    let (cw, pad) = (CAL_W, 16.0);
    let ch = cal_card_h(offset.is_some());
    // Under the date pill with the same 6 px the bar's pills have between them, and ending where the pill ends.
    // the surface starts at the bar's 28 px line; the pills end 3 px above it. The Windows-style layout: beside the taskbar, at
    // its clock
    let (cx, cy) = match &m.hang {
        Some(hang) if !pane => hang.place((w, pix.height() as f32 / s), (cw, ch)),
        _ => (w - cw - 8.0, 3.0),
    };
    if pane {
        let r = pane_rect(w, pix.height() as f32 / s);
        // taller and wider than the screen's edge on the top and right, so only the inner corners show round
        paint::fill_rounded(pix, r.0 * s, -20.0 * s, (r.2 + 20.0) * s, (r.3 + 40.0) * s, 14.0 * s, bg);
        paint::stroke_rounded(pix, (r.0 + 0.5) * s, -19.5 * s, (r.2 + 20.0) * s, (r.3 + 39.0) * s, 14.0 * s, s, border);
    } else {
        paint::fill_rounded(pix, cx * s, cy * s, cw * s, ch * s, 14.0 * s, bg);
        paint::stroke_rounded(pix, (cx + 0.5) * s, (cy + 0.5) * s, (cw - 1.0) * s, (ch - 1.0) * s, 14.0 * s, s, border);
    }

    let (ty, tm, td) = m.today;
    // header: today's date on the left, the time on the right
    let title = calendar::full_date(ty, tm, td, !m.conf.clock_24h);
    paint::draw_text(pix, &fonts.bold, 14.0 * s, (cx + pad) * s, (cy + 28.0) * s, text, &title);
    let tw = paint::text_width(&fonts.bold, 14.0 * s, &m.clock_secs);
    paint::draw_text(pix, &fonts.bold, 14.0 * s, (cx + cw - pad) * s - tw, (cy + 28.0) * s, text, &m.clock_secs);
    if pane && !m.notifs.waits() && !pane_month(m, w, pix.height() as f32 / s, false) {
        let end = cx + pad + paint::text_width(&fonts.bold, 14.0 * s, &title) / s;
        crate::centre::caret(pix, s, (end + 14.0, cy + 28.0), offset.is_some(), dim);
    }

    // the month being shown
    if let Some(offset) = offset {
        let (y, mo) = calendar::shift_month(ty, tm, offset);
        let label = format!("{} {}", calendar::MONTHS[(mo - 1) as usize], y);
        paint::draw_text(pix, &fonts.regular, 12.5 * s, (cx + pad) * s, (cy + 54.0) * s, if offset == 0 { dim } else { text }, &label);
        paint_month(pix, s, fonts, (cx + pad, cy + 82.0, cw - 2.0 * pad), (y, mo), m.today, (text, faint), dark);
    }
    (cx, cy, cw, ch)
}

/// Height of a month as `paint_month` draws it: the weekday letters and six weeks.
pub const MONTH_H: f32 = 22.0 + 6.0 * 34.0;

/// A month's weekday letters (their middle at `y`) and its six weeks under them, `w` wide from `x` (units; `s` pixels to one),
/// today ringed: the calendar's, and the notification centre's (centre.rs). `ink`: the text and the dim text of the days of the
/// months before and after.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale and fonts, then where, which month, today and the colours
pub fn paint_month(
    pix: &mut Pixmap,
    s: f32,
    fonts: &Fonts,
    (x, y, w): (f32, f32, f32),
    (year, month): (i32, u32),
    today: (i32, u32, u32),
    (text, faint): (Rgba, Rgba),
    dark: bool,
) {
    use crate::calendar;
    let (col, row) = (w / 7.0, 34.0);
    // weekday letters
    for (i, d) in calendar::DAYS.iter().enumerate() {
        let l = &d[..1];
        let lw = paint::text_width(&fonts.regular, 12.0 * s, l);
        paint::draw_text(pix, &fonts.regular, 12.0 * s, (x + col * (i as f32 + 0.5)) * s - lw / 2.0, y * s, faint, l);
    }
    // the days
    for (r, line) in calendar::grid(year, month).iter().enumerate() {
        for (c, (day, in_month)) in line.iter().enumerate() {
            let mid_x = x + col * (c as f32 + 0.5);
            let mid_y = y + 22.0 + row * (r as f32 + 0.5);
            let is_today = *in_month && (year, month, *day) == today;
            if is_today {
                paint::fill_circle(pix, mid_x * s, mid_y * s, 15.0 * s, if dark { tones::white(70) } else { paint::accent(255) });
            }
            let label = day.to_string();
            let lw = paint::text_width(&fonts.bold, 15.0 * s, &label);
            let color = if is_today && !dark {
                paint::on_accent()
            } else if *in_month {
                text
            } else {
                faint
            };
            paint::draw_text(pix, &fonts.bold, 15.0 * s, mid_x * s - lw / 2.0, mid_y * s, color, &label);
        }
    }
}

// ---------------------------------------------------------------- the start menu

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAct {
    Lock,
    Sleep,
    Hibernate,
    Logout,
    Restart,
    Shutdown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StartAct {
    /// Open the app with this desktop id.
    Launch(String),
    Power(PowerAct),
    /// Open (or show) a folder of apps, by index (the Folders theme).
    Folder(usize),
    /// Open or close the power choices (the Folders theme).
    TogglePower,
    /// The power choices' own box: what is behind it is neither pointed at nor clicked.
    Cover,
}

#[derive(Clone, Debug)]
pub struct StartHit {
    /// (x, y, w, h) in logical pixels.
    pub rect: (f32, f32, f32, f32),
    pub act: StartAct,
}

/// The power choices' box: above their button `btn`, right edges together, `n` choices, as wide as `min_w` or the button.
pub fn power_box(btn: Rect, n: usize, min_w: f32, card: Rect) -> Rect {
    let (pw, ph) = (min_w.max(btn.2).min(card.2 - 8.0), (n as f32 * 34.0 + 12.0).min(card.3 - 8.0));
    let y = btn.1 - 8.0 - ph;
    if y >= card.1 + 4.0 {
        return (btn.0 + btn.2 - pw, y, pw, ph);
    }
    ((btn.0 - 8.0 - pw).max(card.0 + 4.0), card.1 + card.3 - 4.0 - ph, pw, ph)
}

/// The rows of the power choices in their box.
fn power_rows((x, y, w, h): Rect, n: usize) -> impl Iterator<Item = Rect> {
    let row = (h - 12.0) / n as f32;
    (0..n).map(move |i| (x + 6.0, y + 6.0 + i as f32 * row, w - 12.0, row))
}

/// How a start menu lies on its surface.
struct Lie {
    /// How much smaller than usual everything is drawn, 1.0 as a rule: a menu never gets smaller than its smallest layout, so on a
    /// small screen with large text it is drawn as large as fits.
    fit: f32,
    /// Where cards can lie, in units of that size.
    room: Rect,
    card: Rect,
}

/// `most`: the card's size where there is room for it; `least`: the smallest one it can be laid out in.
fn lie(surface: (f32, f32), hang: Option<&crate::taskbar::Hang>, most: (f32, f32), least: (f32, f32)) -> Lie {
    let of = |fit: f32| {
        let area = (surface.0 / fit, surface.1 / fit);
        // under the bar's start button, or (the Windows-style layout) beside the taskbar at its start button or in its middle
        let hang = hang.map(|h| crate::taskbar::Hang { along: h.along / fit, inset: h.inset / fit, ..*h });
        let room = hang.map_or((8.0, 3.0, area.0 - 16.0, area.1 - 12.0), |h| h.room(area));
        let size = (most.0.min(room.2), most.1.min(room.3));
        let at = hang.map_or((room.0, room.1), |h| h.place(area, size));
        Lie { fit, room, card: (at.0, at.1, size.0, size.1) }
    };
    // (the margins stay as they are in units, so what is left for the card shrinks a little less than the surface)
    let mut lie = of(1.0);
    for _ in 0..4 {
        let small = (lie.room.2 / least.0).min(lie.room.3 / least.1);
        if small >= 1.0 {
            break;
        }
        lie = of((lie.fit * small).max(0.1));
    }
    lie
}

/// A thin bar beside a list that shows `shown` of `all` rows, from row `at` on; none when it shows all of them.
fn scroll_bar(pix: &mut Pixmap, s: f32, (x, top, track): (f32, f32, f32), (at, shown, all): (i32, i32, i32), ink: Rgba) {
    if all > shown {
        let long = (track * shown as f32 / all as f32).max(24.0).min(track);
        let y = top + (track - long) * at as f32 / (all - shown) as f32;
        paint::fill_rounded(pix, x * s, y * s, 3.0 * s, long * s, 1.5 * s, ink);
    }
}

fn within(p: (f32, f32), r: (f32, f32, f32, f32)) -> bool {
    paint::over(p, r)
}

/// Whether `r` is drawn as pointed at: the pointer is on it, and not on the power choices' box over it (`cover`).
pub fn hovered(pointer: (f32, f32), r: (f32, f32, f32, f32), cover: Option<(f32, f32, f32, f32)>) -> bool {
    within(pointer, r) && !cover.is_some_and(|c| within(pointer, c))
}

/// What the pointer is on in the start menu: the last drawn is on top (the power choices over the list).
pub fn start_hit_at(hits: &[StartHit], x: f32, y: f32) -> Option<&StartAct> {
    hits.iter().rev().find(|h| within((x, y), h.rect)).map(|h| &h.act)
}

/// Which folder is open after the pointer moved (the Folders theme: a folder opens to the side while the pointer is on it,
/// and closes when it is on an app of the list, not `on_side`, in the open folder's own card). While the power choices are up
/// no folder opens.
pub fn folder_after_hover(over: Option<&StartAct>, power_open: bool, open: Option<usize>, on_side: bool) -> Option<usize> {
    match over {
        _ if power_open => open,
        Some(StartAct::Folder(i)) => Some(*i),
        Some(StartAct::Launch(_)) if !on_side => None,
        _ => open,
    }
}

pub struct StartPaint {
    pub card: (f32, f32, f32, f32),
    pub hits: Vec<StartHit>,
    /// How far the "All apps" list can scroll (in rows).
    pub max_scroll: i32,
    /// The scroll actually used, after keeping the keyboard selection in view.
    pub scroll: i32,
    pub sub_scroll: i32,
    pub pin_scroll: i32,
    pub parts: StartParts,
}

/// The parts of a start menu that the wheel scrolls by themselves, everything else being its list.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StartParts {
    /// The pins (Simple), and how many rows they can scroll.
    pub pins: Option<(Rect, i32)>,
    /// The card of the open folder (Folders).
    pub side: Option<Rect>,
    /// How many pins are in a row (Simple); 0 where they have no place of their own and are the first rows of the list.
    pub pin_cols: usize,
    /// How high a row of the pins and one of the lists is, for a finger that scrolls them.
    pub pin_row: f32,
    pub list_row: f32,
}

/// `scroll`, changed as little as brings row `at` among the `shown` ones.
fn in_view(at: i32, scroll: i32, shown: i32) -> i32 {
    scroll.max(at + 1 - shown).min(at)
}

impl StartPaint {
    /// In the units of the surface, when it was laid out in units `fit` times as large.
    fn on_surface(mut self, fit: f32) -> StartPaint {
        let to = |r: Rect| (r.0 * fit, r.1 * fit, r.2 * fit, r.3 * fit);
        self.card = to(self.card);
        self.hits.iter_mut().for_each(|h| h.rect = to(h.rect));
        let p = self.parts;
        self.parts = StartParts {
            pins: p.pins.map(|(r, n)| (to(r), n)),
            side: p.side.map(to),
            pin_row: p.pin_row * fit,
            list_row: p.list_row * fit,
            ..p
        };
        self
    }
}

/// What matches a search: names that start with it first, then names that contain it, then apps one of whose other words
/// (GenericName, Keywords: "store" finds Agora) starts with it.
pub fn search_apps<'a>(apps: &'a [App], q: &str) -> Vec<&'a App> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let mut starts: Vec<&App> = vec![];
    let mut has: Vec<&App> = vec![];
    let mut word: Vec<&App> = vec![];
    for a in apps::listed(apps) {
        let n = a.name.to_lowercase();
        if n.starts_with(&q) {
            starts.push(a);
        } else if n.contains(&q) {
            has.push(a);
        } else if a.keywords.iter().any(|k| k.starts_with(&q) || k.split(' ').any(|w| w.starts_with(&q))) {
            word.push(a);
        }
    }
    starts.extend(has);
    starts.extend(word);
    starts
}

/// The dock's pinned apps, for the start menu's grid.
pub fn pinned_apps(m: &Model) -> Vec<&App> {
    m.pinned.iter().filter_map(|id| m.apps.iter().find(|a| &a.id == id && !a.no_display)).collect()
}

/// `text` cut with an ellipsis to fit `max` logical pixels, and no space before the ellipsis.
pub fn fit_text(font: &paint::Face, size: f32, text: &str, max: f32) -> String {
    let cut = crate::fylgja::fit(font, size, text, max);
    if cut == text {
        return cut;
    }
    format!("{}…", cut.trim_end_matches('…').trim_end())
}

/// An app's name, with where it comes from when another has the same: that part stays when the name has to be cut.
fn fit_name(font: &paint::Face, size: f32, app: &App, max: f32) -> String {
    if app.from.is_empty() {
        return fit_text(font, size, &app.name, max);
    }
    let from = format!(" ({})", app.from);
    let room = max - paint::text_width(font, size, &from);
    // (two letters and the dots at least)
    if room < size * 2.0 {
        return fit_text(font, size, &format!("{}{from}", app.name), max);
    }
    fit_text(font, size, &app.name, room) + &from
}

struct StartPal {
    bg: Rgba,
    border: Rgba,
    field: Rgba,
    text: Rgba,
    dim: Rgba,
    hover: Rgba,
    select: Rgba,
}

/// The same palette as Minos and Settings: near-black with the accent. With high contrast: black, white text, outlined.
fn start_pal(dark: bool) -> StartPal {
    if paint::high_contrast() {
        return StartPal {
            bg: tones::BLACK,
            border: paint::HC_LINE,
            field: paint::HC_TILE,
            text: paint::HC_TEXT,
            dim: paint::HC_DIM,
            hover: paint::HC_HOVER,
            select: paint::hc_select(),
        };
    }
    let t = tones::of(dark);
    StartPal {
        bg: tones::at(t.start, 250),
        border: t.start_line,
        field: t.start_field,
        text: t.start_text,
        dim: t.start_dim,
        hover: tones::veil(dark, 20, 16),
        select: paint::seen_or(paint::select(t.start, t.start_text, if dark { 0.42 } else { 0.25 }), t.start, t.start_line),
    }
}

#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
fn app_icon(pix: &mut Pixmap, s: f32, icons: &mut Icons, fonts: &Fonts, app: &App, x: f32, y: f32, size: f32) {
    match icons.get_app(&app.icon, (size * s) as u32) {
        Some(p) => paint::draw_app(pix, p, (x * s) as i32, (y * s) as i32),
        None => {
            let (tile, ink) = paint::letter_tile();
            paint::fill_rounded(pix, x * s, y * s, size * s, size * s, size * 0.24 * s, tile);
            let letter: String = app.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            let ls = size * 0.5 * s;
            let lw = paint::text_width(&fonts.bold, ls, &letter);
            paint::draw_text(pix, &fonts.bold, ls, x * s + (size * s - lw) / 2.0, (y + size / 2.0) * s, ink, &letter);
        }
    }
}

/// The icons the start menu shows, with their sizes: they are drawn before it is opened, or a letter would stand in their places
/// for a moment the first time.
pub fn start_icons(m: &Model) -> impl Iterator<Item = (&str, f32)> {
    let folders = m.conf.start_theme == yggdrasil_conf::StartTheme::Folders;
    let pinned = pinned_apps(m).into_iter().filter(move |_| !folders).map(|a| (a.icon.as_str(), 34.0));
    pinned.chain(m.apps.iter().filter(|a| !a.no_display).map(|a| (a.icon.as_str(), 22.0)))
}

/// What both start menus draw from, besides what was typed and chosen in them.
pub fn start_key(k: &mut Key, m: &Model) {
    k.add((&m.apps, &m.pinned, &m.user, m.hibernate, &m.hang));
}

/// The start menu: search, the pinned apps, every app A to Z, your name and the power buttons; the wheel scrolls the pins
/// (in rows) or the list. Where there is no room for a row of each, the pins are the first rows of the list.
/// `pointer` lights the row under it.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn paint_start(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    v: &StartState,
    pointer: (f32, f32),
    fonts: &Fonts,
    icons: &mut Icons,
) -> StartPaint {
    pix.fill(paint::color((0, 0, 0, 0)));
    let query = v.query.as_str();
    let pal = start_pal(m.dark);
    let Lie { fit, card: (cx, cy, cw, ch), .. } =
        lie((pix.width() as f32 / s, pix.height() as f32 / s), m.hang.as_ref(), (500.0, 600.0), (300.0, 172.0));
    let (_units, s, pointer) = paint::in_units(fit, s, pointer);
    let rr =
        |pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba| paint::fill_rounded(pix, x * s, y * s, w * s, h * s, r * s, c);
    rr(pix, cx, cy, cw, ch, 14.0, pal.bg);
    paint::stroke_rounded(pix, (cx + 0.5) * s, (cy + 0.5) * s, (cw - 1.0) * s, (ch - 1.0) * s, 14.0 * s, s, pal.border);
    let mut hits: Vec<StartHit> = vec![];
    let text = |pix: &mut Pixmap, font: &paint::Face, size: f32, x: f32, y: f32, c: Rgba, t: &str| {
        paint::draw_text(pix, font, size * s, x * s, y * s, c, t);
    };

    // search
    let fx = cx + 16.0;
    let fw = cw - 32.0;
    rr(pix, fx, cy + 16.0, fw, 40.0, 10.0, pal.field);
    paint::stroke_rounded(
        pix,
        (fx + 0.5) * s,
        (cy + 16.5) * s,
        (fw - 1.0) * s,
        39.0 * s,
        10.0 * s,
        s,
        if query.is_empty() && !(v.by_key && v.focus == StartFocus::Search) { pal.border } else { paint::accent(255) },
    );
    if query.is_empty() {
        text(pix, &fonts.regular, 14.0, fx + 14.0, cy + 36.0, pal.dim, "Search apps");
    } else {
        let qw = paint::text_width(&fonts.regular, 14.0 * s, query) / s;
        if v.all {
            rr(pix, fx + 12.0, cy + 25.0, qw + 4.0, 22.0, 4.0, paint::accent(120));
            // everything typed is selected
        }
        text(pix, &fonts.regular, 14.0, fx + 14.0, cy + 36.0, pal.text, query);
        rr(pix, fx + 14.0 + qw + 1.0, cy + 26.0, 1.5, 20.0, 0.5, paint::accent(255));
        // the caret
    }

    let bottom = cy + ch - 62.0; // the power row starts here
                                 // the power button (your name) and, when open, its choices' box: worked out before the list is drawn, because what is
                                 // behind that box is not drawn as pointed at
    let my = bottom + 31.0;
    let name = fit_text(&fonts.regular, 13.5 * s, &m.user, 220.0_f32.min(cw - 100.0) * s);
    let nw = paint::text_width(&fonts.regular, 13.5 * s, &name) / s;
    let ubtn = (cx + cw - 12.0 - (nw + 60.0), my - 19.0, nw + 60.0, 38.0);
    let cover = v.power_open.then(|| power_box(ubtn, power_items(m).len(), 180.0, (cx, cy, cw, ch)));
    let inside = |r: (f32, f32, f32, f32)| hovered(pointer, r, cover);
    let mut max_scroll = 0;
    let mut parts = StartParts { pin_row: 84.0, list_row: 36.0, ..Default::default() };
    let (mut scroll, mut pin_scroll) = (v.scroll, v.pin_scroll);
    if query.trim().is_empty() {
        let pinned = pinned_apps(m);
        // two rows of pins, one, or none where there is no room for one above the list
        let pin_rows = if ch >= 392.0 { 2 } else { (ch >= 308.0) as i32 };
        let cols = ((cw - 32.0) / 76.0).clamp(1.0, 6.0) as usize;
        let rows = pinned.len().div_ceil(cols) as i32;
        let pin_rows = pin_rows.min(rows.max(1));
        if v.focus == StartFocus::Pins && v.by_key && pin_rows > 0 {
            pin_scroll = in_view((v.pin_sel / cols) as i32, pin_scroll, pin_rows);
        }
        pin_scroll = pin_scroll.clamp(0, (rows - pin_rows).max(0));
        if pin_rows > 0 {
            parts.pin_cols = cols;
            text(pix, &fonts.bold, 13.0, cx + 20.0, cy + 76.0, pal.text, "Pinned");
            let area = (cx, cy + 90.0, cw, pin_rows as f32 * 84.0);
            parts.pins = Some((area, rows - pin_rows)).filter(|(_, more)| *more > 0);
            scroll_bar(pix, s, (cx + cw - 9.0, area.1, area.3 - 4.0), (pin_scroll, pin_rows, rows), pal.dim);
        }
        let apps = crate::startmenu::listed(m, &parts);
        let cell_w = (cw - 32.0) / cols as f32;
        for (i, a) in pinned.iter().skip(pin_scroll as usize * cols).take(pin_rows as usize * cols).enumerate() {
            let (col, row) = ((i % cols) as f32, (i / cols) as f32);
            let r = (fx + col * cell_w, cy + 90.0 + row * 84.0, cell_w, 80.0);
            if v.focus == StartFocus::Pins && pin_scroll as usize * cols + i == v.pin_sel {
                rr(pix, r.0, r.1, r.2, r.3, 10.0, pal.select);
            } else if inside(r) {
                rr(pix, r.0, r.1, r.2, r.3, 10.0, pal.hover);
            }
            app_icon(pix, s, icons, fonts, a, r.0 + (cell_w - 34.0) / 2.0, r.1 + 10.0, 34.0);
            let name = fit_name(&fonts.regular, 11.5 * s, a, (cell_w - 6.0) * s);
            let nw = paint::text_width(&fonts.regular, 11.5 * s, &name) / s;
            text(pix, &fonts.regular, 11.5, r.0 + (cell_w - nw) / 2.0, r.1 + 62.0, pal.text, &name);
            hits.push(StartHit { rect: r, act: StartAct::Launch(a.id.clone()) });
        }
        // all apps
        let (row_h, mut top) = (36.0, cy + 64.0);
        if pin_rows > 0 {
            let list_top = cy + 90.0 + pin_rows as f32 * 84.0 + 16.0;
            text(pix, &fonts.bold, 13.0, cx + 20.0, list_top, pal.text, "All apps");
            top = list_top + 14.0;
        }
        let visible = (((bottom - 6.0) - top) / row_h).floor().max(1.0) as i32;
        max_scroll = (apps.len() as i32 - visible).max(0);
        if v.focus == StartFocus::List && v.by_key {
            scroll = in_view(v.sel as i32, scroll, visible);
        }
        scroll = scroll.clamp(0, max_scroll);
        for (n, a) in apps.iter().skip(scroll as usize).take(visible as usize).enumerate() {
            let r = (fx, top + n as f32 * row_h, fw, row_h);
            if v.focus == StartFocus::List && scroll as usize + n == v.sel {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
            } else if inside(r) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.hover);
            }
            app_icon(pix, s, icons, fonts, a, r.0 + 10.0, r.1 + 6.0, 22.0);
            let name = fit_name(&fonts.regular, 13.5 * s, a, (fw - 60.0) * s);
            text(pix, &fonts.regular, 13.5, r.0 + 44.0, r.1 + 17.0, pal.text, &name);
            hits.push(StartHit { rect: r, act: StartAct::Launch(a.id.clone()) });
        }
        scroll_bar(pix, s, (cx + cw - 9.0, top, bottom - 6.0 - top), (scroll, visible, apps.len() as i32), pal.dim);
    } else {
        // search results
        let found = search_apps(&m.apps, query);
        if found.is_empty() {
            text(pix, &fonts.regular, 13.5, cx + 20.0, cy + 90.0, pal.dim, "No apps match");
        }
        let (row_h, top) = (42.0, cy + 70.0);
        let visible = (((bottom - 6.0) - top) / row_h).floor().max(1.0) as usize;
        let first = (v.sel + 1).saturating_sub(visible);
        for (n, a) in found.iter().enumerate().skip(first).take(visible) {
            let r = (fx, top + (n - first) as f32 * row_h, fw, row_h);
            if n == v.sel {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select); // Enter opens this one
            } else if inside(r) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.hover);
            }
            app_icon(pix, s, icons, fonts, a, r.0 + 10.0, r.1 + 7.0, 26.0);
            let name = fit_name(&fonts.regular, 14.0 * s, a, (fw - 70.0) * s);
            text(pix, &fonts.regular, 14.0, r.0 + 48.0, r.1 + 19.0, pal.text, &name);
            hits.push(StartHit { rect: r, act: StartAct::Launch(a.id.clone()) });
        }
    }

    // bottom: your name on the right, as a button; a click opens the power choices above it (Lock, Sleep, Log out...)
    paint::fill_rounded(pix, (cx + 1.0) * s, bottom * s, (cw - 2.0) * s, s, 0.0, pal.border);
    rr(
        pix,
        ubtn.0,
        ubtn.1,
        ubtn.2,
        ubtn.3,
        10.0,
        if v.power_open {
            pal.select
        } else if inside(ubtn) {
            pal.hover
        } else {
            (0, 0, 0, 0)
        },
    );
    if v.focus == StartFocus::Power {
        let (w, h) = ((ubtn.2 - 1.0) * s, (ubtn.3 - 1.0) * s);
        paint::stroke_rounded(pix, (ubtn.0 + 0.5) * s, (ubtn.1 + 0.5) * s, w, h, 10.0 * s, s * 1.5, paint::accent(255));
    }
    let (ax, tx) = (ubtn.0 + 22.0, ubtn.0 + 44.0);
    paint::fill_circle(pix, ax * s, my * s, 15.0 * s, paint::accent(255));
    let initials = yggdrasil_conf::people::initials(&m.user, "").unwrap_or_else(|| "?".into());
    let iw = paint::text_width(&fonts.bold, 13.0 * s, &initials) / s;
    text(pix, &fonts.bold, 13.0, ax - iw / 2.0, my, paint::on_accent(), &initials);
    text(pix, &fonts.regular, 13.5, tx, my, pal.text, &name);
    hits.push(StartHit { rect: ubtn, act: StartAct::TogglePower });
    if let Some((px, py, pw, ph)) = cover {
        let items = power_items(m);
        rr(pix, px, py, pw, ph, 12.0, pal.field);
        paint::stroke_rounded(pix, (px + 0.5) * s, (py + 0.5) * s, (pw - 1.0) * s, (ph - 1.0) * s, 12.0 * s, s, pal.border);
        // the choices are on top of the apps: their click areas go last, and the last drawn wins; the whole box first, so its
        // edges do not let the pointer through to what is behind
        hits.push(StartHit { rect: (px, py, pw, ph), act: StartAct::Cover });
        for (n, ((label, act), r)) in items.iter().zip(power_rows((px, py, pw, ph), items.len())).enumerate() {
            if within(pointer, r) || (v.focus == StartFocus::Power && n == v.power_sel) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
            }
            text(pix, &fonts.regular, 13.5, r.0 + 12.0, r.1 + r.3 / 2.0, pal.text, label);
            hits.push(StartHit { rect: r, act: StartAct::Power(*act) });
        }
    }
    StartPaint { card: (cx, cy, cw, ch), hits, max_scroll, scroll, sub_scroll: 0, pin_scroll, parts }.on_surface(fit)
}

// ---------------------------------------------------------------- the start menu, "Folders" theme

/// Whether this machine can hibernate: the kernel offers "disk", the command line says where to resume
/// from, and there is real swap (not zram) at least as big as the memory.
pub fn hibernate_ok(state: &str, cmdline: &str, meminfo: &str, swaps: &str) -> bool {
    if !state.split_whitespace().any(|w| w == "disk") || !cmdline.contains("resume=") {
        return false;
    }
    let ram: u64 = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let swap: u64 = swaps
        .lines()
        .skip(1)
        .filter(|l| !l.starts_with("/dev/zram"))
        .filter_map(|l| l.split_whitespace().nth(2)?.parse::<u64>().ok())
        .sum();
    ram > 0 && swap >= ram
}

pub fn can_hibernate() -> bool {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    hibernate_ok(&read("/sys/power/state"), &read("/proc/cmdline"), &read("/proc/meminfo"), &read("/proc/swaps"))
}

/// A folder's glyph: a small folder in the accent, on the menu's `ground`.
fn folder_glyph(pix: &mut Pixmap, s: f32, x: f32, y: f32, ground: Rgba) {
    let c = paint::accent_sign(ground);
    paint::fill_rounded(pix, x * s, y * s, 9.0 * s, 6.0 * s, 2.0 * s, paint::lighter(c, 26));
    paint::fill_rounded(pix, x * s, (y + 3.0) * s, 18.0 * s, 13.0 * s, 3.0 * s, c);
}

/// Where the keyboard is in a start menu: Tab goes round these (startmenu.rs).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StartFocus {
    #[default]
    Search,
    /// The pins in their rows (Simple).
    Pins,
    /// All apps (Simple), or favourites and folders (Right or Enter on a folder opens it).
    List,
    /// The apps in the folder that is open at the side (Left goes back).
    Sub,
    /// The power choices.
    Power,
}

/// The power choices, in the order they are listed.
pub fn power_items(m: &Model) -> Vec<(&'static str, PowerAct)> {
    let mut items = vec![("Lock", PowerAct::Lock), ("Sleep", PowerAct::Sleep)];
    if m.hibernate {
        items.push(("Hibernate", PowerAct::Hibernate));
    }
    items.push(("Log out", PowerAct::Logout));
    items.push(("Restart", PowerAct::Restart));
    items.push(("Shut down", PowerAct::Shutdown));
    items
}

/// The "Folders" start menu: narrow, favourites on top, then your apps in folders by kind (a folder opens
/// to the side while the pointer is on it), and a power button that opens the power choices.
pub fn paint_start_folders(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    v: &StartState,
    pointer: (f32, f32),
    fonts: &Fonts,
    icons: &mut Icons,
) -> StartPaint {
    use crate::apps;
    pix.fill(paint::color((0, 0, 0, 0)));
    let pal = start_pal(m.dark);
    let Lie { fit, room, card: (cx, cy, cw, ch) } =
        lie((pix.width() as f32 / s, pix.height() as f32 / s), m.hang.as_ref(), (300.0, 640.0), (300.0, 184.0));
    let (_units, s, pointer) = paint::in_units(fit, s, pointer);
    let rr =
        |pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba| paint::fill_rounded(pix, x * s, y * s, w * s, h * s, r * s, c);
    let text = |pix: &mut Pixmap, font: &paint::Face, size: f32, x: f32, y: f32, c: Rgba, t: &str| {
        paint::draw_text(pix, font, size * s, x * s, y * s, c, t)
    };
    let card = |pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32| {
        paint::fill_rounded(pix, x * s, y * s, w * s, h * s, 14.0 * s, pal.bg);
        paint::stroke_rounded(pix, (x + 0.5) * s, (y + 0.5) * s, (w - 1.0) * s, (h - 1.0) * s, 14.0 * s, s, pal.border);
    };
    card(pix, cx, cy, cw, ch);
    let mut hits: Vec<StartHit> = vec![];
    let mut union = (cx, cy, cw, ch);
    let mut parts = StartParts { list_row: 32.0, ..Default::default() };

    // search
    let (fx, fw) = (cx + 12.0, cw - 24.0);
    rr(pix, fx, cy + 12.0, fw, 36.0, 10.0, pal.field);
    paint::stroke_rounded(
        pix,
        (fx + 0.5) * s,
        (cy + 12.5) * s,
        (fw - 1.0) * s,
        35.0 * s,
        10.0 * s,
        s,
        if v.query.is_empty() && v.focus != StartFocus::Search { pal.border } else { paint::accent(255) },
    );
    if v.query.is_empty() {
        text(pix, &fonts.regular, 13.5, fx + 12.0, cy + 30.0, pal.dim, "Search apps");
    } else {
        let qw = paint::text_width(&fonts.regular, 13.5 * s, &v.query) / s;
        if v.all {
            rr(pix, fx + 10.0, cy + 19.0, qw + 4.0, 21.0, 4.0, paint::accent(120));
            // everything typed is selected
        }
        text(pix, &fonts.regular, 13.5, fx + 12.0, cy + 30.0, pal.text, &v.query);
        rr(pix, fx + 12.0 + qw + 1.0, cy + 21.0, 1.5, 18.0, 0.5, paint::accent(255));
    }

    let top = cy + 60.0;
    let bottom = cy + ch - 56.0;
    // the power button and, when open, its choices' box: worked out before the list is drawn, because what is behind that
    // box is not drawn as pointed at
    let my = bottom + 28.0;
    let pbtn = (cx + cw - 12.0 - 34.0, my - 17.0, 34.0, 34.0);
    let cover = v.power_open.then(|| power_box(pbtn, power_items(m).len(), 170.0, (cx, cy, cw, ch)));
    let inside = |r: (f32, f32, f32, f32)| hovered(pointer, r, cover);
    let row_h = 32.0;
    let mut max_scroll = 0;
    let mut eff_scroll = v.scroll;
    let mut eff_sub_scroll = v.sub_scroll;
    let mut cat_y = None;
    let folders = apps::folders(&m.apps);

    if !v.query.trim().is_empty() {
        let found = search_apps(&m.apps, &v.query);
        if found.is_empty() {
            text(pix, &fonts.regular, 13.0, cx + 18.0, top + 16.0, pal.dim, "No apps match");
        }
        let visible = ((bottom - top) / 38.0).floor().max(1.0) as usize;
        let first = (v.sel + 1).saturating_sub(visible);
        for (n, a) in found.iter().enumerate().skip(first).take(visible) {
            let r = (fx, top + (n - first) as f32 * 38.0, fw, 38.0);
            if n == v.sel {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
            } else if inside(r) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.hover);
            }
            app_icon(pix, s, icons, fonts, a, r.0 + 8.0, r.1 + 6.0, 24.0);
            text(pix, &fonts.regular, 13.5, r.0 + 42.0, r.1 + 18.0, pal.text, &fit_name(&fonts.regular, 13.5 * s, a, (fw - 56.0) * s));
            hits.push(StartHit { rect: r, act: StartAct::Launch(a.id.clone()) });
        }
    } else {
        // one scrolling list: Favorites, then Folders
        enum Line<'a> {
            Head(&'static str),
            Fav(&'a App),
            Folder(usize),
        }
        let favs = pinned_apps(m);
        let mut lines: Vec<Line> = vec![Line::Head("Favorites")];
        lines.extend(favs.iter().map(|a| Line::Fav(a)));
        lines.push(Line::Head("Folders"));
        lines.extend((0..folders.len()).map(Line::Folder));
        // which keyboard-selectable item (favourites, then folders) each line is, if any
        let mut k = 0;
        let sel_idx: Vec<Option<usize>> = lines
            .iter()
            .map(|l| {
                if matches!(l, Line::Head(_)) {
                    None
                } else {
                    k += 1;
                    Some(k - 1)
                }
            })
            .collect();
        let visible = (((bottom - 4.0) - top) / row_h).floor().max(1.0) as i32;
        max_scroll = (lines.len() as i32 - visible).max(0);
        let mut scroll = v.scroll.clamp(0, max_scroll);
        // the keyboard selection is a favourite (0..n_fav) or a folder (after them); keep its line in view
        let n_fav = favs.len();
        let sel_line = if v.sel < n_fav { 1 + v.sel } else { 2 + n_fav + (v.sel - n_fav) } as i32;
        if v.focus == StartFocus::List && v.by_key {
            if sel_line - 1 < scroll {
                scroll = (sel_line - 1).max(0); // show the heading above it too
            } else if sel_line >= scroll + visible {
                scroll = sel_line + 1 - visible;
            }
            scroll = scroll.clamp(0, max_scroll);
        }
        eff_scroll = scroll;
        for (n, line) in lines.iter().skip(scroll as usize).take(visible as usize).enumerate() {
            let r = (fx, top + n as f32 * row_h, fw, row_h);
            match line {
                Line::Head(t) => {
                    text(pix, &fonts.bold, 12.0, r.0 + 6.0, r.1 + 18.0, pal.dim, t);
                }
                Line::Fav(a) => {
                    let kb = v.focus == StartFocus::List && sel_idx.get(scroll as usize + n).copied().flatten() == Some(v.sel);
                    if kb {
                        rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
                    } else if inside(r) {
                        rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.hover);
                    }
                    app_icon(pix, s, icons, fonts, a, r.0 + 8.0, r.1 + 5.0, 22.0);
                    text(
                        pix,
                        &fonts.regular,
                        13.5,
                        r.0 + 40.0,
                        r.1 + 16.0,
                        pal.text,
                        &fit_name(&fonts.regular, 13.5 * s, a, (fw - 54.0) * s),
                    );
                    hits.push(StartHit { rect: r, act: StartAct::Launch(a.id.clone()) });
                }
                Line::Folder(i) => {
                    let open = v.cat == Some(*i)
                        || (v.focus == StartFocus::List && sel_idx.get(scroll as usize + n).copied().flatten() == Some(v.sel));
                    if open {
                        rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
                        cat_y = Some(r.1);
                    } else if inside(r) {
                        rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.hover);
                    }
                    folder_glyph(pix, s, r.0 + 8.0, r.1 + 7.0, pal.bg);
                    text(pix, &fonts.regular, 13.5, r.0 + 40.0, r.1 + 16.0, pal.text, folders[*i].0);
                    text(pix, &fonts.regular, 13.5, r.0 + r.2 - 18.0, r.1 + 16.0, if open { pal.text } else { pal.dim }, ">");
                    hits.push(StartHit { rect: r, act: StartAct::Folder(*i) });
                }
            }
        }
        scroll_bar(pix, s, (cx + cw - 7.0, top, bottom - 4.0 - top), (scroll, visible, lines.len() as i32), pal.dim);
    }

    // bottom: your name, and the power button
    paint::fill_rounded(pix, (cx + 1.0) * s, bottom * s, (cw - 2.0) * s, s, 0.0, pal.border);
    paint::fill_circle(pix, (cx + 30.0) * s, my * s, 14.0 * s, paint::accent(255));
    let initials = yggdrasil_conf::people::initials(&m.user, "").unwrap_or_else(|| "?".into());
    let iw = paint::text_width(&fonts.bold, 12.5 * s, &initials) / s;
    text(pix, &fonts.bold, 12.5, cx + 30.0 - iw / 2.0, my, paint::on_accent(), &initials);
    text(pix, &fonts.regular, 13.0, cx + 52.0, my, pal.text, &fit_text(&fonts.regular, 13.0 * s, &m.user, (cw - 120.0) * s));
    rr(
        pix,
        pbtn.0,
        pbtn.1,
        pbtn.2,
        pbtn.3,
        9.0,
        if v.power_open {
            pal.select
        } else if inside(pbtn) {
            pal.hover
        } else {
            pal.field
        },
    );
    if v.focus == StartFocus::Power {
        paint::stroke_rounded(
            pix,
            (pbtn.0 + 0.5) * s,
            (pbtn.1 + 0.5) * s,
            (pbtn.2 - 1.0) * s,
            (pbtn.3 - 1.0) * s,
            9.0 * s,
            s * 1.5,
            paint::accent(255),
        );
    }
    let isz = (16.0 * s) as u32;
    if let Some(ic) = icons.get_tinted("system-shutdown-symbolic", isz, pal.text) {
        paint::draw_pixmap(pix, ic, ((pbtn.0 + 9.0) * s) as i32, ((pbtn.1 + 9.0) * s) as i32);
    }
    hits.push(StartHit { rect: pbtn, act: StartAct::TogglePower });

    // the folder that is open, to the side
    if let (Some(ci), Some(y0)) = (v.cat, cat_y) {
        if let Some((name, list)) = folders.get(ci) {
            let sw = 290.0;
            // on its right, or on its left where the screen ends (a taskbar on the right), or over it where neither has room
            let (left, right) = (room.0, room.0 + room.2);
            let sx = match cx + cw + 4.0 {
                x if x + sw <= right => x,
                _ if cx - 4.0 - sw >= left => cx - 4.0 - sw,
                _ => right - sw,
            };
            let vis_max = ((room.3 - 52.0) / row_h).floor().max(1.0) as usize;
            let shown = list.len().min(vis_max);
            let sh = 44.0 + shown as f32 * row_h + 8.0;
            let sy = (y0 - 8.0).min(room.1 + room.3 - sh).max(room.1);
            if sx < cx + cw && cx < sx + sw {
                // (a card lets a little through: here that would be the menu's own rows)
                rr(pix, sx, sy, sw, sh, 14.0, tones::at(pal.bg, 255));
            }
            card(pix, sx, sy, sw, sh);
            text(pix, &fonts.bold, 12.0, sx + 16.0, sy + 24.0, pal.dim, name);
            let max_sub = list.len().saturating_sub(shown) as i32;
            let mut sub = v.sub_scroll.clamp(0, max_sub);
            if v.focus == StartFocus::Sub && v.by_key {
                sub = in_view(v.sub_sel as i32, sub, shown as i32).clamp(0, max_sub);
            }
            eff_sub_scroll = sub;
            for (n, a) in list.iter().skip(sub as usize).take(shown).enumerate() {
                let r = (sx + 8.0, sy + 38.0 + n as f32 * row_h, sw - 16.0, row_h);
                if v.focus == StartFocus::Sub && sub as usize + n == v.sub_sel.min(list.len().saturating_sub(1)) {
                    rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
                } else if inside(r) {
                    rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.hover);
                }
                app_icon(pix, s, icons, fonts, a, r.0 + 8.0, r.1 + 5.0, 22.0);
                text(pix, &fonts.regular, 13.5, r.0 + 40.0, r.1 + 16.0, pal.text, &fit_name(&fonts.regular, 13.5 * s, a, (r.2 - 52.0) * s));
                hits.push(StartHit { rect: r, act: StartAct::Launch(a.id.clone()) });
            }
            scroll_bar(pix, s, (sx + sw - 6.0, sy + 38.0, shown as f32 * row_h), (sub, shown as i32, list.len() as i32), pal.dim);
            parts.side = Some((sx, sy, sw, sh));
            let (x, y) = (cx.min(sx), cy.min(sy));
            union = (x, y, (cx + cw).max(sx + sw) - x, (cy + ch).max(sy + sh) - y);
        }
    }

    // the power choices, above the button
    if let Some((px, py, pw, ph)) = cover {
        let items = power_items(m);
        rr(pix, px, py, pw, ph, 12.0, pal.field);
        paint::stroke_rounded(pix, (px + 0.5) * s, (py + 0.5) * s, (pw - 1.0) * s, (ph - 1.0) * s, 12.0 * s, s, pal.border);
        // the whole box first, so its edges do not let the pointer through to the folder behind
        hits.push(StartHit { rect: (px, py, pw, ph), act: StartAct::Cover });
        for (n, ((label, act), r)) in items.iter().zip(power_rows((px, py, pw, ph), items.len())).enumerate() {
            if within(pointer, r) || (v.focus == StartFocus::Power && n == v.power_sel.min(items.len() - 1)) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
            }
            text(pix, &fonts.regular, 13.5, r.0 + 12.0, r.1 + r.3 / 2.0, pal.text, label);
            hits.push(StartHit { rect: r, act: StartAct::Power(*act) });
        }
    }
    StartPaint { card: union, hits, max_scroll, scroll: eff_scroll, sub_scroll: eff_sub_scroll, pin_scroll: 0, parts }.on_surface(fit)
}

/// One dot (or the merged oval at the end) of a dock item's window indicator: where it lies along
/// the strip and which windows (positions in the item's list) it stands for.
#[derive(Debug, PartialEq)]
pub struct DotSlot {
    pub start: f32,
    pub end: f32,
    pub first: usize,
    pub last: usize,
}

/// Lay out `n` window dots in at most `max` px: one per window while they fit; beyond that the
/// strip keeps its width and the last two dots merge into an oval standing for all the rest.
pub fn dot_slots(n: usize, max: f32, d: f32, gap: f32) -> Vec<DotSlot> {
    let cap = (((max - d) / (d + gap)).floor() as usize + 1).max(2);
    let at = |k: usize| k as f32 * (d + gap);
    if n <= cap {
        return (0..n).map(|k| DotSlot { start: at(k), end: at(k) + d, first: k, last: k }).collect();
    }
    let mut v: Vec<DotSlot> = (0..cap - 2).map(|k| DotSlot { start: at(k), end: at(k) + d, first: k, last: k }).collect();
    v.push(DotSlot { start: at(cap - 2), end: at(cap - 1) + d, first: cap - 2, last: n - 1 });
    v
}

/// What the dock and the taskbar draw the apps from.
pub fn apps_key(k: &mut Key, m: &Model) {
    for it in dock_items(m) {
        let asks = m.ask_lit && it.wins.iter().any(|w| asks(&m.wins[*w].app_id));
        k.add((it.wins.iter().map(|w| m.wins[*w].active()).collect::<Vec<_>>(), asks, it));
    }
}

/// What `paint_dock` draws from.
pub fn dock_key(k: &mut Key, m: &Model, layout: &Layout, hover: Option<usize>) {
    k.add((hover, &m.dock.held, layout));
    apps_key(k, m);
}

/// The part of a rectangle that lies in another one.
fn clipped(r: dock::Rect, of: dock::Rect) -> dock::Rect {
    let (x, y) = (r.0.max(of.0), r.1.max(of.1));
    (x, y, ((r.0 + r.2).min(of.0 + of.2) - x).max(0.0), ((r.1 + r.3).min(of.1 + of.3) - y).max(0.0))
}

/// The picture that stands for a guest of Limbo's (yggdrasil_conf::guest): a small window in its frame, its letter in it.
pub fn paint_guest(pix: &mut Pixmap, fonts: &Fonts, (x, y, side): (f32, f32, f32), name: &str, colour: [u8; 3]) {
    use yggdrasil_conf::guest::{GROUND, INSIDE, LETTER};
    let solid = |[r, g, b]: [u8; 3]| (r, g, b, 255);
    let (edge, top, round) = (side * INSIDE.0, side * INSIDE.1, side * 0.25);
    let (w, h) = (side - 2.0 * edge, side - top - edge);
    paint::fill_rounded(pix, x, y, side, side, round, solid(colour));
    paint::fill_rounded(pix, x + edge, y + top, w, h, round - edge, solid(GROUND));
    let letter: String = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let size = side * 0.5;
    let lx = x + (side - paint::text_width(&fonts.bold, size, &letter)) / 2.0;
    paint::draw_text(pix, &fonts.bold, size, lx, y + top + h / 2.0, solid(LETTER), &letter);
}

/// Draws the dock's `items` where the `layout` has them.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn paint_dock(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    items: &[DockItem],
    layout: &Layout,
    fonts: &Fonts,
    icons: &mut Icons,
    hover: Option<usize>,
) -> Vec<Hit> {
    let px = |(x, y, w, h): dock::Rect| (x * s, y * s, w * s, h * s);
    let vertical = m.conf.dock_pos.vertical();
    pix.fill(paint::color((0, 0, 0, 0)));
    let lk = look(m.conf.dock_color, m.conf.dock_opacity, m.dark);
    let icon = layout.in_use() as f32;
    if lk.bg.3 > 0 {
        let r = (icon * 0.4).max(14.0) * s;
        let (x, y, w, h) = px(layout.shelf());
        paint::long_bar(pix, (x + 0.5 * s, y + 0.5 * s, w - s, h - s), r, lk.bg, (s, lk.border));
    }
    for line in layout.lines() {
        // on whole pixels, or it is a pale one twice as thick
        let (x, y, w, h) = px(line);
        paint::fill_rounded(pix, x.round(), y.round(), w.round().max(1.0), h.round().max(1.0), 0.0, lk.line);
    }
    let mut hits = vec![];
    let grown = layout.is_grown();
    let isz = if grown { (layout.largest() * s).ceil() } else { icon * s } as u32;
    // (as large as an icon of 44 px has them)
    let (tile_round, letter_round) = ((icon * 0.3).min(12.0) * s, (icon * 0.25).min(11.0) * s);
    for (place, it) in layout.places().map(|(place, item)| (place, &items[item])) {
        let ((x, y, side, _), tile, cell) = (px(layout.icon(place)), px(layout.tile(place)), px(layout.cell(place)));
        let slots = if it.wins.is_empty() { vec![] } else { dot_slots(it.wins.len(), icon * s, 4.4 * s, 3.2 * s) };
        // this item's hits: its dots (when it has several windows), then the icon itself
        let span = hits.len()..hits.len() + if it.wins.len() > 1 { slots.len() } else { 0 } + 1;
        // (the pointer is not looked at during a drag)
        let lit = match &m.dock.held {
            Some(held) => held.id == it.app_id,
            None => hover.is_some_and(|h| span.contains(&h)),
        };
        let blinks = m.ask_lit && it.wins.iter().any(|&wi| asks(&m.wins[wi].app_id));
        let ground = blinks.then(|| ask_colour(m.dark, yggdrasil_conf::integrations::default_highlight()));
        if let Some(ground) = ground.or(lit.then_some(lk.hover)) {
            paint::fill_rounded(pix, tile.0, tile.1, tile.2, tile.3, tile_round, ground);
        }
        match (it.guest, icons.get_app(&it.icon, isz)) {
            (Some(colour), _) => paint_guest(pix, fonts, (x, y, side), &it.name, colour),
            // while icons are grown, all of them are made from their picture at its largest: a size for each step would be drawn anew
            (_, Some(p)) if grown => paint::draw_sized(pix, p, x, y, side),
            (_, Some(p)) => paint::draw_pixmap(pix, p, x.round() as i32, y.round() as i32),
            _ => {
                // No icon in the theme: a tile in a deep shade of the accent with the app's first letter.
                let (tile, ink) = paint::letter_tile();
                paint::fill_rounded(pix, x, y, side, side, letter_round * side / (icon * s), tile);
                let letter: String = it.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                let size = side * 0.5;
                let lw = paint::text_width(&fonts.bold, size, &letter);
                paint::draw_text(pix, &fonts.bold, size, x + (side - lw) / 2.0, y + side / 2.0, ink, &letter);
            }
        }
        // Running indicator under the icon: one dot per window, the focused one lit, never wider
        // than the icon (past that the last two merge into an oval).
        if !it.wins.is_empty() {
            let active = it.wins.iter().position(|&wi| m.wins[wi].active());
            let (mid, edge) = layout.foot(place);
            let (mid, edge) = (mid * s, edge * s);
            let total = slots.last().map(|d| d.end).unwrap_or(0.0);
            for d in &slots {
                let lit = active.is_some_and(|a| a >= d.first && a <= d.last);
                let c = if lit { lk.text } else { lk.dim };
                let (a, b) = (mid - total / 2.0 + d.start, mid - total / 2.0 + d.end);
                let (rx, ry, rw, rh) = if vertical { (edge - 4.0 * s, a, 8.0 * s, b - a) } else { (a, edge - 4.0 * s, b - a, 8.0 * s) };
                paint::fill_rounded(pix, rx, ry, rw, rh, rw.min(rh) / 2.0, c);
                // a click on a merged oval goes to the next window it stands for
                let target = match active {
                    Some(a) if lit && d.last > d.first => d.first + (a - d.first + 1) % (d.last - d.first + 1),
                    _ => d.first,
                };
                let pad = (d.end - d.start).max(8.0 * s);
                let cut = pad - (d.end - d.start);
                let rect =
                    if vertical { (edge - 6.0 * s, a - cut / 2.0, 12.0 * s, pad) } else { (a - cut / 2.0, edge - 6.0 * s, pad, 12.0 * s) };
                // (beside the pointer the dots stand somewhere else than at rest: there they are not this icon's to click)
                let rect = if grown { clipped(rect, cell) } else { rect };
                if it.wins.len() > 1 {
                    hits.push(Hit { rect, action: Action::DockWin(it.app_id.clone(), it.wins[target]) });
                }
            }
        }
        hits.push(Hit { rect: cell, action: Action::Dock(it.app_id.clone()) });
    }
    hits
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn the_battery_pill_shows_only_once_the_battery_said_its_level() {
        let a = |out: Option<&str>| match out {
            Some(o) => crate::addons::parse(super::BATTERY_ADDON, "Battery", o),
            // the add-on's file is not written yet (a desktop before `battery watch` ran): its conf's icon, no text
            None => crate::addons::View { id: super::BATTERY_ADDON.into(), icon: "battery-good-symbolic".into(), ..Default::default() },
        };
        assert_eq!(super::battery_pill(&a(None)), None, "no file yet: no empty 0 % battery on a desktop");
        assert_eq!(super::battery_pill(&a(Some(r#"{"state":"off"}"#))), None);
        let laptop = a(Some(
            r#"{"text":"72 %","icon":"battery-level-70-charging-symbolic","state":"ok","lines":[{"title":"Battery","value":"72 %","percent":72}]}"#,
        ));
        assert_eq!(super::battery_pill(&laptop), Some((72.0, true)));
    }

    #[test]
    fn a_line_opens_its_rows_as_far_as_the_screen_goes() {
        let Some(fonts) = paint::Fonts::load() else { return };
        let hours: Vec<String> = (0..12).map(|h| format!(r#"{{"title":"{h}:00","value":"{h} mm","percent":{h}}}"#)).collect();
        let text = format!(
            r#"{{"text":"1","help":"Where it is from.","lines":[{{"title":"Rain","value":"0 to 11 mm/h","note":"66 mm in all","more":[{}]}}]}}"#,
            hours.join(",")
        );
        let mut m = crate::quick::tests_model();
        m.addons = vec![crate::addons::parse("weather", "Weather", &text)];
        let card = |m: &Model, high: u32| {
            let mut pix = Pixmap::new(400, high).unwrap();
            super::paint_addon(&mut pix, 1.0, m, 0, &fonts, &mut Icons::new(), None, None)
        };
        let ((_, _, _, closed), hits) = card(&m, 900);
        assert_eq!(hits.iter().map(|(_, h)| h.clone()).collect::<Vec<_>>(), [super::CardHit::Fold("Rain".into())]);
        m.addons[0].opened = Some("Rain".into());
        assert_eq!(card(&m, 900).0 .3, closed + super::rows_h(12));
        // a low screen: without the help sentence, then without the last rows
        assert_eq!(card(&m, 370).0 .3, closed - 16.0 + super::rows_h(12));
        let ((_, y, _, h), _) = card(&m, 250);
        assert!(y + h <= 250.0 && h > closed, "{y} {h}");
    }

    #[test]
    fn a_minimized_window_is_not_full_screen() {
        use super::{full_screen, ST_ACTIVE, ST_FULLSCREEN, ST_MINIMIZED};
        assert!(full_screen(ST_FULLSCREEN) && full_screen(ST_FULLSCREEN | ST_ACTIVE));
        assert!(!full_screen(ST_FULLSCREEN | ST_MINIMIZED) && !full_screen(ST_ACTIVE) && !full_screen(0));
    }

    #[test]
    fn where_an_app_comes_from_stays_when_its_name_is_cut() {
        let Some(fonts) = paint::Fonts::load() else { return };
        let width = |t: &str| paint::text_width(&fonts.regular, 13.0, t);
        let app = App { name: "A name that is rather long".into(), from: "Flatpak".into(), ..Default::default() };
        let whole = "A name that is rather long (Flatpak)";
        assert_eq!(fit_name(&fonts.regular, 13.0, &app, width(whole) + 1.0), whole);
        let cut = fit_name(&fonts.regular, 13.0, &app, width(whole) - 40.0);
        assert!(cut.starts_with("A name") && cut.ends_with("… (Flatpak)") && width(&cut) <= width(whole) - 40.0, "{cut}");
        let tiny = fit_name(&fonts.regular, 13.0, &app, width("(Flatpak)"));
        assert!(tiny.starts_with('A') && tiny.ends_with('…'), "{tiny}");
        let alone = App { from: String::new(), ..app };
        assert_eq!(fit_name(&fonts.regular, 13.0, &alone, 900.0), "A name that is rather long");
    }

    #[test]
    fn an_app_is_found_by_its_keywords_after_the_names() {
        let agora = crate::apps::parse_entry(
            "agora",
            "[Desktop Entry]\nType=Application\nName=Agora\nExec=agora\nGenericName=App Store\nKeywords=apps;store;marketplace;\n",
        )
        .unwrap();
        let store = crate::apps::App { id: "storeman".into(), name: "Storeman".into(), ..Default::default() };
        let apps = vec![agora, store];
        let names = |q: &str| super::search_apps(&apps, q).iter().map(|a| a.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("store"), ["Storeman", "Agora"]);
        assert_eq!(names("Market"), ["Agora"]);
        assert_eq!(names("app st"), ["Agora"]);
        assert!(names("tore").contains(&"Storeman".to_string()) && !names("tore").contains(&"Agora".to_string()));
    }

    #[test]
    fn minos_is_found_by_what_other_systems_call_a_file_manager() {
        let minos = crate::apps::parse_entry("minos", include_str!("../../minos/minos.desktop")).unwrap();
        let apps = vec![minos];
        let found = |q: &str| super::search_apps(&apps, q).len() == 1;
        for q in ["Finder", "File Explorer", "explorer", "files", "file manager"] {
            assert!(found(q), "{q} does not find Minos");
        }
    }

    #[test]
    fn the_dock_peeks_over_a_full_screen_window_from_its_edge() {
        let out = (0.0, 0.0, 1210.0, 834.0);
        assert!(!dock_peeks(TaskbarEdge::Bottom, out, 100.0, (600.0, 700.0), false), "not from the middle of the screen");
        assert!(dock_peeks(TaskbarEdge::Bottom, out, 100.0, (600.0, 833.0), false), "pushed against the bottom edge");
        assert!(dock_peeks(TaskbarEdge::Bottom, out, 100.0, (600.0, 760.0), true), "it stays while the pointer is on it");
        assert!(!dock_peeks(TaskbarEdge::Bottom, out, 100.0, (600.0, 600.0), true), "and goes once it is well above it");
        assert!(dock_peeks(TaskbarEdge::Left, (3000.0, 0.0, 3440.0, 1440.0), 100.0, (3000.0, 500.0), false));
        assert!(!dock_peeks(TaskbarEdge::Bottom, out, 100.0, (1300.0, 833.0), false), "another screen's edge does not count");
        // the auto-hidden taskbar at the top stays while the pointer is within its reach
        assert!(
            dock_peeks(TaskbarEdge::Top, out, 72.0, (600.0, 60.0), true) && !dock_peeks(TaskbarEdge::Top, out, 72.0, (600.0, 90.0), true)
        );
    }

    use super::*;
    use crate::under::Under;

    #[test]
    fn dots_fit_then_merge() {
        let few = dot_slots(3, 44.0, 4.4, 3.2);
        assert_eq!(few.len(), 3);
        let many = dot_slots(20, 44.0, 4.4, 3.2);
        assert!(many.last().unwrap().end <= 44.0 + 0.01, "never wider than the icon");
        let last = many.last().unwrap();
        assert_eq!((last.first, last.last), (many.len() - 1, 19), "the oval stands for the rest");
        assert!(last.end - last.start > 4.4, "and is wider than a dot");
    }

    #[test]
    fn hibernate_needs_resume_and_real_swap() {
        let mem = "MemTotal:       16000000 kB\n";
        let swaps = "Filename Type Size Used Priority\n/swap/swapfile file 16777216 0 -2\n/dev/zram0 partition 8000000 0 100\n";
        assert!(hibernate_ok("freeze mem disk", "quiet resume=UUID=abc", mem, swaps));
        assert!(!hibernate_ok("freeze mem", "quiet resume=UUID=abc", mem, swaps), "the kernel does not offer it");
        assert!(!hibernate_ok("freeze mem disk", "quiet", mem, swaps), "no resume= on the command line");
        let zram_only = "Filename Type Size Used Priority\n/dev/zram0 partition 32000000 0 100\n";
        assert!(!hibernate_ok("disk", "resume=x", mem, zram_only), "zram cannot hold the image");
    }

    // Window proxies need a live connection, so the grouping logic is tested through a minimal
    // stand-in that mirrors dock_items' use of the model.
    fn app(id: &str, name: &str) -> App {
        App { id: id.into(), name: name.into(), icon: id.into(), ..Default::default() }
    }

    /// Writes the Notification Center pane to $NOTIFY_PNG_DIR/pane.png (run by hand to look at it).
    #[test]
    fn pane_draws() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = Model {
            apps: Default::default(),
            pinned: vec![],
            wins: vec![],
            dock: Default::default(),
            clock: String::new(),
            clock_secs: "05:03:11".into(),
            date: String::new(),
            today: (2026, 10, 16),
            user: String::new(),
            notch_open: false,
            fylgja: Default::default(),
            notch_w: 0.0,
            notch_tab: None,
            notch_focus: None,
            notifs: Default::default(),
            tray: Default::default(),
            addons: vec![],
            now_secs: 0,
            hang: None,
            hibernate: false,
            conf: PanelConf::default(),
            dark: true,
            status: Default::default(),
            proton_vpn: false,
            trash_full: false,
            ask_lit: true,
        };
        m.conf.notify_pane = true;
        let now = crate::notify::now_secs();
        for (id, app, sum, age) in [(1, "Mail", "Alice", 600), (2, "Mail", "Bob", 120), (3, "Heimdall", "Critical", 30)] {
            m.notifs.add(crate::notify::Notif {
                id,
                app: app.into(),
                entry: String::new(),
                icon: String::new(),
                summary: sum.into(),
                body: "something happened".into(),
                urgency: 1,
                time: now - age,
                actions: vec![],
                link: String::new(),
                image: String::new(),
                sound: String::new(),
                asks: None,
                from: None,
                reply: String::new(),
            });
        }
        let s = 1.0;
        let mut pix = Pixmap::new(1720, 1100).unwrap();
        pix.fill(paint::color((60, 80, 120, 255)));
        let card = paint_calendar(&mut pix, s, &m, Some(0), &fonts, true);
        let (w, h) = (1720.0, 1100.0);
        let list = pane_list(w, h, true);
        assert_eq!((list.0, list.1, list.2), (card.0, card.1 + card.3 + 10.0, card.2), "under the calendar, as wide as it");
        let p = crate::quick::pal(m.dark);
        let hits = crate::notify::paint_list(&mut pix, s, list, &m.notifs, &p, (0.0, 0.0), now, &fonts, &mut icons);
        assert!(!hits.is_empty());
        assert_eq!(pane_rect(w, h).0, w - 388.0);
        if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
            pix.save_png(std::path::Path::new(&dir).join("pane.png")).unwrap();
        }
    }

    /// In the pane on the smallest screen with the largest text the month makes way for a notification, and comes back when the date is
    /// clicked, but not over a question. With room for both it stays.
    #[test]
    fn the_panes_list_has_room_for_a_notification() {
        use crate::notify::{paint_list, NAct, Notif};
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = bare_model(PanelConf { notify_pane: true, ..PanelConf::default() });
        let (w, h) = (1024.0 / 1.75, 600.0 / 1.75 - 28.0);
        assert!(pane_month(&m, w, h, false), "nothing to show");
        m.notifs.add(Notif { asks: None, ..crate::notify::tests::n(1, "Mail", "Lunch?", 1) });
        assert!(!pane_month(&m, w, h, false) && pane_month(&m, w, h, true));
        assert!(pane_month(&m, 1366.0 / 1.5, 768.0 / 1.5 - 28.0, false), "room for both");
        let mut pix = Pixmap::new((w * 2.0) as u32, (h * 2.0) as u32).unwrap();
        paint_calendar(&mut pix, 2.0, &m, None, &fonts, true);
        let area = pane_list(w, h, false);
        m.notifs.quiet().settle((area.2, area.3), &fonts);
        let hits = paint_list(&mut pix, 2.0, area, &m.notifs, &crate::quick::pal(true), (0.0, 0.0), 60, &fonts, &mut icons);
        if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
            pix.save_png(std::path::Path::new(&dir).join("pane-small.png")).unwrap();
        }
        let row = hits.iter().find(|(_, a)| *a == NAct::Open(1)).expect("the notification").0;
        assert!(row.1 >= area.1 && row.1 + row.3 <= area.1 + area.3 - 34.0, "{row:?} whole over the foot of {area:?}");
        let under = pane_list(w, h, true);
        let hits = paint_list(&mut pix, 2.0, under, &m.notifs, &crate::quick::pal(true), (0.0, 0.0), 60, &fonts, &mut icons);
        assert!(hits.is_empty(), "no buttons over the month's days");
        m.notifs.add(Notif { asks: Some(":1.5".into()), ..crate::notify::tests::n(2, "Firewall", "Allow?", 2) });
        assert!(!pane_month(&m, w, h, true), "a question comes first");
    }

    /// YGG-622: how long the first picture of the start menu keeps the panel's thread, with this computer's own apps and icons:
    /// each icon drawn there, as it was; by the icons' threads; and asked for ahead, as the panel does. (Printed, not judged: a
    /// debug build on a busy computer says little. That the thread never waits for a file is in paint.rs's tests.)
    #[test]
    fn how_long_the_first_start_menu_takes() {
        let Some(fonts) = Fonts::load() else { return };
        let mut m = bare_model(PanelConf::default());
        m.apps = apps::load_all(&fonts).into();
        m.pinned = m.apps.iter().filter(|a| !a.no_display).take(12).map(|a| a.id.clone()).collect();
        let first = |icons: &mut Icons| {
            let mut pix = Pixmap::new(560, 640).unwrap();
            let from = std::time::Instant::now();
            paint_start(&mut pix, 1.0, &m, &Default::default(), (-1.0, -1.0), &fonts, icons);
            (from.elapsed(), pix)
        };
        let (here, want) = first(&mut Icons::new());
        let (tell, told) = std::sync::mpsc::channel();
        let apart = move || {
            Icons::drawn_apart({
                let tell = tell.clone();
                move || _ = tell.send(())
            })
        };
        let settled = |i: &mut Icons| {
            while told.recv_timeout(std::time::Duration::from_millis(400)).is_ok() {
                i.arrived();
            }
        };
        let mut icons = apart();
        icons.started();
        let (by_threads, _) = first(&mut icons);
        settled(&mut icons);
        assert!(first(&mut icons).1.data() == want.data(), "the same picture in the end");
        let mut icons = apart();
        icons.started();
        start_icons(&m).for_each(|(name, size)| icons.ahead(name, size as u32));
        settled(&mut icons);
        let (ahead, _) = first(&mut icons);
        println!("{} apps, the first start menu: {here:?}, icons apart {by_threads:?}, asked for ahead {ahead:?}", m.apps.len());
    }

    #[test]
    fn pinned_apps_come_first_and_missing_ones_are_skipped() {
        let m = Model {
            apps: vec![app("minos", "Minos"), app("vivaldi-stable", "Vivaldi")].into(),
            pinned: vec!["vivaldi-stable".into(), "ghost".into(), "minos".into()],
            wins: vec![],
            dock: Default::default(),
            clock: String::new(),
            clock_secs: String::new(),
            date: String::new(),
            today: (2026, 1, 1),
            user: String::new(),
            notch_open: false,
            fylgja: Default::default(),
            notch_w: 0.0,
            notch_tab: None,
            notch_focus: None,
            notifs: Default::default(),
            tray: Default::default(),
            addons: vec![],
            now_secs: 0,
            hang: None,
            hibernate: false,
            conf: PanelConf::default(),
            dark: true,
            status: Default::default(),
            proton_vpn: false,
            trash_full: false,
            ask_lit: true,
        };
        let items = dock_items(&m);
        assert_eq!(items.iter().map(|i| i.app_id.as_str()).collect::<Vec<_>>(), vec!["vivaldi-stable", "minos", TRASH_ID]); // the trash is always last
        assert_eq!(items.iter().map(|i| i.part).collect::<Vec<_>>(), [Part::Pinned, Part::Pinned, Part::Trash]);
    }

    #[test]
    fn the_power_choices_cover_what_is_behind_them() {
        // a folder's row behind, the power choices' box over part of it, one choice in the box
        let row = (20.0, 390.0, 280.0, 32.0);
        let power = power_box((262.0, 443.0, 34.0, 34.0), 6, 170.0, (8.0, 3.0, 300.0, 482.0));
        assert_eq!(power, (126.0, 219.0, 170.0, 216.0), "above its button, right edges together");
        let choice = (power.0 + 6.0, power.1 + 6.0 + 5.0 * 34.0, power.2 - 12.0, 34.0);
        let hits = vec![
            StartHit { rect: row, act: StartAct::Folder(5) },
            StartHit { rect: power, act: StartAct::Cover },
            StartHit { rect: choice, act: StartAct::Power(PowerAct::Shutdown) },
        ];
        // on a choice: the choice
        assert!(matches!(start_hit_at(&hits, 200.0, 400.0), Some(StartAct::Power(_))));
        // on the box's own edge, over the folder's row: nothing of the list (before, the folder opened behind the choices)
        assert!(matches!(start_hit_at(&hits, 128.0, 400.0), Some(StartAct::Cover)));
        // beside the box, on the row: the folder as always
        assert!(matches!(start_hit_at(&hits, 60.0, 400.0), Some(StartAct::Folder(5))));
        assert!(start_hit_at(&hits, 5.0, 5.0).is_none());
        // and nothing behind the box is drawn as pointed at
        assert!(!hovered((128.0, 400.0), row, Some(power)));
        assert!(!hovered((200.0, 400.0), row, Some(power)));
        assert!(hovered((60.0, 400.0), row, Some(power)));
        assert!(hovered((200.0, 400.0), row, None), "no choices open: the row as always");
        // a button wider than the choices (a long name in the classic menu) sets their width
        assert_eq!(power_box((100.0, 500.0, 240.0, 38.0), 5, 180.0, (0.0, 0.0, 500.0, 600.0)), (100.0, 310.0, 240.0, 182.0));
    }

    /// Forty apps, twenty of them pinned.
    pub(crate) fn full_model(dark: bool, hang: Option<crate::taskbar::Hang>) -> Model {
        let apps: Vec<App> =
            (0..40).map(|i| App { categories: vec!["Utility".into()], ..app(&format!("a{i:02}"), &format!("App {i:02}")) }).collect();
        Model {
            pinned: (0..20).map(|i| format!("a{i:02}")).collect(),
            apps: apps.into(),
            user: "A name that is longer than most".into(),
            hibernate: true,
            dark,
            hang,
            ..bare_model(PanelConf::default())
        }
    }

    struct Drawn {
        pix: Pixmap,
        simple: bool,
        sp: StartPaint,
    }

    /// One of the menus on a surface of `size` logical pixels, its text `zoom` times as large.
    fn draw_menu(m: &Model, simple: bool, size: (u32, u32), zoom: f32, scrolls: (i32, i32), side: bool, power: bool) -> Drawn {
        let mut pix = Pixmap::new(size.0, size.1).unwrap();
        let (mut icons, away) = (Icons::none(), (-9.0, -9.0));
        thread_local!(static FONTS: Fonts = Fonts::load().expect("fonts"));
        let sp = FONTS.with(|fonts| {
            if simple {
                let v = StartState { scroll: scrolls.0, pin_scroll: scrolls.1, power_open: power, ..Default::default() };
                paint_start(&mut pix, zoom, m, &v, away, fonts, &mut icons)
            } else {
                let cat = side.then_some(0);
                let v = StartState { scroll: scrolls.0, cat, sub_scroll: scrolls.1, power_open: power, ..Default::default() };
                paint_start_folders(&mut pix, zoom, m, &v, away, fonts, &mut icons)
            }
        });
        Drawn { pix, simple, sp }
    }

    /// The letters in the circle beside the name, as on the lock screen: two for a name of two words.
    #[test]
    fn the_start_menus_show_both_initials() {
        if Fonts::load().is_none() {
            return;
        }
        for simple in [true, false] {
            let wide = |user: &str| {
                let m = Model { user: user.into(), ..full_model(true, None) };
                let d = draw_menu(&m, simple, (1280, 800), 1.0, (0, 0), false, false);
                let button = d.sp.hits.iter().find(|h| matches!(h.act, StartAct::TogglePower)).expect("the power button").rect;
                let my = (button.1 + button.3 / 2.0) as u32;
                let is = |x: u32, y: u32, c: Rgba| d.pix.pixel(x, y).is_some_and(|p| (p.red(), p.green(), p.blue()) == (c.0, c.1, c.2));
                let left = (0..1280).find(|&x| is(x, my, paint::accent(255))).expect("the circle");
                let inked: Vec<u32> = (left + 4..left + 24).filter(|&x| (my - 6..my + 6).any(|y| !is(x, y, paint::accent(255)))).collect();
                inked.last().expect("letters") - inked[0]
            };
            let (one, two) = (wide("Example"), wide("Example User"));
            assert!(two > one + 4, "simple {simple}: {two} wide, one letter {one}");
        }
    }

    fn launched(d: &Drawn) -> std::collections::BTreeSet<String> {
        let id = |h: &StartHit| if let StartAct::Launch(id) = &h.act { Some(id.clone()) } else { None };
        d.sp.hits.iter().filter_map(id).collect()
    }

    fn hung(edge: TaskbarEdge, along: f32, inset: f32) -> Option<crate::taskbar::Hang> {
        Some(crate::taskbar::Hang { edge, along, inset })
    }

    const EDGES: [TaskbarEdge; 4] = [TaskbarEdge::Bottom, TaskbarEdge::Top, TaskbarEdge::Left, TaskbarEdge::Right];

    #[test]
    fn every_pin_can_be_reached() {
        if Fonts::load().is_none() {
            return;
        }
        let m = full_model(true, None);
        // on a large screen, one with room for one row of pins, and one with room for a single list
        for size in [(1280, 800), (682, 372), (682, 250)] {
            for simple in [true, false] {
                let first = draw_menu(&m, simple, size, 1.0, (0, 0), false, false);
                let by_pins = first.sp.parts.pins.map_or(0, |(_, most)| most);
                let mut seen = launched(&first);
                for n in 0..=by_pins {
                    seen.extend(launched(&draw_menu(&m, simple, size, 1.0, (0, n), false, false)));
                }
                if by_pins == 0 {
                    (0..=first.sp.max_scroll).for_each(|n| seen.extend(launched(&draw_menu(&m, simple, size, 1.0, (n, 0), false, false))));
                }
                assert!(m.pinned.iter().all(|id| seen.contains(id)), "simple {simple}, {size:?}: {seen:?}");
            }
        }
        assert_eq!(pinned_apps(&m).len(), 20, "the keys reach every favorite too");
    }

    #[test]
    fn a_menu_lies_whole_in_the_free_room() {
        if Fonts::load().is_none() {
            return;
        }
        // (scale 1.5 of 1024x600 is 682x400, less the bar or the taskbar; and larger ones)
        for (size, zoom) in
            [((682, 372), 1.0), ((682, 358), 2.5), ((640, 400), 2.5), ((1366, 728), 1.0), ((1366, 728), 2.5), ((3440, 1400), 1.75)]
        {
            let area = (size.0 as f32, size.1 as f32);
            let hangs = EDGES.into_iter().flat_map(|e| [0.0, 300.0, 9999.0].map(|along| hung(e, along, 12.0)));
            for hang in hangs.chain([None]) {
                let m = full_model(true, hang);
                for (simple, side, power) in [(true, false, false), (true, false, true), (false, true, false), (false, false, true)] {
                    let d = draw_menu(&m, simple, size, zoom, (99, 0), side, power);
                    let (w, h) = (area.0 / zoom, area.1 / zoom);
                    let what = format!("{size:?} x{zoom} {hang:?} simple {simple} side {side} power {power}: {:?}", d.sp.card);
                    let inside = |r: Rect| r.0 >= -0.01 && r.1 >= -0.01 && r.2 > 0.0 && r.0 + r.2 <= w + 0.01 && r.1 + r.3 <= h + 0.01;
                    assert!(inside(d.sp.card), "{what}");
                    let c = d.sp.card;
                    let on_card =
                        |r: Rect| r.0 >= c.0 - 0.01 && r.1 >= c.1 - 0.01 && r.0 + r.2 <= c.0 + c.2 + 0.01 && r.1 + r.3 <= c.1 + c.3 + 0.01;
                    assert!(d.sp.hits.iter().all(|h| on_card(h.rect)), "{what} {:?}", d.sp.hits);
                    assert!(!launched(&d).is_empty() || !simple, "at least one row of apps: {what}");
                    assert!(!side || d.sp.parts.side.is_some_and(inside), "{what}");
                    let choices = d.sp.hits.iter().filter(|h| matches!(h.act, StartAct::Power(_))).count();
                    assert_eq!(choices, if power { power_items(&m).len() } else { 0 }, "{what}");
                }
            }
        }
    }

    #[test]
    fn the_wheel_finds_the_parts_wherever_the_menu_stands() {
        if Fonts::load().is_none() {
            return;
        }
        let size = (1366, 728);
        for hang in EDGES.map(|e| hung(e, 683.0, 0.0)).into_iter().chain([None]) {
            let m = full_model(true, hang);
            let d = draw_menu(&m, true, size, 1.0, (0, 0), false, false);
            let (pins, most) = d.sp.parts.pins.unwrap();
            assert_eq!(most, 2, "20 pins, six in a row, two rows seen");
            let of_pins = |h: &&StartHit| matches!(h.act, StartAct::Launch(_)) && h.rect.3 > 50.0;
            assert!(d.sp.hits.iter().filter(of_pins).all(|h| within((h.rect.0 + 9.0, h.rect.1 + 9.0), pins)));
            let last = d.sp.hits.iter().rfind(|h| matches!(h.act, StartAct::Launch(_))).unwrap();
            assert!(!within((last.rect.0 + 9.0, last.rect.1 + 9.0), pins), "the list below has its own wheel");
            // the open folder's card, and the folder's row in the menu's own
            let d = draw_menu(&m, false, size, 1.0, (99, 0), true, false);
            let (side, card) = (d.sp.parts.side.unwrap(), d.sp.card);
            assert!(card.2 >= side.2 + 300.0, "both cards: {card:?} {side:?}");
            let row = d.sp.hits.iter().find(|h| matches!(h.act, StartAct::Folder(0))).unwrap().rect;
            assert!(!within((row.0 + 9.0, row.1 + 9.0), side) && within((side.0 + 9.0, side.1 + 9.0), side), "{hang:?}");
        }
    }

    #[test]
    fn a_scroll_bar_can_be_seen() {
        if Fonts::load().is_none() {
            return;
        }
        for dark in [true, false] {
            for simple in [true, false] {
                let d = draw_menu(&full_model(dark, None), simple, (1366, 500), 1.0, (0, 0), false, false);
                assert!(d.simple == simple && d.sp.max_scroll > 0);
                // down the right edge of the list, where nothing else is
                let c = d.sp.card;
                let x = (c.0 + c.2 - if simple { 7.5 } else { 5.5 }) as u32;
                let rgb = |x: u32, y: u32| d.pix.pixel(x, y).map(|p| p.demultiply()).map(|p| [p.red(), p.green(), p.blue()]).unwrap();
                let best = (c.1 as u32 + 64..(c.1 + c.3) as u32 - 70)
                    .map(|y| yggdrasil_conf::contrast::ratio(rgb(x, y), rgb(x + 3, y)))
                    .fold(0.0, f32::max);
                assert!(best >= 3.0, "{best:.1} : 1, dark {dark}, simple {simple}");
            }
        }
    }

    #[test]
    fn a_folder_s_sign_can_be_seen_in_every_accent() {
        for (accent, dark) in [("White", false), ("Yellow", false), ("Rosewood", true)] {
            crate::readable::set_accent(accent);
            let ground = tones::at(tones::of(dark).start, 255);
            let mut pix = Pixmap::new(20, 20).unwrap();
            pix.fill(paint::color(ground));
            folder_glyph(&mut pix, 1.0, 0.0, 0.0, ground);
            let c = pix.pixel(9, 9).unwrap();
            let ratio = yggdrasil_conf::contrast::ratio([c.red(), c.green(), c.blue()], [ground.0, ground.1, ground.2]);
            assert!(ratio >= 2.9, "{ratio:.1}:1 for {accent}, dark {dark}");
        }
    }

    #[test]
    fn no_folder_opens_while_the_power_choices_are_up() {
        let folder = StartAct::Folder(3);
        let app = StartAct::Launch("minos".into());
        // as always: the folder under the pointer opens, an app in the list closes it, anything else leaves it
        assert_eq!(folder_after_hover(Some(&folder), false, None, false), Some(3));
        assert_eq!(folder_after_hover(Some(&app), false, Some(3), false), None);
        assert_eq!(folder_after_hover(Some(&app), false, Some(3), true), Some(3), "an app in the open folder's own list");
        assert_eq!(folder_after_hover(None, false, Some(3), false), Some(3));
        // the power choices are up: no folder opens, whatever the pointer passes over
        assert_eq!(folder_after_hover(Some(&folder), true, None, false), None);
        assert_eq!(folder_after_hover(Some(&StartAct::Cover), true, None, false), None);
    }

    #[test]
    fn the_password_box_asks_and_nothing_else_does() {
        assert_eq!(without_app("yggdrasil-polkit", "Authentication required"), "Authentication required");
        assert_eq!(without_app("yggdrasil-installer", "Install"), "Install");
        assert_eq!(without_app("yggdrasil-keyring-sync", "Keyring"), "Keyring");
        assert_eq!(without_app("minos-empty-trash", "Empty Trash"), "Empty Trash");
        assert_eq!(without_app("yggdrasil-polkit", ""), "yggdrasil-polkit");
        assert_eq!(without_app("org.example.Editor", "Notes.txt"), "org.example.Editor");
        assert!(asks("yggdrasil-polkit"));
        for other in ["agora", "yggdrasil-settings", "", "polkit", "Yggdrasil-Polkit"] {
            assert!(!asks(other), "{other}");
        }
    }

    #[test]
    fn an_asking_window_blinks_in_the_highlight_colour() {
        // Yggdrasil's orange (the time zone map's chosen zone), deeper on the light style; the operating system's own if it names one
        assert_eq!(ask_colour(true, None), (255, 140, 50, 255));
        assert_eq!(ask_colour(false, None), (234, 108, 16, 255));
        assert_eq!(ask_colour(true, Some([1, 2, 3])), (1, 2, 3, 255));
        tones::set_scheme("aizome");
        assert_eq!(ask_colour(true, Some([1, 2, 3])), (235, 97, 1, 255), "a scheme has its own");
        tones::set_scheme("");
        // behind the icon, as wide as the pointer's own highlight there, and nowhere else
        let mut pix = Pixmap::new(80, 80).unwrap();
        paint_ask(&mut pix, (14.0, 14.0, 52.0, 52.0), 1.0, ask_colour(true, None));
        let at = |x: u32, y: u32| pix.pixel(x, y).map(|c| (c.red(), c.green(), c.blue(), c.alpha())).unwrap();
        assert_eq!(at(40, 40), (255, 140, 50, 255));
        assert_eq!(at(40, 16), (255, 140, 50, 255));
        assert_eq!(at(4, 4).3, 0);
        assert_eq!(at(14, 14).3, 0, "rounded: the corner stays clear");
    }

    #[test]
    fn looks_follow_style_and_opacity() {
        let dark = look(ColorMode::Theme, 69, true);
        let light = look(ColorMode::Theme, 69, false);
        assert!(dark.bg.2 < 60 && light.bg.0 > 200); // dark vs light base
        assert!(dark.text.0 > 200 && light.text.0 < 60); // text flips
        assert_eq!(look(ColorMode::Theme, 100, true).bg.3, 255);
        let clear = look(ColorMode::Neutral, 0, true);
        assert_eq!((clear.bg.3, clear.border.3), (0, 0)); // invisible shelf, no edge line
        assert!(look(ColorMode::Theme, 69, true).bg.2 > look(ColorMode::Neutral, 69, true).bg.2);
        // purple tint vs plain
        assert!(dark.border.0 > 200 && light.border.0 < 60, "a light edge on dark, a dark one on light");
    }

    #[test]
    fn a_chosen_row_of_the_start_menu_stands_out_and_can_be_read() {
        for dark in [true, false] {
            let p = start_pal(dark);
            let ratio = |a: Rgba, b: Rgba| yggdrasil_conf::contrast::ratio([a.0, a.1, a.2], [b.0, b.1, b.2]);
            assert!(ratio(p.text, p.select) >= yggdrasil_conf::contrast::STATUS, "dark {dark}");
            assert!(ratio(p.select, p.bg) >= 1.2, "dark {dark}: {:?} on {:?}", p.select, p.bg);
        }
    }

    /// A model with nothing in it but a clock, for drawing the bar.
    fn bare_model(conf: PanelConf) -> Model {
        Model {
            apps: Default::default(),
            pinned: vec![],
            wins: vec![],
            dock: Default::default(),
            clock: "12:34".into(),
            clock_secs: "12:34:56".into(),
            date: "Wed Dec 2".into(),
            today: (2026, 12, 2),
            user: String::new(),
            notch_open: false,
            fylgja: Default::default(),
            notch_w: 0.0,
            notch_tab: None,
            notch_focus: None,
            notifs: Default::default(),
            tray: Default::default(),
            addons: vec![],
            now_secs: 0,
            hang: None,
            hibernate: false,
            conf,
            dark: true,
            status: Default::default(),
            proton_vpn: false,
            trash_full: false,
            ask_lit: false,
        }
    }

    /// The bar drawn as the panel draws it for `conf` on a screen of scale 1 (`bar_h` tall, `paint::zoom` times its units),
    /// and the place of its clock pill (the date and time).
    fn draw_bar(conf: PanelConf, fonts: &Fonts) -> (Pixmap, (f32, f32, f32, f32)) {
        let m = bare_model(conf);
        let mut icons = Icons::new();
        let mut pix = Pixmap::new(1600, bar_h(&conf)).unwrap();
        let hits = paint_bar(&mut pix, paint::zoom(&conf), false, &m, fonts, &mut icons, None, &mut Fold::default());
        let clock = hits.iter().find(|h| h.action == Action::Clock).expect("the clock pill").rect;
        (pix, clock)
    }

    /// The clock's lettering in its pill: how tall and how wide it is, and how much ink it took (each pixel by how much lighter
    /// than the pill it is: a size of its own, as the letters' area, that the edges' anti-aliasing hardly sways).
    fn ink(pix: &Pixmap, r: (f32, f32, f32, f32)) -> (u32, u32, f64) {
        let (mut top, mut bottom, mut left, mut right, mut mass) = (u32::MAX, 0, u32::MAX, 0, 0.0);
        for y in 0..pix.height() {
            for x in (r.0.max(0.0) as u32)..((r.0 + r.2) as u32).min(pix.width()) {
                // light text over the dark pill (premultiplied: the pill's own red is under 20)
                let red = pix.pixel(x, y).unwrap().red();
                if red > 40 {
                    mass += f64::from(red - 40);
                    top = top.min(y);
                    bottom = bottom.max(y);
                    left = left.min(x);
                    right = right.max(x);
                }
            }
        }
        assert!(top <= bottom, "no text in the clock pill");
        (bottom - top + 1, right - left + 1, mass)
    }

    #[test]
    fn the_bars_text_is_drawn_bigger_with_the_text_size() {
        let Some(fonts) = Fonts::load() else { return };
        let normal = PanelConf::default();
        let big = PanelConf { text_scale: 150, ..PanelConf::default() };
        assert_eq!((bar_h(&normal), bar_h(&big)), (28, 42), "the bar grows with its text");
        let (pix1, clock1) = draw_bar(normal, &fonts);
        let (pix2, clock2) = draw_bar(big, &fonts);
        let (h1, w1, m1) = ink(&pix1, clock1);
        let (h2, w2, m2) = ink(&pix2, clock2);
        let near = |k: f64, by: f64| (k - 1.5).abs() <= by;
        assert!(near(f64::from(w2) / f64::from(w1), 0.06), "the clock's lettering is {w1} then {w2} pixels wide: not 1.5 times");
        assert!(near((m2 / m1).sqrt(), 0.08), "its ink grew {:.2} times: letters 1.5 times as big take 2.25 times the ink", m2 / m1);
        // a few rows tall, where one row of anti-aliasing counts for much
        assert!(near(f64::from(h2) / f64::from(h1), 0.25), "the clock's lettering is {h1} then {h2} pixels tall: not 1.5 times");
        assert!((clock2.2 / clock1.2 - 1.5).abs() < 0.05, "its pill grows with it");
        // past the panel's limit it stops growing (the egui apps go on)
        let huge = PanelConf { text_scale: 250, ..PanelConf::default() };
        assert_eq!(bar_h(&huge), (28.0 * yggdrasil_conf::PANEL_ZOOM_MAX).round() as u32);
    }

    /// A model with these apps installed, the first `pinned` of them in the dock.
    fn docked(apps: usize, pinned: usize) -> Model {
        let mut m = crate::quick::tests_model();
        let ids: Vec<String> = (0..apps).map(|i| format!("app{i}")).collect();
        *m.apps = ids.iter().map(|id| app(id, id)).collect();
        m.pinned = ids[..pinned].to_vec();
        m
    }

    #[test]
    fn a_dragged_app_is_shown_where_it_would_go() {
        let mut m = docked(3, 2);
        let shown = |m: &Model| dock_items(m).into_iter().map(|it| (it.app_id, it.part)).collect::<Vec<_>>();
        let held = |id: &str, slot| Some(Held { id: id.into(), slot });
        let pinned = |ids: &[&str]| {
            let apps = ids.iter().map(|id| (id.to_string(), Part::Pinned));
            apps.chain([(TRASH_ID.to_string(), Part::Trash)]).collect::<Vec<_>>()
        };
        for (id, slot, want) in [
            ("app2", Some(1), &["app0", "app2", "app1"][..]),
            ("app0", Some(1), &["app1", "app0"]),
            ("app0", None, &["app0", "app1"]),
            ("not installed", Some(0), &["app0", "app1"]),
        ] {
            m.dock.held = held(id, slot);
            assert_eq!(shown(&m), pinned(want), "{id} at {slot:?}");
        }
        assert_eq!(m.pinned, ["app0", "app1"], "nothing is pinned before it is let go");
    }

    /// The shelf, the lines and what can be clicked are where the layout says, on every edge, also when the icons got smaller; beside
    /// the shelf nothing is drawn.
    #[test]
    fn the_dock_is_drawn_where_its_layout_has_it() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::none();
        use yggdrasil_conf::DockPos;
        for dock_pos in [DockPos::Bottom, DockPos::Left, DockPos::Right] {
            for (pinned, s) in [(3, 1.0), (30, 1.0), (30, 1.5)] {
                let mut m = docked(pinned, pinned);
                m.conf = PanelConf { dock_pos, dock_opacity: 100, ..m.conf };
                let items = dock_items(&m);
                let layout = dock_layout(&m, &items, 1000);
                let (w, h) = layout.size();
                let mut pix = Pixmap::new((w as f32 * s) as u32, (h as f32 * s) as u32).unwrap();
                let hits = paint_dock(&mut pix, s, &m, &items, &layout, &fonts, &mut icons, None);
                let what = format!("{pinned} apps on the {dock_pos:?} at {s}");
                assert_eq!(hits.len(), pinned + 1, "{what}");
                for (place, _) in layout.places() {
                    let (x, y, w, h) = layout.icon(place);
                    let over = hits.iter().position(|hit| hit.contains((x + w / 2.0) * s, (y + h / 2.0) * s));
                    assert_eq!(over, Some(place), "{what}");
                }
                let at = |x: f32, y: f32| pix.pixel((x * s) as u32, (y * s) as u32).unwrap();
                let (sx, sy, sw, sh) = layout.shelf();
                let ground = if dock_pos.vertical() { at(sx + sw / 2.0, sy + 6.0) } else { at(sx + 6.0, sy + sh / 2.0) };
                assert_eq!(ground.alpha(), 255, "{what}: the shelf");
                for (x, y, w, h) in layout.lines() {
                    assert_ne!(at(x + w / 2.0, y + h / 2.0), ground, "{what}: the line");
                }
                for (x, y) in
                    [(1.0, h as f32 / 2.0), (w as f32 - 1.0, h as f32 / 2.0), (w as f32 / 2.0, 1.0), (w as f32 / 2.0, h as f32 - 1.0)]
                {
                    let on = x >= sx && x < sx + sw && y >= sy && y < sy + sh;
                    assert_eq!(at(x, y).alpha() > 0, on, "{what}: {x}, {y} and the shelf {:?}", layout.shelf());
                }
            }
        }
    }

    /// The time this thread has had a processor for: waiting for one does not count.
    fn cpu_time() -> std::time::Duration {
        let t = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
        std::time::Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    }

    /// The dock's icons at their largest, on a screen of scale 2: a picture for each frame of a fast screen. (Measured without
    /// optimization it says nothing.)
    #[test]
    fn a_frame_of_the_growing_dock_is_drawn_fast() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::none();
        let mut m = docked(24, 24);
        m.conf.dock_grow = 200;
        let mut picture = Pixmap::new(176, 176).unwrap();
        picture.fill(paint::color((200, 40, 40, 255)));
        for name in (0..24).map(|i| format!("app{i}")).chain(["user-trash".to_string()]) {
            icons.put(&name, 176, picture.clone());
        }
        let items = dock_items(&m);
        let rest = dock_layout(&m, &items, 2560);
        let (w, h) = rest.size();
        let (t0, frames) = (std::time::Instant::now(), 60);
        let mut growth = dock::Growth::none(t0);
        let open = t0 + std::time::Duration::from_secs(1);
        let mut took = vec![];
        for frame in 0..frames {
            growth.follow(Some(100.0 + 18.0 * frame as f32), t0);
            let from = cpu_time();
            let layout = rest.clone().grown(&growth, open);
            let mut pix = Pixmap::new(w * 2, h * 2).unwrap();
            let hits = paint_dock(&mut pix, 2.0, &m, &items, &layout, &fonts, &mut icons, None);
            took.push(cpu_time() - from);
            assert_eq!(hits.len(), 25);
        }
        took.sort();
        // (1.8 ms on the computer this was written on, 3.3 ms there while every core was busy: its cores then run slower and are
        // shared. The quarter that went fastest has to fit well into a frame of a 144 Hz screen, 6.9 ms, on such a computer too)
        let quick = took[frames / 4];
        eprintln!("the growing dock: {quick:?} a frame ({} x {})", w * 2, h * 2);
        assert!(cfg!(debug_assertions) || quick < std::time::Duration::from_millis(6), "{took:?}");
    }

    /// The line between two parts of the dock is to be seen on the shelf at least as well as the shelf's own edge, whatever wallpaper
    /// shows through it.
    #[test]
    fn the_line_in_the_dock_is_seen_on_every_wallpaper() {
        let over = |c: Rgba, on: [u8; 3]| {
            let a = f32::from(c.3) / 255.0;
            [(c.0, on[0]), (c.1, on[1]), (c.2, on[2])].map(|(c, on)| (f32::from(c) * a + f32::from(on) * (1.0 - a)).round() as u8)
        };
        for s in &yggdrasil_conf::scheme::SCHEMES {
            tones::set_scheme(s.id);
            for (dark, mode) in
                [(true, ColorMode::Theme), (true, ColorMode::Neutral), (false, ColorMode::Theme), (false, ColorMode::Neutral)]
            {
                for wall in [[0; 3], [255; 3], [128; 3], [200, 40, 40], [40, 90, 200]] {
                    crate::under::set(Under { dark: wall, bright: wall });
                    let lk = look(mode, PanelConf::default().dock_opacity, dark);
                    let ground = over(lk.bg, wall);
                    let [line, edge] = [lk.line, lk.border].map(|c| yggdrasil_conf::contrast::ratio(over(c, ground), ground));
                    assert!(line >= 1.4 && line >= edge, "{}, dark {dark}, on {wall:?}: {line:.2}:1, the edge {edge:.2}:1", s.id);
                }
            }
        }
        tones::set_scheme("");
    }

    /// Text and dim text on the bar and the dock, over a dark, a bright and a striped picture and one of each accent's kind, in every
    /// scheme and style, with and without the tint, at every opacity: 4.5:1 on the darkest and on the brightest of it.
    #[test]
    fn the_text_on_a_shelf_reads_over_every_wallpaper() {
        use yggdrasil_conf::contrast::{ratio, STATUS};
        let one = |c| Under { dark: c, bright: c };
        let walls = [one([0; 3]), one([255; 3]), one([118; 3]), one([200, 40, 40]), one([250, 210, 80]), Under::NOTHING, Under::ANYTHING];
        let rgb = |c: Rgba| [c.0, c.1, c.2];
        for s in &yggdrasil_conf::scheme::SCHEMES {
            tones::set_scheme(s.id);
            for (dark, mode) in
                [(true, ColorMode::Theme), (true, ColorMode::Neutral), (false, ColorMode::Theme), (false, ColorMode::Neutral)]
            {
                for (under, opacity) in walls.iter().flat_map(|u| (0..=100).map(move |o| (*u, o))) {
                    crate::under::set(under);
                    let lk = look(mode, opacity, dark);
                    let asked = (opacity as f32 * 2.55).round() as u8;
                    let what = format!("{}, dark {dark}, {opacity} % over {under:?}: {lk:?}", s.id);
                    assert!(lk.bg.3 >= asked, "{what}");
                    // what the person chose stands where one text reads on all of it, and a shelf that is off stays off
                    assert!(lk.bg.3 == asked || opacity > 0 && under == Under::ANYTHING, "{what}");
                    if (opacity, under) == (0, Under::ANYTHING) {
                        continue;
                    }
                    for back in under.behind(lk.bg) {
                        assert!(ratio(rgb(lk.text), back) >= STATUS && ratio(rgb(lk.dim), back) >= STATUS, "{what} on {back:?}");
                    }
                    // the dim text is on the same side as the text, and never the stronger one
                    let light = |c: Rgba| yggdrasil_conf::contrast::luminance(rgb(c));
                    let back = light((under.behind(lk.bg)[0][0], under.behind(lk.bg)[0][1], under.behind(lk.bg)[0][2], 255));
                    assert_eq!(light(lk.text) > back, light(lk.dim) > back, "{what}");
                    assert!((light(lk.text) - back).abs() + 0.001 >= (light(lk.dim) - back).abs(), "{what}");
                }
            }
        }
        // the usual look stays as it was where it can be read, and as it comes the shelf is never denser than it was chosen
        tones::set_scheme("");
        crate::under::set(Under::NOTHING);
        assert_eq!((look(ColorMode::Theme, 69, true).text, look(ColorMode::Theme, 69, true).dim), {
            let t = tones::of(true);
            (t.shelf_text, t.shelf_dim)
        });
        crate::under::set(Under::ANYTHING);
        for dark in [true, false] {
            assert_eq!(look(ColorMode::Theme, PanelConf::default().bar_opacity, dark).bg.3, 176, "dark {dark}");
        }
        crate::under::set(Under::NOTHING);
    }

    /// With high contrast every colour pair the bar, dock, start menu, calendar and pop-ups draw meets the levels the egui apps'
    /// high contrast is held to (`yggdrasil_conf::contrast`, the same check as yggdrasil-ui's test), and the bar's pills are
    /// opaque black even when the bar is set fully see-through.
    #[test]
    fn high_contrast_meets_the_contrast_levels() {
        use yggdrasil_conf::contrast::{ratio, LINES, STATUS, TEXT};
        let rgb = |c: Rgba| [c.0, c.1, c.2];
        let at = |a: Rgba, b: Rgba, min: f32, what: &str| {
            assert!(b.3 == 255, "{what}: the background must be opaque to be counted on");
            let r = ratio(rgb(a), rgb(b));
            assert!(r >= min, "{what} is {r:.2}:1, under {min}:1");
        };
        let conf = PanelConf { high_contrast: true, bar_opacity: 0, dock_opacity: 0, ..PanelConf::default() };
        paint::set_access(&conf);
        assert!(paint::high_contrast());
        for (mode, dark) in [(ColorMode::Theme, true), (ColorMode::Neutral, false)] {
            let lk = look(mode, 0, dark);
            for (bg, name) in [(lk.bg, "bar"), (lk.hover, "bar under the pointer")] {
                at(lk.text, bg, TEXT, &format!("text on the {name}"));
                at(lk.dim, bg, TEXT, &format!("dim text on the {name}"));
            }
            at(lk.border, lk.bg, LINES, "the dock's edge");
            at(lk.line, lk.bg, LINES, "the line between two parts of the dock");
            // the add-ons' warnings on a pill
            at((240, 96, 96, 255), lk.bg, STATUS, "an add-on's alert");
            at((232, 176, 72, 255), lk.bg, STATUS, "an add-on's warning");
            let p = start_pal(dark);
            for (bg, name) in
                [(p.bg, "start menu"), (p.field, "search field"), (p.hover, "row under the pointer"), (p.select, "chosen row")]
            {
                at(p.text, bg, TEXT, &format!("start menu text on the {name}"));
            }
            for (bg, name) in [(p.bg, "start menu"), (p.field, "search field")] {
                at(p.dim, bg, TEXT, &format!("start menu dim text on the {name}"));
                at(p.border, bg, LINES, &format!("start menu lines on the {name}"));
            }
        }
        // the accent as the panel draws it (lit desktop, unread count, focus rings): readable on black, and what is on it
        for a in [[0x7c, 0x54, 0xd6], [0x65, 0x00, 0x0b], [255, 255, 255], [255, 230, 0], [128, 128, 128], [0, 0, 0]] {
            let c = paint::hc_accent(a);
            let accent = (c[0], c[1], c[2], 255);
            at(accent, (0, 0, 0, 255), TEXT, &format!("the accent {a:?} on black"));
            at(accent, paint::HC_TILE, TEXT, &format!("the accent {a:?} on a tile"));
            at(paint::hc_on_accent(c), accent, TEXT, &format!("text on the accent {a:?}"));
            at(paint::HC_TEXT, paint::hc_select_for(c), TEXT, &format!("text on a row chosen in {a:?}"));
        }
        // the pop-ups, Fylgja and the volume pill: black cards
        for (bg, name) in [((0, 0, 0, 255), "card"), (paint::HC_TILE, "tile"), (paint::HC_HOVER, "card under the pointer")] {
            at(paint::HC_TEXT, bg, TEXT, &format!("text on a {name}"));
            at(paint::HC_DIM, bg, TEXT, &format!("dim text on a {name}"));
            at(paint::HC_LINE, bg, LINES, &format!("lines on a {name}"));
        }
        // and drawn: the clock pill is opaque black with white lettering though the bar is set to 0 % opacity
        if let Some(fonts) = Fonts::load() {
            let (pix, clock) = draw_bar(conf, &fonts);
            let inside = pix.pixel((clock.0 + 4.0) as u32, (clock.1 + clock.3 / 2.0) as u32).unwrap();
            assert_eq!((inside.red(), inside.green(), inside.blue(), inside.alpha()), (0, 0, 0, 255), "the pill is black");
            let brightest = (clock.0 as u32..(clock.0 + clock.2) as u32)
                .flat_map(|x| (0..pix.height()).map(move |y| (x, y)))
                .map(|(x, y)| pix.pixel(x, y).unwrap().demultiply())
                .filter(|p| p.alpha() == 255)
                .map(|p| (p.red(), p.green(), p.blue(), 255))
                .max_by_key(|p| p.0 as u32 + p.1 as u32 + p.2 as u32)
                .unwrap();
            at(brightest, (0, 0, 0, 255), TEXT, "the clock's lettering on its pill");
        }
        paint::set_access(&PanelConf::default());
    }
}
