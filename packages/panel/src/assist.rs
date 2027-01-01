//! Snap Assist: after a window goes into a zone (zones.rs), the layout's other zones are offered to the other windows open on that
//! screen's desktop. The first empty zone shows those windows as tiles; a click (or Enter) puts that window there and the next empty
//! zone takes its turn, until every zone is filled or no window is left. A click anywhere else, or Escape, stops (what was placed
//! stays). One look at the compositor's windows when it opens (yggdrasil-wm); nothing runs while it waits.

use resvg::tiny_skia::Pixmap;
use yggdrasil_conf::zones::{self, Layout, Monitor, Rect};

use crate::apps::{self, App};
use crate::drawn::{Counted, Key};
use crate::paint::{self, Fonts, Icons};
use crate::tones;
use crate::zones::{Rect4, Session};

/// A window that can fill a zone.
#[derive(Clone, Debug, PartialEq)]
pub struct Win {
    pub address: String,
    pub class: String,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct Assist {
    pub monitor: Monitor,
    pub layout: Layout,
    pub gap: u32,
    /// The zones still empty, in the order they are offered.
    pub empty: Vec<usize>,
    pub wins: Vec<Win>,
    /// The tile chosen with the keyboard.
    pub sel: usize,
    /// How far the tiles are scrolled (rows).
    pub scroll: usize,
}

/// The windows on desktop `workspace` of `screen`, not hidden, minimized or full-screen, other than `placed`, in the
/// compositor's order.
pub fn offer(windows: Vec<yggdrasil_wm::Window>, screen: &yggdrasil_wm::Screen, workspace: i64, placed: &str) -> Vec<Win> {
    windows
        .into_iter()
        .filter(|c| c.monitor.as_deref() == Some(screen.name.as_str()) && c.workspace == Some(workspace))
        .filter(|c| c.mapped && !c.hidden && !c.fullscreen && !c.special && c.id != placed)
        .map(|c| Win { address: c.id, class: c.class, title: c.title })
        .collect()
}

/// After a window went into zone `hit` of the session's layouts: the other zones and windows, if there is anything to offer.
pub fn begin(s: &Session, (li, zi): (usize, usize)) -> Option<Assist> {
    let layout = s.layouts.get(li)?.clone();
    let empty: Vec<usize> = (0..layout.zones.len()).filter(|z| *z != zi).collect();
    if empty.is_empty() {
        return None;
    }
    let desk = yggdrasil_wm::Desk::detect()?;
    let screen = desk.screens().into_iter().find(|m| m.name == s.monitor.name)?;
    let ws = screen.active_workspace?;
    let wins = offer(desk.windows(), &screen, ws, &s.address);
    if wins.is_empty() {
        return None;
    }
    Some(Assist { monitor: s.monitor.clone(), layout, gap: s.gap, empty, wins, sel: 0, scroll: 0 })
}

impl Assist {
    /// Where a zone is on the screen (global logical pixels).
    pub fn zone_rect(&self, z: usize) -> Option<Rect> {
        Some(zones::place(*self.layout.zones.get(z)?, self.monitor.free_area(), self.gap))
    }

    /// Window `w` goes into the zone whose turn it is: returns where (address, rectangle) and whether anything is left to
    /// offer. The window leaves the choices; the next empty zone takes its turn.
    pub fn take(&mut self, w: usize) -> Option<((String, Rect), bool)> {
        let z = *self.empty.first()?;
        let rect = self.zone_rect(z)?;
        let win = (w < self.wins.len()).then(|| self.wins.remove(w))?;
        self.empty.remove(0);
        self.sel = 0;
        self.scroll = 0;
        Some(((win.address, rect), !self.empty.is_empty() && !self.wins.is_empty()))
    }

