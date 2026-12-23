//! What the bar and the dock show and where things are: pure layout and drawing, no Wayland.

use resvg::tiny_skia::Pixmap;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1;

use crate::apps::{self, App};
use crate::paint::{self, Fonts, Icons, Rgba};
use yggdrasil_conf::{ColorMode, DockPos, PanelConf, TaskbarEdge};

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
}

/// Dark or light, tinted with the accent ("theme") or plain ("neutral"), at an opacity
/// from 0 (nothing but the content) to 100. The default is Minos's near-black over the wallpaper. With high contrast (Settings >
/// Accessibility): opaque black whatever the style and opacity (text over a wallpaper has no contrast to count on), white
/// text, the dim text and lines light enough to meet the levels of `yggdrasil_conf::contrast`.
pub fn look(mode: ColorMode, opacity: u32, dark: bool) -> Look {
    if paint::high_contrast() {
        return Look { bg: (0, 0, 0, 255), border: paint::HC_LINE, text: paint::HC_TEXT, dim: paint::HC_DIM, hover: paint::HC_HOVER };
    }
    let (r, g, b) = match (mode, dark) {
        (ColorMode::Theme, true) => (18, 11, 30),
        (ColorMode::Theme, false) => (240, 234, 252),
        (ColorMode::Neutral, true) => (22, 22, 26),
        (ColorMode::Neutral, false) => (246, 246, 249),
    };
    let alpha = (opacity.min(100) as f32 * 2.55).round() as u8;
    // The edge line fades with the shelf, and is gone when the shelf is.
    let edge = alpha.min(40) / 2 + if alpha > 0 { 6 } else { 0 };
    if dark {
        Look {
            bg: (r, g, b, alpha),
            border: (255, 255, 255, edge),
            text: (236, 230, 248, 255),
            dim: (178, 168, 200, 255),
            hover: (255, 255, 255, 34),
        }
    } else {
        Look { bg: (r, g, b, alpha), border: (0, 0, 0, edge), text: (28, 22, 44, 255), dim: (96, 88, 120, 255), hover: (0, 0, 0, 30) }
    }
}

pub const BAR_H: u32 = 28;

/// The bar's height for `c`: `BAR_H`, grown with the text size (Settings > Accessibility; the bar is drawn `paint::zoom` times
/// bigger, pills, text and icons alike).
pub fn bar_h(c: &PanelConf) -> u32 {
    (BAR_H as f32 * paint::zoom(c)).round() as u32
}
const GAP: f32 = 10.0;
const PAD_X: f32 = 14.0;
const PAD_TOP: f32 = 9.0;

/// The dock's height for an icon size: the icon, padding above and room for the running dot below.
pub fn dock_h(icon: u32) -> u32 {
    icon + 24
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

    /// Ask, once per app id, which Steam game the window's program is when no desktop entry matches its app id.
    pub fn look_up_game(&mut self, apps_list: &[App]) {
        if self.app_id.is_empty() || self.steam_for == self.app_id {
            return;
        }
        self.steam_for = self.app_id.clone();
        self.steam = None;
        if apps::for_app_id(apps_list, &self.app_id).is_none() && apps::steam_game(&self.app_id).is_none() {
            self.steam = crate::wm::steam_game_of(&self.app_id);
        }
    }
}

/// A window's desktop entry: by its app id, else by the Steam game its program is.
pub fn app_of<'a>(apps_list: &'a [App], w: &Win) -> Option<&'a App> {
    apps::for_app_id(apps_list, &w.app_id).or_else(|| w.steam.as_ref().and_then(|_| apps::for_app_id(apps_list, &w.match_id())))
}

pub struct Model {
    pub apps: Vec<App>,
    pub pinned: Vec<String>,
    pub wins: Vec<Win>,
    /// The time (24 hours) and the date ("Sun 19 Dec").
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
    /// Desktops, network and Bluetooth, read in the background.
    pub status: crate::status::Status,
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
    /// The section title the keyboard focus is on, ringed in the accent (only once a key was used in the notch).
    pub notch_focus: Option<usize>,
    /// The notifications kept until opened or cleared, and how the list is opened out.
    pub notifs: crate::notify::Store,
    /// Apps' notification-area icons (the tray), as the StatusNotifierWatcher lists them.
    pub tray: Vec<crate::tray::TrayItem>,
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
    Notch,
    /// One of Fylgja's section titles in the bar, by index.
    NotchSection(usize),
    Network,
    /// The log-out / restart / shut-down countdown: do it now, or not at all.
    ConfirmNow,
    ConfirmCancel,
    Bluetooth,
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
    /// The chevron beside the tray icons: the ones that are hidden, or that had no room beside the notch (their keys).
    TrayMore(Vec<String>),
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
    /// One of quick settings' dots: the page of tiles, and whether it is the one shown.
    QuickPage(usize, bool),
    /// A screen reader moved one of quick settings' sliders up or down by this many percent, or set it to a level.
    SlideBy(crate::fylgja::Slider, i32),
    SlideTo(crate::fylgja::Slider, u32),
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
/// the operating system's (`os`) or Yggdrasil's orange, a little deeper on the light style.
pub fn ask_colour(dark: bool, os: Option<[u8; 3]>) -> paint::Rgba {
    match os {
        Some([r, g, b]) => (r, g, b, 255),
        None if dark => (255, 140, 50, 255),
        None => (234, 108, 16, 255),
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
    /// Indices into Model::wins.
    pub wins: Vec<usize>,
    pub pinned: bool,
    pub active: bool,
}

/// Pinned apps first (in order), then every other running app, one icon per app.
pub fn dock_items(m: &Model) -> Vec<DockItem> {
    let mut items: Vec<DockItem> = vec![];
    for id in &m.pinned {
        let app = m.apps.iter().find(|a| &a.id == id);
        let Some(app) = app else { continue };
        items.push(DockItem {
            app_id: app.id.clone(),
            name: app.name.clone(),
            icon: app.icon.clone(),
            wins: vec![],
            pinned: true,
            active: false,
        });
    }
    for (i, w) in m.wins.iter().enumerate().filter(|(_, w)| w.listed()) {
        let app = app_of(&m.apps, w);
        let id = app.map(|a| a.id.clone()).unwrap_or_else(|| w.match_id());
        let pos = items.iter().position(|it| it.app_id == id).unwrap_or_else(|| {
            items.push(DockItem {
                app_id: id.clone(),
                name: app.map(|a| a.name.clone()).unwrap_or_else(|| w.app_id.clone()),
                icon: app.map(|a| a.icon.clone()).unwrap_or_else(|| apps::fallback_icon(&w.match_id())),
                wins: vec![],
                pinned: false,
                active: false,
            });
            items.len() - 1
        });
        items[pos].wins.push(i);
        if w.active() {
            items[pos].active = true;
        }
    }
    // The trash sits at the right end, like on a Mac and in Windows' recycle bin.
    items.push(DockItem {
        app_id: TRASH_ID.into(),
        name: "Trash".into(),
        icon: if m.trash_full { "user-trash-full" } else { "user-trash" }.into(),
        wins: vec![],
        pinned: true,
        active: false,
    });
    items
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

/// Which dock slot (an index into `dock_items`) is under `along`, the pointer's place along the dock in logical pixels.
pub fn dock_slot(along: f32, icon: u32) -> usize {
    ((along - PAD_X + GAP / 2.0) / (icon as f32 + GAP)).floor().max(0.0) as usize
}

/// The pinned list with `id` moved to where the pinned app `shown[slot]` is now (`shown`: the pinned apps the dock shows, in
/// order; a pinned app that is not installed is not shown but keeps its place in the list). A slot past the last shown app
/// means the last one.
pub fn reorder_pinned(pinned: &[String], shown: &[String], id: &str, slot: usize) -> Vec<String> {
    let Some(target) = shown.get(slot.min(shown.len().saturating_sub(1))) else { return pinned.to_vec() };
    let (Some(from), Some(to)) = (pinned.iter().position(|p| p == id), pinned.iter().position(|p| p == target)) else {
        return pinned.to_vec();
    };
    if from == to {
        return pinned.to_vec();
    }
    let mut out = pinned.to_vec();
    let moved = out.remove(from);
    out.insert(to, moved);
    out
}

/// The dock's size in logical pixels for the current items: wide on the bottom, tall on a side.
pub fn dock_size(items: &[DockItem], icon: u32, pos: DockPos) -> (u32, u32) {
    let n = items.len().max(1) as f32;
    let len = (PAD_X * 2.0 + n * icon as f32 + (n - 1.0) * GAP).ceil() as u32;
    if pos.vertical() {
        (dock_h(icon), len)
    } else {
        (len, dock_h(icon))
    }
}

pub fn app_name_for_bar(m: &Model) -> String {
    match m.wins.iter().find(|w| w.listed() && w.active()) {
        Some(w) => app_of(&m.apps, w).map(|a| a.name.clone()).unwrap_or_else(|| w.app_id.clone()),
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
    let nw = if m.notch_open { m.notch_w * s } else { 150.0 * s };
    let nx = (w - nw) / 2.0;
    let cy_tab = h / 2.0;
    // drawn from above the edge so the top corners are square and the bottom ones round
    let th = if m.notch_open { h } else { py + ph };
    paint::fill_rounded(pix, nx, -12.0 * s, nw, 12.0 * s + th, if m.notch_open { 0.0 } else { 10.0 * s }, (0, 0, 0, 255));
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
                paint::fill_rounded(pix, x - 9.0 * s, cy_tab - 10.0 * s, widths[i] + 18.0 * s, 20.0 * s, 10.0 * s, (255, 255, 255, 30));
            } else if hover == Some(base + hits.len()) {
                paint::fill_rounded(pix, x - 9.0 * s, cy_tab - 10.0 * s, widths[i] + 18.0 * s, 20.0 * s, 10.0 * s, (255, 255, 255, 14));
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
                    paint::accent(255),
                );
            }
            let col = if i == sel { (255, 255, 255, 255) } else { paint::hc_or((150, 150, 165, 255), paint::HC_DIM) };
            paint::draw_text(pix, &fonts.bold, 11.5 * s, x, cy_tab, col, n);
            hits.push(Hit { rect, action: Action::NotchSection(i) });
            x += widths[i] + gap;
        }
    }
    hits.push(Hit { rect: (nx, 0.0, nw, h), action: Action::Notch });
    hits
}

