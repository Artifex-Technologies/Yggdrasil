//! The Windows-style layout's taskbar (Settings > Appearance > Layout): one strip along any edge of the main display instead of
//! the top bar and the dock. The start button and the apps (the dock's items: pinned first, then the running ones) sit at its
//! start or in its middle; the Recycle Bin (unless `taskbar_bin` is off), the bar add-ons, the tray, the status button (network, sound and a laptop's battery: quick settings,
//! quick.rs) and the date and time with the notifications' bell (the notification centre, centre.rs) at its far end. Pure layout
//! and drawing, no Wayland.
//!
//! A right click on an empty part opens its menu (`menu_items`): the Task Manager, Taskbar settings, the four edges and "Lock
//! the taskbar", as Windows 10 has it. Locked (the default) it cannot be moved at all: the menu has no edges and a drag does
//! nothing. Unlocked, the menu's edges move it, and so does dragging it from an empty part to another edge (main.rs): `edge_at`
//! says which edge the pointer points at and `paint_drop` draws the preview on that edge. `Hang` places the menus and cards it
//! opens beside it, whatever its edge.

use resvg::tiny_skia::Pixmap;
use yggdrasil_conf::{PanelConf, TaskbarAlign, TaskbarEdge};

use crate::barplan::{self, Item, Plan, Show, Which};
use crate::drawn::Key;
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::pills;
use crate::shell::{self, Action, Hit, Model};

pub type Rect = (f32, f32, f32, f32);

/// The taskbar's thickness in its own units: a bottom or top one as tall as Windows 11's, a side one wider so the clock's two
/// lines fit.
pub const THICK: f32 = 48.0;
pub const THICK_SIDE: f32 = 64.0;
/// An app's button (square), the icon in it, and the room between two buttons.
const BTN: f32 = 40.0;
const ICON: f32 = 24.0;
const GAP: f32 = 4.0;
/// A tray icon's box.
const TRAY: f32 = 28.0;
/// The room kept at both ends.
const END: f32 = 8.0;
/// How far the menus and cards it opens stay from it and from the screen's sides.
pub const MARGIN: f32 = 10.0;

/// The taskbar's thickness in its own units along `edge`.
pub fn thick_of(edge: TaskbarEdge) -> f32 {
    if edge.vertical() {
        THICK_SIDE
    } else {
        THICK
    }
}

/// The taskbar's thickness in logical pixels: `THICK` or `THICK_SIDE`, grown with the text size (Settings > Accessibility; it
/// is drawn `paint::zoom` times bigger, as the bar is).
pub fn thickness(c: &PanelConf) -> u32 {
    (thick_of(c.taskbar_edge) * paint::zoom(c)).round() as u32
}

/// The taskbar's size as a layer surface asks for it (0: as long as the edge).
pub fn surface_size(c: &PanelConf) -> (u32, u32) {
    let t = thickness(c);
    if c.taskbar_edge.vertical() {
        (t, 0)
    } else {
        (0, t)
    }
}

/// The edge a pointer at (x, y) on a screen of `w` x `h` points at: the screen cut along its diagonals into four, as Windows
/// decides where a dragged taskbar goes.
pub fn edge_at(w: f32, h: f32, x: f32, y: f32) -> TaskbarEdge {
    let (dx, dy) = (x / w.max(1.0) - 0.5, y / h.max(1.0) - 0.5);
    if dx.abs() > dy.abs() {
        if dx < 0.0 {
            TaskbarEdge::Left
        } else {
            TaskbarEdge::Right
        }
    } else if dy < 0.0 {
        TaskbarEdge::Top
    } else {
        TaskbarEdge::Bottom
    }
}

/// Where the taskbar's top left corner is on a screen of `screen` size when it is `size` big (logical pixels): against its edge.
pub fn origin(edge: TaskbarEdge, screen: (f32, f32), size: (f32, f32)) -> (f32, f32) {
    match edge {
        TaskbarEdge::Bottom => (0.0, screen.1 - size.1),
        TaskbarEdge::Right => (screen.0 - size.0, 0.0),
        TaskbarEdge::Left | TaskbarEdge::Top => (0.0, 0.0),
    }
}

/// How far a press on the taskbar must move before it is a drag to another edge (logical pixels).
pub const DRAG_START: f32 = 12.0;

/// Where a menu or card that the taskbar or the dock opened goes: beside its `edge`, centred on `along` (the place along it that it
/// was opened from, in the pop-up's units and counted from the start of the pop-up's surface).
/// `inset`: the taskbar's thickness when it reserves no room (auto-hide), as the pop-up's surface then reaches under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hang {
    pub edge: TaskbarEdge,
    pub along: f32,
    pub inset: f32,
}

impl Hang {
    /// The top left corner of a `card` on a pop-up surface of `area` size (both in the pop-up's own units): `MARGIN` from the
    /// taskbar, centred on `along` and kept `MARGIN` inside the surface.
    pub fn place(&self, area: (f32, f32), card: (f32, f32)) -> (f32, f32) {
        let fit = |at: f32, room: f32, size: f32| at.clamp(MARGIN, (room - size - MARGIN).max(MARGIN));
        let across_x = fit(self.along - card.0 / 2.0, area.0, card.0);
        let across_y = fit(self.along - card.1 / 2.0, area.1, card.1);
        let off = self.inset + MARGIN;
        match self.edge {
            TaskbarEdge::Bottom => (across_x, (area.1 - card.1 - off).max(MARGIN)),
            TaskbarEdge::Top => (across_x, off),
            TaskbarEdge::Left => (off, across_y),
            TaskbarEdge::Right => ((area.0 - card.0 - off).max(MARGIN), across_y),
        }
    }

    /// Where a card can lie on a pop-up surface of `area` size: `MARGIN` from the taskbar and from the surface's other edges.
    pub fn room(&self, (w, h): (f32, f32)) -> Rect {
        let off = self.inset + MARGIN;
        let (across, along) = (w - off - MARGIN, h - off - MARGIN);
        match self.edge {
            TaskbarEdge::Bottom => (MARGIN, MARGIN, w - 2.0 * MARGIN, along),
            TaskbarEdge::Top => (MARGIN, off, w - 2.0 * MARGIN, along),
            TaskbarEdge::Left => (off, MARGIN, across, h - 2.0 * MARGIN),
            TaskbarEdge::Right => (MARGIN, MARGIN, across, h - 2.0 * MARGIN),
        }
    }

    /// Whether a pointer at `p` (the pop-up's units) is on the ground between a `card` and the taskbar, where the dock's window
    /// list stays open: the card widened by `pad`, stretched to the taskbar's edge of the pop-up, and along the taskbar as far as
    /// `reach` on both sides of where it was opened, so a slanting move from the button to the card never leaves it.
    pub fn safe(&self, card: Rect, p: (f32, f32), pad: f32, reach: f32) -> bool {
        let (cx, cy, cw, ch) = card;
        let span = |lo: f32, len: f32, at: f32| at >= lo.min(self.along - reach) - pad && at <= (lo + len).max(self.along + reach) + pad;
        match self.edge {
            TaskbarEdge::Bottom => span(cx, cw, p.0) && p.1 >= cy - pad,
            TaskbarEdge::Top => span(cx, cw, p.0) && p.1 <= cy + ch + pad,
            TaskbarEdge::Left => span(cy, ch, p.1) && p.0 <= cx + cw + pad,
            TaskbarEdge::Right => span(cy, ch, p.1) && p.0 >= cx - pad,
        }
    }
}

