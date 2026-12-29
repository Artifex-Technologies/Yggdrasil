//! The open start menu: what was typed, chosen and scrolled in it, and what the keys do, for both of its styles (shell.rs draws
//! them). `StartState::key` is a pure function of that and the model, tested without a display.

use crate::apps::{self, App};
use crate::shell::{self, Model, StartAct, StartFocus as F, StartParts};

/// The start menu's state: what was typed, how far its lists are scrolled, and (Folders theme) which
/// folder is open at the side and whether the power choices are showing.
#[derive(Debug, Default)]
pub struct StartState {
    pub query: String,
    /// Ctrl+A: the whole query is selected.
    pub all: bool,
    pub scroll: i32,
    /// How many rows of pins are scrolled away (Simple theme).
    pub pin_scroll: i32,
    /// Keyboard: where Tab has got to, and the selected row in the list (or of what was found), the pins, the folder at the side, and
    /// the power choices.
    pub focus: F,
    pub sel: usize,
    pub pin_sel: usize,
    pub sub_sel: usize,
    pub power_sel: usize,
    /// A key moved the selection last, so it is kept in view and shown; the wheel and a finger scroll away from it.
    pub by_key: bool,
    pub cat: Option<usize>,
    pub sub_scroll: i32,
    pub power_open: bool,
}

/// A key as it was pressed: its code, what it types, and the keys held with it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pressed<'a> {
    pub key: u32,
    pub typed: &'a str,
    pub ctrl: bool,
    pub shift: bool,
}

const BACKSPACE: u32 = 14;
const TAB: u32 = 15;
const ENTER: [u32; 2] = [28, 96];
const A: u32 = 30;
const HOME: u32 = 102;
const UP: u32 = 103;
const PAGE_UP: u32 = 104;
const LEFT: u32 = 105;
const RIGHT: u32 = 106;
const END: u32 = 107;
const DOWN: u32 = 108;
const PAGE_DOWN: u32 = 109;
const DELETE: u32 = 111;

/// What of a start menu scrolls by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scrolls {
    List,
    Pins,
    /// The apps of the open folder.
    Side,
}

impl StartParts {
    /// What the wheel or a finger scrolls there: the open folder's card and the pins themselves, elsewhere the list.
    pub fn scrolled_at(&self, at: (f32, f32)) -> Scrolls {
        let on = |r: shell::Rect| crate::paint::over(at, r);
        if self.side.is_some_and(on) {
            Scrolls::Side
        } else if self.pins.is_some_and(|(r, _)| on(r)) {
            Scrolls::Pins
        } else {
            Scrolls::List
        }
    }
}

/// Rows that Page Up and Page Down go.
const PAGE: usize = 8;

/// Where a key leads from row `at` of `n`; None for a key that does not move along rows.
fn along(key: u32, at: usize, n: usize) -> Option<usize> {
    let to = match key {
        UP => at.saturating_sub(1),
        DOWN => at + 1,
        PAGE_UP => at.saturating_sub(PAGE),
        PAGE_DOWN => at + PAGE,
        HOME => 0,
        END => n,
        _ => return None,
    };
    Some(to.min(n.saturating_sub(1)))
}

/// Every app of the Simple menu's list: A to Z, after the pins where those have no place of their own.
pub fn listed<'a>(m: &'a Model, parts: &StartParts) -> Vec<&'a App> {
    let mut list = apps::listed(&m.apps);
    if parts.pin_cols == 0 {
        list.splice(..0, shell::pinned_apps(m));
    }
    list
}

impl StartState {
    pub fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// The parts that Tab goes round, in order.
    fn stops(&self, simple: bool, pins: usize) -> Vec<F> {
        match (self.searching(), simple) {
            (true, _) => vec![F::Search, F::Power],
            (_, true) if pins > 0 => vec![F::Search, F::Pins, F::List, F::Power],
            _ => vec![F::Search, F::List, F::Power],
        }
    }

    /// The wheel or a finger: `by` rows on; `most`: how far the list goes.
    pub fn scroll_by(&mut self, what: Scrolls, by: i32, parts: &StartParts, most: i32) {
        self.by_key = false;
        match what {
            // (the painter knows how far the folder goes)
            Scrolls::Side => self.sub_scroll = (self.sub_scroll + by).clamp(0, 1000),
            Scrolls::Pins => self.pin_scroll = (self.pin_scroll + by).clamp(0, parts.pins.map_or(0, |(_, n)| n)),
            Scrolls::List => self.scroll = (self.scroll + by).clamp(0, most),
        }
    }

