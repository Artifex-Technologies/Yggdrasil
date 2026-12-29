//! Where everything in the dock is: how large its icons are so that all fit on their edge of the screen, the shelf under them, the
//! lines between its three parts, what is at a place, and where a dragged icon would go. The painter, the clicks, the cards beside an
//! icon and the surface's size all ask a [`Layout`]; nothing outside this file works out where an icon is.
//!
//! All numbers are whole logical pixels, "along" the edge the dock is on and "across" it, and count from the corner of the dock's
//! surface. That surface is as thick as the icon size chosen in Settings needs, whatever the size in use: it is what the dock reserves,
//! so no window moves when an app opens. The shelf lies in it at the screen's edge, as thick as its icons need.

use yggdrasil_conf::DockPos;

/// Between two icons, and between an icon and a line, at the chosen size and where the icons are at their smallest.
const GAP: u32 = 10;
const GAP_MIN: u32 = 4;
/// The smallest that the icons get before some are left out.
const ICON_MIN: u32 = 16;
/// From the shelf's ends to the first and the last icon, and from its inner side to the icons.
const PAD_X: u32 = 14;
const PAD_TOP: u32 = 9;
/// From the shelf's side at the screen's edge to the middle of the running dots.
const FOOT: u32 = 8;
/// How thick the line between two parts is.
const LINE: u32 = 1;
/// The least that stays free on both sides of the shelf.
const END: u32 = 8;

pub type Rect = (f32, f32, f32, f32);

/// How thick a shelf with icons of this size is: the icon, the padding on its inner side and room for the running dots.
pub fn thickness(icon: u32) -> u32 {
    icon + 24
}

/// The dock's three parts, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The pinned apps, in the person's order, open or not.
    Pinned,
    /// The open apps that are not pinned, in the order in which they were opened.
    Open,
    Trash,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pos: DockPos,
    /// The length of the dock's edge that is free for it.
    room: u32,
    /// How thick the surface is.
    deep: u32,
    /// The icon size in use, and the gap.
    icon: u32,
    gap: u32,
    len: u32,
    /// How many pinned apps are shown.
    pinned: usize,
    /// For each place: which item is there, and where its icon starts.
    items: Vec<usize>,
    icons: Vec<u32>,
    /// Where the lines start.
    lines: Vec<u32>,
}

impl Layout {
    /// The dock for items of these parts (in the parts' order, the Trash last) at the chosen icon size `wanted`, on an edge with `room`
    /// along it. Icons and gaps get smaller together until all fit; past the smallest, open apps are left out from the end, then pinned
    /// ones, never the Trash. `lifted`: an app of the middle part is being dragged. Both lines stand meanwhile, also beside a part
    /// that is empty: there is a line to drag it over, and nothing changes its size under the pointer.
    pub fn new(parts: &[Part], lifted: bool, wanted: u32, pos: DockPos, room: u32) -> Layout {
        let count = |part: Part| parts.iter().filter(|p| **p == part).count();
        let (all_pinned, all_open) = (count(Part::Pinned), count(Part::Open));
        let (mut pinned, mut open) = (all_pinned, all_open);
        let after = |part: usize| lifted || part > 0;
        let length = |pinned: usize, open: usize, icon: u32, gap: u32| {
            let icons = (pinned + open + 1) as u32;
            let lines = u32::from(after(pinned)) + u32::from(after(open));
            2 * PAD_X + icons * icon + lines * LINE + (icons + lines - 1) * gap
        };
        let most = room.saturating_sub(2 * END);
        let least = wanted.min(ICON_MIN);
        let steps = (wanted - least).max(GAP - GAP_MIN);
        let sizes = (0..=steps).rev().map(|k| (least + (wanted - least) * k / steps, GAP_MIN + ((GAP - GAP_MIN) * k + steps / 2) / steps));
        let (icon, gap) = sizes.into_iter().find(|(icon, gap)| length(pinned, open, *icon, *gap) <= most).unwrap_or((least, GAP_MIN));
        while pinned + open > 0 && length(pinned, open, icon, gap) > most {
            if open > 0 {
                open -= 1;
            } else {
                pinned -= 1;
            }
        }

        let (mut icons, mut lines, mut at) = (vec![], vec![], PAD_X);
        for (part, line) in [(pinned, after(pinned)), (open, after(open)), (1, false)] {
            for _ in 0..part {
                icons.push(at);
                at += icon + gap;
            }
            if line {
                lines.push(at);
                at += LINE + gap;
            }
        }
        let items = (0..pinned).chain(all_pinned..all_pinned + open).chain([all_pinned + all_open]).collect();
        let len = length(pinned, open, icon, gap);
        Layout { pos, room, deep: thickness(wanted), icon, gap, len, pinned, items, icons, lines }
    }