/// A rectangle `length` long along the taskbar from `at`, `across` thick and centred across it (`thick`: the taskbar's
/// thickness), in the taskbar's own units.
fn piece(edge: TaskbarEdge, at: f32, length: f32, thick: f32, across: f32) -> Rect {
    let side = (thick - across) / 2.0;
    if edge.vertical() {
        (side, at, across, length)
    } else {
        (at, side, length, across)
    }
}

/// The middle of a hit's rectangle along the taskbar, in its own units (`s`: the surface's scale; hits are in pixels).
pub fn along_of(edge: TaskbarEdge, rect: Rect, s: f32) -> f32 {
    if edge.vertical() {
        (rect.1 + rect.3 / 2.0) / s
    } else {
        (rect.0 + rect.2 / 2.0) / s
    }
}

/// Where the start button goes along a taskbar `len` long: at its start, or with the apps in its middle (`group`: the start
/// button and the apps together), never into the far end's `tail`.
pub fn group_start(align: TaskbarAlign, len: f32, group: f32, tail: f32) -> f32 {
    match align {
        TaskbarAlign::Start => END,
        TaskbarAlign::Center => ((len - group) / 2.0).min(len - tail - END - group).max(END),
    }
}

/// How many app buttons fit between the start button (at `start`) and the far end's `tail`.
pub fn apps_that_fit(len: f32, start: f32, tail: f32, n: usize) -> usize {
    let room = len - tail - END - start - BTN - GAP;
    (((room + GAP) / (BTN + GAP)).floor().max(0.0) as usize).min(n)
}

/// The length along the taskbar of the start button and `n` apps.
pub fn group_len(n: usize) -> f32 {
    BTN + n as f32 * (BTN + GAP)
}

/// The short date for a side taskbar: "Dec 2" from the bar's "Tue Dec 2".
fn short_date(date: &str) -> &str {
    date.split_once(' ').map(|(_, d)| d).unwrap_or(date)
}

/// The far end's things for the plan (barplan.rs), from the end inwards: the clock, the status button (it shows the battery, which has
/// no place of its own here), Proton VPN, the tray's icons, the arrow and the bar add-ons.
fn far_end(m: &Model, s: f32, edge: TaskbarEdge, fonts: &Fonts, icons: &mut Icons, ink: Rgba) -> Vec<Item> {
    let vertical = edge.vertical();
    let wide = |size: f32, text: &str| paint::text_width(&fonts.regular, size, text);
    // the bell beside the time (under it on a side taskbar)
    let clock = if vertical {
        Item::new(Which::Clock, BTN + 4.0 + BELL_SLOT)
    } else {
        let time = wide(12.0, &m.clock) + 20.0 + BELL_SLOT;
        Item { small: Some(time), ..Item::new(Which::Clock, time.max(wide(11.5, &m.date) + 20.0 + BELL_SLOT)) }
    };
    let mut v = vec![clock, Item::new(Which::Status, status_len(vertical, pills::battery(m).is_some()))];
    v.extend(crate::vpn::shown(m).map(|state| match state.short() {
        text if vertical || text.is_empty() => Item::new(Which::Vpn, TRAY),
        text => Item { small: Some(TRAY), ..Item::new(Which::Vpn, wide(12.0, text) + 40.0) },
    }));
    v.extend(pills::tray_items(m, TRAY));
    v.push(Item::new(Which::Arrow, pills::ARROW));
    v.extend(pills::with_pill(m).map(|a| {
        let icon = pills::icon_there(a, s, icons, STATUS_ICON, a.level.colour(ink, m.dark));
        if vertical || a.text.is_empty() {
            // its icon alone, if it has one: no countdown is to be seen then
            return Item { counts: a.counts().filter(|_| !icon), ..pills::addon_item(a, TRAY, None) };
        }
        let before = if a.icon.is_empty() { 0.0 } else { 20.0 } + if a.ring.is_some() { RING_SLOT } else { 0.0 };
        let full = wide(12.0, &pills::measured(a, m.now_secs, &fonts.regular)) + 20.0 + before;
        pills::addon_item(a, full, icon.then_some(TRAY))
    }));
    v
}

/// The room for an add-on's ring before its text.
const RING_SLOT: f32 = 20.0;

/// The room for the bell in the date and time button, and its size.
const BELL_SLOT: f32 = 24.0;
const BELL: f32 = 18.0;

/// The status button's icons: their size, and the room for each along a bottom or top taskbar (the battery is wider).
const STATUS_ICON: f32 = 16.0;
const STATUS_SLOT: f32 = 22.0;
const BATTERY_SLOT: f32 = 30.0;

/// The status button's length along the taskbar: its icons in a row, or (a side taskbar) one under the other.
fn status_len(vertical: bool, battery: bool) -> f32 {
    if vertical {
        12.0 + 2.0 * STATUS_SLOT + if battery { STATUS_SLOT } else { 0.0 }
    } else {
        12.0 + 2.0 * STATUS_SLOT + if battery { BATTERY_SLOT } else { 0.0 }
    }
}

/// What `paint` draws from.
pub fn key(k: &mut Key, m: &Model, hover: Option<usize>, end: &Plan) {
    k.add((hover, end, m.fylgja.snap.master, m.conf.taskbar_bin));
    pills::key(k, m);
    shell::apps_key(k, m);
}