    fn go(&mut self, to: F) {
        self.focus = to;
        self.power_open = to == F::Power;
        self.power_sel = 0;
        if to == F::Search {
            self.cat = None;
        }
    }

    /// A folder under the selection shows its apps at the side, like hovering it.
    fn show_folder(&mut self, favourites: usize) {
        self.cat = self.sel.checked_sub(favourites);
        self.sub_sel = 0;
        self.sub_scroll = 0;
    }

    /// A key was pressed: what it chose, if it did. `parts`: how the menu lies.
    pub fn key(&mut self, m: &Model, parts: &StartParts, p: Pressed) -> Option<StartAct> {
        let simple = m.conf.start_theme != yggdrasil_conf::StartTheme::Folders;
        let pins = shell::pinned_apps(m);
        let shown_pins = if simple && parts.pin_cols > 0 { pins.len() } else { 0 };
        let launch = |a: &App| StartAct::Launch(a.id.clone());
        self.by_key = true;
        match p.key {
            TAB => {
                let stops = self.stops(simple, shown_pins);
                let now = if self.focus == F::Sub { F::List } else { self.focus };
                let at = stops.iter().position(|s| *s == now).unwrap_or(0);
                self.go(stops[(at + if p.shift { stops.len() - 1 } else { 1 }) % stops.len()]);
            }
            // choices that the pointer opened: the arrows go into them
            UP | DOWN if self.power_open && self.focus != F::Power => self.go(F::Power),
            UP | DOWN | LEFT | RIGHT | HOME | END | PAGE_UP | PAGE_DOWN => self.arrow(m, simple, shown_pins, parts.pin_cols, p.key),
            k if ENTER.contains(&k) => match self.focus {
                F::Search => return shell::search_apps(&m.apps, &self.query).get(self.sel).copied().map(launch),
                F::Pins => return pins.get(self.pin_sel).copied().map(launch),
                F::List if simple => return listed(m, parts).get(self.sel).copied().map(launch),
                F::List if self.sel < pins.len() => return pins.get(self.sel).copied().map(launch),
                F::List => {
                    self.show_folder(pins.len());
                    self.focus = F::Sub;
                }
                F::Sub => return apps::folders(&m.apps).get(self.cat?)?.1.get(self.sub_sel).copied().map(launch),
                F::Power => return shell::power_items(m).get(self.power_sel).map(|(_, a)| StartAct::Power(*a)),
            },
            // Ctrl+A: select what was typed (the next key replaces it, Backspace clears it)
            A if p.ctrl => {
                self.go(F::Search);
                self.all = !self.query.is_empty();
            }
            BACKSPACE | DELETE => {
                self.go(F::Search);
                if self.all {
                    self.query.clear();
                } else if p.ctrl {
                    // the last word
                    let t = self.query.trim_end().len();
                    let cut = self.query[..t].rfind(' ').map(|i| i + 1).unwrap_or(0);
                    self.query.truncate(cut);
                } else if p.key == BACKSPACE {
                    self.query.pop();
                }
                self.all = false;
                self.scroll = 0;
                self.sel = 0;
            }
            _ => {
                // typing goes to the search box from anywhere; over a selection it replaces it
                let chars: String = p.typed.chars().filter(|c| !c.is_control()).collect();
                if !chars.is_empty() {
                    self.go(F::Search);
                    if std::mem::take(&mut self.all) {
                        self.query.clear();
                    }
                    self.query.push_str(&chars);
                    self.scroll = 0;
                    self.sel = 0;
                }
            }
        }
        None
    }