    /// The icon size in use.
    pub fn in_use(&self) -> u32 {
        self.icon
    }

    /// The size of the dock's surface.
    pub fn size(&self) -> (u32, u32) {
        self.turned((self.len, self.deep))
    }

    fn turned<T>(&self, (along, across): (T, T)) -> (T, T) {
        if self.pos.vertical() {
            (across, along)
        } else {
            (along, across)
        }
    }

    /// A rectangle `length` long from `along` and `thick` from `across`, counted from the shelf's side that is first on the screen.
    fn rect(&self, along: f32, length: f32, across: u32, thick: u32) -> Rect {
        let shelf = match self.pos {
            DockPos::Left => 0,
            DockPos::Bottom | DockPos::Right => self.deep - thickness(self.icon),
        };
        let ((x, y), (w, h)) = (self.turned((along, (shelf + across) as f32)), self.turned((length, thick as f32)));
        (x, y, w, h)
    }

    /// The icons' side toward the middle of the screen has `PAD_TOP`, the one toward the edge the running dots.
    fn icons_across(&self) -> u32 {
        match self.pos {
            DockPos::Left => thickness(self.icon) - self.icon - PAD_TOP,
            DockPos::Bottom | DockPos::Right => PAD_TOP,
        }
    }

    pub fn shelf(&self) -> Rect {
        self.rect(0.0, self.len as f32, 0, thickness(self.icon))
    }

    /// The places in use, each with the item that is there (its index in the parts that `new` was given).
    pub fn places(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.items.iter().copied().enumerate()
    }

    /// The icon at a place.
    pub fn icon(&self, place: usize) -> Rect {
        self.rect(self.icons[place] as f32, self.icon as f32, self.icons_across(), self.icon)
    }

    /// The ground that lights up behind the icon at a place; it stays clear of its neighbours'.
    pub fn tile(&self, place: usize) -> Rect {
        let by = (self.gap as f32 / 2.0).min(4.0);
        let (x, y, w, h) = self.icon(place);
        (x - by, y - by, w + 2.0 * by, h + 2.0 * by)
    }

    /// What belongs to the icon at a place: the shelf from halfway to the icon before it to halfway to the next one, so no part of the
    /// shelf belongs to nobody.
    pub fn cell(&self, place: usize) -> Rect {
        let from = place.checked_sub(1).map_or(0.0, |before| self.ends(before));
        self.rect(from, self.ends(place) - from, 0, thickness(self.icon))
    }

    /// Where the cell of a place ends.
    fn ends(&self, place: usize) -> f32 {
        self.icons.get(place + 1).map_or(self.len as f32, |next| (self.icons[place] + self.icon + next) as f32 / 2.0)
    }

    /// The middle of the running dots of a place: along the dock, and across it.
    pub fn foot(&self, place: usize) -> (f32, f32) {
        let across = if self.pos == DockPos::Left { FOOT } else { self.deep - FOOT };
        (self.middle(place), across as f32)
    }

    fn middle(&self, place: usize) -> f32 {
        self.icons[place] as f32 + self.icon as f32 / 2.0
    }