/// The taskbar on a surface of `pix`'s size (`s` pixels to its units) along `edge`. Returns its click areas in pixels. `end` keeps what
/// its far end showed last.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap and scale, then what to draw, with what, and how it was
pub fn paint(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    edge: TaskbarEdge,
    fonts: &Fonts,
    icons: &mut Icons,
    hover: Option<usize>,
    end: &mut Plan,
) -> Vec<Hit> {
    let vertical = edge.vertical();
    let (w, h) = (pix.width() as f32 / s, pix.height() as f32 / s);
    let (len, thick) = if vertical { (h, w) } else { (w, h) };
    pix.fill(paint::color((0, 0, 0, 0)));
    let lk = shell::look(m.conf.dock_color, m.conf.dock_opacity, m.dark);
    // the strip, and a line along the side that faces the screen
    if lk.bg.3 > 0 {
        paint::fill_rounded(pix, 0.0, 0.0, w * s, h * s, 0.0, lk.bg);
    }
    let line = s.max(1.0);
    let edge_line = match edge {
        TaskbarEdge::Bottom => (0.0, 0.0, w * s, line),
        TaskbarEdge::Top => (0.0, h * s - line, w * s, line),
        TaskbarEdge::Left => (w * s - line, 0.0, line, h * s),
        TaskbarEdge::Right => (0.0, 0.0, line, h * s),
    };
    paint::fill_rounded(pix, edge_line.0, edge_line.1, edge_line.2, edge_line.3, 0.0, lk.border);
    let px = |r: Rect| (r.0 * s, r.1 * s, r.2 * s, r.3 * s);
    let mut hits: Vec<Hit> = vec![];
    let lit = |hits: &Vec<Hit>| hover == Some(hits.len());
    let button = |pix: &mut Pixmap, r: Rect, on: bool, hot: bool| {
        if hot {
            paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, lk.hover);
        } else if on {
            paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, (lk.hover.0, lk.hover.1, lk.hover.2, lk.hover.3 / 2));
        }
    };

    // ---- the far end, from the end inwards: the clock, the status button, Proton VPN, the tray, the arrow, the add-ons
    let items = shell::dock_items(m);
    let apps: Vec<&shell::DockItem> = items.iter().filter(|it| it.app_id != shell::TRASH_ID).collect();
    // the start button and a few apps keep their room; what may not give way takes the apps', never the start button's
    let bin = items.last().filter(|it| it.app_id == shell::TRASH_ID && m.conf.taskbar_bin);
    let bin_len = if bin.is_some() { BTN + GAP } else { 0.0 };
    let room = |apps: usize| len - 2.0 * END - group_len(apps) - GAP - bin_len;
    *end = barplan::plan(&far_end(m, s, edge, fonts, icons, lk.text), room(apps.len().min(4)), room(0), GAP, end);
    let battery = pills::battery(m);
    for slot in end.shown() {
        let across = match &slot.which {
            Which::Clock | Which::Status if vertical => thick - 8.0,
            Which::Clock | Which::Status => BTN,
            // its text across a side taskbar when it has no icon
            Which::Addon(id) if vertical && pills::addon(m, id).is_some_and(|(_, a)| a.icon.is_empty()) => thick - 8.0,
            _ => TRAY,
        };
        let r = piece(edge, len - END - slot.at - slot.len, slot.len, thick, across);
        // the status button is two areas (its battery and the rest): pointing at either lights it whole
        let hot = lit(&hits) || slot.which == Which::Status && battery.is_some() && hover == Some(hits.len() + 1);
        button(pix, r, false, hot);
        let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        let action = match &slot.which {
            Which::Clock => {
                // the time and the date, and the bell after them (the moon while Do not disturb is on) with the unread count
                let ((tx, ty), (bx, by)) = if vertical {
                    ((cx, r.1 + (r.3 - BELL_SLOT) / 2.0 + 2.0), (cx, r.1 + r.3 - BELL_SLOT / 2.0 - 4.0))
                } else {
                    ((r.0 + (r.2 - BELL_SLOT) / 2.0 + 2.0, cy), (r.0 + r.2 - BELL_SLOT / 2.0 - 6.0, cy))
                };
                let mut line = |size: f32, y: f32, c: Rgba, text: &str| {
                    let w = paint::text_width(&fonts.regular, size * s, text);
                    paint::draw_text(pix, &fonts.regular, size * s, tx * s - w / 2.0, y * s, c, text);
                };
                if slot.show == Show::Small {
                    line(12.0, ty, lk.text, &m.clock);
                } else {
                    line(12.0, ty - 7.5, lk.text, &m.clock);
                    line(11.5, ty + 8.0, lk.dim, if vertical { short_date(&m.date) } else { &m.date });
                }
                crate::centre::bell(pix, s, icons, (bx, by), BELL, m.conf.notify_dnd, lk.text);
                crate::centre::badge(pix, s, fonts, (bx + 8.5, by - 7.5), m.notifs.unread_count());
                Action::Clock
            }
            Which::Status => {
                let (vol, muted) = m.fylgja.snap.master.unwrap_or((100, false));
                let names = [m.status.net.icon(), crate::quick::volume_icon(vol, muted)];
                let isz = (STATUS_ICON * s) as u32;
                // along the button: its icons one after the other, then the battery
                let mut a = if vertical { r.1 } else { r.0 } + 6.0;
                for name in names {
                    let (ix, iy) = if vertical { (cx, a + STATUS_SLOT / 2.0) } else { (a + STATUS_SLOT / 2.0, cy) };
                    if let Some(ic) = icons.get_tinted(name, isz, lk.text) {
                        let half = STATUS_ICON / 2.0;
                        paint::draw_pixmap(pix, ic, ((ix - half) * s).round() as i32, ((iy - half) * s).round() as i32);
                    }
                    a += STATUS_SLOT;
                }
                if let Some((i, v, pct, charging)) = battery {
                    let slot = if vertical { STATUS_SLOT } else { BATTERY_SLOT };
                    let (bx, by) = if vertical { (cx - 12.5, a + slot / 2.0) } else { (a + (slot - 25.0) / 2.0, cy) };
                    shell::draw_battery(pix, s, bx, by, pct, charging, v.level, (lk.text, m.dark));
                    let br = if vertical { (r.0, a, r.2, slot) } else { (a, r.1, slot, r.3) };
                    hits.push(Hit { rect: px(br), action: Action::QuickBattery(i) });
                }
                Action::QuickSettings
            }
            Which::Tray(key) => {
                let Some(it) = m.tray.iter().find(|t| &t.key == key) else { continue };
                let tsz = (16.0 * s) as u32;
                let (ix, iy) = ((cx * s - tsz as f32 / 2.0).round() as i32, (cy * s - tsz as f32 / 2.0).round() as i32);
                match crate::tray::icon_pixmap(it, icons, tsz) {
                    Some(pm) => paint::draw_pixmap(pix, &pm, ix, iy),
                    None => {
                        let letter = it.letter();
                        let lw = paint::text_width(&fonts.bold, 11.0 * s, &letter);
                        paint::draw_text(pix, &fonts.bold, 11.0 * s, cx * s - lw / 2.0, cy * s, lk.text, &letter);
                    }
                }
                Action::Tray(key.clone())
            }
            Which::Arrow => {
                // it points to where the list opens: away from the screen's edge. Two lines, as our fonts have no sign for up and down
                let (dx, dy) = match edge {
                    TaskbarEdge::Bottom => (0.0, -1.0),
                    TaskbarEdge::Top => (0.0, 1.0),
                    TaskbarEdge::Left => (1.0, 0.0),
                    TaskbarEdge::Right => (-1.0, 0.0),
                };
                let at = |along: f32, across: f32| ((cx + dx * along - dy * across) * s, (cy + dy * along + dx * across) * s);
                paint::stroke_lines(pix, &[at(-2.0, -4.0), at(2.0, 0.0), at(-2.0, 4.0)], 1.6 * s, lk.dim);
                pills::draw_dot(pix, s, m, end, (r.0 + r.2 - 5.0, r.1 + 6.0));
                Action::Fold
            }
            Which::Addon(id) => {
                let Some((i, a)) = pills::addon(m, id) else { continue };
                let col = a.level.colour(lk.text, m.dark);
                let text = a.display(m.now_secs);
                let only_icon = vertical || text.is_empty() || slot.show == Show::Small;
                let icon_x = if only_icon { cx - STATUS_ICON / 2.0 } else { r.0 + 10.0 };
                let drawn =
                    !a.icon.is_empty() && pills::draw_icon(pix, s, icons, a, ((icon_x * s).round() as i32, cy * s), STATUS_ICON, col);
                if !only_icon {
                    let mut tx = if drawn { r.0 + 30.0 } else { r.0 + 10.0 };
                    if a.ring.is_some() {
                        pills::draw_ring(pix, s, a, ((tx + 7.0) * s, cy * s), 5.5, lk.text, col);
                        tx += RING_SLOT;
                    }
                    paint::draw_text(pix, &fonts.regular, 12.0 * s, tx * s, cy * s, col, &text);
                } else if !drawn {
                    // no icon to show on a side taskbar: as much of its text as fits across it
                    let short = crate::fylgja::fit(&fonts.regular, 10.5 * s, &text, (thick - 6.0) * s);
                    let sw = paint::text_width(&fonts.regular, 10.5 * s, &short);
                    paint::draw_text(pix, &fonts.regular, 10.5 * s, cx * s - sw / 2.0, cy * s, col, &short);
                }
                Action::Addon(i)
            }
            Which::Vpn => {
                let Some(state) = crate::vpn::shown(m) else { continue };
                let text = if vertical || slot.show == Show::Small { "" } else { state.short() };
                let icon_x = if text.is_empty() { cx - STATUS_ICON / 2.0 } else { r.0 + 10.0 };
                if let Some(ic) = icons.get_tinted(state.icon(), (STATUS_ICON * s) as u32, lk.text) {
                    paint::draw_pixmap(pix, ic, (icon_x * s).round() as i32, ((cy - STATUS_ICON / 2.0) * s).round() as i32);
                }
                paint::draw_text(pix, &fonts.regular, 12.0 * s, (r.0 + 30.0) * s, cy * s, lk.text, text);
                Action::Vpn
            }
            // these stand elsewhere, or have no place on a taskbar
            Which::Start | Which::Desktops | Which::Name | Which::Battery | Which::Unread | Which::Bluetooth | Which::Network => continue,
        };
        hits.push(Hit { rect: px(r), action });
    }
    if let Some(it) = bin {
        // at the far end's inner side, so that it stays there however many apps are open
        let r = piece(edge, len - END - end.used - bin_len, BTN, thick, BTN);
        button(pix, r, false, lit(&hits));
        app_icon(pix, s, (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0), it, fonts, icons);
        hits.push(Hit { rect: px(r), action: Action::Dock(it.app_id.clone()) });
    }
    let tail_len = end.used + GAP + bin_len;

    // ---- the start button and the apps, from the start or in the middle
    let start = group_start(m.conf.taskbar_align, len, group_len(apps.len()), tail_len);
    let fit = apps_that_fit(len, start, tail_len, apps.len());
    let start = group_start(m.conf.taskbar_align, len, group_len(fit), tail_len);
    let r = piece(edge, start, BTN, thick, BTN);
    button(pix, r, false, lit(&hits));
    let lsz = (22.0 * s) as u32;
    if let Some(ic) = icons.start_mark(lsz, lk.text) {
        let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        paint::draw_pixmap(pix, ic, (cx * s - lsz as f32 / 2.0).round() as i32, (cy * s - lsz as f32 / 2.0).round() as i32);
    }
    hits.push(Hit { rect: px(r), action: Action::Logo });
    let mut at = start + BTN + GAP;
    for it in apps.iter().take(fit) {
        let r = piece(edge, at, BTN, thick, BTN);
        if m.ask_lit && it.wins.iter().any(|&wi| shell::asks(&m.wins[wi].app_id)) {
            shell::paint_ask(pix, px(r), s, shell::ask_colour(m.dark, yggdrasil_conf::integrations::default_highlight()));
        } else {
            button(pix, r, it.active, lit(&hits));
        }
        let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        app_icon(pix, s, (cx, cy), it, fonts, icons);
        // running: a short line on the side toward the screen's edge; the focused app's is longer and in the accent
        if !it.wins.is_empty() {
            let (long, c): (f32, Rgba) = if it.active { (16.0, paint::accent(255)) } else { (6.0, lk.dim) };
            let mark = match edge {
                TaskbarEdge::Bottom => (cx - long / 2.0, r.1 + r.3 - 3.0, long, 3.0),
                TaskbarEdge::Top => (cx - long / 2.0, r.1, long, 3.0),
                TaskbarEdge::Left => (r.0, cy - long / 2.0, 3.0, long),
                TaskbarEdge::Right => (r.0 + r.2 - 3.0, cy - long / 2.0, 3.0, long),
            };
            paint::fill_rounded(pix, mark.0 * s, mark.1 * s, mark.2 * s, mark.3 * s, 1.5 * s, c);
        }
        hits.push(Hit { rect: px(r), action: Action::Dock(it.app_id.clone()) });
        at += BTN + GAP;
    }
    hits
}