    fn arrow(&mut self, m: &Model, simple: bool, pins: usize, cols: usize, key: u32) {
        let favourites = if simple { 0 } else { shell::pinned_apps(m).len() };
        match self.focus {
            F::Search if self.searching() => {
                self.sel = along(key, self.sel, shell::search_apps(&m.apps, &self.query).len()).unwrap_or(self.sel);
            }
            F::Search if key == DOWN => self.go(if pins > 0 { F::Pins } else { F::List }),
            F::Search => {}
            F::Pins => match key {
                UP if self.pin_sel < cols => self.go(F::Search),
                DOWN if self.pin_sel / cols == (pins - 1) / cols => {
                    self.go(F::List);
                    self.sel = 0;
                }
                _ => {
                    let to = match key {
                        UP => self.pin_sel - cols,
                        DOWN => self.pin_sel + cols,
                        LEFT => self.pin_sel.saturating_sub(1),
                        RIGHT => self.pin_sel + 1,
                        HOME | PAGE_UP => 0,
                        _ => pins,
                    };
                    self.pin_sel = to.min(pins - 1);
                }
            },
            F::List if key == UP && self.sel == 0 => {
                self.go(if pins > 0 { F::Pins } else { F::Search });
                self.pin_sel = pins.saturating_sub(1) / cols.max(1) * cols;
            }
            F::List if simple => {
                let all = apps::listed(&m.apps).len() + if cols == 0 { shell::pinned_apps(m).len() } else { 0 };
                self.sel = along(key, self.sel, all).unwrap_or(self.sel);
            }
            F::List => {
                if let Some(to) = along(key, self.sel, favourites + apps::folders(&m.apps).len()) {
                    self.sel = to;
                    self.show_folder(favourites);
                } else if key == RIGHT && self.sel >= favourites {
                    self.show_folder(favourites);
                    self.focus = F::Sub;
                }
            }
            F::Sub if key == LEFT => self.focus = F::List,
            F::Sub => {
                let n = self.cat.and_then(|c| apps::folders(&m.apps).get(c).map(|(_, l)| l.len())).unwrap_or(0);
                self.sub_sel = along(key, self.sub_sel, n).unwrap_or(self.sub_sel);
            }
            F::Power => self.power_sel = along(key, self.power_sel, shell::power_items(m).len()).unwrap_or(self.power_sel),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Forty apps, "App 00" (a00) to "App 39", the first twenty pinned, all in one folder.
    pub(crate) fn menu_model(simple: bool) -> Model {
        let mut m = shell::tests::full_model(true, None);
        m.conf.start_theme = if simple { yggdrasil_conf::StartTheme::Windows } else { yggdrasil_conf::StartTheme::Folders };
        m
    }

    const SIX: StartParts = StartParts { pins: None, side: None, pin_cols: 6, pin_row: 84.0, list_row: 36.0 };

    struct Hands<'a> {
        m: &'a Model,
        parts: StartParts,
        st: StartState,
        did: BTreeSet<String>,
    }

    impl Hands<'_> {
        fn press(&mut self, key: u32) -> Option<StartAct> {
            self.st.key(self.m, &self.parts, Pressed { key, ..Default::default() })
        }
        fn type_in(&mut self, text: &str) {
            for c in text.chars() {
                let typed = c.to_string();
                assert_eq!(self.st.key(self.m, &self.parts, Pressed { typed: &typed, ..Default::default() }), None);
            }
        }
        /// Notes what Enter would open here; goes on from the same place.
        fn enter(&mut self) {
            if let Some(act) = self.press(ENTER[0]) {
                self.did.insert(format!("{act:?}"));
            }
        }
        /// Enter on every place that `key` leads to, `n` times.
        fn sweep(&mut self, key: u32, n: usize) {
            for _ in 0..n {
                self.enter();
                self.press(key);
            }
        }
    }