    /// The lines between the parts, a little shorter than an icon.
    pub fn lines(&self) -> impl Iterator<Item = Rect> + '_ {
        let short = self.icon / 8;
        self.lines.iter().map(move |at| self.rect(*at as f32, LINE as f32, self.icons_across() + short, self.icon - 2 * short))
    }

    /// The place that `along` belongs to; past an end of the dock the one at that end.
    fn at(&self, along: f32) -> usize {
        (0..self.icons.len()).find(|place| along < self.ends(*place)).unwrap_or(self.icons.len() - 1)
    }

    /// Where an app that is dragged to `along` would go: its place among the pinned apps, or None for back into the middle part. A
    /// `pinned` one stays pinned: past the line it goes to the end of its part. The answer is the same once the app is shown there, so
    /// nothing jumps to and fro under a pointer that rests.
    pub fn drop_at(&self, along: f32, pinned: bool) -> Option<usize> {
        if pinned {
            return Some(self.at(along).min(self.pinned.saturating_sub(1)));
        }
        let line = self.lines.first().map_or(PAD_X as f32, |at| *at as f32 + LINE as f32 / 2.0);
        let place = (along - PAD_X as f32 + self.gap as f32 / 2.0) / (self.icon + self.gap) as f32;
        (along < line).then(|| place.max(0.0) as usize)
    }

    /// Where the dock starts along the room it has, in the middle of it as the compositor puts it.
    pub fn start(&self) -> f32 {
        self.room as f32 / 2.0 - self.len as f32 / 2.0
    }

    /// The middle of an item's icon along that room; None for one that is left out.
    pub fn anchor(&self, item: usize) -> Option<f32> {
        self.items.iter().position(|i| *i == item).map(|place| self.start() + self.middle(place))
    }
}

/// An app that is being dragged, and where it would go now (`Layout::drop_at`).
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub id: String,
    pub slot: Option<usize>,
}

/// What the dock knows beside the list of pinned apps and the windows.
#[derive(Default)]
pub struct Memory {
    /// The open apps, pinned or not, in the order in which they were opened, each with its windows.
    opened: Vec<(String, Vec<String>)>,
    pub held: Option<Held>,
}

impl Memory {
    /// These windows are open now, each with its app. An app keeps its place until its last window closes; one that was not open goes to
    /// the end, but for a window that gives itself another name (an office program that opens a document in its first window): it stays
    /// where it was.
    pub fn open(&mut self, now: &[(String, String)]) {
        let has = |id: &str| now.iter().any(|(_, app)| app == id);
        for (window, id) in now {
            if self.opened.iter().any(|(app, _)| app == id) {
                continue;
            }
            match self.opened.iter_mut().find(|(app, windows)| windows.contains(window) && !has(app)) {
                Some((app, _)) => app.clone_from(id),
                None => self.opened.push((id.clone(), vec![])),
            }
        }
        self.opened.retain(|(app, _)| has(app));
        for (app, windows) in &mut self.opened {
            *windows = now.iter().filter(|(_, id)| id == app).map(|(window, _)| window.clone()).collect();
        }
    }

    /// The place of an app in the order of opening; one that it has not heard of yet comes last.
    pub fn since(&self, id: &str) -> usize {
        self.opened.iter().position(|(app, _)| app == id).unwrap_or(self.opened.len())
    }
}