    /// Arrow keys and Tab: the next or previous tile (wrapping).
    pub fn step(&mut self, by: i32) {
        let n = self.wins.len() as i32;
        if n > 0 {
            self.sel = (self.sel as i32 + by).rem_euclid(n) as usize;
        }
    }
}

const TILE_W: f32 = 168.0;
const TILE_H: f32 = 128.0;
const GAP: f32 = 12.0;

/// The tiles' grid inside the zone whose turn it is: columns, rows that fit, and the grid's top-left (surface pixels).
fn grid(area: Rect4, n: usize) -> (usize, usize, f32, f32) {
    let inner_w = (area.2 - 2.0 * 24.0).max(TILE_W);
    let cols = (((inner_w + GAP) / (TILE_W + GAP)).floor() as usize).clamp(1, n.max(1));
    let rows_fit = (((area.3 - 72.0 + GAP) / (TILE_H + GAP)).floor() as usize).max(1);
    let gw = cols as f32 * TILE_W + (cols as f32 - 1.0) * GAP;
    (cols, rows_fit, area.0 + (area.2 - gw) / 2.0, area.1 + 56.0)
}

/// What it is drawn from.
pub fn key(k: &mut Key, a: &Assist, apps_list: &Counted<Vec<App>>) {
    k.add((a, apps_list));
}

/// Draws the empty zones (the one whose turn it is with the windows as tiles) over a dimmed screen. `to_surface` maps global
/// pixels onto the surface. Returns each tile's rectangle and window index.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    pix: &mut Pixmap,
    scale: f32,
    a: &Assist,
    origin: (f32, f32),
    apps_list: &[App],
    pointer: Option<(f32, f32)>,
    fonts: &Fonts,
    icons: &mut Icons,
) -> Vec<(Rect4, usize)> {
    pix.fill(paint::color((0, 0, 0, 0)));
    let (w, h) = (pix.width() as f32, pix.height() as f32);
    paint::fill_rounded(pix, 0.0, 0.0, w, h, 0.0, tones::at(tones::BLACK, 110));
    let surf = |r: Rect| -> Rect4 { (r.0 as f32 - origin.0, r.1 as f32 - origin.1, r.2 as f32, r.3 as f32) };
    let mut hits = vec![];
    for (i, z) in a.empty.iter().enumerate() {
        let Some(r) = a.zone_rect(*z).map(surf) else { continue };
        if i > 0 {
            // a later turn: just where it is
            paint::fill_rounded(pix, r.0 * scale, r.1 * scale, r.2 * scale, r.3 * scale, 14.0 * scale, tones::white(14));
            paint::stroke_rounded(pix, r.0 * scale, r.1 * scale, r.2 * scale, r.3 * scale, 14.0 * scale, 1.0 * scale, tones::white(50));
            continue;
        }
        paint::fill_rounded(pix, r.0 * scale, r.1 * scale, r.2 * scale, r.3 * scale, 14.0 * scale, tones::at(tones::night().well, 200));
        paint::stroke_rounded(pix, r.0 * scale, r.1 * scale, r.2 * scale, r.3 * scale, 14.0 * scale, 2.0 * scale, paint::night_accent(220));
        let head = "Choose a window for this space";
        paint::draw_text(pix, &fonts.bold, 14.0 * scale, (r.0 + 24.0) * scale, (r.1 + 26.0) * scale, tones::of(true).text, head);
        let hint = "Click elsewhere or press Esc to cancel";
        let hw = paint::text_width(&fonts.regular, 11.5 * scale, hint) / scale;
        paint::draw_text(
            pix,
            &fonts.regular,
            11.5 * scale,
            (r.0 + r.2 - 24.0 - hw) * scale,
            (r.1 + 26.0) * scale,
            tones::of(true).dim_month,
            hint,
        );
        let (cols, rows_fit, gx, gy) = grid(r, a.wins.len());
        let first = a.scroll * cols;
        for (k, win) in a.wins.iter().enumerate().skip(first).take(cols * rows_fit) {
            let slot = k - first;
            let t = (gx + (slot % cols) as f32 * (TILE_W + GAP), gy + (slot / cols) as f32 * (TILE_H + GAP), TILE_W, TILE_H);
            let over = pointer.is_some_and(|p| paint::over(p, t));
            let fill = if over || k == a.sel { tones::at(tones::night().picked, 245) } else { tones::at(tones::night().menu, 240) };
            paint::fill_rounded(pix, t.0 * scale, t.1 * scale, t.2 * scale, t.3 * scale, 10.0 * scale, fill);
            if k == a.sel {
                paint::stroke_rounded(
                    pix,
                    t.0 * scale,
                    t.1 * scale,
                    t.2 * scale,
                    t.3 * scale,
                    10.0 * scale,
                    2.0 * scale,
                    paint::night_accent(255),
                );
            }
            let app = apps::for_app_id(apps_list, &win.class);
            let (name, icon) = match (app, yggdrasil_conf::guest::of(&win.class)) {
                (Some(a), _) => (a.name.clone(), a.icon.clone()),
                (None, Some((guest, _))) => (guest.to_string(), String::new()),
                (None, None) => (win.class.clone(), win.class.to_lowercase()),
            };
            crate::notify::draw_app_icon(
                pix,
                scale,
                icons,
                fonts,
                &name,
                &icon,
                "",
                t.0 + (TILE_W - 52.0) / 2.0,
                t.1 + 18.0,
                52.0,
                false,
                tones::WHITE,
            );
            let label = if win.title.is_empty() { name.clone() } else { win.title.clone() };
            let line = crate::fylgja::fit(&fonts.regular, 12.0 * scale, &label, (TILE_W - 20.0) * scale);
            let lw = paint::text_width(&fonts.regular, 12.0 * scale, &line) / scale;
            paint::draw_text(
                pix,
                &fonts.regular,
                12.0 * scale,
                (t.0 + (TILE_W - lw) / 2.0) * scale,
                (t.1 + 96.0) * scale,
                tones::night().soft,
                &line,
            );
            hits.push((t, k));
        }
        let shown = cols * rows_fit;
        if a.wins.len() > first + shown || first > 0 {
            let more = format!("{} of {} · scroll for more", (a.wins.len() - first).min(shown), a.wins.len());
            paint::draw_text(
                pix,
                &fonts.regular,
                11.0 * scale,
                (r.0 + 24.0) * scale,
                (r.1 + r.3 - 16.0) * scale,
                tones::of(true).dim_month,
                &more,
            );
        }
    }
    hits
}

