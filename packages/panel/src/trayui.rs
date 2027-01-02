//! The menus under the bar: an app's own (read over dbusmenu), a dock app's, a desktop's, the taskbar's. A plain list of rows, drawn like
//! the calendar's card. The list of what is behind the bar's arrow (foldlist.rs) is a card of the same kind.

use std::collections::HashMap;

use resvg::tiny_skia::Pixmap;

use crate::drawn::{Counted, Key};
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::shell::Model;
use crate::tones;
use crate::tray::MenuItem;

pub type Rect = (f32, f32, f32, f32);

#[derive(Clone, Debug)]
pub enum TrayMode {
    /// What is behind the arrow of the bar with this surface (`State::folds`).
    Folded(usize),
    /// One app's menu: the entries, and the ids of the submenus opened so far.
    Menu { key: String, items: Vec<MenuItem>, path: Vec<i32> },
    /// The open windows of one dock app (the dock id), as pictures.
    Windows { app_id: String },
}

impl TrayMode {
    /// Whether the two are the same list, whatever is in it: a second press on the button that opened it closes it.
    pub fn same_list(&self, other: &TrayMode) -> bool {
        match (self, other) {
            (TrayMode::Folded(a), TrayMode::Folded(b)) => a == b,
            (TrayMode::Menu { key: a, .. }, TrayMode::Menu { key: b, .. }) => a == b,
            _ => false,
        }
    }

    /// Whether it has the keyboard while it is open: every list and menu, but not the dock's pictures, which a pointer at rest opens.
    pub fn has_keys(&self) -> bool {
        !matches!(self, TrayMode::Windows { .. })
    }
}

#[derive(Clone, Debug)]
pub struct TrayPop {
    /// Where on the bar the card hangs from, or along the dock's edge (logical px).
    pub anchor_x: f32,
    pub mode: TrayMode,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowAct {
    /// What the pill of this row does on the bar (the arrow's list).
    Press(crate::shell::Action),
    /// Choose a menu entry of this item.
    Choose(String, i32),
    /// Open a submenu.
    Sub(i32),
    Back,
    /// Go to this window (an index into Model::wins).
    Window(usize),
    /// Close this window.
    CloseWin(usize),
}

pub const ROW_H: f32 = 30.0;
const SEP_H: f32 = 9.0;
pub const CARD_W: f32 = 290.0;

/// A card's ground, its line, its text and its dimmer text.
pub fn colours(dark: bool) -> (Rgba, Rgba, Rgba, Rgba) {
    if paint::high_contrast() {
        (tones::BLACK, paint::HC_LINE, paint::HC_TEXT, paint::HC_DIM)
    } else {
        let t = tones::of(dark);
        (tones::at(t.pane, if dark { 244 } else { 246 }), tones::veil(dark, 36, 30), t.text, t.dim_tray)
    }
}

/// Where a card `cw` wide starts on a pop-up `w` wide that hangs from `at` on the top bar: centred under it, on the screen.
pub fn under(at: f32, w: f32, cw: f32) -> f32 {
    (at - cw / 2.0).clamp(8.0, (w - cw - 8.0).max(8.0))
}

pub fn paint_card(pix: &mut Pixmap, s: f32, (x, y, w, h): Rect, bg: Rgba, border: Rgba) {
    paint::fill_rounded(pix, x * s, y * s, w * s, h * s, 12.0 * s, bg);
    paint::stroke_rounded(pix, (x + 0.5) * s, (y + 0.5) * s, (w - 1.0) * s, (h - 1.0) * s, 12.0 * s, s, border);
}

/// The entries at the level the user has navigated to.
pub fn current<'a>(items: &'a [MenuItem], path: &[i32]) -> &'a [MenuItem] {
    let mut level = items;
    for id in path {
        match level.iter().find(|m| m.id == *id) {
            Some(m) => level = &m.children,
            None => break,
        }
    }
    level
}

/// The row that a key leads to in a list of `n`, from the one that the keys have reached: Down and Tab to the next, Up and Shift+Tab
/// to the one before, both round the ends, Home and End to these. None for any other key.
pub fn step(key: u32, shift: bool, at: Option<usize>, n: usize) -> Option<usize> {
    let last = n.checked_sub(1)?;
    match (key, shift) {
        (108, _) | (15, false) => Some(at.filter(|i| *i < last).map_or(0, |i| i + 1)),
        (103, _) | (15, true) => Some(at.filter(|i| *i > 0).map_or(last, |i| i - 1)),
        (102, _) => Some(0),
        (107, _) => Some(last),
        _ => None,
    }
}

/// The ground of the row that is lit.
pub fn hot(dark: bool) -> Rgba {
    paint::hc_or(tones::veil(dark, 26, 22), paint::HC_HOVER)
}

/// Whether this row is the one that is lit: the one that the keys have reached (`row`), else the one under the pointer.
pub fn lit(rect: Rect, act: &RowAct, pointer: (f32, f32), row: Option<&RowAct>) -> bool {
    row.map_or_else(|| crate::quick::over(pointer, rect), |r| r == act)
}