/// The pinned list with `id` moved, or added, to place `slot` among the pinned apps that the dock shows (`shown`, in order; a pinned app
/// that is not installed is not shown but keeps its place in the list). A place past the last one means the last one.
pub fn with_at(pinned: &[String], shown: &[String], id: &str, slot: usize) -> Vec<String> {
    let here = shown.iter().position(|s| s == id);
    if here.is_some_and(|h| h == slot.min(shown.len() - 1)) {
        return pinned.to_vec();
    }
    let mut out: Vec<String> = pinned.iter().filter(|p| *p != id).cloned().collect();
    let others: Vec<&String> = shown.iter().filter(|s| *s != id).collect();
    let of = |app: &String| out.iter().position(|p| p == app);
    let to = match others.get(slot) {
        Some(next) => of(next),
        None => others.last().and_then(|last| of(last)).map(|i| i + 1),
    };
    out.insert(to.unwrap_or(out.len()), id.to_string());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDGES: [DockPos; 3] = [DockPos::Bottom, DockPos::Left, DockPos::Right];

    fn parts(pinned: usize, open: usize) -> Vec<Part> {
        let mut parts = vec![Part::Pinned; pinned];
        parts.extend(vec![Part::Open; open]);
        parts.push(Part::Trash);
        parts
    }

    fn bottom(pinned: usize, open: usize, icon: u32, room: u32) -> Layout {
        Layout::new(&parts(pinned, open), false, icon, DockPos::Bottom, room)
    }

    /// Every dock there can be: 0 to 80 apps, the icon sizes, the screens' lengths; on a side the bar takes from the length, more of it
    /// with a larger text size.
    fn every(mut check: impl FnMut(&Layout, usize, u32, u32, String)) {
        for apps in 0..=80 {
            for pinned in [0, apps / 3, apps] {
                for icon in [16, 32, 44, 72, 128] {
                    for long in [600, 1080, 1280, 2560, 5120] {
                        for (pos, zoom) in [(EDGES[0], 0.0), (EDGES[1], 1.0), (EDGES[1], 1.75), (EDGES[2], 2.5)] {
                            for lifted in [false, true] {
                                let room = long - (28.0 * zoom) as u32;
                                let l = Layout::new(&parts(pinned, apps - pinned), lifted, icon, pos, room);
                                check(
                                    &l,
                                    apps,
                                    icon,
                                    room,
                                    format!("{pinned} of {apps} pinned, {icon} px, {room} {pos:?}, lifted {lifted}"),
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    fn holds((x, y, w, h): Rect, (a, b, c, d): Rect) -> bool {
        a >= x && b >= y && a + c <= x + w && b + d <= y + h
    }

    #[test]
    fn everything_is_on_the_shelf_and_the_shelf_on_the_screen() {
        every(|l, apps, wanted, room, what| {
            let (size, shelf) = (l.size(), l.shelf());
            assert!(l.len + 2 * END <= room, "{what}: {} long", l.len);
            assert!(l.start() >= END as f32, "{what}");
            assert!(holds((0.0, 0.0, size.0 as f32, size.1 as f32), shelf), "{what}: the shelf {shelf:?} on {size:?}");
            assert_eq!(l.turned(size).1, thickness(wanted), "{what}: the room it reserves is the chosen size's");
            // the shelf is at the screen's edge
            match l.pos {
                DockPos::Bottom => assert_eq!(shelf.1 + shelf.3, size.1 as f32, "{what}"),
                DockPos::Left => assert_eq!(shelf.0, 0.0, "{what}"),
                DockPos::Right => assert_eq!(shelf.0 + shelf.2, size.0 as f32, "{what}"),
            }
            assert_eq!(l.places().last().map(|(_, item)| item), Some(apps), "{what}: the Trash is seen, at the end");
            let places: Vec<usize> = l.places().map(|(place, _)| place).collect();
            // the icons and the lines in their order: each inside the shelf and clear of the one before it
            let mut all: Vec<Rect> = places.iter().map(|p| l.icon(*p)).chain(l.lines()).collect();
            let along = |r: &Rect| l.turned((r.0, r.1)).0;
            all.sort_by(|a, b| along(a).total_cmp(&along(b)));
            for r in &all {
                assert!(holds(shelf, *r), "{what}: {r:?} on the shelf {shelf:?}");
            }
            for two in all.windows(2) {
                let end = along(&two[0]) + l.turned((two[0].2, two[0].3)).0;
                assert_eq!(along(&two[1]) - end, l.gap as f32, "{what}: {two:?}");
            }
            for tiles in places.windows(2).map(|p| (l.tile(p[0]), l.tile(p[1]))) {
                assert!(along(&tiles.0) + l.turned((tiles.0 .2, tiles.0 .3)).0 <= along(&tiles.1), "{what}: {tiles:?}");
            }
        });
    }

    /// The same once it is drawn: the painter puts an icon on whole pixels of the screen.
    #[test]
    fn no_icon_touches_another_at_any_scale() {
        every(|l, _, _, _, what| {
            for s in [1.0, 1.25, 1.5, 2.0] {
                let size = (l.icon as f32 * s) as i32;
                let starts: Vec<i32> = l.icons.iter().map(|at| (*at as f32 * s).round() as i32).collect();
                assert!(starts.windows(2).all(|two| two[1] - two[0] > size), "{what} at {s}: {starts:?}, {size} wide");
                assert!(starts.last().unwrap() + size < (l.len as f32 * s).round() as i32, "{what} at {s}");
            }
        });
    }

    #[test]
    fn every_place_on_the_shelf_belongs_to_one_icon() {
        every(|l, _, _, _, what| {
            let mut end = 0.0;
            for (place, _) in l.places() {
                let ((x, y, w, h), cell) = (l.icon(place), l.cell(place));
                let (from, _) = l.turned((x, y));
                for along in [from, from + l.icon as f32 / 2.0, from + l.icon as f32 - 0.1] {
                    assert_eq!(l.at(along), place, "{what}: {along}");
                }
                assert!(holds(cell, (x, y, w, h)), "{what}: {cell:?} around the icon");
                assert_eq!(l.turned((cell.0, cell.1)).0, end, "{what}: no gap before place {place}");
                end += l.turned((cell.2, cell.3)).0;
                let shelf = l.shelf();
                assert_eq!(l.turned((cell.2, cell.3)).1, l.turned((shelf.2, shelf.3)).1, "{what}: across the whole shelf");
            }
            assert_eq!(end, l.len as f32, "{what}: to the end of the shelf");
            assert_eq!((l.at(-50.0), l.at(l.len as f32 + 50.0)), (0, l.icons.len() - 1), "{what}: beside the dock");
        });
    }

    #[test]
    fn icons_and_gaps_get_smaller_together_and_only_as_far_as_they_must() {
        // as chosen while there is room: 14 at both ends, 10 between two icons and beside a line
        let l = bottom(3, 2, 44, 1280);
        assert_eq!((l.icon, l.gap, l.size()), (44, 10, (28 + 6 * 44 + 2 + 7 * 10, 68)));
        assert_eq!(l.icon(0), (14.0, 9.0, 44.0, 44.0));
        // one app more never makes the icons larger, and they are as large as they can be
        let mut before = (44, 10);
        for apps in 0..=80 {
            let l = bottom(apps, 0, 44, 1280);
            assert!(l.icon <= before.0 && l.gap <= before.1, "{apps} apps: {} after {before:?}", l.icon);
            before = (l.icon, l.gap);
            let left_out = apps + 1 - l.items.len();
            assert!(left_out == 0 || l.icon == ICON_MIN && l.gap == GAP_MIN, "{apps} apps: {left_out} left out at {} px", l.icon);
        }
        // thirty at 1280 px
        let l = bottom(20, 10, 44, 1280);
        assert_eq!((l.items.len(), l.icon, l.gap), (31, 32, 7));
        assert_eq!(l.shelf(), (0.0, 12.0, l.len as f32, 56.0), "a thinner shelf at the screen's edge");
        // a size below the smallest stays what it is
        assert_eq!(bottom(80, 0, 12, 600).icon, 12);
    }

    #[test]
    fn open_apps_are_left_out_first_from_the_end_and_never_the_trash() {
        let shown = |pinned, open, room| bottom(pinned, open, 44, room).items;
        // 600 px: 27 icons of 16 px and two lines
        assert_eq!(shown(20, 20, 600), (0..26).chain([40]).collect::<Vec<_>>());
        assert_eq!(shown(40, 20, 600), (0..26).chain([60]).collect::<Vec<_>>(), "then pinned ones");
        assert_eq!(shown(3, 3, 10), [6], "no room for anything");
    }

    #[test]
    fn a_line_stands_between_two_parts_and_nowhere_else() {
        for (pinned, open, lines) in [(0, 0, 0), (3, 0, 1), (0, 2, 1), (3, 2, 2)] {
            assert_eq!(bottom(pinned, open, 44, 1920).lines.len(), lines, "{pinned} pinned, {open} open");
        }
        let l = bottom(3, 2, 44, 1920);
        for (line, place) in [(0, 2), (1, 4)] {
            assert_eq!(l.ends(place), l.lines[line] as f32 + 0.5, "in the middle of the gap after place {place}");
        }
    }

    /// What `drop_at` says for a dragged app, with the app shown where it said before, until it says the same again.
    fn settles(pinned: usize, open: usize, from_pinned: bool, along: f32, mut slot: Option<usize>) -> Option<usize> {
        let before = slot;
        for _ in 0..3 {
            let there = usize::from(!from_pinned && slot.is_some());
            let l = Layout::new(&parts(pinned + there, open - there), !from_pinned, 44, DockPos::Bottom, 1920);
            let next = l.drop_at(along, from_pinned);
            if next == slot {
                return slot;
            }
            slot = next;
        }
        panic!("{pinned} pinned, {open} open, pointer at {along}, first {before:?}: it does not settle")
    }

    #[test]
    fn a_dragged_icon_goes_where_it_is_let_go() {
        // three pinned apps from 14, 54 apart; the line at 176, the middle part from 187
        for (along, slot) in [(-40.0, 0), (30.0, 0), (62.9, 0), (63.1, 1), (116.9, 1), (120.0, 2), (170.9, 2), (171.1, 3), (176.0, 3)] {
            assert_eq!(settles(3, 2, false, along, None), Some(slot), "an open app at {along}");
            let end = slot.min(2);
            assert_eq!(settles(3, 2, true, along, Some(1)), Some(end), "a pinned app at {along}");
        }
        for along in [177.0, 200.0, 260.0, 900.0] {
            assert_eq!(settles(3, 2, false, along, None), None, "within its part, at {along}");
            assert_eq!(settles(3, 2, true, along, Some(0)), Some(2), "a pinned app is not unpinned at {along}");
        }
        // over the line it stands there itself, and is back in its part once it is past the line again
        assert_eq!((settles(3, 2, false, 200.0, Some(3)), settles(3, 2, false, 231.0, Some(3))), (Some(3), None));
        // with nothing pinned there is a line before the first app
        assert_eq!((settles(0, 1, false, 5.0, None), settles(0, 1, false, 40.0, None)), (Some(0), None));
        for along in -30..1000 {
            for slot in [None, Some(0), Some(3)] {
                settles(3, 1, false, along as f32, slot);
            }
        }
    }

    #[test]
    fn a_drag_does_not_change_the_docks_size() {
        for (pinned, open) in [(3, 1), (0, 4), (40, 9)] {
            let size = |there: usize| Layout::new(&parts(pinned + there, open - there), true, 44, DockPos::Bottom, 1280).size();
            assert_eq!(size(0), size(1), "{pinned} pinned, {open} open");
        }
    }

    #[test]
    fn a_card_finds_the_middle_of_its_icon() {
        for pos in EDGES {
            let l = Layout::new(&parts(1, 1), false, 44, pos, 1000);
            assert_eq!(l.len, 28 + 3 * 44 + 2 + 4 * 10);
            assert_eq!(l.anchor(0), Some(500.0 - 101.0 + 14.0 + 22.0), "{pos:?}");
            assert_eq!(l.anchor(1), Some(500.0 - 101.0 + 14.0 + 22.0 + 65.0), "{pos:?}, past the line");
        }
        assert_eq!(bottom(80, 0, 44, 600).anchor(79), None, "one that is left out");
    }

    /// A side dock is the bottom one turned: the dots are at the screen's edge, 8 px from it.
    #[test]
    fn a_side_dock_is_the_bottom_dock_on_its_end() {
        let at = |pos| Layout::new(&parts(1, 1), false, 44, pos, 1000);
        let [bottom, left, right] = EDGES.map(at);
        assert_eq!((left.size(), right.size()), ((bottom.size().1, bottom.size().0), left.size()));
        assert_eq!(
            (bottom.icon(1), right.icon(1), left.icon(1)),
            ((79.0, 9.0, 44.0, 44.0), (9.0, 79.0, 44.0, 44.0), (15.0, 79.0, 44.0, 44.0))
        );
        assert_eq!((bottom.foot(0), right.foot(0), left.foot(0)), ((36.0, 60.0), (36.0, 60.0), (36.0, 8.0)));
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn apps_keep_the_order_they_were_opened_in() {
        let order = |m: &Memory, ids: &[&str]| {
            let mut ids = ids.to_vec();
            ids.sort_by_key(|id| m.since(id));
            ids.join(" ")
        };
        let now = |windows: &[(&str, &str)]| windows.iter().map(|(w, app)| (w.to_string(), app.to_string())).collect::<Vec<_>>();
        let mut m = Memory::default();
        m.open(&now(&[("1", "steam"), ("2", "code")]));
        // the first window of steam is closed, a newer one stays: the list of windows has it behind code now
        m.open(&now(&[("2", "code"), ("3", "steam")]));
        assert_eq!(order(&m, &["code", "steam"]), "steam code");
        m.open(&now(&[("2", "code")]));
        m.open(&now(&[("2", "code"), ("4", "agora"), ("5", "steam")]));
        assert_eq!(order(&m, &["agora", "steam", "new", "code"]), "code agora steam new", "opened again it goes to the end");
        // a window that gives itself another name stays where it is, and one of several is a new app
        m.open(&now(&[("2", "writer"), ("4", "agora"), ("5", "steam")]));
        assert_eq!(order(&m, &["agora", "steam", "writer"]), "writer agora steam");
        m.open(&now(&[("2", "writer"), ("4", "agora"), ("5", "steam"), ("6", "writer")]));
        m.open(&now(&[("2", "calc"), ("4", "agora"), ("5", "steam"), ("6", "writer")]));
        assert_eq!(order(&m, &["calc", "agora", "steam", "writer"]), "writer agora steam calc");
    }

    #[test]
    fn a_dragged_app_takes_the_place_of_the_one_under_the_pointer() {
        let pinned = ids(&["a", "b", "c", "d"]);
        assert_eq!(with_at(&pinned, &pinned, "a", 2), ids(&["b", "c", "a", "d"]));
        assert_eq!(with_at(&pinned, &pinned, "d", 0), ids(&["d", "a", "b", "c"]));
        assert_eq!(with_at(&pinned, &pinned, "b", 1), pinned);
        assert_eq!(with_at(&pinned, &pinned, "a", 9), ids(&["b", "c", "d", "a"]));
        // one that is not pinned yet
        assert_eq!(with_at(&pinned, &pinned, "new", 1), ids(&["a", "new", "b", "c", "d"]));
        assert_eq!(with_at(&pinned, &pinned, "new", 4), ids(&["a", "b", "c", "d", "new"]));
        assert_eq!(with_at(&[], &[], "new", 0), ids(&["new"]));
        // "x" is pinned but not installed, so not shown: it keeps its place
        let (all, shown) = (ids(&["a", "x", "b", "c"]), ids(&["a", "b", "c"]));
        assert_eq!(with_at(&all, &shown, "c", 1), ids(&["a", "x", "c", "b"]));
        assert_eq!(with_at(&all, &shown, "b", 1), all);
        assert_eq!(with_at(&ids(&["a", "b", "x"]), &ids(&["a", "b"]), "a", 5), ids(&["b", "a", "x"]));
    }
}
