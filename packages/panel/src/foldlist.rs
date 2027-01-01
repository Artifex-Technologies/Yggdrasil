//! The list that the bar's arrow opens, under the top bar or beside the taskbar: what there was no room for (barplan.rs), and the tray
//! icons whose apps keep them hidden. A press on a row does what its pill on the bar does. And the menu of the desktops, for a bar that
//! has room for the current one alone.

use resvg::tiny_skia::Pixmap;

use crate::addons::{Level, View};
use crate::barplan::Which;
use crate::drawn::Key;
use crate::paint::{self, Fonts, Icons};
use crate::pills;
use crate::shell::{Action, Model};
use crate::taskbar::MARGIN;
use crate::tray::MenuItem;
use crate::trayui::{self, Rect, RowAct, CARD_W, ROW_H};

/// Its name among the pop-ups' menus: a screen reader's click on a row carries it (`Action::MenuEntry`).
pub const MENU: &str = "folded";

/// The desktops' menu, and its entry for a new one; the others are the desktops, counted from 1.
pub const DESKTOPS: &str = "desktops";
const NEW: i32 = 0;

const ICON: f32 = 18.0;
/// Where a row's icon and its name start.
const ICON_X: f32 = 14.0;
const NAME_X: f32 = 42.0;

/// One row: what it stands for, and what its pill does when it is clicked.
#[derive(Debug)]
pub struct Row {
    pub which: Which,
    pub act: Action,
}

impl Row {
    /// Its id for a reader: the same as long as the row is there, whatever comes and goes beside it.
    pub fn id(&self) -> i32 {
        (crate::a11y::hash(&format!("{:?}", self.which)) & 0x7fff_ffff) as i32
    }
}

/// The rows for what one bar folded: the tray icons, the add-ons, then the system's own. What went meanwhile has none.
pub fn rows<'a>(folded: impl Iterator<Item = &'a Which>, m: &Model) -> Vec<Row> {
    let mut v: Vec<Row> = folded
        .filter_map(|w| {
            let act = match w {
                Which::Tray(key) => Action::Tray(m.tray.iter().find(|t| &t.key == key)?.key.clone()),
                Which::Addon(id) => Action::Addon(pills::addon(m, id)?.0),
                Which::Battery => Action::Addon(pills::battery(m)?.0),
                Which::Bluetooth => Action::Bluetooth,
                Which::Vpn => crate::vpn::shown(m).map(|_| Action::Vpn)?,
                Which::Network => Action::Network,
                _ => return None,
            };
            Some(Row { which: w.clone(), act })
        })
        .collect();
    v.sort_by_key(|r| match r.which {
        Which::Tray(_) => 0,
        Which::Addon(_) => 1,
        _ => 2,
    });
    v
}

/// The rows for a screen reader, by the names their pills have on the bar.
pub fn entries(rows: &[Row], m: &Model) -> Vec<MenuItem> {
    rows.iter()
        .filter_map(|r| {
            let (_, label, _) = crate::a11y::describe(&r.act, m)?;
            Some(entry(r.id(), label, None))
        })
        .collect()
}

fn entry(id: i32, label: String, checked: Option<bool>) -> MenuItem {
    MenuItem { id, label, enabled: true, separator: false, checked, children: vec![] }
}

/// The desktops with a mark at the current one and, as long as there may be more, one for a new one.
pub fn desktops(m: &Model) -> Vec<MenuItem> {
    let n = m.status.desktops.len().max(1);
    let mut v: Vec<MenuItem> =
        (0..n).map(|i| entry(i as i32 + 1, format!("Desktop {}", i + 1), Some(i == m.status.current.min(n - 1)))).collect();
    if n < crate::status::MAX_DESKTOPS {
        v.push(entry(NEW, "New desktop".into(), None));
    }
    v
}

/// What an entry of that menu does: the same as the desktop's number on the bar, or the "+".
pub fn desktop_choice(id: i32) -> Action {
    match usize::try_from(id - 1) {
        Ok(i) => Action::Workspace(i),
        Err(_) => Action::NewWorkspace,
    }
}