/// Scrolls the tiles a row at a time, within what there is.
pub fn scroll(a: &mut Assist, by: i32, area: Rect4) {
    let (cols, rows_fit, _, _) = grid(area, a.wins.len());
    let rows = a.wins.len().div_ceil(cols);
    let max = rows.saturating_sub(rows_fit) as i32;
    a.scroll = (a.scroll as i32 + by).clamp(0, max) as usize;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assist(n: usize) -> Assist {
        let monitor =
            Monitor { name: "DP-1".into(), x: 0, y: 0, width: 3440, height: 1440, scale: 1.0, transform: 0, reserved: [0, 28, 0, 70] };
        let layout = zones::builtin().into_iter().find(|l| l.zones.len() == 3).unwrap();
        let wins = (0..n).map(|i| Win { address: format!("0x{i}"), class: "foot".into(), title: format!("w{i}") }).collect();
        Assist { monitor, layout, gap: 8, empty: vec![1, 2], wins, sel: 0, scroll: 0 }
    }

    #[test]
    fn the_clients_on_this_desktop_are_offered() {
        // the compositor's `clients` lines (id, app id, title, place, size, workspace, states, output, process id)
        let win = |id: u32, class: &str, title: &str, ws: i64, states: &str, output: &str| {
            yggdrasil_wm::own::parse_client(&format!("{id}\t{class}\t{title}\t0,0\t800x600\t{ws}\t{states}\t{output}\t0")).unwrap()
        };
        let windows = vec![
            win(1, "vivaldi", "Mail", 1, "floating", "DP-1"),
            win(2, "foot", "Shell", 1, "tiled", "DP-1"),
            win(3, "x", "placed", 1, "floating", "DP-1"),
            win(4, "y", "other desk", 2, "floating", "DP-1"),
            win(5, "z", "min", 1, "floating,minimized", "DP-1"),
            win(6, "z", "full", 1, "floating,fullscreen", "DP-1"),
            win(7, "z", "other screen", 1, "floating", "HDMI-A-1"),
        ];
        let screen = yggdrasil_wm::own::parse_screen(0, "DP-1\t0,0\t3440x1440\t1\t0,28,0,70\tfocused", Some(1)).unwrap();
        let w = offer(windows, &screen, 1, "3");
        assert_eq!(w.iter().map(|w| w.address.as_str()).collect::<Vec<_>>(), vec!["1", "2"], "in the compositor's order");
    }

    #[test]
    fn zones_fill_in_turn_until_none_or_no_window_is_left() {
        let mut a = assist(3);
        let first = a.zone_rect(1).unwrap();
        let ((addr, rect), more) = a.take(1).unwrap();
        assert_eq!((addr.as_str(), rect, more), ("0x1", first, true));
        assert_eq!(a.empty, vec![2]);
        assert_eq!(a.wins.len(), 2);
        let (_, more) = a.take(0).unwrap();
        assert!(!more, "every zone is filled");
        assert_eq!(a.take(0), None);

        let mut a = assist(1);
        let (_, more) = a.take(0).unwrap();
        assert!(!more, "no window left for the third zone");
        assert_eq!(assist(2).take(5), None, "a tile that is not there");
    }

    #[test]
    fn keys_and_scrolling_stay_in_range() {
        let mut a = assist(3);
        a.step(-1);
        assert_eq!(a.sel, 2);
        a.step(1);
        assert_eq!(a.sel, 0);
        let mut a = assist(40);
        let area = (0.0, 0.0, 600.0, 400.0);
        scroll(&mut a, 100, area);
        let (cols, rows_fit, _, _) = grid(area, 40);
        assert_eq!(a.scroll, 40usize.div_ceil(cols) - rows_fit);
        scroll(&mut a, -100, area);
        assert_eq!(a.scroll, 0);
    }

    /// On a live session (`cargo test -- --ignored live`): opens a foot window of its own,
    /// lists this desktop's windows as Snap Assist does, puts the foot window into a zone and reads back where the compositor put
    /// it, then closes it.
    #[test]
    #[ignore]
    fn live_assist_lists_and_places() {
        let mut foot = std::process::Command::new("foot").args(["-a", "assist-test", "sleep", "30"]).spawn().expect("foot");
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let desk = yggdrasil_wm::Desk::detect().expect("a compositor");
        let screen = desk.screens().remove(0);
        let wins = offer(desk.windows(), &screen, screen.active_workspace.unwrap(), "none");
        let w = wins.iter().find(|w| w.class == "assist-test").expect("the test window is offered").clone();
        let mut a = assist(0);
        a.monitor = screen.monitor();
        a.wins = vec![w.clone()];
        let ((addr, rect), more) = a.take(0).unwrap();
        crate::zones::place(&addr, rect);
        std::thread::sleep(std::time::Duration::from_millis(600));
        let got = desk.windows().into_iter().find(|c| c.id == addr).unwrap();
        let _ = foot.kill();
        let _ = foot.wait();
        let (at, size) = (got.at.unwrap(), got.size.unwrap());
        eprintln!("zone {rect:?} -> at {at:?} size {size:?}, more {more}");
        assert_eq!((at.0 as i32, at.1 as i32, size.0 as i32, size.1 as i32), rect);
    }
}