/// An app's icon (or the Recycle Bin's) with its middle at (cx, cy), in the taskbar's units.
fn app_icon(pix: &mut Pixmap, s: f32, (cx, cy): (f32, f32), it: &shell::DockItem, fonts: &Fonts, icons: &mut Icons) {
    let isz = (ICON * s) as u32;
    let (ix, iy) = ((cx * s - isz as f32 / 2.0).round() as i32, (cy * s - isz as f32 / 2.0).round() as i32);
    match (it.guest, icons.get_app(&it.icon, isz)) {
        (Some(colour), _) => shell::paint_guest(pix, fonts, (ix as f32, iy as f32, ICON * s), &it.name, colour),
        (_, Some(p)) => paint::draw_pixmap(pix, p, ix, iy),
        _ => {
            // no icon in the theme: a tile in a deep shade of the accent with the app's first letter, as the dock draws it
            let (tile, ink) = paint::letter_tile();
            paint::fill_rounded(pix, ix as f32, iy as f32, ICON * s, ICON * s, 6.0 * s, tile);
            let letter: String = it.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            let lw = paint::text_width(&fonts.bold, 13.0 * s, &letter);
            paint::draw_text(pix, &fonts.bold, 13.0 * s, cx * s - lw / 2.0, cy * s, ink, &letter);
        }
    }
}

/// The taskbar's own menu (a right click on its empty part), as the tray pop-up's menus are keyed.
pub const MENU: &str = "taskbar";
const M_TASK_MANAGER: i32 = 1;
/// The activity graph `paint_menu_glyph` draws (also on the button in Fylgja's Stats).
pub const GRAPH: i32 = M_TASK_MANAGER;
const M_SETTINGS: i32 = 2;
/// The gear `paint_menu_glyph` draws (quick settings' way to Settings, where the icon theme has none).
pub const GEAR: i32 = M_SETTINGS;
const M_LOCK: i32 = 7;
/// The menu's edges in its order, with their entries' ids.
const M_EDGES: [(i32, TaskbarEdge); 4] = [(3, TaskbarEdge::Left), (4, TaskbarEdge::Top), (5, TaskbarEdge::Right), (6, TaskbarEdge::Bottom)];
/// The program the Task Manager entry and the button in Fylgja's Stats start (as Ctrl+Shift+Esc does).
pub const TASK_MANAGER: &str = "yggdrasil-taskmanager";

