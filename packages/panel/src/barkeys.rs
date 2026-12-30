//! The keyboard on the desktop's own parts (Win + B, YGG-28): the pop-ups, the dock or taskbar, and the bar. It uses what each of them
//! can be clicked on (`shell::Hit`), so whatever a painter draws as a button is reached. Tab goes on to the next one and from the last
//! to the next part, the arrows stay in the part, Enter or Space presses, the Menu key (or Shift + F10) is the right click, Escape
//! gives the keyboard back to the window. This file says where a key leads; `State` (main.rs) moves the keyboard and presses.

use crate::paint::{self, Rgba};
use crate::shell::{Action, Hit};

/// Where the keyboard is: a surface (its id) and what on it. Nothing yet (`on`) until the surface was drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct At {
    pub surf: usize,
    pub on: Option<Action>,
    /// Its place among the stops, for when it goes (an app that is closed, a pop-up whose time is up).
    pub place: usize,
}

impl At {
    pub fn new(surf: usize) -> At {
        At { surf, on: None, place: 0 }
    }
}

/// How the buttons of a part follow each other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Along {
    Across,
    Down,
    /// The pop-ups: one card after the other, the newest first, and in a card what it opens, its buttons, and what puts it away.
    Cards,
}

/// The pop-up an action belongs to, and how late it comes in its card.
fn in_card(a: &Action) -> Option<(u32, u8)> {
    Some(match a {
        Action::ToastOpen(id) => (*id, 0),
        Action::ToastButton(id, _) => (*id, 1),
        Action::ToastReply(id) => (*id, 2),
        Action::ToastSend(id) => (*id, 3),
        Action::ToastClose(id) => (*id, 4),
        _ => return None,
    })
}

/// What the keys stop at, in order. Not what does nothing (a question beside its buttons), nor what is a part of another button (a
/// window's dot under its app, the battery on the status button).
pub fn stops(hits: &[Hit], along: Along) -> Vec<Action> {
    let middle = |h: &Hit| match along {
        Along::Down => h.rect.1 + h.rect.3 / 2.0,
        _ => h.rect.0 + h.rect.2 / 2.0,
    };
    let mut v: Vec<&Hit> =
        hits.iter().filter(|h| !matches!(h.action, Action::ToastCard(_) | Action::DockWin(..) | Action::QuickBattery(_))).collect();
    if along == Along::Cards {
        v.retain(|h| in_card(&h.action).is_some());
        v.sort_by_key(|h| in_card(&h.action).map(|(id, late)| (std::cmp::Reverse(id), late)));
    } else {
        v.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
    }
    v.into_iter().map(|h| h.action.clone()).collect()
}

/// What a key does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// To this one of the stops.
    To(usize),
    /// To the next part, or the one before.
    Part {
        back: bool,
    },
    Press,
    Menu,
    Leave,
    Nothing,
}

/// The key (an evdev code) with the keyboard on stop `at` of `n`.
pub fn step(key: u32, shift: bool, at: usize, n: usize) -> Step {
    match key {
        1 => Step::Leave,
        15 if shift && at == 0 => Step::Part { back: true },
        15 if shift => Step::To(at - 1),
        15 if at + 1 >= n => Step::Part { back: false },
        15 => Step::To(at + 1),
        _ if n == 0 => Step::Nothing,
        103 | 105 => Step::To((at + n - 1) % n),
        106 | 108 => Step::To((at + 1) % n),
        102 => Step::To(0),
        107 => Step::To(n - 1),
        28 | 96 | 57 => Step::Press,
        127 => Step::Menu,
        68 if shift => Step::Menu,
        _ => Step::Nothing,
    }
}

/// The ring round what the keyboard is on, with corners of this radius.
pub fn ring(pix: &mut resvg::tiny_skia::Pixmap, s: f32, (x, y, w, h): (f32, f32, f32, f32), round: f32, c: Rgba) {
    let line = 2.0 * s;
    let (x, y, w, h) = (x + line / 2.0, y + line / 2.0, (w - line).max(1.0), (h - line).max(1.0));
    paint::stroke_rounded(pix, x, y, w, h, (round - line / 2.0).clamp(0.0, w.min(h) / 2.0), line, c);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(x: f32, y: f32, action: Action) -> Hit {
        Hit { rect: (x, y, 10.0, 10.0), action }
    }

    #[test]
    fn the_stops_follow_each_other_as_they_stand_on_the_screen() {
        let dock = |id: &str| Action::Dock(id.into());
        // (painted from both ends to the middle, as the bar is)
        let hits = [
            hit(0.0, 90.0, Action::Logo),
            hit(80.0, 0.0, Action::Clock),
            hit(40.0, 50.0, dock("a")),
            hit(41.0, 58.0, Action::DockWin("a".into(), 0)),
            hit(60.0, 20.0, Action::QuickSettings),
            hit(61.0, 20.0, Action::QuickBattery(0)),
        ];
        assert_eq!(stops(&hits, Along::Across), [Action::Logo, dock("a"), Action::QuickSettings, Action::Clock]);
        assert_eq!(stops(&hits, Along::Down), [Action::Clock, Action::QuickSettings, dock("a"), Action::Logo]);
    }

    #[test]
    fn the_newest_pop_up_comes_first_and_putting_it_away_last() {
        let hits = [
            hit(90.0, 0.0, Action::ToastClose(3)),
            hit(0.0, 0.0, Action::ToastOpen(3)),
            hit(90.0, 50.0, Action::ToastClose(7)),
            hit(10.0, 80.0, Action::ToastButton(7, 0)),
            hit(50.0, 80.0, Action::ToastButton(7, 1)),
            hit(0.0, 50.0, Action::ToastCard(7)),
        ];
        let want =
            [Action::ToastButton(7, 0), Action::ToastButton(7, 1), Action::ToastClose(7), Action::ToastOpen(3), Action::ToastClose(3)];
        assert_eq!(stops(&hits, Along::Cards), want);
    }

    #[test]
    fn tab_goes_through_all_parts_and_the_arrows_stay_in_one() {
        let (left, right, up, down, tab) = (105, 106, 103, 108, 15);
        assert_eq!(step(right, false, 2, 3), Step::To(0));
        assert_eq!(step(left, false, 0, 3), Step::To(2));
        assert_eq!((step(down, false, 0, 3), step(up, false, 1, 3)), (Step::To(1), Step::To(0)));
        assert_eq!((step(tab, false, 1, 3), step(tab, false, 2, 3)), (Step::To(2), Step::Part { back: false }));
        assert_eq!((step(tab, true, 1, 3), step(tab, true, 0, 3)), (Step::To(0), Step::Part { back: true }));
        assert_eq!((step(102, false, 2, 3), step(107, false, 0, 3)), (Step::To(0), Step::To(2)));
        for key in [28, 96, 57] {
            assert_eq!(step(key, false, 0, 1), Step::Press);
        }
        assert_eq!((step(127, false, 0, 1), step(68, true, 0, 1), step(68, false, 0, 1)), (Step::Menu, Step::Menu, Step::Nothing));
        assert_eq!(step(1, false, 0, 0), Step::Leave);
        // nothing to stop at: no key divides by it
        assert_eq!([left, right, up, down, 102, 107, 28].map(|k| step(k, false, 0, 0)), [Step::Nothing; 7]);
    }
}