/// The top bar: no strip of its own, just pills over the wallpaper (their backdrop is the bar's
/// opacity setting; 0 leaves floating text), a black tab in the middle where the notch will open.
pub fn paint_bar(pix: &mut Pixmap, s: f32, slim: bool, m: &Model, fonts: &Fonts, icons: &mut Icons, hover: Option<usize>) -> Vec<Hit> {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    pix.fill(paint::color((0, 0, 0, 0)));
    let lk = look(m.conf.bar_color, m.conf.bar_opacity, m.dark);
    let cy = h / 2.0;
    let ph = 22.0 * s;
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
        // The tiling screen's bar: the focused app on the left and the clock in the middle.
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
        return hits;
    }

    // ---- left: the start button, the desktops, the focused app's name
    let mut x = 8.0 * s;
    let lw = 30.0 * s;
    pill(pix, x, lw);
    if lit(&hits) {
        paint::fill_rounded(pix, x, py, lw, ph, r, lk.hover);
    }
    let isz = (15.0 * s) as u32;
    if let Some(ic) = icons.get_svg("logo-solid", include_str!("../assets/logo-solid.svg"), isz, lk.text) {
        paint::draw_pixmap(pix, ic, (x + (lw - isz as f32) / 2.0) as i32, (cy - isz as f32 / 2.0).round() as i32);
    }
    hits.push(Hit { rect: (x, 0.0, lw, h), action: Action::Logo });
    x += lw + 6.0 * s;

    let n = m.status.desktops.len().max(1);
    let slot = 22.0 * s;
    let can_add = n < crate::status::MAX_DESKTOPS;
    let wpw = 4.0 * s * 2.0 + slot * (n as f32 + if can_add { 1.0 } else { 0.0 });
    pill(pix, x, wpw);
    let mut sx = x + 4.0 * s;
    for i in 0..n {
        let current = i == m.status.current.min(n - 1);
        if current {
            paint::fill_rounded(pix, sx + 1.0 * s, py + 2.0 * s, slot - 2.0 * s, ph - 4.0 * s, 5.0 * s, paint::accent(255));
        } else if lit(&hits) {
            paint::fill_rounded(pix, sx + 1.0 * s, py + 2.0 * s, slot - 2.0 * s, ph - 4.0 * s, 5.0 * s, lk.hover);
        }
        let label = (i + 1).to_string();
        let tw = paint::text_width(&fonts.bold, 12.0 * s, &label);
        paint::draw_text(pix, &fonts.bold, 12.0 * s, sx + (slot - tw) / 2.0, cy, if current { paint::on_accent() } else { lk.dim }, &label);
        hits.push(Hit { rect: (sx, 0.0, slot, h), action: Action::Workspace(i) });
        sx += slot;
    }
    if can_add {
        if lit(&hits) {
            paint::fill_rounded(pix, sx + 1.0 * s, py + 2.0 * s, slot - 2.0 * s, ph - 4.0 * s, 5.0 * s, lk.hover);
        }
        let tw = paint::text_width(&fonts.bold, 14.0 * s, "+");
        paint::draw_text(pix, &fonts.bold, 14.0 * s, sx + (slot - tw) / 2.0, cy, lk.dim, "+");
        hits.push(Hit { rect: (sx, 0.0, slot, h), action: Action::NewWorkspace });
    }
    x += wpw + 6.0 * s;

    // The focused app's name; it gives way to the notch when the screen is narrow.
    let name = app_name_for_bar(m);
    let nw = paint::text_width(&fonts.bold, 12.5 * s, &name) + 20.0 * s;
    if x + nw < (w - 150.0 * s) / 2.0 - 8.0 * s {
        pill(pix, x, nw);
        paint::draw_text(pix, &fonts.bold, 12.5 * s, x + 10.0 * s, cy, lk.text, &name);
    }

    // An add-on's pill: its text (and icon), red or amber when it says something needs attention.
    let addon_pill = |pix: &mut Pixmap, icons: &mut Icons, hits: &mut Vec<Hit>, rx: &mut f32, i: usize, a: &crate::addons::View| {
        if a.off || (a.text.is_empty() && a.icon.is_empty()) {
            return;
        }
        let text = a.display(m.now_secs);
        let isz = (14.0 * s) as u32;
        let icon_w = if a.icon.is_empty() {
            0.0
        } else if text.is_empty() {
            isz as f32
        } else {
            isz as f32 + 6.0 * s
        };
        // a ring (how far a limit is used, say) after the icon, before the text
        let ring_w = if a.ring.is_some() { isz as f32 + 6.0 * s } else { 0.0 };
        let aw = paint::text_width(&fonts.regular, 12.0 * s, &text) + 20.0 * s + icon_w + ring_w;
        *rx -= aw;
        pill(pix, *rx, aw);
        if hover == Some(hits.len()) {
            paint::fill_rounded(pix, *rx, py, aw, ph, r, lk.hover);
        }
        let col = match a.level {
            crate::addons::Level::Alert => (240, 96, 96, 255),
            crate::addons::Level::Warn => (232, 176, 72, 255),
            crate::addons::Level::Ok => lk.text,
        };
        if !a.icon.is_empty() {
            if let Some(ic) = icons.get_tinted(&a.icon, isz, lk.text) {
                paint::draw_pixmap(pix, ic, (*rx + 10.0 * s) as i32, (cy - isz as f32 / 2.0).round() as i32);
            }
        }
        if let Some(p) = a.ring {
            let (rcx, rr) = (*rx + 10.0 * s + icon_w + isz as f32 / 2.0, isz as f32 / 2.0 - 1.5 * s);
            paint::stroke_arc(pix, rcx, cy, rr, 2.2 * s, 1.0, (lk.text.0, lk.text.1, lk.text.2, 60));
            paint::stroke_arc(pix, rcx, cy, rr, 2.2 * s, p / 100.0, col);
        }
        paint::draw_text(pix, &fonts.regular, 12.0 * s, *rx + 10.0 * s + icon_w + ring_w, cy, col, &text);
        hits.push(Hit { rect: (*rx, 0.0, aw, h), action: Action::Addon(i) });
        *rx -= 6.0 * s;
    };

    // ---- right: the battery, network, Bluetooth, the clock (24 hours)
    let mut rx = w - 8.0 * s;
    // The date and the time in one pill; clicking it opens the calendar.
    let stamp = format!("{}   {}", m.date, m.clock);
    let cw = paint::text_width(&fonts.regular, 12.5 * s, &stamp) + 20.0 * s;
    rx -= cw;
    pill(pix, rx, cw);
    if lit(&hits) {
        paint::fill_rounded(pix, rx, py, cw, ph, r, lk.hover);
    }
    paint::draw_text(pix, &fonts.regular, 12.5 * s, rx + 10.0 * s, cy, lk.text, &stamp);
    hits.push(Hit { rect: (rx, 0.0, cw, h), action: Action::Clock });
    rx -= 6.0 * s;

    // A laptop's battery, right beside the clock (an add-on of Settings' own; it says "off" on a computer with no battery)
    // drawn as on a Mac: "72%" and a battery that fills to the level (green with a bolt while charging, amber and red when low)
    if let Some((i, a, (pct, charging))) =
        m.addons.iter().enumerate().find_map(|(i, a)| (a.id == BATTERY_ADDON).then(|| battery_pill(a)).flatten().map(|b| (i, a, b)))
    {
        let label = format!("{}%", pct.round() as u32);
        let tw = paint::text_width(&fonts.regular, 12.5 * s, &label);
        // the battery is 23 units and its nub 2 (draw_battery)
        let aw = 10.0 * s + tw + 6.0 * s + 25.0 * s + 10.0 * s;
        rx -= aw;
        pill(pix, rx, aw);
        if lit(&hits) {
            paint::fill_rounded(pix, rx, py, aw, ph, r, lk.hover);
        }
        paint::draw_text(pix, &fonts.regular, 12.5 * s, rx + 10.0 * s, cy, lk.text, &label);
        draw_battery(pix, s, (rx + 10.0 * s + tw + 6.0 * s) / s, cy / s, pct, charging, a.level, lk.text);
        hits.push(Hit { rect: (rx, 0.0, aw, h), action: Action::Addon(i) });
        rx -= 6.0 * s;
    }

    // Unread notifications: a small purple count beside the clock; clicking it opens the list.
    let unread = m.notifs.unread_count();
    if unread > 0 {
        let label = if unread > 9 { "9+".to_string() } else { unread.to_string() };
        let bw = (paint::text_width(&fonts.bold, 11.5 * s, &label) + 16.0 * s).max(24.0 * s);
        rx -= bw;
        paint::fill_rounded(pix, rx, py, bw, ph, r, paint::accent(if paint::high_contrast() { 255 } else { 235 }));
        paint::draw_text(
            pix,
            &fonts.bold,
            11.5 * s,
            rx + (bw - paint::text_width(&fonts.bold, 11.5 * s, &label)) / 2.0,
            cy,
            paint::hc_or((255, 255, 255, 255), paint::on_accent()),
            &label,
        );
        hits.push(Hit { rect: (rx, 0.0, bw, h), action: Action::Notifications });
        rx -= 6.0 * s;
    }

    // The tray: the icons apps put in the notification area, right to left, beside the system icons. On a narrow screen
    // they must not run into the notch (Fylgja) in the middle: what is still to come on the left of them (add-ons, the
    // network and Bluetooth icons) is set aside first, and the icons with no room go into the chevron's list.
    {
        let tsz = (16.0 * s) as u32;
        let tw = 26.0 * s;
        let notch_w = if m.notch_open { m.notch_w * s } else { 150.0 * s };
        let notch_right = (w + notch_w) / 2.0 + 8.0 * s;
        let addons_w: f32 = m
            .addons
            .iter()
            .filter(|a| !(a.off || (a.text.is_empty() && a.icon.is_empty())))
            .map(|a| {
                let text = a.display(m.now_secs);
                let icon_w = if a.icon.is_empty() {
                    0.0
                } else if text.is_empty() {
                    14.0 * s
                } else {
                    20.0 * s
                };
                let ring_w = if a.ring.is_some() { 20.0 * s } else { 0.0 };
                paint::text_width(&fonts.regular, 12.0 * s, &text) + 26.0 * s + icon_w + ring_w
            })
            .sum();
        let system_w = (if m.status.bt != crate::status::Bt::Missing { 2.0 } else { 1.0 }) * 34.0 * s;
        // an icon a bar add-on stands in for is neither in the tray nor behind its arrow: its entries are on that add-on's card
        let in_tray = |t: &&crate::tray::TrayItem| crate::addons::stands_for(&m.addons, &t.id).is_none();
        let shown: Vec<&crate::tray::TrayItem> = m.tray.iter().filter(in_tray).filter(|t| t.shown()).collect();
        let room = |n: usize, chevron: bool| {
            rx - n as f32 * (tw + 6.0 * s) - if chevron { 24.0 * s } else { 0.0 } - addons_w - system_w >= notch_right
        };
        let any_passive = m.tray.iter().filter(in_tray).any(|t| !t.shown());
        let mut fit = shown.len().min(8);
        while fit > 0 && !room(fit, any_passive || fit < shown.len()) {
            fit -= 1;
        }
        let crowded: Vec<String> = shown[fit..].iter().map(|t| t.key.clone()).collect();
        for it in shown.iter().take(fit) {
            rx -= tw;
            pill(pix, rx, tw);
            if hover == Some(hits.len()) {
                paint::fill_rounded(pix, rx, py, tw, ph, r, lk.hover);
            }
            let (ix, iy) = ((rx + (tw - tsz as f32) / 2.0) as i32, (cy - tsz as f32 / 2.0).round() as i32);
            let drawn = crate::tray::icon_pixmap(it, icons, tsz);
            match drawn {
                Some(pm) => paint::draw_pixmap(pix, &pm, ix, iy),
                None => {
                    let letter: String =
                        it.title.chars().chain(it.id.chars()).next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
                    let lw = paint::text_width(&fonts.bold, 11.0 * s, &letter);
                    paint::draw_text(pix, &fonts.bold, 11.0 * s, rx + (tw - lw) / 2.0, cy, lk.text, &letter);
                }
            }
            hits.push(Hit { rect: (rx, 0.0, tw, h), action: Action::Tray(it.key.clone()) });
            rx -= 6.0 * s;
        }
        // icons the apps keep hidden (status "Passive"), and the ones with no room, are one click away
        if any_passive || !crowded.is_empty() {
            let mut keys = crowded.clone();
            keys.extend(m.tray.iter().filter(in_tray).filter(|t| !t.shown()).map(|t| t.key.clone()));
            let cw = 18.0 * s;
            rx -= cw;
            pill(pix, rx, cw);
            if hover == Some(hits.len()) {
                paint::fill_rounded(pix, rx, py, cw, ph, r, lk.hover);
            }
            let w2 = paint::text_width(&fonts.bold, 13.0 * s, "‹");
            paint::draw_text(pix, &fonts.bold, 13.0 * s, rx + (cw - w2) / 2.0, cy - 1.0 * s, lk.dim, "‹");
            hits.push(Hit { rect: (rx, 0.0, cw, h), action: Action::TrayMore(keys) });
            rx -= 6.0 * s;
        }
    }

    // Bar add-ons (installed from Agora, for instance): their text in a pill; red when they say something needs attention.
    // The battery's is beside the clock (drawn there).
    for (i, a) in m.addons.iter().enumerate().rev() {
        if a.id != BATTERY_ADDON {
            addon_pill(pix, icons, &mut hits, &mut rx, i, a);
        }
    }

    let iw = 28.0 * s;
    let isz = (14.0 * s) as u32;
    let icon_pill = |pix: &mut Pixmap, icons: &mut Icons, hits: &mut Vec<Hit>, rx: &mut f32, name: &str, action: Action| {
        *rx -= iw;
        pill(pix, *rx, iw);
        if hover == Some(hits.len()) {
            paint::fill_rounded(pix, *rx, py, iw, ph, r, lk.hover);
        }
        if let Some(ic) = icons.get_tinted(name, isz, lk.text) {
            paint::draw_pixmap(pix, ic, (*rx + (iw - isz as f32) / 2.0) as i32, (cy - isz as f32 / 2.0).round() as i32);
        } else {
            crate::quick::glyph(pix, s, name, ((*rx + iw / 2.0) / s, cy / s), 14.0 / 18.0, lk.text);
        }
        hits.push(Hit { rect: (*rx, 0.0, iw, h), action });
        *rx -= 6.0 * s;
    };
    if m.status.bt != crate::status::Bt::Missing {
        let name = match m.status.bt {
            crate::status::Bt::Off => "bluetooth-disabled-symbolic",
            crate::status::Bt::Connected => "bluetooth-active-symbolic",
            _ => "bluetooth-paired-symbolic",
        };
        icon_pill(pix, icons, &mut hits, &mut rx, name, Action::Bluetooth);
    }
    icon_pill(pix, icons, &mut hits, &mut rx, m.status.net.icon(), Action::Network);
    // the notch over everything (its click areas are already in, at the front)
    paint_notch(pix, s, m, fonts, hover, notch_first_hit, h, py, ph);
    hits
}