/// What an entry of the taskbar's menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuChoice {
    TaskManager,
    Settings,
    Edge(TaskbarEdge),
    Lock,
}

/// The taskbar's menu: the Task Manager (only when it is installed: `task_manager`), Taskbar settings, the edges (the current one
/// ticked; only while unlocked: a locked taskbar is not moved) and "Lock the taskbar" (ticked while locked).
pub fn menu_items(c: &PanelConf, task_manager: bool) -> Vec<crate::tray::MenuItem> {
    let mk = |id: i32, label: &str, checked: Option<bool>| crate::tray::MenuItem {
        id,
        label: label.into(),
        enabled: true,
        separator: false,
        checked,
        children: vec![],
    };
    let mut v = vec![];
    if task_manager {
        v.push(mk(M_TASK_MANAGER, "Task Manager", None));
        v.push(crate::tray::MenuItem { separator: true, ..mk(0, "", None) });
    }
    v.push(mk(M_SETTINGS, "Taskbar settings", None));
    for (id, e) in M_EDGES.into_iter().filter(|_| !c.taskbar_locked) {
        let name = match e {
            TaskbarEdge::Left => "Left",
            TaskbarEdge::Top => "Top",
            TaskbarEdge::Right => "Right",
            TaskbarEdge::Bottom => "Bottom",
        };
        v.push(mk(id, name, Some(e == c.taskbar_edge)));
    }
    v.push(mk(M_LOCK, "Lock the taskbar", Some(c.taskbar_locked)));
    v
}

/// What the menu's entry `id` does.
pub fn menu_choice(id: i32) -> Option<MenuChoice> {
    match id {
        M_TASK_MANAGER => Some(MenuChoice::TaskManager),
        M_SETTINGS => Some(MenuChoice::Settings),
        M_LOCK => Some(MenuChoice::Lock),
        _ => M_EDGES.iter().find(|(i, _)| *i == id).map(|(_, e)| MenuChoice::Edge(*e)),
    }
}

/// Whether a program is installed: a file of that name in a folder of PATH (asked as the menu opens).
pub fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// The picture in front of a menu entry, in an 18 x 18 box at (x, y) (the card's units; `s` pixels to them): an activity graph
/// for the Task Manager, a gear for the settings, a screen with that edge's band for an edge, and for "Lock the taskbar" a tick
/// while locked (nothing while not), as Windows 10 has it.
pub fn paint_menu_glyph(pix: &mut Pixmap, s: f32, id: i32, checked: Option<bool>, (x, y): (f32, f32), c: Rgba) {
    let line = 1.4 * s;
    let screen = |pix: &mut Pixmap| paint::stroke_rounded(pix, (x + 1.0) * s, (y + 3.0) * s, 16.0 * s, 12.0 * s, 2.5 * s, line, c);
    let pts = |v: &[(f32, f32)]| v.iter().map(|(a, b)| ((x + a) * s, (y + b) * s)).collect::<Vec<_>>();
    match menu_choice(id) {
        Some(MenuChoice::TaskManager) => {
            screen(pix);
            let graph = pts(&[(3.5, 9.5), (6.0, 9.5), (7.5, 6.5), (9.5, 12.0), (11.5, 7.5), (12.5, 9.5), (14.5, 9.5)]);
            paint::stroke_lines(pix, &graph, 1.3 * s, c);
        }
        Some(MenuChoice::Settings) => {
            let (cx, cy) = ((x + 9.0) * s, (y + 9.0) * s);
            paint::stroke_arc(pix, cx, cy, 5.0 * s, 1.4 * s, 1.0, c);
            paint::stroke_arc(pix, cx, cy, 2.0 * s, 1.3 * s, 1.0, c);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let (dx, dy) = (a.cos(), a.sin());
                paint::stroke_lines(pix, &[(cx + dx * 5.4 * s, cy + dy * 5.4 * s), (cx + dx * 7.6 * s, cy + dy * 7.6 * s)], 1.8 * s, c);
            }
        }
        Some(MenuChoice::Edge(e)) => {
            screen(pix);
            let band = match e {
                TaskbarEdge::Left => (1.0, 3.0, 4.5, 12.0),
                TaskbarEdge::Right => (12.5, 3.0, 4.5, 12.0),
                TaskbarEdge::Top => (1.0, 3.0, 16.0, 4.0),
                TaskbarEdge::Bottom => (1.0, 11.0, 16.0, 4.0),
            };
            paint::fill_rounded(pix, (x + band.0) * s, (y + band.1) * s, band.2 * s, band.3 * s, 2.0 * s, c);
        }
        Some(MenuChoice::Lock) if checked == Some(true) => {
            paint::stroke_lines(pix, &pts(&[(3.0, 9.5), (7.0, 13.5), (15.0, 4.5)]), 1.8 * s, c);
        }
        Some(MenuChoice::Lock) | None => {}
    }
}

/// A tick at (x, y), the middle of a 12 x 12 box: the menu's current edge.
pub fn paint_tick(pix: &mut Pixmap, s: f32, (x, y): (f32, f32), c: Rgba) {
    let pts: Vec<(f32, f32)> = [(-5.0, 0.5), (-1.5, 4.0), (5.0, -4.0)].iter().map(|(a, b)| ((x + a) * s, (y + b) * s)).collect();
    paint::stroke_lines(pix, &pts, 1.8 * s, c);
}

