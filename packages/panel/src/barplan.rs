//! Which of the things on a bar show in full, small or behind its arrow when there is no room for all of them. The top bar's right
//! half, its left half and the taskbar's far end all ask here. Pure: lengths in, places out. Nothing in it draws, so its tests go
//! through every width of a screen and every text size.
//!
//! What gives way, and in which order, is in `steps`. What a person must see (the time, the unread count, the signs of
//! yggdrasil_conf::signs) never goes behind the arrow.

/// An item that got small or folded comes back only with this much room to spare, so that one at the limit does not come and go
/// with every change of its neighbours.
const SPARE: f32 = 12.0;

/// One thing on a bar, by what it is, so that the next plan knows it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Which {
    Start,
    Desktops,
    /// The name of the app in front.
    Name,
    Clock,
    Battery,
    /// The taskbar's status button: network, sound and battery.
    Status,
    Unread,
    /// A tray icon, by its key.
    Tray(String),
    /// The arrow that opens the list of what is folded: there only while something is.
    Arrow,
    /// A bar add-on, by its id.
    Addon(String),
    Bluetooth,
    /// Proton VPN's state, while its app is installed.
    Vpn,
    Network,
}

/// How an item shows. Each is less than the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Show {
    Full,
    /// Its icon without the text, the time without the date.
    Small,
    /// Behind the arrow (the app's name, which has no arrow beside it, is just not there).
    Folded,
}

/// An item before it has its place. Lengths are along the bar, in its own units.
#[derive(Clone, Debug)]
pub struct Item {
    pub which: Which,
    pub full: f32,
    /// None: it does not get smaller.
    pub small: Option<f32>,
    /// What a person must see: it may get small, it is never folded.
    pub sign: bool,
    /// An add-on that asks for attention goes after the others.
    pub alert: bool,
    /// Behind the arrow whatever the room: a tray icon its app keeps hidden.
    pub away: bool,
    /// Its text counts down to this moment: until then it does not get shorter, or its neighbours would move along. None where in full
    /// it is its icon alone (on a side taskbar).
    pub counts: Option<i64>,
}

impl Item {
    pub fn new(which: Which, full: f32) -> Item {
        Item { which, full, small: None, sign: false, alert: false, away: false, counts: None }
    }
}

/// An item with its place.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub which: Which,
    pub show: Show,
    /// Where it starts, from the end of the bar the items are listed from, and how long it is (0: folded).
    pub at: f32,
    pub len: f32,
    full: f32,
    counts: Option<i64>,
}

/// The items in the order they were given, and how much of the room they take.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub slots: Vec<Slot>,
    pub used: f32,
}

impl Plan {
    /// What has a place on the bar.
    pub fn shown(&self) -> impl Iterator<Item = &Slot> {
        self.slots.iter().filter(|s| s.show != Show::Folded)
    }

    /// What is behind the arrow.
    pub fn folded(&self) -> impl Iterator<Item = &Which> {
        self.slots.iter().filter(|s| s.show == Show::Folded && s.which != Which::Arrow).map(|s| &s.which)
    }

    /// Whether the text of a countdown that still runs at `now` is to be seen on the bar.
    pub fn counting(&self, now: i64) -> bool {
        self.slots.iter().any(|s| s.counts.is_some_and(|until| now < until) && s.show == Show::Full)
    }
}

/// What one bar showed when it was last drawn: its end with the start button and its end with the clock.
#[derive(Debug, Default)]
pub struct Fold {
    pub start: Plan,
    pub end: Plan,
}