/// A battery as a Mac draws it: an outline that fills to `pct` (green with a bolt while charging, amber and red when low),
/// 23 x 11.5 units with its nub, its left side at `bx` and its middle at `cy` (units; `s` pixels to one), its outline in `ink`.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap and scale, where, and what it shows
pub fn draw_battery(pix: &mut Pixmap, s: f32, bx: f32, cy: f32, pct: f32, charging: bool, level: crate::addons::Level, ink: Rgba) {
    let (bw, bh, nub) = (23.0 * s, 11.5 * s, 2.0 * s);
    let (bx, cy) = (bx * s, cy * s);
    let by = cy - bh / 2.0;
    let (outline, cr) = ((ink.0, ink.1, ink.2, 150), 3.0 * s);
    paint::stroke_rounded(pix, bx, by, bw, bh, cr, 1.1 * s, outline);
    paint::fill_rounded(pix, bx + bw + 0.6 * s, cy - 2.5 * s, nub, 5.0 * s, 1.0 * s, outline);
    let fill = match level {
        _ if charging => (52, 199, 89, 255),
        crate::addons::Level::Alert => (240, 96, 96, 255),
        crate::addons::Level::Warn => (232, 176, 72, 255),
        crate::addons::Level::Ok => ink,
    };
    let inset = 2.0 * s;
    let fw = (bw - inset * 2.0) * pct.clamp(0.0, 100.0) / 100.0;
    if fw > 0.5 {
        paint::fill_rounded(pix, bx + inset, by + inset, fw.max(1.5 * s), bh - inset * 2.0, 1.5 * s, fill);
    }
    if charging {
        // a bolt across the middle, dark over the green
        let (mx, my, u) = (bx + bw / 2.0, cy, s);
        let bolt = [
            (mx + 1.2 * u, my - 4.6 * u),
            (mx - 2.6 * u, my + 0.6 * u),
            (mx - 0.2 * u, my + 0.6 * u),
            (mx - 1.2 * u, my + 4.6 * u),
            (mx + 2.6 * u, my - 0.6 * u),
            (mx + 0.2 * u, my - 0.6 * u),
        ];
        paint::fill_polygon(pix, &bolt, (20, 20, 24, 255));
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
fn draw_clock(pix: &mut Pixmap, font: &ab_glyph::FontVec, size: f32, cx: f32, cy: f32, c: Rgba, text: &str, s: f32) {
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
    let help = wrap(&a.help, 46);
    let button_h = if a.settings.is_some() { 42.0 } else { 0.0 };
    let blocks_h: f32 = card.iter().enumerate().map(|(i, b)| block_height(b, i == 0 && lines.is_empty())).sum();
    let ch = pad
        + if titled { 26.0 } else { 0.0 }
        + tabs_h
        + lines.iter().map(|l| line_h(l)).sum::<f32>()
        + blocks_h
        + help.len() as f32 * 16.0
        + button_h
        + pad;
    // under its pill at the top right, or (the Windows-style layout) beside the taskbar at its button
    let (cx, cy) = match &m.hang {
        Some(hang) => hang.place((w, pix.height() as f32 / s), (cw, ch)),
        None => (w - cw - 8.0, 8.0),
    };
    let dark = m.dark;
    let hc = paint::high_contrast();
    let (bg, text, dim) = if hc {
        ((0, 0, 0, 255), paint::HC_TEXT, paint::HC_DIM)
    } else if dark {
        ((24, 24, 30, 245), (240, 240, 245, 255), (150, 150, 165, 255))
    } else {
        ((250, 250, 252, 245), (20, 20, 28, 255), (100, 100, 115, 255))
    };
    let (soft, edge, hover_fill) = if hc {
        (paint::HC_TILE, paint::HC_LINE, paint::HC_HOVER)
    } else if dark {
        ((255, 255, 255, 12), (255, 255, 255, 34), (255, 255, 255, 34))
    } else {
        ((0, 0, 0, 10), (0, 0, 0, 30), (0, 0, 0, 22))
    };
    let over = |r: Rect| pointer.is_some_and(|(px, py)| px >= r.0 && px < r.0 + r.2 && py >= r.1 && py < r.1 + r.3);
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
        let col = if l.alert { (240, 96, 96, 255) } else { text };
        paint::draw_text(pix, &fonts.regular, 12.5 * s, x0 * s, (y + 6.0) * s, text, &l.title);
        let vw = paint::text_width(&fonts.bold, 12.5 * s, &l.value);
        paint::draw_text(pix, &fonts.bold, 12.5 * s, (cx + cw - pad) * s - vw, (y + 6.0) * s, col, &l.value);
        y += 14.0;
        if let Some(p) = l.percent {
            paint::fill_rounded(
                pix,
                x0 * s,
                (y + 6.0) * s,
                iw * s,
                6.0 * s,
                3.0 * s,
                if dark { (255, 255, 255, 30) } else { (0, 0, 0, 25) },
            );
            let fill = if l.alert { (240, 96, 96, 255) } else { paint::accent(255) };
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
    }
    // a button: rounded, a faint edge, lighter under the pointer; accent ones filled
    let button = |pix: &mut Pixmap, icons: &mut Icons, r: Rect, label: &str, icon: &str, accent: bool| {
        let hov = over(r);
        let fill = if accent {
            paint::accent(if hov || hc { 255 } else { 220 })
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
                    paint::fill_rounded(
                        pix,
                        bx * s,
                        (y + 84.0) * s,
                        bw * s,
                        4.0 * s,
                        2.0 * s,
                        if dark { (255, 255, 255, 30) } else { (0, 0, 0, 25) },
                    );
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

/// With `pane` the calendar sits at the top of a pane that runs the full height of the right edge (the
/// Notification Center draws its list below the calendar, `pane_list`); the pane's own rectangle is `pane_rect`. `offset` None:
/// the date alone, without a month.
pub fn paint_calendar(pix: &mut Pixmap, s: f32, m: &Model, offset: Option<i32>, fonts: &Fonts, pane: bool) -> (f32, f32, f32, f32) {
    use crate::calendar;
    pix.fill(paint::color((0, 0, 0, 0)));
    let w = pix.width() as f32 / s;
    let dark = m.dark;
    let (bg, border, text, dim, faint): (Rgba, Rgba, Rgba, Rgba, Rgba) = if paint::high_contrast() {
        ((0, 0, 0, 255), paint::HC_LINE, paint::HC_TEXT, paint::HC_DIM, paint::HC_DIM)
    } else if dark {
        ((18, 18, 24, 240), (255, 255, 255, 36), (240, 240, 246, 255), (160, 160, 176, 255), (96, 96, 110, 255))
    } else {
        ((250, 250, 252, 244), (0, 0, 0, 30), (24, 24, 32, 255), (96, 96, 112, 255), (170, 170, 182, 255))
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
                paint::fill_circle(pix, mid_x * s, mid_y * s, 15.0 * s, if dark { (255, 255, 255, 70) } else { paint::accent(255) });
            }
            let label = day.to_string();
            let lw = paint::text_width(&fonts.bold, 15.0 * s, &label);
            let color = if is_today && !dark {
                (255, 255, 255, 255)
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
pub fn power_box(btn: (f32, f32, f32, f32), n: usize, min_w: f32) -> (f32, f32, f32, f32) {
    let (pw, ph) = (min_w.max(btn.2), n as f32 * 34.0 + 12.0);
    (btn.0 + btn.2 - pw, btn.1 - 8.0 - ph, pw, ph)
}

fn within(p: (f32, f32), r: (f32, f32, f32, f32)) -> bool {
    p.0 >= r.0 && p.0 < r.0 + r.2 && p.1 >= r.1 && p.1 < r.1 + r.3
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
/// and closes when it is on an app of the list, left of `x` 316). While the power choices are up no folder opens.
pub fn folder_after_hover(over: Option<&StartAct>, power_open: bool, open: Option<usize>, x: f32) -> Option<usize> {
    match over {
        _ if power_open => open,
        Some(StartAct::Folder(i)) => Some(*i),
        Some(StartAct::Launch(_)) if x < 316.0 => None,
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
}

/// Every app to list, A to Z, without the ones that hide themselves.
pub fn all_apps(apps: &[App]) -> Vec<&App> {
    let mut v: Vec<&App> = apps.iter().filter(|a| !a.no_display).collect();
    v.sort_by_key(|a| a.name.to_lowercase());
    v.dedup_by(|a, b| a.name == b.name);
    v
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
    for a in all_apps(apps) {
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

/// `text` cut with an ellipsis to fit `max` logical pixels.
fn fit_text(font: &ab_glyph::FontVec, size: f32, text: &str, max: f32) -> String {
    if paint::text_width(font, size, text) <= max {
        return text.to_string();
    }
    let mut t: String = text.to_string();
    while !t.is_empty() && paint::text_width(font, size, &format!("{t}…")) > max {
        t.pop();
    }
    format!("{}…", t.trim_end())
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
            bg: (0, 0, 0, 255),
            border: paint::HC_LINE,
            field: paint::HC_TILE,
            text: paint::HC_TEXT,
            dim: paint::HC_DIM,
            hover: paint::HC_HOVER,
            select: paint::hc_select(),
        };
    }
    if dark {
        StartPal {
            bg: (14, 15, 20, 250),
            border: (38, 39, 53, 255),
            field: (27, 28, 37, 255),
            text: (230, 231, 238, 255),
            dim: (154, 155, 171, 255),
            hover: (255, 255, 255, 20),
            select: (58, 42, 107, 255),
        }
    } else {
        StartPal {
            bg: (248, 248, 251, 250),
            border: (214, 214, 224, 255),
            field: (234, 234, 242, 255),
            text: (28, 28, 38, 255),
            dim: (104, 104, 122, 255),
            hover: (0, 0, 0, 16),
            select: (218, 206, 246, 255),
        }
    }
}

#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
fn app_icon(pix: &mut Pixmap, s: f32, icons: &mut Icons, fonts: &Fonts, app: &App, x: f32, y: f32, size: f32) {
    match icons.get_app(&app.icon, (size * s) as u32) {
        Some(p) => paint::draw_pixmap(pix, p, (x * s) as i32, (y * s) as i32),
        None => {
            paint::fill_rounded(pix, x * s, y * s, size * s, size * s, size * 0.24 * s, (84, 58, 140, 255));
            let letter: String = app.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            let ls = size * 0.5 * s;
            let lw = paint::text_width(&fonts.bold, ls, &letter);
            paint::draw_text(pix, &fonts.bold, ls, x * s + (size * s - lw) / 2.0, (y + size / 2.0) * s, (236, 230, 248, 255), &letter);
        }
    }
}

/// The start menu: search, the pinned apps, every app A to Z (the wheel scrolls it), your name and
/// the power buttons. `pointer` lights the row under it.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn paint_start(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    query: &str,
    select_all: bool,
    scroll: i32,
    power_open: bool,
    pointer: (f32, f32),
    fonts: &Fonts,
    icons: &mut Icons,
) -> StartPaint {
    pix.fill(paint::color((0, 0, 0, 0)));
    let pal = start_pal(m.dark);
    let surf_h = pix.height() as f32 / s;
    let cw = 500.0;
    let ch = (surf_h - 12.0).clamp(240.0, 600.0);
    // under the bar's start button, or (the Windows-style layout) beside the taskbar at its start button or in its middle
    let (cx, cy) = match &m.hang {
        Some(hang) => hang.place((pix.width() as f32 / s, surf_h), (cw, ch)),
        None => (8.0, 3.0),
    };
    let rr =
        |pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba| paint::fill_rounded(pix, x * s, y * s, w * s, h * s, r * s, c);
    rr(pix, cx, cy, cw, ch, 14.0, pal.bg);
    paint::stroke_rounded(pix, (cx + 0.5) * s, (cy + 0.5) * s, (cw - 1.0) * s, (ch - 1.0) * s, 14.0 * s, s, pal.border);
    let mut hits: Vec<StartHit> = vec![];
    let text = |pix: &mut Pixmap, font: &ab_glyph::FontVec, size: f32, x: f32, y: f32, c: Rgba, t: &str| {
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
        if query.is_empty() { pal.border } else { paint::accent(255) },
    );
    if query.is_empty() {
        text(pix, &fonts.regular, 14.0, fx + 14.0, cy + 36.0, pal.dim, "Search apps");
    } else {
        let qw = paint::text_width(&fonts.regular, 14.0 * s, query) / s;
        if select_all {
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
    let name = fit_text(&fonts.regular, 13.5 * s, &m.user, 220.0 * s);
    let nw = paint::text_width(&fonts.regular, 13.5 * s, &name) / s;
    let ubtn = (cx + cw - 12.0 - (nw + 60.0), my - 19.0, nw + 60.0, 38.0);
    let cover = power_open.then(|| power_box(ubtn, power_items(m).len(), 180.0));
    let inside = |r: (f32, f32, f32, f32)| hovered(pointer, r, cover);
    let mut max_scroll = 0;
    if query.trim().is_empty() {
        // pinned
        text(pix, &fonts.bold, 13.0, cx + 20.0, cy + 76.0, pal.text, "Pinned");
        let pinned = pinned_apps(m);
        let cell_w = (cw - 32.0) / 6.0;
        for (i, a) in pinned.iter().take(12).enumerate() {
            let (col, row) = ((i % 6) as f32, (i / 6) as f32);
            let r = (fx + col * cell_w, cy + 90.0 + row * 84.0, cell_w, 80.0);
            if inside(r) {
                rr(pix, r.0, r.1, r.2, r.3, 10.0, pal.hover);
            }
            app_icon(pix, s, icons, fonts, a, r.0 + (cell_w - 34.0) / 2.0, r.1 + 10.0, 34.0);
            let name = fit_text(&fonts.regular, 11.5 * s, &a.name, (cell_w - 6.0) * s);
            let nw = paint::text_width(&fonts.regular, 11.5 * s, &name) / s;
            text(pix, &fonts.regular, 11.5, r.0 + (cell_w - nw) / 2.0, r.1 + 62.0, pal.text, &name);
            hits.push(StartHit { rect: r, act: StartAct::Launch(a.id.clone()) });
        }
        // all apps
        let list_top = cy + 90.0 + if pinned.len() > 6 { 2.0 } else { 1.0 } * 84.0 + 16.0;
        text(pix, &fonts.bold, 13.0, cx + 20.0, list_top, pal.text, "All apps");
        let apps = all_apps(&m.apps);
        let (row_h, top) = (36.0, list_top + 14.0);
        let visible = (((bottom - 6.0) - top) / row_h).floor().max(1.0) as i32;
        max_scroll = (apps.len() as i32 - visible).max(0);
        let scroll = scroll.clamp(0, max_scroll);
        for (n, a) in apps.iter().skip(scroll as usize).take(visible as usize).enumerate() {
            let r = (fx, top + n as f32 * row_h, fw, row_h);
            if inside(r) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.hover);
            }
            app_icon(pix, s, icons, fonts, a, r.0 + 10.0, r.1 + 6.0, 22.0);
            let name = fit_text(&fonts.regular, 13.5 * s, &a.name, (fw - 60.0) * s);
            text(pix, &fonts.regular, 13.5, r.0 + 44.0, r.1 + 17.0, pal.text, &name);
            hits.push(StartHit { rect: r, act: StartAct::Launch(a.id.clone()) });
        }
        // a thin scroll bar when there is more
        if max_scroll > 0 {
            let track = bottom - 6.0 - top;
            let th = (track * visible as f32 / apps.len() as f32).max(24.0);
            let ty = top + (track - th) * scroll as f32 / max_scroll as f32;
            rr(pix, cx + cw - 9.0, ty, 3.0, th, 1.5, (255, 255, 255, 40));
        }
    } else {
        // search results
        let found = search_apps(&m.apps, query);
        if found.is_empty() {
            text(pix, &fonts.regular, 13.5, cx + 20.0, cy + 90.0, pal.dim, "No apps match");
        }
        let (row_h, top) = (42.0, cy + 70.0);
        let visible = (((bottom - 6.0) - top) / row_h).floor().max(1.0) as usize;
        for (n, a) in found.iter().take(visible).enumerate() {
            let r = (fx, top + n as f32 * row_h, fw, row_h);
            if n == 0 {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select); // Enter opens this one
            } else if inside(r) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.hover);
            }
            app_icon(pix, s, icons, fonts, a, r.0 + 10.0, r.1 + 7.0, 26.0);
            let name = fit_text(&fonts.regular, 14.0 * s, &a.name, (fw - 70.0) * s);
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
        if power_open {
            pal.select
        } else if inside(ubtn) {
            pal.hover
        } else {
            (0, 0, 0, 0)
        },
    );
    let (ax, tx) = (ubtn.0 + 22.0, ubtn.0 + 44.0);
    paint::fill_circle(pix, ax * s, my * s, 15.0 * s, paint::accent(255));
    let initial: String = m.user.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
    let iw = paint::text_width(&fonts.bold, 15.0 * s, &initial) / s;
    text(pix, &fonts.bold, 15.0, ax - iw / 2.0, my, paint::hc_or((255, 255, 255, 255), paint::on_accent()), &initial);
    text(pix, &fonts.regular, 13.5, tx, my, pal.text, &name);
    hits.push(StartHit { rect: ubtn, act: StartAct::TogglePower });
    if let Some((px, py, pw, ph)) = cover {
        let items = power_items(m);
        rr(pix, px, py, pw, ph, 12.0, pal.field);
        paint::stroke_rounded(pix, (px + 0.5) * s, (py + 0.5) * s, (pw - 1.0) * s, (ph - 1.0) * s, 12.0 * s, s, pal.border);
        // the choices are on top of the apps: their click areas go last, and the last drawn wins; the whole box first, so its
        // edges do not let the pointer through to what is behind
        hits.push(StartHit { rect: (px, py, pw, ph), act: StartAct::Cover });
        for (n, (label, act)) in items.iter().enumerate() {
            let r = (px + 6.0, py + 6.0 + n as f32 * 34.0, pw - 12.0, 34.0);
            if within(pointer, r) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
            }
            text(pix, &fonts.regular, 13.5, r.0 + 12.0, r.1 + 17.0, pal.text, label);
            hits.push(StartHit { rect: r, act: StartAct::Power(*act) });
        }
    }
    StartPaint { card: (cx, cy, cw, ch), hits, max_scroll, scroll, sub_scroll: 0 }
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

/// A folder's glyph: a small purple folder.
fn folder_glyph(pix: &mut Pixmap, s: f32, x: f32, y: f32) {
    paint::fill_rounded(pix, x * s, y * s, 9.0 * s, 6.0 * s, 2.0 * s, (150, 110, 235, 255));
    paint::fill_rounded(pix, x * s, (y + 3.0) * s, 18.0 * s, 13.0 * s, 3.0 * s, paint::accent(255));
}

/// Where the keyboard is in the Folders start menu: Tab goes round Search, the list, and the power choices.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StartFocus {
    #[default]
    Search,
    /// Favourites and folders (Up / Down; Right or Enter on a folder opens it).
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

/// How many favourites are listed, and how many folders (the keyboard selection runs over both).
pub fn folders_counts(m: &Model) -> (usize, usize) {
    (pinned_apps(m).len().min(8), crate::apps::folders(&m.apps).len())
}

pub struct FoldersView<'a> {
    pub query: &'a str,
    /// Ctrl+A was pressed: the whole query is selected (the next key replaces it).
    pub select_all: bool,
    pub scroll: i32,
    pub focus: StartFocus,
    /// The selected row: a search result, or a favourite / folder (favourites first).
    pub sel: usize,
    pub sub_sel: usize,
    pub power_sel: usize,
    /// The folder whose apps are showing to the side.
    pub cat: Option<usize>,
    pub sub_scroll: i32,
    pub power_open: bool,
}

/// The "Folders" start menu: narrow, favourites on top, then your apps in folders by kind (a folder opens
/// to the side while the pointer is on it), and a power button that opens the power choices.
pub fn paint_start_folders(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    v: &FoldersView,
    pointer: (f32, f32),
    fonts: &Fonts,
    icons: &mut Icons,
) -> StartPaint {
    use crate::apps;
    pix.fill(paint::color((0, 0, 0, 0)));
    let pal = start_pal(m.dark);
    let (surf_w, surf_h) = (pix.width() as f32 / s, pix.height() as f32 / s);
    let cw = 300.0;
    let ch = (surf_h - 12.0).clamp(240.0, 640.0);
    // under the bar's start button, or (the Windows-style layout) beside the taskbar at its start button or in its middle
    let (cx, cy) = match &m.hang {
        Some(hang) => hang.place((surf_w, surf_h), (cw, ch)),
        None => (8.0, 3.0),
    };
    let rr =
        |pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba| paint::fill_rounded(pix, x * s, y * s, w * s, h * s, r * s, c);
    let text = |pix: &mut Pixmap, font: &ab_glyph::FontVec, size: f32, x: f32, y: f32, c: Rgba, t: &str| {
        paint::draw_text(pix, font, size * s, x * s, y * s, c, t)
    };
    let card = |pix: &mut Pixmap, x: f32, y: f32, w: f32, h: f32| {
        paint::fill_rounded(pix, x * s, y * s, w * s, h * s, 14.0 * s, pal.bg);
        paint::stroke_rounded(pix, (x + 0.5) * s, (y + 0.5) * s, (w - 1.0) * s, (h - 1.0) * s, 14.0 * s, s, pal.border);
    };
    card(pix, cx, cy, cw, ch);
    let mut hits: Vec<StartHit> = vec![];
    let mut union = (cx, cy, cw, ch);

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
        let qw = paint::text_width(&fonts.regular, 13.5 * s, v.query) / s;
        if v.select_all {
            rr(pix, fx + 10.0, cy + 19.0, qw + 4.0, 21.0, 4.0, paint::accent(120));
            // everything typed is selected
        }
        text(pix, &fonts.regular, 13.5, fx + 12.0, cy + 30.0, pal.text, v.query);
        rr(pix, fx + 12.0 + qw + 1.0, cy + 21.0, 1.5, 18.0, 0.5, paint::accent(255));
    }

    let top = cy + 60.0;
    let bottom = cy + ch - 56.0;
    // the power button and, when open, its choices' box: worked out before the list is drawn, because what is behind that
    // box is not drawn as pointed at
    let my = bottom + 28.0;
    let pbtn = (cx + cw - 12.0 - 34.0, my - 17.0, 34.0, 34.0);
    let cover = v.power_open.then(|| power_box(pbtn, power_items(m).len(), 170.0));
    let inside = |r: (f32, f32, f32, f32)| hovered(pointer, r, cover);
    let row_h = 32.0;
    let mut max_scroll = 0;
    let mut eff_scroll = v.scroll;
    let mut eff_sub_scroll = v.sub_scroll;
    let mut cat_y = None;
    let folders = apps::folders(&m.apps);

    if !v.query.trim().is_empty() {
        let found = search_apps(&m.apps, v.query);
        if found.is_empty() {
            text(pix, &fonts.regular, 13.0, cx + 18.0, top + 16.0, pal.dim, "No apps match");
        }
        let visible = ((bottom - top) / 38.0).floor().max(1.0) as usize;
        for (n, a) in found.iter().take(visible).enumerate() {
            let r = (fx, top + n as f32 * 38.0, fw, 38.0);
            if n == v.sel.min(visible.saturating_sub(1)).min(found.len().saturating_sub(1)) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
            } else if inside(r) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.hover);
            }
            app_icon(pix, s, icons, fonts, a, r.0 + 8.0, r.1 + 6.0, 24.0);
            text(
                pix,
                &fonts.regular,
                13.5,
                r.0 + 42.0,
                r.1 + 18.0,
                pal.text,
                &fit_text(&fonts.regular, 13.5 * s, &a.name, (fw - 56.0) * s),
            );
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
        lines.extend(favs.iter().take(8).map(|a| Line::Fav(a)));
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
        let n_fav = favs.len().min(8);
        let sel_line = if v.sel < n_fav { 1 + v.sel } else { 2 + n_fav + (v.sel - n_fav) } as i32;
        if v.focus == StartFocus::List {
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
                        &fit_text(&fonts.regular, 13.5 * s, &a.name, (fw - 54.0) * s),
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
                    folder_glyph(pix, s, r.0 + 8.0, r.1 + 7.0);
                    text(pix, &fonts.regular, 13.5, r.0 + 40.0, r.1 + 16.0, pal.text, folders[*i].0);
                    text(pix, &fonts.regular, 13.5, r.0 + r.2 - 18.0, r.1 + 16.0, pal.dim, ">");
                    hits.push(StartHit { rect: r, act: StartAct::Folder(*i) });
                }
            }
        }
        if max_scroll > 0 {
            let track = bottom - 4.0 - top;
            let th = (track * visible as f32 / lines.len() as f32).max(24.0);
            rr(pix, cx + cw - 7.0, top + (track - th) * scroll as f32 / max_scroll as f32, 3.0, th, 1.5, (255, 255, 255, 40));
        }
    }

    // bottom: your name, and the power button
    paint::fill_rounded(pix, (cx + 1.0) * s, bottom * s, (cw - 2.0) * s, s, 0.0, pal.border);
    paint::fill_circle(pix, (cx + 30.0) * s, my * s, 14.0 * s, paint::accent(255));
    let initial: String = m.user.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
    let iw = paint::text_width(&fonts.bold, 14.0 * s, &initial) / s;
    text(pix, &fonts.bold, 14.0, cx + 30.0 - iw / 2.0, my, paint::hc_or((255, 255, 255, 255), paint::on_accent()), &initial);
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
            // on its right, or on its left where the screen ends (a taskbar on the right)
            let sx = if cx + cw + 4.0 + sw > surf_w { cx - 4.0 - sw } else { cx + cw + 4.0 };
            let vis_max = (((surf_h - 16.0) - 52.0) / row_h).floor().max(3.0) as usize;
            let shown = list.len().min(vis_max);
            let sh = 44.0 + shown as f32 * row_h + 8.0;
            let sy = (y0 - 8.0).min(surf_h - 8.0 - sh).max(cy);
            card(pix, sx, sy, sw, sh);
            text(pix, &fonts.bold, 12.0, sx + 16.0, sy + 24.0, pal.dim, name);
            let max_sub = list.len().saturating_sub(shown) as i32;
            let mut sub = v.sub_scroll.clamp(0, max_sub);
            if v.focus == StartFocus::Sub {
                let k = v.sub_sel.min(list.len().saturating_sub(1)) as i32;
                if k < sub {
                    sub = k;
                } else if k >= sub + shown as i32 {
                    sub = k + 1 - shown as i32;
                }
                sub = sub.clamp(0, max_sub);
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
                text(
                    pix,
                    &fonts.regular,
                    13.5,
                    r.0 + 40.0,
                    r.1 + 16.0,
                    pal.text,
                    &fit_text(&fonts.regular, 13.5 * s, &a.name, (r.2 - 52.0) * s),
                );
                hits.push(StartHit { rect: r, act: StartAct::Launch(a.id.clone()) });
            }
            max_scroll = max_scroll.max(0);
            union = (cx, cy.min(sy), sx + sw - cx, (cy + ch).max(sy + sh) - cy.min(sy));
        }
    }

    // the power choices, above the button
    if let Some((px, py, pw, ph)) = cover {
        let items = power_items(m);
        rr(pix, px, py, pw, ph, 12.0, pal.field);
        paint::stroke_rounded(pix, (px + 0.5) * s, (py + 0.5) * s, (pw - 1.0) * s, (ph - 1.0) * s, 12.0 * s, s, pal.border);
        // the whole box first, so its edges do not let the pointer through to the folder behind
        hits.push(StartHit { rect: (px, py, pw, ph), act: StartAct::Cover });
        for (n, (label, act)) in items.iter().enumerate() {
            let r = (px + 6.0, py + 6.0 + n as f32 * 34.0, pw - 12.0, 34.0);
            if within(pointer, r) || (v.focus == StartFocus::Power && n == v.power_sel.min(items.len() - 1)) {
                rr(pix, r.0, r.1, r.2, r.3 - 2.0, 8.0, pal.select);
            }
            text(pix, &fonts.regular, 13.5, r.0 + 12.0, r.1 + 17.0, pal.text, label);
            hits.push(StartHit { rect: r, act: StartAct::Power(*act) });
        }
    }
    StartPaint { card: union, hits, max_scroll, scroll: eff_scroll, sub_scroll: eff_sub_scroll }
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