/// Where the dragged taskbar would go: its outline on that edge, in the accent, over everything (`pix` is the preview's surface,
/// as big as the taskbar would be there).
pub fn paint_drop(pix: &mut Pixmap, s: f32) {
    pix.fill(paint::color((0, 0, 0, 0)));
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    let inset = 4.0 * s;
    paint::fill_rounded(pix, inset, inset, w - 2.0 * inset, h - 2.0 * inset, 10.0 * s, paint::accent(70));
    paint::stroke_rounded(
        pix,
        inset + s,
        inset + s,
        w - 2.0 * inset - 2.0 * s,
        h - 2.0 * inset - 2.0 * s,
        10.0 * s,
        2.0 * s,
        paint::accent(255),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_taskbar_goes_to_the_edge_the_pointer_points_at() {
        let (w, h) = (1600.0, 900.0);
        assert_eq!(edge_at(w, h, 800.0, 880.0), TaskbarEdge::Bottom);
        assert_eq!(edge_at(w, h, 800.0, 20.0), TaskbarEdge::Top);
        assert_eq!(edge_at(w, h, 30.0, 450.0), TaskbarEdge::Left);
        assert_eq!(edge_at(w, h, 1570.0, 450.0), TaskbarEdge::Right);
        // the screen is cut along its diagonals, not by distance in pixels: near the bottom left corner, below the diagonal
        assert_eq!(edge_at(w, h, 200.0, 850.0), TaskbarEdge::Bottom);
        assert_eq!(edge_at(w, h, 100.0, 700.0), TaskbarEdge::Left);
    }

    #[test]
    fn the_taskbar_sits_against_its_edge() {
        let screen = (1600.0, 900.0);
        assert_eq!(origin(TaskbarEdge::Bottom, screen, (1600.0, 48.0)), (0.0, 852.0));
        assert_eq!(origin(TaskbarEdge::Top, screen, (1600.0, 48.0)), (0.0, 0.0));
        assert_eq!(origin(TaskbarEdge::Left, screen, (64.0, 900.0)), (0.0, 0.0));
        assert_eq!(origin(TaskbarEdge::Right, screen, (64.0, 900.0)), (1536.0, 0.0));
    }

    #[test]
    fn a_card_hangs_beside_the_taskbar_on_every_edge_and_stays_on_the_surface() {
        let area = (1600.0, 852.0);
        let card = (300.0, 200.0);
        let at = |edge, along| Hang { edge, along, inset: 0.0 }.place(area, card);
        assert_eq!(at(TaskbarEdge::Bottom, 800.0), (650.0, 852.0 - 200.0 - MARGIN));
        assert_eq!(at(TaskbarEdge::Top, 800.0), (650.0, MARGIN));
        assert_eq!(at(TaskbarEdge::Bottom, 20.0).0, MARGIN, "kept inside at the start");
        assert_eq!(at(TaskbarEdge::Bottom, 1590.0).0, 1600.0 - 300.0 - MARGIN, "and at the end");
        assert_eq!(at(TaskbarEdge::Left, 400.0), (MARGIN, 300.0));
        assert_eq!(at(TaskbarEdge::Right, 840.0), (1600.0 - 300.0 - MARGIN, 852.0 - 200.0 - MARGIN));
        // a card bigger than the surface starts at its margin
        assert_eq!(Hang { edge: TaskbarEdge::Bottom, along: 50.0, inset: 0.0 }.place((200.0, 100.0), card), (MARGIN, MARGIN));
        // an auto-hidden taskbar reserves nothing: the card keeps clear of it all the same
        assert_eq!(Hang { edge: TaskbarEdge::Top, along: 800.0, inset: 48.0 }.place(area, card), (650.0, 48.0 + MARGIN));
        assert_eq!(Hang { edge: TaskbarEdge::Left, along: 400.0, inset: 64.0 }.place(area, card).0, 64.0 + MARGIN);
    }

    #[test]
    fn the_window_list_stays_while_the_pointer_is_between_it_and_its_button() {
        let card = (500.0, 10.0, 300.0, 200.0);
        let top = Hang { edge: TaskbarEdge::Top, along: 650.0, inset: 0.0 };
        assert!(top.safe(card, (650.0, 5.0), 40.0, 70.0), "between the button and the card");
        assert!(top.safe(card, (600.0, 150.0), 40.0, 70.0), "on the card");
        assert!(!top.safe(card, (650.0, 400.0), 40.0, 70.0), "well below it");
        assert!(!top.safe(card, (1200.0, 5.0), 40.0, 70.0), "far along the taskbar");
        let left = Hang { edge: TaskbarEdge::Left, along: 300.0, inset: 0.0 };
        let card = (10.0, 200.0, 300.0, 200.0);
        assert!(left.safe(card, (4.0, 300.0), 40.0, 70.0) && left.safe(card, (200.0, 380.0), 40.0, 70.0));
        assert!(!left.safe(card, (500.0, 300.0), 40.0, 70.0) && !left.safe(card, (20.0, 800.0), 40.0, 70.0));
    }

    #[test]
    fn the_apps_sit_at_the_start_or_in_the_middle_and_never_under_the_far_end() {
        let tail = 300.0;
        assert_eq!(group_start(TaskbarAlign::Start, 1600.0, group_len(5), tail), END);
        let mid = group_start(TaskbarAlign::Center, 1600.0, group_len(5), tail);
        assert!((mid + group_len(5) / 2.0 - 800.0).abs() < 0.01, "centred: {mid}");
        // a long row in the middle moves toward the start rather than under the clock and the tray
        let long = group_start(TaskbarAlign::Center, 1600.0, group_len(28), tail);
        assert!(long + group_len(28) <= 1600.0 - tail - END + 0.01, "{long}");
        // more apps than room: only those that fit
        let fit = apps_that_fit(1600.0, END, tail, 60);
        assert!(fit < 60 && END + group_len(fit) <= 1600.0 - tail - END, "{fit}");
        assert_eq!(apps_that_fit(1600.0, END, tail, 3), 3);
    }

    #[test]
    fn the_menu_has_the_edges_only_while_unlocked_and_the_task_manager_only_when_installed() {
        let c = PanelConf { taskbar_edge: TaskbarEdge::Right, taskbar_locked: false, ..PanelConf::default() };
        let items = menu_items(&c, true);
        let labels: Vec<&str> = items.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["Task Manager", "", "Taskbar settings", "Left", "Top", "Right", "Bottom", "Lock the taskbar"]);
        assert!(items[1].separator);
        let ticked: Vec<&str> = items.iter().filter(|m| m.checked.is_some()).map(|m| m.label.as_str()).collect();
        assert_eq!(ticked, ["Left", "Top", "Right", "Bottom", "Lock the taskbar"]);
        let on: Vec<&str> = items.iter().filter(|m| m.checked == Some(true)).map(|m| m.label.as_str()).collect();
        assert_eq!(on, ["Right"], "the current edge; the lock is off");
        let locked = PanelConf { taskbar_locked: true, ..c };
        let labels: Vec<String> = menu_items(&locked, true).into_iter().map(|m| m.label).collect();
        assert_eq!(labels, ["Task Manager", "", "Taskbar settings", "Lock the taskbar"], "locked: not moved, no edges");
        assert_eq!(menu_items(&locked, true).last().and_then(|m| m.checked), Some(true));
        assert!(!menu_items(&c, false).iter().any(|m| m.label == "Task Manager" || m.separator), "hidden, never greyed out");
        for m in items.iter().filter(|m| !m.separator) {
            assert!(menu_choice(m.id).is_some(), "{}", m.label);
        }
        assert_eq!(menu_choice(4), Some(MenuChoice::Edge(TaskbarEdge::Top)));
        assert_eq!(menu_choice(0), None);
    }

    /// YGG-361: the Recycle Bin is beside the far end's things on every edge, clear of them and of the apps however many are open, under
    /// Windows' name; switched off, its room is the apps' again.
    #[test]
    fn the_recycle_bin_has_its_place_beside_the_far_end() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        for edge in TaskbarEdge::ALL {
            let mut m = crate::quick::tests_model();
            m.conf = PanelConf { layout: yggdrasil_conf::DesktopLayout::Windows, taskbar_edge: edge, ..PanelConf::default() };
            for i in 0..60 {
                m.apps.push(crate::apps::App { id: format!("app{i}"), name: format!("App {i}"), ..Default::default() });
                m.pinned.push(format!("app{i}"));
            }
            let mut painted = |m: &Model| {
                let size = if edge.vertical() { (64, 900) } else { (1600, 48) };
                let mut pix = Pixmap::new(size.0, size.1).unwrap();
                paint(&mut pix, 1.0, m, edge, &fonts, &mut icons, None, &mut Plan::default())
            };
            let apps = |hits: &[Hit]| hits.iter().filter(|h| matches!(&h.action, Action::Dock(id) if id != shell::TRASH_ID)).count();
            let bin = Action::Dock(shell::TRASH_ID.into());
            let hits = painted(&m);
            let at: Vec<usize> = (0..hits.len()).filter(|i| hits[*i].action == bin).collect();
            assert_eq!(at.len(), 1, "{edge:?}");
            let span = |r: Rect| if edge.vertical() { (r.1, r.1 + r.3) } else { (r.0, r.0 + r.2) };
            let (from, to) = span(hits[at[0]].rect);
            for (i, h) in hits.iter().enumerate().filter(|(i, _)| *i != at[0]) {
                let (a, b) = span(h.rect);
                // what was drawn before it is the far end, what comes after it the start button and the apps
                assert!(if i < at[0] { a >= to } else { b <= from }, "{edge:?}: {:?} at {a} to {b}, the bin at {from} to {to}", h.action);
            }
            assert_eq!(shell::dock_items(&m).last().map(|it| it.name.clone()), Some("Recycle Bin".to_string()));
            let with = apps(&hits);
            m.conf.taskbar_bin = false;
            let hits = painted(&m);
            assert!(!hits.iter().any(|h| h.action == bin), "{edge:?}: switched off");
            assert_eq!(apps(&hits), with + 1, "{edge:?}: its room is an app's");
        }
    }

    /// The status button is one button to the pointer, with its battery an area of its own first (a right click there opens the
    /// battery's card); on a computer without a battery it has none.
    #[test]
    fn the_status_buttons_battery_is_its_own_area_inside_it() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        for edge in TaskbarEdge::ALL {
            let conf = PanelConf { layout: yggdrasil_conf::DesktopLayout::Windows, taskbar_edge: edge, ..PanelConf::default() };
            let mut m = crate::quick::tests_model();
            m.conf = conf;
            let size = if edge.vertical() { (64, 900) } else { (1600, 48) };
            let paint_with = |m: &Model, icons: &mut Icons| {
                let mut pix = Pixmap::new(size.0, size.1).unwrap();
                paint(&mut pix, 1.0, m, edge, &fonts, icons, None, &mut Plan::default())
            };
            let hits = paint_with(&m, &mut icons);
            assert!(
                hits.iter().any(|h| h.action == Action::QuickSettings) && !hits.iter().any(|h| matches!(h.action, Action::QuickBattery(_)))
            );
            m.addons.push(crate::addons::View {
                id: shell::BATTERY_ADDON.into(),
                lines: vec![crate::addons::Line { percent: Some(72.0), ..Default::default() }],
                ..Default::default()
            });
            let hits = paint_with(&m, &mut icons);
            let at = |a: &Action| hits.iter().position(|h| &h.action == a).unwrap_or_else(|| panic!("{a:?} on {edge:?}"));
            let (b, q) = (at(&Action::QuickBattery(0)), at(&Action::QuickSettings));
            assert_eq!(b + 1, q, "the battery first, then the whole button");
            let (br, qr) = (hits[b].rect, hits[q].rect);
            assert!(br.0 >= qr.0 && br.1 >= qr.1 && br.0 + br.2 <= qr.0 + qr.2 + 0.01 && br.1 + br.3 <= qr.1 + qr.3 + 0.01, "{edge:?}");
        }
    }

    /// YGG-416: a picture of one's own is on the start button in its own colours, on the taskbar and on the top bar, and the logo is back
    /// once it is gone or is none of ours.
    #[test]
    fn the_start_button_shows_a_picture_of_ones_own() {
        let Some(fonts) = Fonts::load() else { return };
        let file = std::env::temp_dir().join(format!("ygg-start-picture-{}.png", std::process::id()));
        let picture = |side: u32| {
            let mut p = Pixmap::new(side, side).unwrap();
            p.fill(resvg::tiny_skia::Color::from_rgba8(0, 200, 0, 255));
            p.encode_png().unwrap()
        };
        let mut icons = Icons::new();
        let green = |icons: &mut Icons| {
            let m = pills::tests::model(PanelConf::default(), vec![], 0);
            let count = |pix: &Pixmap| pix.pixels().iter().filter(|p| (p.red(), p.green(), p.blue()) == (0, 200, 0)).count();
            let (mut under, mut top) = (Pixmap::new(1600, thickness(&m.conf)).unwrap(), Pixmap::new(1600, 40).unwrap());
            paint(&mut under, 1.0, &m, TaskbarEdge::Bottom, &fonts, icons, None, &mut Plan::default());
            shell::paint_bar(&mut top, 1.0, false, &m, &fonts, icons, None, &mut Default::default());
            (count(&under), count(&top))
        };
        assert!(!icons.read_start_picture(&file));
        assert_eq!(green(&mut icons), (0, 0), "the logo");
        for side in [128, 16] {
            std::fs::write(&file, picture(side)).unwrap();
            assert!(icons.read_start_picture(&file) && !icons.read_start_picture(&file), "read again only when it is another one");
            assert_eq!(green(&mut icons), (22 * 22, 15 * 15), "{side}");
        }
        // one that the helper did not write is not shown
        std::fs::write(&file, picture(200)).unwrap();
        assert!(icons.read_start_picture(&file));
        assert_eq!(green(&mut icons), (0, 0));
        std::fs::remove_file(&file).unwrap();
        assert!(!icons.read_start_picture(&file));
    }

    /// YGG-417: a system built on this desktop had Labyrinth's arrowhead on its start button. The mark is its own now, as a shape in the
    /// colour of the text, whatever colours the drawing has.
    #[test]
    fn the_start_button_shows_the_systems_own_mark() {
        let file = std::env::temp_dir().join(format!("ygg-mark-{}.svg", std::process::id()));
        let of = |icons: &mut Icons, ink| icons.start_mark(20, ink).unwrap().clone();
        let mut icons = Icons::new();
        let (white, black) = ((255, 255, 255, 255), (0, 0, 0, 255));
        let arrowhead = of(&mut icons, white);
        let square = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'><g fill='#437569'><path d='M0 0H5V10H0Z'/>\
                      <path d='M5 0H10V5H5Z' fill='red'/></g></svg>";
        std::fs::write(&file, square).unwrap();
        icons.read_mark(&file);
        for (ink, level) in [(white, 255), (black, 0)] {
            let mark = of(&mut icons, ink);
            let full = mark.pixels().iter().filter(|p| p.alpha() == 255).count();
            assert_eq!(full, 300, "three quarters of 20 x 20");
            assert!(mark.pixels().iter().all(|p| p.alpha() == 0 || (p.red(), p.green(), p.blue()) == (level, level, level)));
        }
        // a drawing that is none, or is gone: the one that is built in
        std::fs::write(&file, "nothing to draw").unwrap();
        icons.read_mark(&file);
        assert!(of(&mut icons, white).data() == arrowhead.data());
        std::fs::remove_file(&file).unwrap();
        icons.read_mark(&file);
        assert!(of(&mut icons, white).data() == arrowhead.data());
    }

    /// YGG-585: on a crowded taskbar the add-ons were drawn on over the start button and off the screen. Now they give way, and the apps
    /// keep their room as long as there is something that can.
    #[test]
    fn nothing_on_the_taskbar_is_over_another_or_off_it() {
        use pills::tests::{faults, model, sets, TEXT_SIZES};
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut bad = vec![];
        for (name, addons, trays) in sets() {
            for (text_scale, edge) in TEXT_SIZES.into_iter().flat_map(|t| TaskbarEdge::ALL.map(|e| (t, e))) {
                let conf =
                    PanelConf { text_scale, layout: yggdrasil_conf::DesktopLayout::Windows, taskbar_edge: edge, ..PanelConf::default() };
                let m = model(conf, addons.clone(), trays);
                let battery = pills::battery(&m).unwrap().0;
                let mut all = vec![Action::Logo, Action::Clock, Action::QuickSettings, Action::QuickBattery(battery), Action::Vpn];
                all.extend((0..m.addons.len()).filter(|i| *i != battery).map(Action::Addon));
                all.extend(m.tray.iter().map(|t| Action::Tray(t.key.clone())));
                for (w, h) in [(1024, 600), (1280, 720), (1366, 768), (1920, 1080), (3440, 1440)] {
                    let (wide, high) = if edge.vertical() { (thickness(&conf), h) } else { (w, thickness(&conf)) };
                    let mut pix = Pixmap::new(wide, high).unwrap();
                    let mut end = Plan::default();
                    let hits = paint(&mut pix, paint::zoom(&conf), &m, edge, &fonts, &mut icons, None, &mut end);
                    let mut found = faults(&m, &hits, &end, &pix, &all);
                    let sign = m.addons.iter().position(|a| yggdrasil_conf::signs::of(&a.id).is_some());
                    if sign.is_some_and(|i| !hits.iter().any(|h| h.action == Action::Addon(i))) {
                        found.push("the sign is not on the taskbar".into());
                    }
                    let apps = hits.iter().filter(|h| matches!(h.action, Action::Dock(_))).count();
                    let may_go = |w: &Which| matches!(w, Which::Tray(_) | Which::Addon(_)) && *w != Which::Addon("screen-sharing".into());
                    if apps < 4 && end.shown().any(|s| may_go(&s.which)) {
                        found.push(format!("only {apps} apps have room"));
                    }
                    bad.extend(found.into_iter().map(|f| format!("{name}, {w} x {h}, {edge:?} at {text_scale} %: {f}")));
                }
            }
        }
        assert!(bad.is_empty(), "{} faults, the first: {}", bad.len(), bad[0]);
    }

    /// Along a side an add-on is its icon alone, so no countdown is to be seen there; one without an icon shows its text.
    #[test]
    fn a_countdown_is_to_be_seen_but_for_an_icon_on_a_side() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut counts = |taskbar_edge: TaskbarEdge, icon: &str| {
            let timer = pills::tests::addon("timer", "Timer", r#"{"text":"Tea {countdown}","until":299}"#, icon);
            let m = pills::tests::model(PanelConf { taskbar_edge, ..PanelConf::default() }, vec![timer], 0);
            let size = if taskbar_edge.vertical() { (64, 1200) } else { (1600, 48) };
            let (mut pix, mut end) = (Pixmap::new(size.0, size.1).unwrap(), Plan::default());
            paint(&mut pix, 1.0, &m, taskbar_edge, &fonts, &mut icons, None, &mut end);
            end.counting(0)
        };
        assert_eq!([TaskbarEdge::Bottom, TaskbarEdge::Left].map(|e| counts(e, "timer")), [true, false]);
        assert_eq!([TaskbarEdge::Bottom, TaskbarEdge::Left].map(|e| counts(e, "")), [true, true]);
    }

    /// The ring of an add-on (how far a limit is used) is before its text, filled as far as it says, and has room of its own.
    #[test]
    fn an_add_ons_ring_is_before_its_text() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut drawn = |ring: &str| {
            let agents = pills::tests::addon("agents", "Agents", &format!(r#"{{"text":"78%"{ring}}}"#), "");
            let m = pills::tests::model(PanelConf::default(), vec![agents], 0);
            let (mut pix, mut end) = (Pixmap::new(1600, 48).unwrap(), Plan::default());
            let hits = paint(&mut pix, 1.0, &m, TaskbarEdge::Bottom, &fonts, &mut icons, None, &mut end);
            let r = hits.iter().find(|h| h.action == Action::Addon(0)).expect("its button").rect;
            // where the ring's upper right and lower left quarters are, and how wide the button is
            let (x, y) = (r.0 as u32 + 17, r.1 as u32 + r.3 as u32 / 2);
            let ink = |x: u32, y: u32| pix.pixel(x, y).map_or(0, |p| p.red() as u32);
            (ink(x + 4, y - 4), ink(x - 4, y + 4), r.2)
        };
        let (bare, full) = (drawn(""), drawn(r#","ring":100"#));
        let part = drawn(r#","ring":30"#);
        assert_eq!(full.2, bare.2 + RING_SLOT, "room for it");
        assert_eq!(part.0, full.0, "filled in the first quarter");
        assert!(part.1 + 60 < full.1, "and faint in the third: {} and {}", part.1, full.1);
    }

    /// The arrow points away from the screen's edge, to where its list opens: there is ink at its tip and none across from it.
    #[test]
    fn the_arrow_points_to_its_list() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        use TaskbarEdge::{Bottom, Left, Right, Top};
        for (edge, (dx, dy)) in [(Bottom, (0.0, -1.0)), (Top, (0.0, 1.0)), (Left, (1.0, 0.0)), (Right, (-1.0, 0.0))] {
            let conf = PanelConf { text_scale: 175, taskbar_edge: edge, ..PanelConf::default() };
            let m = pills::tests::model(conf, vec![], 12);
            let size = if edge.vertical() { (thickness(&conf), 1200) } else { (1600, thickness(&conf)) };
            let mut pix = Pixmap::new(size.0, size.1).unwrap();
            let hits = paint(&mut pix, 1.75, &m, edge, &fonts, &mut icons, None, &mut Plan::default());
            let r = hits.iter().find(|h| h.action == Action::Fold).unwrap().rect;
            let at = |along: f32| {
                let (x, y) = (r.0 + r.2 / 2.0 + dx * along * 1.75, r.1 + r.3 / 2.0 + dy * along * 1.75);
                pix.pixel(x as u32, y as u32).unwrap().red()
            };
            assert!(at(1.4) > at(-2.0) + 60, "{edge:?}: {} at the tip, {} across from it", at(1.4), at(-2.0));
        }
    }

    #[test]
    fn a_side_taskbar_shows_the_short_date() {
        assert_eq!(short_date("Tue Dec 2"), "Dec 2");
        assert_eq!(short_date("2.12."), "2.12.");
    }
}