/// What gives way when there is no room, first to last; of a kind the last item first, the one furthest from the clock.
fn steps(items: &[Item]) -> Vec<(usize, Show)> {
    let mut out = vec![];
    let mut give = |to: Show, of: &dyn Fn(&Item) -> bool| {
        let may = |it: &Item| of(it) && !it.away && (to == Show::Folded || it.small.is_some());
        out.extend(items.iter().enumerate().rev().filter(|(_, it)| may(it)).map(|(i, _)| (i, to)));
    };
    let addon = |it: &Item| matches!(it.which, Which::Addon(_)) && !it.sign;
    give(Show::Folded, &|it| it.which == Which::Name);
    give(Show::Small, &|it| it.which == Which::Desktops);
    give(Show::Folded, &|it| matches!(it.which, Which::Tray(_)));
    give(Show::Small, &addon);
    give(Show::Folded, &|it| addon(it) && !it.alert);
    give(Show::Folded, &|it| addon(it) && it.alert);
    give(Show::Small, &|it| it.which == Which::Vpn);
    give(Show::Folded, &|it| it.which == Which::Bluetooth);
    give(Show::Folded, &|it| it.which == Which::Vpn);
    give(Show::Folded, &|it| it.which == Which::Network);
    give(Show::Small, &|it| it.which == Which::Clock);
    give(Show::Small, &|it| it.which == Which::Battery);
    // past that only on a narrow screen with big text: the battery goes before a sign loses its word
    give(Show::Folded, &|it| it.which == Which::Battery);
    give(Show::Small, &|it| it.sign);
    out
}