pub fn paint_dock(pix: &mut Pixmap, s: f32, m: &Model, fonts: &Fonts, icons: &mut Icons, hover: Option<usize>) -> Vec<Hit> {
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    pix.fill(paint::color((0, 0, 0, 0)));
    let lk = look(m.conf.dock_color, m.conf.dock_opacity, m.dark);
    let icon = m.conf.dock_icon as f32;
    if lk.bg.3 > 0 {
        let r = (icon * 0.4).max(14.0) * s;
        paint::fill_rounded(pix, 0.5 * s, 0.5 * s, w - s, h - s, r, lk.bg);
        paint::stroke_rounded(pix, 0.5 * s, 0.5 * s, w - s, h - s, r, s, lk.border);
    }
    let items = dock_items(m);
    let mut hits = vec![];
    let isz = (icon * s) as u32;
    let pos = m.conf.dock_pos;
    // Along the dock's length the icons run from `PAD_X`; across it they sit `PAD_TOP` from the
    // side that faces the screen (the top of a bottom dock), leaving the running dot room on the edge side.
    let mut along = PAD_X * s;
    let across = match pos {
        DockPos::Bottom | DockPos::Right => PAD_TOP * s,
        DockPos::Left => (dock_h(m.conf.dock_icon) as f32 - icon - PAD_TOP) * s,
    };
    for it in items.iter() {
        let (x, y) = if pos.vertical() { (across, along) } else { (along, across) };
        let rect = (x - 4.0 * s, y - 4.0 * s, icon * s + 8.0 * s, icon * s + 8.0 * s);
        let slots = if it.wins.is_empty() { vec![] } else { dot_slots(it.wins.len(), icon * s, 4.4 * s, 3.2 * s) };
        // this item's hits: its dots (when it has several windows), then the icon itself
        let span = hits.len()..hits.len() + if it.wins.len() > 1 { slots.len() } else { 0 } + 1;
        if m.ask_lit && it.wins.iter().any(|&wi| asks(&m.wins[wi].app_id)) {
            paint_ask(pix, rect, s, ask_colour(m.dark, yggdrasil_conf::integrations::default_highlight()));
        } else if hover.is_some_and(|h| span.contains(&h)) {
            paint::fill_rounded(pix, rect.0, rect.1, rect.2, rect.3, 12.0 * s, lk.hover);
        }
        match icons.get_app(&it.icon, isz) {
            Some(p) => paint::draw_pixmap(pix, p, x.round() as i32, y.round() as i32),
            None => {
                // No icon in the theme: a purple tile with the app's first letter.
                paint::fill_rounded(pix, x, y, icon * s, icon * s, 11.0 * s, (84, 58, 140, 255));
                let letter: String = it.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                let size = icon * 0.5 * s;
                let lw = paint::text_width(&fonts.bold, size, &letter);
                paint::draw_text(pix, &fonts.bold, size, x + (icon * s - lw) / 2.0, y + icon * s / 2.0, (236, 230, 248, 255), &letter);
            }
        }
        // Running indicator under the icon: one dot per window, the focused one lit, never wider
        // than the icon (past that the last two merge into an oval).
        if !it.wins.is_empty() {
            let active = it.wins.iter().position(|&wi| m.wins[wi].active());
            let edge = match pos {
                DockPos::Bottom => h - 8.0 * s,
                DockPos::Left => 8.0 * s,
                DockPos::Right => w - 8.0 * s,
            };
            let mid = if pos.vertical() { y } else { x } + icon * s / 2.0;
            let total = slots.last().map(|d| d.end).unwrap_or(0.0);
            for d in &slots {
                let lit = active.is_some_and(|a| a >= d.first && a <= d.last);
                let c = if lit { lk.text } else { lk.dim };
                let (a, b) = (mid - total / 2.0 + d.start, mid - total / 2.0 + d.end);
                let (rx, ry, rw, rh) =
                    if pos.vertical() { (edge - 4.0 * s, a, 8.0 * s, b - a) } else { (a, edge - 4.0 * s, b - a, 8.0 * s) };
                paint::fill_rounded(pix, rx, ry, rw, rh, rw.min(rh) / 2.0, c);
                // a click on a merged oval goes to the next window it stands for
                let target = match active {
                    Some(a) if lit && d.last > d.first => d.first + (a - d.first + 1) % (d.last - d.first + 1),
                    _ => d.first,
                };
                let pad = (d.end - d.start).max(8.0 * s);
                let cut = pad - (d.end - d.start);
                let rect = if pos.vertical() {
                    (edge - 6.0 * s, a - cut / 2.0, 12.0 * s, pad)
                } else {
                    (a - cut / 2.0, edge - 6.0 * s, pad, 12.0 * s)
                };
                if it.wins.len() > 1 {
                    hits.push(Hit { rect, action: Action::DockWin(it.app_id.clone(), it.wins[target]) });
                }
            }
        }
        hits.push(Hit { rect, action: Action::Dock(it.app_id.clone()) });
        along += (icon + GAP) * s;
    }
    hits
}