/// What it is drawn from.
pub fn key(k: &mut Key, pop: &TrayPop, m: &Model, thumbs: &Counted<HashMap<String, Pixmap>>, row: Option<&RowAct>) {
    match &pop.mode {
        TrayMode::Windows { app_id } => crate::previews::key(k, app_id, m, thumbs),
        _ => _ = k.add((pop, &m.hang, row)),
    }
}

/// Draws the card and returns its rectangle and the clickable rows (logical px; `s` is the scale). `row`: see [`lit`].
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, fonts and icons, then what to draw and where
pub fn paint(
    pix: &mut Pixmap,
    s: f32,
    pop: &TrayPop,
    model: &Model,
    thumbs: &HashMap<String, Pixmap>,
    (pointer, row): ((f32, f32), Option<&RowAct>),
    fonts: &Fonts,
    icons: &mut Icons,
) -> (Rect, Vec<(Rect, RowAct)>) {
    pix.fill(paint::color((0, 0, 0, 0)));
    if let TrayMode::Windows { app_id } = &pop.mode {
        return crate::previews::paint(pix, s, app_id, model, thumbs, pointer, fonts, icons);
    }
    let w = pix.width() as f32 / s;
    let (bg, border, text, dim) = colours(model.dark);
    // what to list
    struct Row {
        label: String,
        sep: bool,
        enabled: bool,
        checked: Option<bool>,
        sub: bool,
        /// The taskbar's menu: the picture in front of the entry (its id, `taskbar::paint_menu_glyph`).
        glyph: Option<i32>,
        act: Option<RowAct>,
    }
    let mut rows: Vec<Row> = vec![];
    match &pop.mode {
        // their pictures are drawn elsewhere
        TrayMode::Windows { .. } | TrayMode::Folded(_) => {}
        TrayMode::Menu { key, items, path } => {
            if !path.is_empty() {
                rows.push(Row {
                    label: "‹  Back".into(),
                    sep: false,
                    enabled: true,
                    checked: None,
                    sub: false,
                    glyph: None,
                    act: Some(RowAct::Back),
                });
            }
            for m in current(items, path) {
                let act = if m.separator || !m.enabled {
                    None
                } else if !m.children.is_empty() {
                    Some(RowAct::Sub(m.id))
                } else {
                    Some(RowAct::Choose(key.clone(), m.id))
                };
                rows.push(Row {
                    label: m.label.clone(),
                    sep: m.separator,
                    enabled: m.enabled,
                    checked: m.checked,
                    sub: !m.children.is_empty(),
                    glyph: (key == crate::taskbar::MENU && !m.separator).then_some(m.id),
                    act,
                });
            }
            if rows.is_empty() {
                rows.push(Row {
                    label: "(empty menu)".into(),
                    sep: false,
                    enabled: false,
                    checked: None,
                    sub: false,
                    glyph: None,
                    act: None,
                });
            }
        }
    }
    let height: f32 = rows.iter().map(|r| if r.sep { SEP_H } else { ROW_H }).sum::<f32>() + 12.0;
    let (cx, cy) = match &model.hang {
        // beside the taskbar or the dock, at what opened it
        Some(hang) => hang.place((w, pix.height() as f32 / s), (CARD_W, height)),
        None => (under(pop.anchor_x, w, CARD_W), 3.0),
    };
    paint_card(pix, s, (cx, cy, CARD_W, height), bg, border);
    let mut y = cy + 6.0;
    let mut hits = vec![];
    for r in &rows {
        if r.sep {
            paint::fill_rounded(
                pix,
                (cx + 12.0) * s,
                (y + SEP_H / 2.0) * s,
                (CARD_W - 24.0) * s,
                s.max(1.0),
                0.5,
                tones::veil(model.dark, 30, 30),
            );
            y += SEP_H;
            continue;
        }
        let rect = (cx + 4.0, y, CARD_W - 8.0, ROW_H);
        if r.act.as_ref().is_some_and(|a| lit(rect, a, pointer, row)) {
            paint::fill_rounded(pix, rect.0 * s, rect.1 * s, rect.2 * s, rect.3 * s, 8.0 * s, hot(model.dark));
        }
        let col = if r.enabled { text } else { dim };
        let mut tx = cx + 16.0;
        if let Some(id) = r.glyph {
            crate::taskbar::paint_menu_glyph(pix, s, id, r.checked, (cx + 14.0, y + 6.0), col);
            // the current edge: a tick at the end ("Lock the taskbar" has its tick in front)
            if r.checked == Some(true) && crate::taskbar::menu_choice(id).is_some_and(|c| matches!(c, crate::taskbar::MenuChoice::Edge(_)))
            {
                crate::taskbar::paint_tick(pix, s, (cx + CARD_W - 22.0, y + ROW_H / 2.0), paint::accent(255));
            }
            tx = cx + 42.0;
        } else if let Some(c) = r.checked {
            // a ring, with a dot in it when it is chosen: the fonts have no tick mark
            let (x, y) = ((cx + 21.0) * s, (y + ROW_H / 2.0) * s);
            paint::stroke_arc(pix, x, y, 5.5 * s, 1.2 * s, 1.0, col);
            if c {
                paint::fill_circle(pix, x, y, 3.0 * s, col);
            }
            tx = cx + 34.0;
        }
        let shown = crate::fylgja::fit(&fonts.regular, 13.0 * s, &r.label, (CARD_W - (tx - cx) - 28.0) * s);
        paint::draw_text(pix, &fonts.regular, 13.0 * s, tx * s, (y + ROW_H / 2.0) * s, col, &shown);
        if r.sub {
            paint::draw_text(pix, &fonts.bold, 14.0 * s, (cx + CARD_W - 24.0) * s, (y + ROW_H / 2.0) * s, dim, "›");
        }
        if let Some(a) = &r.act {
            hits.push((rect, a.clone()));
        }
        y += ROW_H;
    }
    ((cx, cy, CARD_W, height), hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: i32, label: &str, kids: Vec<MenuItem>) -> MenuItem {
        MenuItem { id, label: label.into(), enabled: true, separator: false, checked: None, children: kids }
    }

    #[test]
    fn navigating_into_submenus() {
        let items = vec![m(1, "Play", vec![]), m(2, "More", vec![m(3, "Inner", vec![m(4, "Deep", vec![])])])];
        assert_eq!(current(&items, &[]).len(), 2);
        assert_eq!(current(&items, &[2])[0].label, "Inner");
        assert_eq!(current(&items, &[2, 3])[0].label, "Deep");
        assert_eq!(current(&items, &[99]).len(), 2, "an unknown id stays where it is");
    }

    #[test]
    fn keys_go_through_the_rows() {
        let (up, down, tab, home, end) = (103, 108, 15, 102, 107);
        let from = |key: u32, shift: bool| [None, Some(0), Some(2)].map(|at| step(key, shift, at, 3));
        assert_eq!(from(down, false), [Some(0), Some(1), Some(0)]);
        assert_eq!(from(up, false), [Some(2), Some(2), Some(1)]);
        assert_eq!((from(tab, false), from(tab, true)), (from(down, false), from(up, false)));
        assert_eq!((from(home, false), from(end, false)), ([Some(0); 3], [Some(2); 3]));
        assert_eq!(from(30, false), [None; 3], "a letter");
        assert_eq!(step(down, false, None, 0), None, "a list with no rows");
    }

    /// An entry that can be chosen and is not has a ring: nothing but its words further in was there.
    #[test]
    fn an_entry_that_is_not_chosen_has_a_ring() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let items = [Some(true), Some(false), None].map(|checked| MenuItem { checked, ..m(1, "", vec![]) }).to_vec();
        let pop = TrayPop { anchor_x: 300.0, mode: TrayMode::Menu { key: "an app".into(), items, path: vec![] } };
        for dark in [true, false] {
            let mut model = crate::pills::tests::model(yggdrasil_conf::PanelConf::default(), vec![], 0);
            model.dark = dark;
            let mut pix = Pixmap::new(600, 200).unwrap();
            let (_, hits) = paint(&mut pix, 1.0, &pop, &model, &Default::default(), ((-1.0, -1.0), None), &fonts, &mut icons);
            // (the card's color, the ring's left edge, its middle)
            let at = |row: usize, x: f32| pix.pixel((hits[row].0 .0 + x) as u32, (hits[row].0 .1 + ROW_H / 2.0) as u32).unwrap().red();
            let drawn = [0, 1, 2].map(|row| [11.5, 17.0].map(|x| at(row, x).abs_diff(at(row, 4.0)) >= 60));
            assert_eq!(drawn, [[true, true], [true, false], [false, false]], "dark {dark}");
        }
    }

    /// The row that the keys have reached is to be seen on a dark card and on a light one.
    #[test]
    fn the_lit_row_is_to_be_seen_in_both_looks() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let pop = TrayPop {
            anchor_x: 300.0,
            mode: TrayMode::Menu { key: "desktops".into(), items: vec![m(1, "One", vec![]), m(2, "Two", vec![])], path: vec![] },
        };
        for dark in [true, false] {
            let mut model = crate::pills::tests::model(yggdrasil_conf::PanelConf::default(), vec![], 0);
            model.dark = dark;
            let mut pix = Pixmap::new(600, 200).unwrap();
            let row = RowAct::Choose("desktops".into(), 2);
            let none = Default::default();
            let (_, hits) = paint(&mut pix, 1.0, &pop, &model, &none, ((-1.0, -1.0), Some(&row)), &fonts, &mut icons);
            let [one, two] = [0, 1].map(|i| pix.pixel(hits[i].0 .0 as u32 + 4, (hits[i].0 .1 + ROW_H / 2.0) as u32).unwrap().red());
            assert!(one.abs_diff(two) >= 15, "dark {dark}: the lit row is {two}, the other {one}");
        }
    }
}