    fn hands(m: &Model, parts: StartParts) -> Hands<'_> {
        Hands { m, parts, st: StartState::default(), did: BTreeSet::new() }
    }

    fn every_app() -> BTreeSet<String> {
        (0..40).map(|i| format!("{:?}", StartAct::Launch(format!("a{i:02}")))).collect()
    }

    /// Tab goes round the menu's parts and Shift+Tab back, and from each the arrows and Enter reach all that is in it.
    #[test]
    fn the_keys_reach_everything_in_the_simple_menu() {
        let m = menu_model(true);
        let mut h = hands(&m, SIX);
        let mut round = vec![];
        for _ in 0..4 {
            h.press(TAB);
            round.push(h.st.focus);
        }
        assert_eq!(round, [F::Pins, F::List, F::Power, F::Search]);
        assert!(!h.st.power_open, "the choices close when Tab leaves them");
        h.st.key(&m, &SIX, Pressed { key: TAB, shift: true, ..Default::default() });
        assert_eq!((h.st.focus, h.st.power_open), (F::Power, true));

        h.sweep(DOWN, 6);
        assert_eq!(h.did.len(), 6, "{:?}", h.did);
        let mut h = hands(&m, SIX);
        h.press(TAB);
        h.sweep(RIGHT, 20);
        assert_eq!((h.did.len(), h.st.pin_sel), (20, 19));
        // pins, row by row, then the list below them and back
        let mut h = hands(&m, SIX);
        let at: Vec<_> = [DOWN, RIGHT, DOWN, DOWN, DOWN, DOWN, DOWN, UP, UP, UP, UP, UP, UP, UP]
            .into_iter()
            .map(|k| {
                h.press(k);
                (h.st.focus, if h.st.focus == F::Pins { h.st.pin_sel } else { h.st.sel })
            })
            .collect();
        let (p, l) = (F::Pins, F::List);
        let down = [(p, 0), (p, 1), (p, 7), (p, 13), (p, 19), (l, 0), (l, 1)];
        let up = [(l, 0), (p, 18), (p, 12), (p, 6), (p, 0), (F::Search, 0), (F::Search, 0)];
        assert_eq!(at, [down, up].concat());

        let mut h = hands(&m, SIX);
        (0..2).for_each(|_| _ = h.press(TAB));
        h.sweep(DOWN, 40);
        assert_eq!(h.did, every_app());
        h.press(HOME);
        h.press(PAGE_DOWN);
        assert_eq!(h.st.sel, PAGE);
        h.press(END);
        assert_eq!(h.st.sel, 39);
    }

    /// Where there is no room for the pins they are the first rows of the list.
    #[test]
    fn the_keys_reach_everything_in_a_small_simple_menu() {
        let m = menu_model(true);
        let small = StartParts { pin_cols: 0, ..SIX };
        let mut h = hands(&m, small);
        h.press(TAB);
        assert_eq!(h.st.focus, F::List);
        h.sweep(DOWN, 60);
        assert_eq!((h.did.clone(), h.st.sel), (every_app(), 59));
        h.press(HOME);
        h.press(UP);
        assert_eq!(h.st.focus, F::Search);
    }

    #[test]
    fn the_keys_reach_everything_in_the_folders_menu() {
        let m = menu_model(false);
        let mut h = hands(&m, StartParts::default());
        h.press(DOWN);
        h.sweep(DOWN, 20);
        assert_eq!((h.did.len(), h.st.sel, h.st.cat), (20, 20, Some(0)), "the favourites, then the folder, open at the side");
        assert_eq!(h.press(ENTER[0]), None);
        assert_eq!(h.st.focus, F::Sub);
        h.sweep(DOWN, 40);
        assert_eq!(h.did, every_app());
        h.press(LEFT);
        assert_eq!(h.st.focus, F::List);
        let mut round = vec![];
        for _ in 0..3 {
            h.press(TAB);
            round.push((h.st.focus, h.st.power_open, h.st.cat));
        }
        assert_eq!(round, [(F::Power, true, Some(0)), (F::Search, false, None), (F::List, false, None)]);
    }

    /// Typing goes to the search from anywhere, the arrows go along all that was found, and Enter opens what is chosen, the first when
    /// nothing was.
    #[test]
    fn what_was_found_is_chosen_with_the_arrows() {
        for simple in [true, false] {
            let m = menu_model(simple);
            let mut h = hands(&m, SIX);
            h.press(TAB);
            h.type_in("app");
            assert_eq!((h.st.focus, h.st.query.as_str()), (F::Search, "app"));
            assert_eq!(h.press(ENTER[0]), Some(StartAct::Launch("a00".into())));
            h.sweep(DOWN, 45);
            assert_eq!(h.did, every_app());
            h.type_in(" 1");
            assert_eq!(h.st.sel, 0, "another search starts at its first");
            h.press(TAB);
            assert_eq!(h.st.focus, F::Power);
            h.press(BACKSPACE);
            assert_eq!((h.st.focus, h.st.power_open, h.st.query.as_str()), (F::Search, false, "app "));
            h.st.key(&m, &SIX, Pressed { key: A, ctrl: true, ..Default::default() });
            h.type_in("x");
            assert_eq!(h.st.query, "x");
            assert_eq!(h.press(ENTER[0]), None, "nothing was found");
        }
    }

    /// The pointer opened the power choices: the arrows go into them, not on behind them.
    #[test]
    fn the_arrows_go_into_choices_that_a_click_opened() {
        let m = menu_model(true);
        let mut h = hands(&m, SIX);
        h.st.power_open = true;
        h.press(DOWN);
        assert_eq!((h.st.focus, h.st.power_sel), (F::Power, 0));
    }

    /// With nothing installed and nothing pinned no key goes anywhere wrong.
    #[test]
    fn an_empty_menu_takes_every_key() {
        for simple in [true, false] {
            let m = Model { pinned: vec![], apps: Default::default(), ..menu_model(simple) };
            for parts in [SIX, StartParts::default()] {
                let mut h = hands(&m, parts);
                for a in [UP, DOWN, LEFT, RIGHT, HOME, END, PAGE_UP, PAGE_DOWN, TAB, ENTER[0], BACKSPACE] {
                    for b in [TAB, DOWN, UP, RIGHT, ENTER[0]] {
                        h.press(a);
                        h.press(b);
                    }
                }
            }
        }
    }
}