/// Gives every item its place. `room` is what they should fit in, `most` what they may never go past (the taskbar's things may take
/// the room its apps would like to have; on the top bar the two are one), `gap` lies between two of them, and `before` is the plan
/// this bar was last drawn with.
pub fn plan(items: &[Item], room: f32, most: f32, gap: f32, before: &Plan) -> Plan {
    let known: Vec<Option<&Slot>> = items.iter().map(|it| before.slots.iter().find(|b| b.which == it.which)).collect();
    let full: Vec<f32> = items
        .iter()
        .zip(&known)
        .map(|(it, b)| b.filter(|b| it.counts.is_some() && b.counts == it.counts).map_or(it.full, |b| b.full.max(it.full)))
        .collect();
    let steps = steps(items);
    // how everything shows after the first `n` steps
    let after = |n: usize| {
        let mut show: Vec<Show> = items.iter().map(|it| if it.away { Show::Folded } else { Show::Full }).collect();
        steps[..n].iter().for_each(|&(i, to)| show[i] = to);
        if let Some(a) = items.iter().position(|it| it.which == Which::Arrow).filter(|_| !show.contains(&Show::Folded)) {
            show[a] = Show::Folded;
        }
        show
    };
    let len = |i: usize, show: Show| match show {
        Show::Full => full[i],
        Show::Small => items[i].small.unwrap_or(full[i]),
        Show::Folded => 0.0,
    };
    let used = |show: &[Show], gap: f32| {
        let there = show.iter().filter(|s| **s != Show::Folded).count();
        show.iter().enumerate().map(|(i, s)| len(i, *s)).sum::<f32>() + gap * there.saturating_sub(1) as f32
    };
    let fewest = |room: f32| (0..steps.len()).find(|n| used(&after(*n), gap) <= room).unwrap_or(steps.len());
    // as far as the last plan went, unless that no longer fits, or there is room to spare
    let was = steps.iter().zip(1..).filter(|((i, to), _)| known[*i].is_some_and(|b| b.show >= *to)).map(|(_, n)| n).max().unwrap_or(0);
    let show = after(was.clamp(fewest(room), fewest(room - SPARE)));
    // what may not go is still too long: all of it gets shorter alike, but for the arrow, which a finger must hit
    let arrow: f32 = items.iter().enumerate().filter(|(_, it)| it.which == Which::Arrow).map(|(i, _)| len(i, show[i])).sum();
    let want = used(&show, gap);
    let k = if want > most { ((most - arrow) / (want - arrow)).max(0.0) } else { 1.0 };
    let mut at = 0.0;
    let mut slots = vec![];
    for (i, it) in items.iter().enumerate() {
        let len = len(i, show[i]) * if it.which == Which::Arrow { 1.0 } else { k };
        slots.push(Slot { which: it.which.clone(), show: show[i], at, len, full: full[i], counts: it.counts });
        if show[i] != Show::Folded {
            at += len + gap * k;
        }
    }
    let used = slots.iter().rev().find(|s| s.show != Show::Folded).map_or(0.0, |s| s.at + s.len);
    Plan { slots, used }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAP: f32 = 6.0;
    const ARROW: f32 = 24.0;
    /// The widest digit and the colon of the font the desktop comes with, at the bar's size.
    const DIGIT: f32 = 7.8;
    const COLON: f32 = 3.4;

    fn addon(id: &str, full: f32, small: Option<f32>) -> Item {
        Item { small, ..Item::new(Which::Addon(id.into()), full) }
    }

    /// The right half as the bar lists it, from the clock inwards, with the lengths it has at text size 100 %.
    fn right(trays: usize, addons: Vec<Item>) -> Vec<Item> {
        let mut v = vec![
            Item { small: Some(56.0), ..Item::new(Which::Clock, 107.4) },
            Item { small: Some(45.0), ..Item::new(Which::Battery, 71.0) },
            Item::new(Which::Unread, 24.0),
        ];
        v.extend((0..trays).map(|i| Item { away: i >= 8, ..Item::new(Which::Tray(format!("t{i}")), 26.0) }));
        v.push(Item::new(Which::Arrow, ARROW));
        v.extend(addons);
        let vpn = Item { small: Some(28.0), ..Item::new(Which::Vpn, 56.0) };
        v.extend([Item::new(Which::Bluetooth, 28.0), vpn, Item::new(Which::Network, 28.0)]);
        v
    }

    fn calm() -> Vec<Item> {
        right(
            4,
            vec![
                addon("weather", 59.0, Some(34.0)),
                addon("timer", 34.0, None),
                addon("health", 64.7, Some(34.0)),
                addon("authenticator", 34.0, None),
                addon("agents", 56.9, None),
            ],
        )
    }

    fn busy_addons() -> Vec<Item> {
        vec![
            addon("weather", 127.4, Some(34.0)),
            Item { counts: Some(5000), ..addon("timer", 96.5, Some(34.0)) },
            Item { sign: true, alert: true, ..addon("screen-sharing", 72.8, Some(34.0)) },
            addon("osk", 34.0, None),
            Item { alert: true, ..addon("health", 64.7, Some(34.0)) },
            addon("controllers", 106.2, Some(34.0)),
            addon("authenticator", 34.0, None),
            addon("agents", 56.9, None),
        ]
    }

    fn busy() -> Vec<Item> {
        right(6, busy_addons())
    }

    /// Two dozen tray icons, and the busy day's add-ons twice.
    fn overfull() -> Vec<Item> {
        let mut twice = busy_addons();
        for mut it in busy_addons() {
            let Which::Addon(id) = &it.which else { unreachable!() };
            it.which = Which::Addon(format!("{id}-2"));
            it.sign = false;
            twice.push(it);
        }
        right(24, twice)
    }

    /// The room in one half of a bar `w` pixels wide at a text size: beside the closed notch and off the screen's edge.
    fn half(w: u32, zoom: f32) -> f32 {
        w as f32 / zoom / 2.0 - 91.0
    }

    fn fresh(items: &[Item], room: f32) -> Plan {
        plan(items, room, room, GAP, &Plan::default())
    }

    fn show(p: &Plan, which: &Which) -> Show {
        p.slots.iter().find(|s| &s.which == which).unwrap_or_else(|| panic!("{which:?} is lost")).show
    }

    /// What holds for every plan, whatever the screen.
    fn sound(what: &str, items: &[Item], p: &Plan, room: f32) {
        assert!(p.used <= room + 0.01, "{what}: {} of {room} units", p.used);
        assert_eq!(p.slots.len(), items.len(), "{what}: nothing is lost");
        let mut end = -GAP;
        for (it, s) in items.iter().zip(&p.slots) {
            assert_eq!(it.which, s.which, "{what}: everything keeps its place in the row");
            let must = it.sign || matches!(it.which, Which::Clock | Which::Unread);
            assert!(!must || s.show != Show::Folded, "{what}: {:?} is folded", it.which);
            if s.show == Show::Folded {
                assert_eq!(s.len, 0.0, "{what}: {:?}", it.which);
                continue;
            }
            assert!(s.len > 0.0 && s.at >= end - 0.01, "{what}: {:?} lies over the one before it", it.which);
            end = s.at + s.len;
        }
        assert!(end <= p.used + 0.01, "{what}");
        let arrow = p.slots.iter().find(|s| s.which == Which::Arrow).unwrap();
        assert_eq!(arrow.show != Show::Folded, p.folded().count() > 0, "{what}: the arrow is there for what is folded, and only then");
        assert!(arrow.show == Show::Folded || arrow.len >= ARROW, "{what}: the arrow is {} units long", arrow.len);
    }

    #[test]
    fn on_every_screen_nothing_is_lost_and_nothing_is_wider_than_the_room() {
        for (name, items) in [("calm", calm()), ("busy", busy()), ("overfull", overfull())] {
            for zoom in [1.0, 1.1, 1.25, 1.5, 1.75] {
                for w in (800..=3840).step_by(3) {
                    let what = format!("{name}, {w} px, text x{zoom}");
                    let room = half(w, zoom);
                    let p = fresh(&items, room);
                    sound(&what, &items, &p, room);
                    assert_eq!(p, fresh(&items, room), "{what}: the same again");
                    assert_eq!(p, plan(&items, room, room, GAP, &p), "{what}: drawn once more it stays");
                }
            }
        }
    }

    #[test]
    fn with_room_for_everything_everything_is_there_in_full() {
        let p = fresh(&calm(), 2000.0);
        assert!(p.slots.iter().all(|s| s.show == Show::Full || s.which == Which::Arrow));
        assert_eq!(p.folded().count(), 0);
        let sum: f32 = calm().iter().filter(|it| it.which != Which::Arrow).map(|it| it.full).sum();
        assert!((p.used - sum - GAP * 14.0).abs() < 0.01, "each once, the battery too: {}", p.used);
    }

    /// The order, one step after the other as the room gets shorter.
    #[test]
    fn what_gives_way_and_in_which_order() {
        let addon = |id: &str| Which::Addon(id.into());
        let mut items = right(
            2,
            vec![
                Item { sign: true, alert: true, ..self::addon("screen-sharing", 72.8, Some(34.0)) },
                self::addon("weather", 59.0, Some(34.0)),
                Item { alert: true, ..self::addon("health", 64.7, Some(34.0)) },
                self::addon("agents", 56.9, None),
            ],
        );
        items.insert(5, Item { away: true, ..Item::new(Which::Tray("hidden".into()), 26.0) });
        let mut room = 800.0;
        let mut last = fresh(&items, room);
        let mut order = vec![];
        while room > 120.0 {
            room -= 0.5;
            let now = plan(&items, room, room, GAP, &last);
            sound(&format!("{room}"), &items, &now, room);
            for (a, b) in last.slots.iter().zip(&now.slots).filter(|(a, b)| a.show != b.show) {
                assert!(b.show > a.show, "{:?} comes back in a shorter room", a.which);
                order.push((a.which.clone(), b.show));
            }
            last = now;
        }
        use Show::{Folded, Small};
        let want = [
            (Which::Tray("t1".into()), Folded),
            (Which::Tray("t0".into()), Folded),
            (addon("health"), Small),
            (addon("weather"), Small),
            (addon("agents"), Folded),
            (addon("weather"), Folded),
            (addon("health"), Folded),
            (Which::Vpn, Small),
            (Which::Bluetooth, Folded),
            (Which::Vpn, Folded),
            (Which::Network, Folded),
            (Which::Clock, Small),
            (Which::Battery, Small),
            (Which::Battery, Folded),
            (addon("screen-sharing"), Small),
        ];
        assert_eq!(order, want);
    }

    /// The left half: the app's name goes first, then the desktops become the one that is shown. There is no arrow.
    #[test]
    fn on_the_left_the_name_goes_before_the_desktops() {
        let items = [
            Item::new(Which::Start, 30.0),
            Item { small: Some(30.0), ..Item::new(Which::Desktops, 8.0 + 9.0 * 22.0) },
            Item::new(Which::Name, 90.0),
        ];
        let shows = |room: f32| fresh(&items, room).slots.iter().map(|s| s.show).collect::<Vec<_>>();
        use Show::{Folded, Full, Small};
        assert_eq!(shows(400.0), [Full, Full, Full]);
        assert_eq!(shows(300.0), [Full, Full, Folded]);
        assert_eq!(shows(200.0), [Full, Small, Folded]);
        assert_eq!(fresh(&items, half(800, 1.75)).used, 66.0, "the start button and the one desktop");
    }

    /// A tray icon its app keeps hidden, or past the eighth, is behind the arrow on the widest screen.
    #[test]
    fn what_is_kept_away_is_behind_the_arrow_whatever_the_room() {
        let p = fresh(&right(9, vec![]), 3000.0);
        assert_eq!(p.folded().collect::<Vec<_>>(), [&Which::Tray("t8".into())]);
        assert_eq!(show(&p, &Which::Arrow), Show::Full);
        assert_eq!(show(&p, &Which::Tray("t7".into())), Show::Full);
    }

    /// What may never go does not fit beside the notch on an 800 pixel screen with the biggest text: it gets shorter alike.
    #[test]
    fn what_may_never_go_gets_shorter_on_the_narrowest_screen() {
        let room = half(800, 1.75);
        let p = fresh(&busy(), room);
        sound("800 px, 175 %", &busy(), &p, room);
        assert!((p.used - room).abs() < 0.01, "all of the room is used: {} of {room}", p.used);
        let there: Vec<&Which> = p.shown().map(|s| &s.which).collect();
        assert_eq!(there, [&Which::Clock, &Which::Unread, &Which::Arrow, &Which::Addon("screen-sharing".into())]);
        // and no room at all is no reason to fall over
        for room in [30.0, 10.0, 0.0, -50.0] {
            assert!(fresh(&busy(), room).slots.iter().all(|s| s.len >= 0.0 && s.at.is_finite()), "{room}");
        }
    }

    /// The taskbar: what may not go takes the room its apps would like, up to the start button and no further.
    #[test]
    fn what_may_never_go_takes_the_apps_room_but_not_the_start_buttons() {
        let items = [
            Item::new(Which::Clock, 90.0),
            Item::new(Which::Status, 86.0),
            Item::new(Which::Arrow, ARROW),
            Item { sign: true, ..addon("screen-sharing", 73.0, Some(28.0)) },
            addon("weather", 60.0, Some(28.0)),
        ];
        let p = plan(&items, 100.0, 300.0, 4.0, &Plan::default());
        assert_eq!(p.used, 90.0 + 86.0 + ARROW + 28.0 + 3.0 * 4.0);
        let p = plan(&items, 100.0, 200.0, 4.0, &Plan::default());
        assert!((p.used - 200.0).abs() < 0.01, "{}", p.used);
    }

    #[test]
    fn an_item_at_the_limit_comes_back_only_with_room_to_spare() {
        let items = busy();
        let mut room = 1000.0;
        let mut p = fresh(&items, room);
        while p.folded().count() < 9 {
            room -= 0.5;
            p = plan(&items, room, room, GAP, &p);
        }
        let limit = room;
        while plan(&items, room, room, GAP, &p) == p {
            room += 0.5;
        }
        assert!((SPARE - 1.0..=SPARE + 1.0).contains(&(room - limit)), "it came back {} units later", room - limit);
        // back and forth within that nothing moves
        for d in [3.0, 11.0, 0.5, 8.0, 0.0, 10.0] {
            assert_eq!(plan(&items, limit + d, limit + d, GAP, &p), p, "{d} units more");
        }
    }

    /// Whatever the bar went through, what it shows lies between "it just fits" and "it fits with that much to spare".
    #[test]
    fn where_it_came_from_changes_little() {
        let mut seed = 7u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % n
        };
        let mut p = Plan::default();
        for _ in 0..20_000 {
            let items = [calm(), busy(), overfull()][next(3)].clone();
            let room = 120.0 + next(1500) as f32;
            p = plan(&items, room, room, GAP, &p);
            sound(&format!("{room}"), &items, &p, room);
            for (now, (just, spare)) in p.slots.iter().zip(fresh(&items, room).slots.iter().zip(&fresh(&items, room - SPARE).slots)) {
                assert!(just.show <= now.show && now.show <= spare.show || now.which == Which::Arrow, "{:?} at {room}", now.which);
            }
        }
    }

    /// A countdown that got small or is behind the arrow is not to be seen on the bar: the clock need not go by seconds for it.
    #[test]
    fn a_countdown_counts_where_it_is_to_be_seen() {
        let timer = Item { counts: Some(9), ..addon("timer", 96.0, Some(34.0)) };
        let items = [Item::new(Which::Clock, 100.0), Item::new(Which::Arrow, ARROW), timer];
        for (room, shows) in [(210.0, Show::Full), (150.0, Show::Small), (130.0, Show::Folded)] {
            let p = fresh(&items, room);
            assert_eq!(show(&p, &Which::Addon("timer".into())), shows);
            assert_eq!(p.counting(8), shows == Show::Full, "{shows:?}");
            assert!(!p.counting(9), "{shows:?}: it is over");
        }
        assert!(!fresh(&calm(), 2000.0).counting(0), "nothing counts down");
    }

    /// A countdown as the bar measures it: every digit as wide as the widest.
    fn counting(left: i64) -> Item {
        let text = crate::addons::View { text: "Tea {countdown}".into(), until: Some(left), ..Default::default() }.display(0);
        let long = |c: char| if c.is_ascii_digit() { DIGIT } else { COLON };
        Item { counts: Some(9000), ..addon("timer", 60.0 + text[4..].chars().map(long).sum::<f32>(), Some(34.0)) }
    }

    #[test]
    fn a_running_countdown_moves_nothing_beside_it() {
        for w in (1280..=3440).step_by(8) {
            let room = half(w, 1.0);
            let mut items = busy();
            let timer = items.iter().position(|it| it.counts.is_some()).unwrap();
            let mut p = Plan::default();
            let mut first: Option<Vec<(Which, Show, f32)>> = None;
            // where it has a digit less than the second before, and between
            for left in [3601, 3600, 3599, 3000, 601, 600, 599, 60, 59, 10, 9, 1, 0] {
                items[timer] = counting(left);
                p = plan(&items, room, room, GAP, &p);
                let now: Vec<_> = p.slots.iter().map(|s| (s.which.clone(), s.show, s.at)).collect();
                assert_eq!(first.get_or_insert_with(|| now.clone()), &now, "{w} px, {left} s left");
            }
        }
        // the next countdown is measured anew
        let mut items = calm();
        items.insert(5, counting(3601));
        let long = fresh(&items, 2000.0);
        items[5] = Item { counts: Some(9001), ..counting(59) };
        assert!(plan(&items, 2000.0, 2000.0, GAP, &long).used < long.used);
    }
}