#[cfg(test)]
mod tests {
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
    fn a_minimized_window_is_not_full_screen() {
        use super::{full_screen, ST_ACTIVE, ST_FULLSCREEN, ST_MINIMIZED};
        assert!(full_screen(ST_FULLSCREEN) && full_screen(ST_FULLSCREEN | ST_ACTIVE));
        assert!(!full_screen(ST_FULLSCREEN | ST_MINIMIZED) && !full_screen(ST_ACTIVE) && !full_screen(0));
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_dragged_dock_icon_takes_the_place_of_the_one_under_the_pointer() {
        let pinned = ids(&["a", "b", "c", "d"]);
        assert_eq!(super::reorder_pinned(&pinned, &pinned, "a", 2), ids(&["b", "c", "a", "d"]));
        assert_eq!(super::reorder_pinned(&pinned, &pinned, "d", 0), ids(&["d", "a", "b", "c"]));
        assert_eq!(super::reorder_pinned(&pinned, &pinned, "b", 1), pinned);
        // past the last pinned app (a running app or the trash): the end of the pinned ones
        assert_eq!(super::reorder_pinned(&pinned, &pinned, "a", 9), ids(&["b", "c", "d", "a"]));
        // "x" is pinned but not installed, so not shown: it keeps its place
        let with_missing = ids(&["a", "x", "b", "c"]);
        assert_eq!(super::reorder_pinned(&with_missing, &ids(&["a", "b", "c"]), "c", 1), ids(&["a", "x", "c", "b"]));
    }

    #[test]
    fn an_app_is_found_by_its_keywords_after_the_names() {
        let agora = crate::apps::parse_entry(
            "agora",
            "[Desktop Entry]\nType=Application\nName=Agora\nGenericName=App Store\nKeywords=apps;store;marketplace;\n",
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
    fn the_dock_slot_changes_halfway_through_the_gap() {
        // icons of 48 from 14, 10 apart: the first spans 14..62, the second 72..120
        assert_eq!(super::dock_slot(0.0, 48), 0);
        assert_eq!(super::dock_slot(66.9, 48), 0);
        assert_eq!(super::dock_slot(67.1, 48), 1);
        assert_eq!(super::dock_slot(119.0, 48), 1);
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
            apps: vec![],
            pinned: vec![],
            wins: vec![],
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
            tray: vec![],
            addons: vec![],
            now_secs: 0,
            hang: None,
            hibernate: false,
            conf: PanelConf::default(),
            dark: true,
            status: Default::default(),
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

    #[test]
    fn pinned_apps_come_first_and_missing_ones_are_skipped() {
        let m = Model {
            apps: vec![app("minos", "Minos"), app("vivaldi-stable", "Vivaldi")],
            pinned: vec!["vivaldi-stable".into(), "ghost".into(), "minos".into()],
            wins: vec![],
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
            tray: vec![],
            addons: vec![],
            now_secs: 0,
            hang: None,
            hibernate: false,
            conf: PanelConf::default(),
            dark: true,
            status: Default::default(),
            trash_full: false,
            ask_lit: true,
        };
        let items = dock_items(&m);
        assert_eq!(items.iter().map(|i| i.app_id.as_str()).collect::<Vec<_>>(), vec!["vivaldi-stable", "minos", TRASH_ID]); // the trash is always last
        assert!(items.iter().all(|i| i.pinned && i.wins.is_empty()));
    }

    #[test]
    fn the_power_choices_cover_what_is_behind_them() {
        // a folder's row behind, the power choices' box over part of it, one choice in the box
        let row = (20.0, 390.0, 280.0, 32.0);
        let power = power_box((262.0, 443.0, 34.0, 34.0), 6, 170.0);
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
        assert_eq!(power_box((100.0, 500.0, 240.0, 38.0), 5, 180.0), (100.0, 310.0, 240.0, 182.0));
    }

    #[test]
    fn no_folder_opens_while_the_power_choices_are_up() {
        let folder = StartAct::Folder(3);
        let app = StartAct::Launch("minos".into());
        // as always: the folder under the pointer opens, an app in the list closes it, anything else leaves it
        assert_eq!(folder_after_hover(Some(&folder), false, None, 100.0), Some(3));
        assert_eq!(folder_after_hover(Some(&app), false, Some(3), 100.0), None);
        assert_eq!(folder_after_hover(Some(&app), false, Some(3), 400.0), Some(3), "an app in the open folder's own list");
        assert_eq!(folder_after_hover(None, false, Some(3), 100.0), Some(3));
        // the power choices are up: no folder opens, whatever the pointer passes over
        assert_eq!(folder_after_hover(Some(&folder), true, None, 100.0), None);
        assert_eq!(folder_after_hover(Some(&StartAct::Cover), true, None, 200.0), None);
    }

    #[test]
    fn the_password_box_asks_and_nothing_else_does() {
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
    fn dock_width_grows_with_items() {
        let one = dock_size(
            &[DockItem { app_id: "a".into(), name: "A".into(), icon: "a".into(), wins: vec![], pinned: true, active: false }],
            44,
            DockPos::Bottom,
        );
        let it = |n: &str| DockItem { app_id: n.into(), name: n.into(), icon: n.into(), wins: vec![], pinned: true, active: false };
        let three = dock_size(&[it("a"), it("b"), it("c")], 44, DockPos::Bottom);
        let side = dock_size(&[it("a"), it("b"), it("c")], 44, DockPos::Left);
        assert_eq!((side.0, side.1), (three.1, three.0)); // a side dock is the bottom dock turned on its end
        assert!(three.0 > one.0);
        assert_eq!(one.1, dock_h(44));
        assert_eq!(three.0 - one.0, 2 * (44 + GAP as u32));
        assert!(dock_size(&[it("a")], 64, DockPos::Bottom).0 > one.0 && dock_size(&[it("a")], 64, DockPos::Bottom).1 > one.1);
        // bigger icons, bigger dock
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
    }

    /// A model with nothing in it but a clock, for drawing the bar.
    fn bare_model(conf: PanelConf) -> Model {
        Model {
            apps: vec![],
            pinned: vec![],
            wins: vec![],
            clock: "12:34".into(),
            clock_secs: "12:34:56".into(),
            date: "Wed 2 Dec".into(),
            today: (2026, 12, 2),
            user: String::new(),
            notch_open: false,
            fylgja: Default::default(),
            notch_w: 0.0,
            notch_tab: None,
            notch_focus: None,
            notifs: Default::default(),
            tray: vec![],
            addons: vec![],
            now_secs: 0,
            hang: None,
            hibernate: false,
            conf,
            dark: true,
            status: Default::default(),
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
        let hits = paint_bar(&mut pix, paint::zoom(&conf), false, &m, fonts, &mut icons, None);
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
        assert_eq!(bar_h(&huge), (28.0 * paint::ZOOM_MAX).round() as u32);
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