/// What a screen reader hears of the arrow these rows are behind.
pub fn arrow(rows: &[Row], m: &Model, open: bool) -> crate::a11y::Arrow {
    let alerts = rows.iter().filter(|r| pills::level(m, &r.which) != Level::Ok).count();
    crate::a11y::Arrow { items: rows.len(), alerts, open }
}

/// Whether one of these rows shows a countdown that still runs.
pub fn counting(rows: &[Row], m: &Model) -> bool {
    let counts = |id: &str| pills::addon(m, id).is_some_and(|(_, a)| a.counts().is_some_and(|until| m.now_secs < until));
    rows.iter().any(|r| matches!(&r.which, Which::Addon(id) if counts(id)))
}

/// What it is drawn from.
pub fn key(k: &mut Key, at: f32, row: Option<&RowAct>, rows: &[Row], m: &Model) {
    k.add((at, row, rows, &m.hang));
    pills::key(k, m);
}

/// Draws the list hanging from `at` on the bar, one row lit (`trayui::lit`); in columns side by side when it is longer than the screen.
/// Returns its rectangle and the rows that can be clicked (the pop-up's units; `s` pixels to them).
pub fn paint(
    pix: &mut Pixmap,
    s: f32,
    (at, pointer, row): (f32, (f32, f32), Option<&RowAct>),
    rows: &[Row],
    m: &Model,
    fonts: &Fonts,
    icons: &mut Icons,
) -> (Rect, Vec<(Rect, RowAct)>) {
    pix.fill(paint::color((0, 0, 0, 0)));
    let (w, h) = (pix.width() as f32 / s, pix.height() as f32 / s);
    // the bar has room for everything again: the panel is about to close it
    if rows.is_empty() {
        return Default::default();
    }
    let fit = ((h - 2.0 * MARGIN - 12.0) / ROW_H).floor().max(1.0) as usize;
    let columns = rows.len().div_ceil(fit);
    let high = rows.len().div_ceil(columns);
    let cw = CARD_W.min((w - 16.0) / columns as f32);
    let card = (cw * columns as f32, high as f32 * ROW_H + 12.0);
    let (cx, cy) = match &m.hang {
        Some(hang) => hang.place((w, h), card),
        None => (trayui::under(at, w, card.0), 3.0),
    };
    let (bg, border, text, dim) = trayui::colours(m.dark);
    trayui::paint_card(pix, s, (cx, cy, card.0, card.1), bg, border);
    let mut hits = vec![];
    for (i, Row { which, act }) in rows.iter().enumerate() {
        let (x, y) = (cx + (i / high) as f32 * cw, cy + 6.0 + (i % high) as f32 * ROW_H);
        let (rect, act) = ((x + 4.0, y, cw - 8.0, ROW_H), RowAct::Press(act.clone()));
        if trayui::lit(rect, &act, pointer, row) {
            paint::fill_rounded(pix, rect.0 * s, rect.1 * s, rect.2 * s, rect.3 * s, 8.0 * s, trayui::hot(m.dark));
        }
        let mid = y + ROW_H / 2.0;
        let centre = (x + ICON_X + ICON / 2.0, mid);
        let symbol = |pix: &mut Pixmap, icons: &mut Icons, name: &str| {
            crate::quick::icon(pix, s, icons, name, centre, ICON, text);
        };
        let mut addon: Option<&View> = None;
        let words;
        let name = match which {
            Which::Tray(key) => {
                let Some(it) = m.tray.iter().find(|t| &t.key == key) else { continue };
                if let Some(ic) = crate::tray::icon_pixmap(it, icons, (ICON * s) as u32) {
                    paint::draw_pixmap(pix, &ic, ((x + ICON_X) * s) as i32, ((y + 6.0) * s) as i32);
                }
                it.name()
            }
            Which::Addon(id) => {
                let Some((_, a)) = pills::addon(m, id) else { continue };
                addon = Some(a);
                let col = a.level.colour(text, m.dark);
                if !pills::draw_icon(pix, s, icons, a, (((x + ICON_X) * s) as i32, mid * s), ICON, col) {
                    pills::draw_ring(pix, s, a, (centre.0 * s, centre.1 * s), 6.5, text, col);
                }
                a.name.as_str()
            }
            Which::Battery => {
                let Some((_, a, pct, charging)) = pills::battery(m) else { continue };
                addon = Some(a);
                crate::shell::draw_battery(pix, s, x + 11.0, mid, pct, charging, a.level, (text, m.dark));
                a.name.as_str()
            }
            Which::Bluetooth => {
                symbol(pix, icons, m.status.bt.icon());
                "Bluetooth"
            }
            Which::Vpn => {
                let Some(state) = crate::vpn::shown(m) else { continue };
                symbol(pix, icons, state.icon());
                words = state.words();
                words.as_str()
            }
            Which::Network => {
                symbol(pix, icons, m.status.net.icon());
                "Network"
            }
            _ => continue,
        };
        // the name at the start of the row and an add-on's text at its end; where they do not both fit, the text gives way first
        let mut room = cw - NAME_X - 14.0;
        if let Some(a) = addon.filter(|a| !a.text.is_empty()) {
            let own = paint::text_width(&fonts.regular, 13.0, name).min(room * 0.6);
            let says = crate::fylgja::fit(&fonts.regular, 12.0 * s, &a.display(m.now_secs), (room - own - 12.0) * s);
            let wide = paint::text_width(&fonts.regular, 12.0, &pills::measured(a, m.now_secs, &fonts.regular)).min(room - own - 12.0);
            paint::draw_text(pix, &fonts.regular, 12.0 * s, (x + cw - 14.0 - wide) * s, mid * s, a.level.colour(dim, m.dark), &says);
            room -= wide + 12.0;
        }
        let name = crate::fylgja::fit(&fonts.regular, 13.0 * s, name, room * s);
        paint::draw_text(pix, &fonts.regular, 13.0 * s, (x + NAME_X) * s, mid * s, text, &name);
        hits.push((rect, act));
    }
    ((cx, cy, card.0, card.1), hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::barplan::{Fold, Plan};
    use crate::pills::tests::{model, sets};
    use crate::taskbar::Hang;
    use yggdrasil_conf::{PanelConf, TaskbarEdge};

    /// What the top bar of a screen `w` pixels wide folds.
    fn folded(m: &Model, w: u32, fonts: &Fonts, icons: &mut Icons) -> Plan {
        let mut fold = Fold::default();
        let mut pix = Pixmap::new(w, crate::shell::bar_h(&m.conf)).unwrap();
        crate::shell::paint_bar(&mut pix, paint::zoom(&m.conf), false, m, fonts, icons, None, &mut fold);
        fold.end
    }

    /// Everything the bar has no room for is a row of its own on a card that is whole on the screen, whatever the screen, the text size
    /// and the place the card hangs from; and a press on it is the press on its pill.
    #[test]
    fn everything_that_is_folded_has_a_row_that_can_be_clicked() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        for (name, addons, trays) in sets() {
            for text_scale in [100, 175] {
                let mut m = model(PanelConf { text_scale, ..PanelConf::default() }, addons.clone(), trays);
                let s = paint::zoom(&m.conf);
                for (w, h) in [(1024, 540), (1280, 690)] {
                    let plan = folded(&m, w, &fonts, &mut icons);
                    let rows = rows(plan.folded(), &m);
                    assert_eq!(rows.len(), plan.folded().count(), "{name}, {w} px at {text_scale} %");
                    for hang in [None].into_iter().chain(TaskbarEdge::ALL.map(Some)) {
                        m.hang = hang.map(|edge| Hang { edge, along: w as f32 / s - 200.0, inset: 0.0 });
                        let what = format!("{name}, {w} x {h}, {hang:?} at {text_scale} %");
                        let mut pix = Pixmap::new(w, h).unwrap();
                        let at = (w as f32 / s - 200.0, (0.0, 0.0), None);
                        let (card, hits) = paint(&mut pix, s, at, &rows, &m, &fonts, &mut icons);
                        let inside = |r: Rect, of: Rect| {
                            r.0 >= of.0 && r.1 >= of.1 && r.0 + r.2 <= of.0 + of.2 + 0.01 && r.1 + r.3 <= of.1 + of.3 + 0.01
                        };
                        assert!(rows.is_empty() || inside(card, (0.0, 0.0, w as f32 / s, h as f32 / s)), "{what}: {card:?}");
                        let want: Vec<RowAct> = rows.iter().map(|r| RowAct::Press(r.act.clone())).collect();
                        assert_eq!(hits.iter().map(|h| h.1.clone()).collect::<Vec<_>>(), want, "{what}");
                        for (i, (r, _)) in hits.iter().enumerate() {
                            assert!(inside(*r, card), "{what}: row {i} is not on the card");
                            let over = |b: &Rect| r.0 < b.0 + b.2 && b.0 < r.0 + r.2 && r.1 < b.1 + b.3 - 0.01 && b.1 < r.1 + r.3 - 0.01;
                            assert!(!hits[i + 1..].iter().any(|(b, _)| over(b)), "{what}: row {i} is over another");
                        }
                        if let Some(dir) = std::env::var_os("BAR_PNG_DIR").filter(|_| hang.is_none() && w == 1280 && !rows.is_empty()) {
                            pix.save_png(std::path::Path::new(&dir).join(format!("list-{w}-{text_scale}-{name}.png"))).unwrap();
                        }
                    }
                }
            }
        }
    }

    /// One row is lit: the one under the pointer, or the one that the keys have reached, wherever the pointer is.
    #[test]
    fn one_row_is_lit() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let m = model(PanelConf::default(), sets()[1].1.clone(), 0);
        let rows = rows([Which::Addon("timer".into()), Which::Bluetooth, Which::Network].iter(), &m);
        let mut draw = |pointer, row: Option<&RowAct>| {
            let mut pix = Pixmap::new(600, 300).unwrap();
            let hits = paint(&mut pix, 1.0, (300.0, pointer, row), &rows, &m, &fonts, &mut icons).1;
            (pix, hits)
        };
        let (plain, hits) = draw((-1.0, -1.0), None);
        let mid = |i: usize| (hits[i].0 .0 + 5.0, hits[i].0 .1 + ROW_H / 2.0);
        let lit =
            |pix: &Pixmap| [0, 1, 2].map(|i| pix.pixel(mid(i).0 as u32, mid(i).1 as u32) != plain.pixel(mid(i).0 as u32, mid(i).1 as u32));
        assert_eq!(lit(&draw(mid(0), None).0), [true, false, false]);
        assert_eq!(lit(&draw(mid(0), Some(&hits[2].1)).0), [false, false, true]);
    }

    /// A name that is too long is cut before the add-on's text, not written into it.
    #[test]
    fn a_long_name_ends_before_the_text() {
        let Some(fonts) = Fonts::load() else { return };
        let long = crate::pills::tests::addon("long", &"A long name ".repeat(12), r#"{"text":"12 of 30"}"#, "");
        let wide = paint::text_width(&fonts.regular, 12.0, &long.text);
        let m = model(PanelConf::default(), vec![long], 0);
        let mut pix = Pixmap::new(600, 300).unwrap();
        let rows = rows([Which::Addon("long".into())].iter(), &m);
        let hits = paint(&mut pix, 1.0, (300.0, (-1.0, -1.0), None), &rows, &m, &fonts, &mut Icons::new()).1;
        let (x, y, w, h) = hits[0].0;
        let blank = |x: f32| (y as u32..(y + h) as u32).all(|y| pix.pixel(x as u32, y) == pix.pixel(hits[0].0 .0 as u32 + 1, y));
        let text = x + w - 10.0 - wide;
        assert!((2..10).all(|gap| blank(text - gap as f32)), "nothing in the gap before the text");
        assert!(!(text as u32..(x + w) as u32 - 10).all(|x| blank(x as f32)), "the text is there");
        assert!(!((x + NAME_X) as u32..text as u32 - 12).all(|x| blank(x as f32)), "and the name");
    }

    /// The rows in their order, by the names a screen reader has for them. A row keeps its id when others come and go, and what went
    /// since the bar was drawn has none.
    #[test]
    fn the_rows_have_the_names_of_their_pills() {
        let mut m = model(PanelConf::default(), sets()[1].1.clone(), 2);
        let addon = |id: &str| Which::Addon(id.into());
        let tray = |i: usize| Which::Tray(format!(":1.{i}/StatusNotifierItem"));
        let folded = [
            tray(1),
            tray(9),
            addon("timer"),
            addon("health"),
            addon("gone"),
            Which::Bluetooth,
            Which::Vpn,
            Which::Network,
            tray(0),
            Which::Battery,
        ];
        let behind = |m: &Model| entries(&rows(folded.iter(), m), m);
        let labels = |m: &Model| behind(m).into_iter().map(|e| e.label).collect::<Vec<_>>();
        let vpn = "Proton VPN, connected, Switzerland";
        let want = ["App 1", "App 0", "Timer, Tea 5 minutes left +1", "Health, Break", "Bluetooth", vpn, "Network", "Battery, 72 %"];
        assert_eq!(labels(&m), want);
        let id = |m: &Model, label: &str| behind(m).iter().find(|e| e.label == label).map(|e| e.id);
        let (health, network) = (id(&m, "Health, Break"), id(&m, "Network"));
        let ids: std::collections::HashSet<i32> = behind(&m).iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), want.len(), "each its own");
        assert!(counting(&rows(folded.iter(), &m), &m), "the timer's");
        m.now_secs = m.addons.iter().find_map(|a| a.counts()).unwrap();
        assert!(!counting(&rows(folded.iter(), &m), &m), "its time is over");
        m.tray.clear();
        m.addons.retain(|a| a.id != "timer");
        assert_eq!(labels(&m), ["Health, Break", "Bluetooth", vpn, "Network", "Battery, 72 %"]);
        assert_eq!((id(&m, "Health, Break"), id(&m, "Network")), (health, network));
        // the reader hears how many there are, and how many ask for attention
        let rows = rows(folded.iter(), &m);
        assert_eq!(arrow(&rows, &m, true), crate::a11y::Arrow { items: 5, alerts: 1, open: true });
        assert!(!counting(&rows, &m), "the timer went");
        m.proton_vpn = false;
        assert!(!labels(&m).contains(&vpn.to_string()), "without its app there is no row");
        // and a press finds the add-on where it is now
        let at = m.addons.iter().position(|a| a.id == "health").unwrap();
        assert_eq!(rows[0].act, Action::Addon(at));
    }

    /// The menu of the desktops: each of them, the current one marked, and a new one while there may be more.
    #[test]
    fn the_desktops_menu_has_every_desktop_and_a_new_one() {
        let mut m = model(PanelConf::default(), vec![], 0);
        m.status.current = 1;
        let seen = |m: &Model| desktops(m).into_iter().map(|e| (e.label, e.checked, desktop_choice(e.id))).collect::<Vec<_>>();
        let v = seen(&m);
        assert_eq!(v.len(), 5);
        assert_eq!(v[1], ("Desktop 2".into(), Some(true), Action::Workspace(1)));
        assert_eq!(v[3], ("Desktop 4".into(), Some(false), Action::Workspace(3)));
        assert_eq!(v[4], ("New desktop".into(), None, Action::NewWorkspace));
        m.status.desktops = vec![crate::status::Desktop::default(); crate::status::MAX_DESKTOPS];
        assert_eq!(seen(&m).len(), crate::status::MAX_DESKTOPS, "no more than there may be");
        // the bar shows one before it has read them
        m.status.desktops.clear();
        assert_eq!(seen(&m)[0], ("Desktop 1".into(), Some(true), Action::Workspace(0)));
    }
}
