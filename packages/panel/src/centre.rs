//! The Windows-style layout's notification centre (YGG-20): the flyout the taskbar's date and time button opens, beside the
//! taskbar on any edge, in Windows 11's arrangement and Yggdrasil's look (quick settings' colours and cards).
//!
//! On top the notifications card: the title "Notifications" with Do not disturb and Clear all on its right (Clear all only while
//! there is something to clear); while Do not disturb or the quiet hours hold the pop-ups back, a note saying so with a link to
//! Settings' notifications page; then the notifications grouped by app, the group with the newest first, each group showing its
//! newest and "N more notifications" for the rest (a click opens the group out, "Show fewer" folds it again). A caret opens a row out
//! to a text longer than it (YGG-550). A question that waits for an answer shows its buttons, also in a folded group, and always
//! has room: on a small screen the month makes way for it, then the whole calendar card (YGG-516). Under it the calendar
//! card: today's date with a caret that folds the month away, the month with arrows to the one before and after, and at its
//! foot Focus: minus, the minutes, plus and a Focus button. Focus is Do not disturb for that many minutes
//! (`yggdrasil_conf::PanelConf::start_focus`: its end is kept in panel.conf, so a Focus outlasts a restart of the panel); while
//! it runs the foot counts the minutes left and offers End focus instead.
//!
//! It draws notify.rs's store (its groups, what of it is opened out, where the list starts) and answers with notify.rs's actions
//! (`notify::NAct`: open, dismiss, clear a group or all, Do not disturb), so it works on the same notifications as Fylgja's list
//! and the right-hand pane; what only it has is `CAct`. Pure layout and drawing here; main.rs carries the actions out and wakes
//! for Focus (the clock's timer: when the countdown shown changes while it is open, otherwise only at Focus's end).

use resvg::tiny_skia::Pixmap;
use yggdrasil_conf::notifyrules::NotifyRules;

use crate::drawn::{Key, Moment};
use crate::notify::{self, Group, Line, Look, NAct, Notif, On, Scroll, Store};
use crate::paint::{self, Fonts, Icons, Rgba};
use crate::quick::{self, over, Pal};
use crate::shell::Model;
use crate::taskbar::MARGIN;
use crate::tones;

pub type Rect = (f32, f32, f32, f32);

/// The flyout's width (quick settings'), and the room inside its cards' edges.
pub const W: f32 = quick::CARD_W;
const PAD: f32 = 16.0;
/// Between the notifications card and the calendar card.
const GAP: f32 = 12.0;
const HEAD_H: f32 = 52.0;
const NOTE_H: f32 = 82.0;
const GROUP_H: f32 = 34.0;
const ITEM_H: f32 = 66.0;
const MORE_H: f32 = 30.0;
const EMPTY_H: f32 = 72.0;
const LIST_FOOT: f32 = 10.0;
/// The room a critical notification's red dot takes before its text.
const DOT: f32 = 12.0;
const CAL_HEAD: f32 = 50.0;
const MONTH_ROW: f32 = 40.0;
const FOCUS_H: f32 = 58.0;
/// How much lower than it should be the calendar card can be, for the list's sake.
const CAL_GIVES: f32 = 16.0;

/// Focus's lengths in minutes, as minus and plus step through them.
pub const FOCUS_STEPS: [u32; 12] = [5, 10, 15, 20, 25, 30, 45, 60, 90, 120, 180, 240];

#[derive(Clone, Debug, Default)]
pub struct CState {
    /// The month shown, from this one.
    pub offset: i32,
    /// The quiet hours, read when it opened.
    pub rules: NotifyRules,
    /// Which of its own buttons the keyboard is on. None: on none of them (it can be in the list, `Store::focus`).
    pub on: Option<CAct>,
    /// The caret was pressed for the month: it stays, also where that leaves a notification no room.
    pub month: bool,
}

impl CState {
    pub fn new() -> CState {
        CState { rules: NotifyRules::load(), ..CState::default() }
    }
}

/// What a click in the notification centre does.
#[derive(Clone, Debug, PartialEq)]
pub enum CAct {
    /// Something of the notifications (notify.rs's own: open, dismiss, a group opened out or cleared, Clear all, Do not disturb).
    N(NAct),
    /// The note's link: Settings > Appearance > Notifications.
    Settings,
    /// The month shown or folded away (the caret).
    Calendar,
    /// Another month (-1 the one before).
    Month(i32),
    /// Back to this month (the date at the top of the calendar).
    Today,
    /// Focus's minutes, more (true) or fewer.
    Minutes(bool),
    /// Focus for this many minutes.
    Focus(u32),
    EndFocus,
}

#[derive(Clone, Debug)]
pub struct CHit {
    pub rect: Rect,
    pub act: CAct,
}

/// Where one of the centre's own buttons is for the keyboard: its line, and its place there. The list lies between lines 1 and 2.
fn place(a: &CAct) -> Option<(u8, u8)> {
    Some(match a {
        CAct::N(NAct::ClearAll) => (0, 0),
        CAct::N(NAct::ToggleDnd) => (0, 1),
        CAct::Settings => (1, 0),
        CAct::Today => (2, 0),
        CAct::Calendar => (2, 1),
        CAct::Month(by) => (3, u8::from(*by > 0)),
        CAct::Minutes(up) => (4, u8::from(*up)),
        CAct::Focus(_) | CAct::EndFocus => (4, 2),
        CAct::N(_) => return None,
    })
}
const LIST: u8 = 2;

/// The centre's own buttons (what of it is not in the list) in the order the keyboard goes through them.
pub fn own(hits: &[CHit]) -> Vec<CAct> {
    let mut v: Vec<CAct> = hits.iter().filter(|h| place(&h.act).is_some()).map(|h| h.act.clone()).collect();
    v.sort_by_key(place);
    v
}

/// The button the keyboard is on, or what has its place now: End focus where Focus was, or the nearest one on the same side of the list. Never Clear all, which
/// nobody chose.
pub fn still(own: &[CAct], on: &CAct) -> Option<CAct> {
    let at = place(on)?;
    let far = |a: &&CAct| place(a).map(|p| ((p.0 < LIST) != (at.0 < LIST), p.0.abs_diff(at.0), p.1.abs_diff(at.1)));
    let other = || own.iter().filter(|a| **a != CAct::N(NAct::ClearAll)).min_by_key(far);
    own.iter().find(|a| *a == on).or_else(other).cloned()
}

/// Where a key leads from one of the centre's own buttons, or out of the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Go {
    To(CAct),
    /// Into the list, to its first place or its last.
    List {
        last: bool,
    },
    Press,
    Stay,
    /// The key is not for the buttons.
    Not,
}

/// The key (an evdev code) with the keyboard on `on`, one of its `own` buttons: Tab and Shift+Tab go through all of them, the list
/// between them (`list`: it has something to stop at), and round; Up and Down go a line at a time, Left and Right stay in the line;
/// Enter or Space presses.
pub fn step(own: &[CAct], on: &CAct, key: u32, shift: bool, list: bool) -> Go {
    use crate::fylgja::{DOWN, ENTER, KP_ENTER, LEFT, RIGHT, SPACE, TAB, UP};
    let (Some(i), Some((line, along))) = (own.iter().position(|a| a == on), place(on)) else { return Go::Not };
    let line_of = |a: &CAct| place(a).map_or(0, |p| p.0);
    let above = line < LIST;
    let to = |a: Option<&CAct>| a.cloned().map_or(Go::Stay, Go::To);
    // the button in the line of `next` that is as far along as this one
    let there = |next: Option<&CAct>| {
        let of = next.map(line_of);
        to(own.iter().filter(|a| Some(line_of(a)) == of).min_by_key(|a| place(a).map(|p| p.1.abs_diff(along))))
    };
    match key {
        TAB if shift => match i.checked_sub(1).map(|i| &own[i]) {
            before if list && !above && before.is_none_or(|a| line_of(a) < LIST) => Go::List { last: true },
            before => to(before.or(own.last())),
        },
        TAB => match own.get(i + 1) {
            after if list && above && after.is_none_or(|a| line_of(a) >= LIST) => Go::List { last: false },
            after => to(after.or(own.first())),
        },
        UP => match own.iter().rfind(|a| line_of(a) < line) {
            before if list && !above && before.is_none_or(|a| line_of(a) < LIST) => Go::List { last: true },
            before => there(before),
        },
        DOWN => match own.iter().find(|a| line_of(a) > line) {
            after if list && above && after.is_none_or(|a| line_of(a) >= LIST) => Go::List { last: false },
            after => there(after),
        },
        LEFT => to(i.checked_sub(1).map(|i| &own[i]).filter(|a| line_of(a) == line)),
        RIGHT => to(own.get(i + 1).filter(|a| line_of(a) == line)),
        ENTER | KP_ENTER | SPACE => Go::Press,
        _ => Go::Not,
    }
}

/// Out of the list: `back` to the button over it, or on to the first one under it. With none there Tab (`round`) goes round.
pub fn out(own: &[CAct], back: bool, round: bool) -> Go {
    let above = |a: &&CAct| place(a).is_some_and(|p| p.0 < LIST);
    let next = if back { own.iter().rfind(above) } else { own.iter().find(|a| !above(a)).or(own.first().filter(|_| round)) };
    next.cloned().map_or(Go::Stay, Go::To)
}

/// The next of Focus's lengths up or down from `minutes`, staying within `FOCUS_STEPS`.
pub fn focus_step(minutes: u32, up: bool) -> u32 {
    let (first, last) = (FOCUS_STEPS[0], FOCUS_STEPS[FOCUS_STEPS.len() - 1]);
    if up {
        FOCUS_STEPS.iter().copied().find(|m| *m > minutes).unwrap_or(last)
    } else {
        FOCUS_STEPS.iter().rev().copied().find(|m| *m < minutes).unwrap_or(first)
    }
}

/// The minutes a countdown of `left` seconds shows: whole minutes, rounded up (the last seconds still show "1 min").
pub fn minutes_left(left: u64) -> u64 {
    left.div_ceil(60)
}

/// When the countdown shown next changes (seconds since 1970) for a Focus ending at `until`, at `now`: the moment a whole minute
/// more has passed, or the end. The flyout wakes then while it is open; closed, only the end wakes it.
pub fn next_count(until: u64, now: u64) -> Option<u64> {
    let left = until.checked_sub(now).filter(|l| *l > 0)?;
    Some(until - 60 * ((left - 1) / 60))
}

/// Why pop-ups are held back now, for the note under the title.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// Do not disturb, on until turned off.
    Dnd,
    /// A Focus, ending then (seconds since 1970).
    Focus(u64),
    /// The quiet hours (Settings), ending then (minutes into the day).
    Quiet(u32),
}

/// The note at `now` (`minute`: the same moment as minutes into the day), or None while pop-ups show.
pub fn note(m: &Model, rules: &NotifyRules, now: u64, minute: u32) -> Option<Note> {
    if m.conf.notify_dnd {
        return Some(match m.conf.focus_left(now) {
            Some(_) => Note::Focus(m.conf.notify_dnd_until),
            None => Note::Dnd,
        });
    }
    rules.quiet_at(minute).then_some(Note::Quiet(rules.quiet_to))
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// A group's heading (the app): its index among the groups.
    Head(usize),
    /// A notification: its group's index and its own within the group (0 the newest).
    Item(usize, usize),
    /// "N more notifications" under what a folded group shows: the group and how many more it holds.
    More(usize, usize),
    /// "Show fewer" under an opened-out group.
    Fewer(usize),
}

/// The list's rows: each group's heading, its newest notification and the questions in it that wait, then "N more notifications"
/// when it holds more; an opened-out group (`expanded`, notify.rs's) shows them all and "Show fewer".
pub fn rows(groups: &[Group], store: &Store) -> Vec<Row> {
    let mut v = vec![];
    for (g, grp) in groups.iter().enumerate() {
        if grp.items.is_empty() {
            continue;
        }
        v.push(Row::Head(g));
        let open = grp.items.len() > 1 && store.expanded.contains(&grp.key);
        let shown = |i: &usize| open || *i == 0 || grp.items[*i].asks.is_some() || store.opened_out(grp.items[*i].id);
        v.extend((0..grp.items.len()).filter(shown).map(|i| Row::Item(g, i)));
        let more = grp.items.len() - (0..grp.items.len()).filter(shown).count();
        if open {
            v.push(Row::Fewer(g));
        } else if more > 0 {
            v.push(Row::More(g, more));
        }
    }
    v
}

/// How a row writes notification `n`: beside the red dot of a critical one there is less room.
fn look(n: &Notif) -> Look {
    let width = W - 20.0 - 24.0 - if n.urgency == 2 { DOT } else { 0.0 };
    Look { title: 12.5, text: 11.5, width, joined: false }
}

/// The rows as the list lays them out (`notify::Store::place`).
fn lines(rows: &[Row], groups: &[Group], store: &Store) -> Vec<Line> {
    let line = |(i, r): (usize, &Row)| match r {
        Row::Head(_) => Line { height: GROUP_H, ..Line::default() },
        Row::Item(g, n) => {
            let n = &groups[*g].items[*n];
            let headed = i > 0 && matches!(rows[i - 1], Row::Head(_));
            Line { headed, opens: matches!(n.row_act(), NAct::Open(_)), ..store.line(n, ITEM_H) }
        }
        // (known by its oldest notification: a new one that comes does not take the keyboard away)
        Row::More(g, _) | Row::Fewer(g) => Line { height: MORE_H, fold: groups[*g].items.last().map(|n| n.id), ..Line::default() },
    };
    rows.iter().enumerate().map(line).collect()
}

/// The calendar card's height: its date, the month when shown, and Focus at its foot.
pub fn cal_h(month: bool) -> f32 {
    CAL_HEAD + if month { MONTH_ROW + crate::shell::MONTH_H + 6.0 } else { 0.0 } + FOCUS_H
}

/// Where everything goes, in the pop-up surface's units.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Both cards together (what the pointer may click without closing it).
    pub card: Rect,
    /// The notifications card, and the calendar card under it (None: it made way for a notification).
    pub top: Rect,
    pub cal: Option<Rect>,
    /// Whether the calendar card shows the month, and its caret (left out while there is no room to show the month).
    pub month: bool,
    pub caret: bool,
    pub note: Option<Note>,
    pub rows: Vec<Row>,
    /// How high each row is, where the list starts, and how many of its rows show from there. The last is cut off at the list's end
    /// when its whole text shows, or no notification before it does.
    pub heights: Vec<f32>,
    pub start: Scroll,
    pub shown: usize,
    /// Where the list starts, and how tall it is.
    pub list_y: f32,
    pub list_h: f32,
}

/// The flyout on a pop-up surface of `area` size, beside the taskbar (`m.hang`): the calendar card at its full height, the
/// notifications card as tall as its rows need and the room left allows (the rest scroll). The list starts where what it keeps in
/// view is (`Store::place`), and the calendar card leaves one notification room: the month goes first (unless `asked` for, where no
/// question waits), then the whole card.
pub fn layout(m: &mut Model, groups: &[Group], note: Option<Note>, area: (f32, f32), asked: bool) -> Layout {
    // an auto-hidden bottom or top taskbar: the surface reaches under it, and the cards keep clear of it
    let inset = m.hang.map(|h| if h.edge.vertical() { 0.0 } else { h.inset }).unwrap_or(0.0);
    let note_h = if note.is_some() { NOTE_H } else { 0.0 };
    let room = area.1 - 2.0 * MARGIN - inset - HEAD_H - note_h - LIST_FOOT;
    let rows = rows(groups, &m.notifs);
    let lines = lines(&rows, groups, &m.notifs);
    let heights: Vec<f32> = lines.iter().map(|l| l.height).collect();
    let waits = m.notifs.waits();
    let one = match rows.is_empty() {
        true => 0.0,
        false => GROUP_H + ITEM_H + if waits { notify::BUTTONS_H } else { 0.0 },
    };
    // how high the calendar card is, with the month or without, where this much is left for the list; None: it has no room
    let card = |month: bool, list: f32| Some((room - GAP - list).min(cal_h(month))).filter(|h| *h >= cal_h(month) - CAL_GIVES);
    let over = || card(true, 0.0).filter(|_| !waits);
    let with = card(true, one).or_else(|| over().filter(|_| asked)).filter(|_| m.conf.centre_month);
    let cal = with.or_else(|| card(false, one));
    let cal_room = cal.map_or(0.0, |h| GAP + h);
    let list_room = (room - cal_room).max(0.0);
    m.notifs.quiet().place(lines, list_room, true);
    let start = m.notifs.scroll;
    let whole = |r: &Row| matches!(r, Row::Item(g, i) if m.notifs.is_whole(groups[*g].items[*i].id) == Some(true));
    let (mut shown, mut list_h) = (0, -start.into);
    for (row, h) in rows.iter().zip(&heights).skip(start.row) {
        if list_h + h > list_room + 0.5 {
            let before = &rows[start.row..start.row + shown];
            if list_h < list_room && (whole(row) || !before.iter().any(|r| matches!(r, Row::Item(..)))) {
                list_h = list_room;
                shown += 1;
            }
            break;
        }
        list_h += h;
        shown += 1;
    }
    if rows.is_empty() {
        list_h = EMPTY_H.min(list_room);
    }
    let top_h = HEAD_H + note_h + list_h + LIST_FOOT;
    let size = (W, top_h + cal_room);
    let (x, y) = match &m.hang {
        Some(h) => h.place(area, size),
        None => (area.0 - W - 8.0, 8.0),
    };
    Layout {
        card: (x, y, size.0, size.1),
        top: (x, y, W, top_h),
        cal: cal.map(|h| (x, y + top_h + GAP, W, h)),
        month: with.is_some(),
        caret: card(true, one).or_else(over).is_some(),
        note,
        rows,
        heights,
        start,
        shown,
        list_y: y + HEAD_H + note_h,
        list_h,
    }
}

/// What `paint` drew: both cards, the list, the calendar card alone while it shows the month (the wheel turns its months), and what
/// each part does when clicked (the last on top).
pub struct CPaint {
    pub card: Rect,
    pub list: Rect,
    pub month: Option<Rect>,
    pub hits: Vec<CHit>,
}

// ---------------------------------------------------------------- pictures

/// A bell (the taskbar's date and time button; drawn here, as not every icon pack has one), and the crescent moon of Do not
/// disturb. One path each (`Icons::get_svg` colours the first), 24 units square.
const BELL: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' width='24' height='24'><path fill-rule='evenodd' \
d='M12 2.75C8.6 2.75 6.25 5.35 6.25 8.75V12.6L4.3 15.6C4 16.1 4.3 16.75 4.9 16.75H19.1C19.7 16.75 20 16.1 19.7 15.6L17.75 12.6V8.75\
C17.75 5.35 15.4 2.75 12 2.75ZM12 4.35C9.5 4.35 7.85 6.3 7.85 8.75V13.05L6.6 15.15H17.4L16.15 13.05V8.75C16.15 6.3 14.5 4.35 12 4.35Z\
M9.6 18.1H14.4C14.15 19.5 13.2 20.4 12 20.4C10.8 20.4 9.85 19.5 9.6 18.1Z'/></svg>";
const MOON: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' width='24' height='24'><path \
d='M14.5 3.3A9 9 0 1 0 20.7 15.4A7.2 7.2 0 0 1 14.5 3.3Z'/></svg>";

/// The bell, or the moon while Do not disturb is on (`dnd`), `size` units square centred on (cx, cy), in `ink`.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale and icons, then where, how big, which and its colour
pub fn bell(pix: &mut Pixmap, s: f32, icons: &mut Icons, (cx, cy): (f32, f32), size: f32, dnd: bool, ink: Rgba) {
    let (name, svg) = if dnd { ("centre-moon", MOON) } else { ("centre-bell", BELL) };
    if let Some(ic) = icons.get_svg(name, svg, (size * s) as u32, ink) {
        paint::draw_pixmap(pix, ic, ((cx - size / 2.0) * s).round() as i32, ((cy - size / 2.0) * s).round() as i32);
    }
}

/// The unread count on the bell: the bar's badge, small, its middle at (cx, cy); "9+" past nine.
pub fn badge(pix: &mut Pixmap, s: f32, fonts: &Fonts, (cx, cy): (f32, f32), unread: usize) {
    if unread == 0 {
        return;
    }
    let label = if unread > 9 { "9+".to_string() } else { unread.to_string() };
    let tw = paint::text_width(&fonts.bold, 9.0 * s, &label) / s;
    let (bw, bh) = ((tw + 7.0).max(14.0), 14.0);
    paint::fill_rounded(pix, (cx - bw / 2.0) * s, (cy - bh / 2.0) * s, bw * s, bh * s, bh / 2.0 * s, paint::accent(255));
    let ink = paint::on_accent();
    paint::draw_text(pix, &fonts.bold, 9.0 * s, (cx - tw / 2.0) * s, cy * s, ink, &label);
}

/// A caret: an open V pointing up or down.
pub fn caret(pix: &mut Pixmap, s: f32, (cx, cy): (f32, f32), up: bool, c: Rgba) {
    let d = if up { -1.0 } else { 1.0 };
    let pts = [((cx - 5.0) * s, (cy - 2.5 * d) * s), (cx * s, (cy + 2.5 * d) * s), ((cx + 5.0) * s, (cy - 2.5 * d) * s)];
    paint::stroke_lines(pix, &pts, 1.6 * s, c);
}

/// A round button's ground: lit while pointed at.
fn ground(pix: &mut Pixmap, s: f32, r: Rect, hot: bool, p: &Pal) {
    if hot {
        paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 8.0 * s, p.hot);
    }
}

/// A pill-shaped button with its text (and room for a picture before it, `lead` units): in the accent while `on`.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale and fonts, then where, what, its state and the colours
fn pill(pix: &mut Pixmap, s: f32, fonts: &Fonts, r: Rect, label: &str, lead: f32, on: bool, hot: bool, p: &Pal) -> Rgba {
    let (ground, ink) = if on { (paint::chosen(hot), paint::on_accent()) } else { (if hot { p.hot } else { p.tile }, p.text) };
    paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, r.3 / 2.0 * s, ground);
    if paint::high_contrast() && !on {
        paint::stroke_rounded(pix, (r.0 + 0.5) * s, (r.1 + 0.5) * s, (r.2 - 1.0) * s, (r.3 - 1.0) * s, r.3 / 2.0 * s, s, p.border);
    }
    paint::draw_text(pix, &fonts.regular, 12.0 * s, (r.0 + 12.0 + lead) * s, (r.1 + r.3 / 2.0) * s, ink, label);
    ink
}

/// The length of a pill holding `label` and a picture `lead` units wide.
fn pill_w(fonts: &Fonts, label: &str, lead: f32) -> f32 {
    paint::text_width(&fonts.regular, 12.0, label) + 24.0 + lead
}

/// A time of day (seconds since 1970) as the clock shows it: "10:28", or "10:28 AM".
pub fn time_of(t: u64, h24: bool) -> String {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = t as libc::time_t;
    unsafe { libc::localtime_r(&t, &mut tm) };
    clock_of((tm.tm_hour * 60 + tm.tm_min) as u32, h24)
}

/// Minutes into the day as the clock shows them.
fn clock_of(min: u32, h24: bool) -> String {
    let (h, m) = ((min / 60) % 24, min % 60);
    if h24 {
        format!("{h:02}:{m:02}")
    } else {
        format!("{}:{m:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" })
    }
}

/// The note's words: what holds the pop-ups back, and until when.
pub fn note_words(n: &Note, h24: bool) -> (String, String) {
    match n {
        Note::Dnd => ("Do not disturb is on".into(), "Only critical alerts and questions pop up".into()),
        Note::Focus(end) => {
            ("Do not disturb is on".into(), format!("Focus until {}. Only critical alerts and questions pop up.", time_of(*end, h24)))
        }
        Note::Quiet(to) => {
            ("Quiet hours are on".into(), format!("Until {}, only critical alerts and questions pop up", clock_of(*to, h24)))
        }
    }
}

/// "4 more notifications" for the `n` a folded group holds besides its newest.
pub fn more_words(n: usize) -> String {
    format!("{n} more notification{}", if n == 1 { "" } else { "s" })
}

/// What it is drawn from.
pub fn key(k: &mut Key, m: &Model, st: &CState, now: &Moment) {
    k.add((st, &m.hang, m.today, note(m, &st.rules, now.secs, now.minute), m.conf.focus_left(now.secs).map(minutes_left)));
    k.add((m.conf.focus_minutes, m.conf.centre_month));
    notify::list_key(k, &m.notifs, now.secs);
}

/// Draws the notification centre on a pop-up surface of `pix`'s size (`s` pixels to its units) beside the taskbar, at `now`
/// (seconds since 1970).
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale, model, state, pointer, time, fonts and icons
pub fn paint(
    pix: &mut Pixmap,
    s: f32,
    m: &mut Model,
    st: &CState,
    pointer: (f32, f32),
    at: &Moment,
    fonts: &Fonts,
    icons: &mut Icons,
) -> CPaint {
    pix.fill(paint::color((0, 0, 0, 0)));
    let area = (pix.width() as f32 / s, pix.height() as f32 / s);
    let groups = m.notifs.groups();
    for r in rows(&groups, &m.notifs) {
        if let Row::Item(g, i) = r {
            let n = &groups[g].items[i];
            m.notifs.quiet().measure(n, look(n), fonts);
        }
    }
    let now = at.secs;
    let note = note(m, &st.rules, now, at.minute);
    let l = layout(m, &groups, note, area, st.month);
    let p = quick::pal(m.dark);
    let mut hits: Vec<CHit> = vec![];
    for r in [Some(l.top), l.cal].into_iter().flatten() {
        paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 12.0 * s, p.bg);
        paint::stroke_rounded(pix, (r.0 + 0.5) * s, (r.1 + 0.5) * s, (r.2 - 1.0) * s, (r.3 - 1.0) * s, 12.0 * s, s, p.border);
    }
    head(pix, s, m, &groups, &l, pointer, fonts, icons, &p, &mut hits);
    list(pix, s, &groups, &m.notifs, &l, pointer, now, fonts, icons, &p, &mut hits);
    if let Some(cal) = l.cal {
        calendar(pix, s, m, st, cal, (l.month, l.caret), pointer, now, fonts, &p, &mut hits);
    }
    if let Some(on) = st.on.as_ref().and_then(|on| still(&own(&hits), on)) {
        if let Some((x, y, w, h)) = hits.iter().find(|h| h.act == on).map(|h| h.rect) {
            // round the outside of a pill, whose ground can be the accent itself; just inside of the others
            let (by, round) = match on {
                CAct::N(_) | CAct::Focus(_) | CAct::EndFocus => (3.0, h / 2.0 + 3.0),
                CAct::Today => (-6.0, 8.0),
                _ => (0.0, 8.0),
            };
            let r = ((x - by) * s, (y - by) * s, (w + 2.0 * by) * s, (h + 2.0 * by) * s);
            crate::barkeys::ring(pix, s, r, round * s, p.accent);
        }
    }
    CPaint { card: l.card, list: (l.top.0, l.list_y, l.top.2, l.list_h), month: l.cal.filter(|_| l.month), hits }
}

/// The title with Do not disturb and Clear all on its right, and the note under it.
#[allow(clippy::too_many_arguments)]
fn head(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    groups: &[Group],
    l: &Layout,
    pointer: (f32, f32),
    fonts: &Fonts,
    icons: &mut Icons,
    p: &Pal,
    hits: &mut Vec<CHit>,
) {
    let (x, y, w, _) = l.top;
    let cy = y + HEAD_H / 2.0;
    paint::draw_text(pix, &fonts.bold, 14.0 * s, (x + PAD) * s, cy * s, p.text, "Notifications");
    // Do not disturb at the far right (where it stays, whether or not there is anything to clear), Clear all before it
    let mut right = x + w - PAD;
    let dnd = m.conf.notify_dnd;
    let label = "Do not disturb";
    let bw = pill_w(fonts, label, 20.0);
    let r = (right - bw, cy - 14.0, bw, 28.0);
    let ink = pill(pix, s, fonts, r, label, 20.0, dnd, over(pointer, r), p);
    bell(pix, s, icons, (r.0 + 19.0, cy), 15.0, true, ink);
    hits.push(CHit { rect: r, act: CAct::N(NAct::ToggleDnd) });
    right = r.0 - 8.0;
    if !groups.is_empty() {
        let label = "Clear all";
        let bw = pill_w(fonts, label, 0.0);
        let r = (right - bw, cy - 14.0, bw, 28.0);
        pill(pix, s, fonts, r, label, 0.0, false, over(pointer, r), p);
        hits.push(CHit { rect: r, act: CAct::N(NAct::ClearAll) });
    }

    let Some(n) = &l.note else { return };
    let r = (x + 12.0, y + HEAD_H, w - 24.0, NOTE_H - 10.0);
    paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 10.0 * s, p.tile);
    bell(pix, s, icons, (r.0 + 20.0, r.1 + 20.0), 18.0, true, paint::accent(255));
    let (first, second) = note_words(n, m.conf.clock_24h);
    let tx = r.0 + 40.0;
    let room = (r.0 + r.2 - 10.0 - tx) * s;
    paint::draw_text(
        pix,
        &fonts.bold,
        12.5 * s,
        tx * s,
        (r.1 + 20.0) * s,
        p.text,
        &crate::fylgja::fit(&fonts.bold, 12.5 * s, &first, room),
    );
    paint::draw_text(
        pix,
        &fonts.regular,
        11.5 * s,
        tx * s,
        (r.1 + 38.0) * s,
        p.dim,
        &crate::fylgja::fit(&fonts.regular, 11.5 * s, &second, room),
    );
    let link = "Notification settings";
    let lw = paint::text_width(&fonts.regular, 12.0 * s, link) / s;
    let lr = (tx - 4.0, r.1 + 46.0, lw + 8.0, 22.0);
    let hot = over(pointer, lr);
    let ink = paint::accent_words(p.text, &[paint::seen(p.tile, p.bg), paint::seen(p.hot, p.bg)]);
    paint::draw_text(pix, &fonts.regular, 12.0 * s, tx * s, (lr.1 + 11.0) * s, ink, link);
    if hot {
        paint::fill_rounded(pix, tx * s, (lr.1 + 18.0) * s, lw * s, s, 0.0, ink);
    }
    hits.push(CHit { rect: lr, act: CAct::Settings });
}

/// The groups and their notifications, from the first row shown; "No new notifications" when there are none.
#[allow(clippy::too_many_arguments)]
fn list(
    pix: &mut Pixmap,
    s: f32,
    groups: &[Group],
    store: &Store,
    l: &Layout,
    pointer: (f32, f32),
    now: u64,
    fonts: &Fonts,
    icons: &mut Icons,
    p: &Pal,
    hits: &mut Vec<CHit>,
) {
    let (x, _, w, _) = l.top;
    if l.rows.is_empty() {
        let msg = "No new notifications";
        let mw = paint::text_width(&fonts.regular, 12.5 * s, msg);
        paint::draw_text(pix, &fonts.regular, 12.5 * s, (x + w / 2.0) * s - mw / 2.0, (l.list_y + l.list_h / 2.0) * s, p.dim, msg);
        return;
    }
    let sight = (l.list_y, l.list_y + l.list_h);
    let mut y = l.list_y - l.start.into;
    for (row, h) in l.rows.iter().zip(&l.heights).skip(l.start.row).take(l.shown) {
        let r = (x, y, w, *h);
        let draw = |pix: &mut Pixmap, parts: &mut _| paint_row(pix, s, groups, row, store, r, sight, pointer, now, fonts, icons, p, parts);
        hits.extend(notify::in_sight(pix, s, r, sight, draw).into_iter().map(|(rect, act)| CHit { rect, act: CAct::N(act) }));
        y += h;
    }
    // more above or below what is shown: a small arrow at that end says the wheel brings it
    if l.start > Scroll::default() {
        caret(pix, s, (x + w / 2.0, l.list_y - 3.0), true, p.dim);
    }
    if y > sight.1 + 0.5 || l.start.row + l.shown < l.rows.len() {
        caret(pix, s, (x + w / 2.0, l.list_y + l.list_h + 4.0), false, p.dim);
    }
}

/// One row of the list, and its parts that can be clicked.
#[allow(clippy::too_many_arguments)]
fn paint_row(
    pix: &mut Pixmap,
    s: f32,
    groups: &[Group],
    row: &Row,
    store: &Store,
    (x, y, w, h): Rect,
    sight: (f32, f32),
    pointer: (f32, f32),
    now: u64,
    fonts: &Fonts,
    icons: &mut Icons,
    p: &Pal,
    hits: &mut Vec<(Rect, NAct)>,
) {
    let red = tones::status().red;
    match row {
        Row::Head(g) => {
            let grp = &groups[*g];
            let r = (x + 8.0, y + 4.0, w - 16.0, GROUP_H - 4.0);
            let urgent = grp.items.iter().any(|n| n.urgency == 2);
            notify::draw_app_icon(pix, s, icons, fonts, &grp.name, &grp.icon, "", x + PAD, y + 10.0, 18.0, urgent, p.text);
            let tx = x + PAD + 26.0;
            let name = crate::fylgja::fit(&fonts.bold, 12.0 * s, &grp.name, (x + w - PAD - 30.0 - tx) * s);
            paint::draw_text(pix, &fonts.bold, 12.0 * s, tx * s, (y + 19.0) * s, p.text, &name);
            // pointed at: the small x that clears the app's notifications
            if over(pointer, r) {
                let b = (x + w - PAD - 24.0, y + 7.0, 24.0, 24.0);
                ground(pix, s, b, over(pointer, b), p);
                cross(pix, s, (b.0 + 12.0, b.1 + 12.0), p.text);
                hits.push((b, NAct::ClearGroup(grp.key.clone())));
            }
        }
        Row::Item(g, i) => {
            let n = &groups[*g].items[*i];
            let r = (x + 10.0, y, w - 20.0, h - 6.0);
            let hot = over(pointer, r);
            paint::fill_rounded(pix, r.0 * s, r.1 * s, r.2 * s, r.3 * s, 10.0 * s, if hot { p.hot } else { p.tile });
            hits.push((r, n.row_act()));
            let right = r.0 + r.2 - 12.0;
            if hot {
                // pointed at: the x that puts it away, where its time was
                let b = (right - 20.0, r.1 + 8.0, 22.0, 22.0);
                ground(pix, s, b, over(pointer, b), p);
                cross(pix, s, (b.0 + 11.0, b.1 + 11.0), p.text);
                hits.push((b, NAct::Dismiss(n.id)));
            } else {
                let t = notify::ago(n.time, now);
                let tw = paint::text_width(&fonts.regular, 10.5 * s, &t) / s;
                paint::draw_text(pix, &fonts.regular, 10.5 * s, (right - tw) * s, (r.1 + 19.0) * s, p.dim, &t);
            }
            let mut tx = r.0 + 12.0;
            if n.urgency == 2 {
                paint::fill_circle(pix, (tx + 3.0) * s, (r.1 + 19.0) * s, 3.0 * s, red);
                tx += DOT;
            }
            let text = store.text(n, look(n), fonts);
            let under = r.1 + 40.0 + text.title.len().saturating_sub(1) as f32 * notify::LINE_H;
            notify::paint_lines(pix, s, (&fonts.bold, 12.5), (tx, r.1 + 19.0), &text.title, p.text, sight);
            notify::paint_lines(pix, s, (&fonts.regular, 11.5), (tx, under), &text.text, p.dim, sight);
            let focus = store.focus.filter(|f| f.0 == n.id).map(|f| f.1);
            if focus == Some(On::Row) {
                crate::barkeys::ring(pix, s, (r.0 * s, r.1 * s, r.2 * s, r.3 * s), 10.0 * s, p.accent);
            }
            if text.long {
                let (at, whole) = ((right - 5.0, r.1 + 42.0), store.is_whole(n.id) == Some(true));
                hits.push((notify::paint_caret(pix, s, at, whole, p, pointer, focus == Some(On::Caret)), NAct::Whole(n.id)));
            }
            let at = (tx, r.1 + ITEM_H - 11.0 + text.more());
            notify::paint_answers(pix, s, fonts, store, n, at, right, p, pointer, hits);
        }
        Row::More(g, _) | Row::Fewer(g) => {
            let label = match row {
                Row::More(_, k) => more_words(*k),
                _ => "Show fewer".to_string(),
            };
            let lw = paint::text_width(&fonts.regular, 12.0 * s, &label) / s;
            let r = (x + 14.0, y + 2.0, lw + 16.0, MORE_H - 6.0);
            ground(pix, s, r, over(pointer, r), p);
            if groups[*g].items.last().is_some_and(|n| store.focus == Some((n.id, On::Fold))) {
                crate::barkeys::ring(pix, s, (r.0 * s, r.1 * s, r.2 * s, r.3 * s), 8.0 * s, p.accent);
            }
            let ink = paint::accent_words(p.text, &[paint::seen(p.tile, p.bg), paint::seen(p.hot, p.bg)]);
            paint::draw_text(pix, &fonts.regular, 12.0 * s, (r.0 + 8.0) * s, (r.1 + r.3 / 2.0) * s, ink, &label);
            hits.push((r, NAct::Toggle(groups[*g].key.clone())));
        }
    }
}

/// A small x.
fn cross(pix: &mut Pixmap, s: f32, (cx, cy): (f32, f32), c: Rgba) {
    let d = 4.0;
    paint::stroke_lines(pix, &[((cx - d) * s, (cy - d) * s), ((cx + d) * s, (cy + d) * s)], 1.5 * s, c);
    paint::stroke_lines(pix, &[((cx - d) * s, (cy + d) * s), ((cx + d) * s, (cy - d) * s)], 1.5 * s, c);
}

/// The calendar card: today's date and the caret, the month when shown, and Focus at its foot.
#[allow(clippy::too_many_arguments)]
fn calendar(
    pix: &mut Pixmap,
    s: f32,
    m: &Model,
    st: &CState,
    (x, y, w, h): Rect,
    (month, has_caret): (bool, bool),
    pointer: (f32, f32),
    now: u64,
    fonts: &Fonts,
    p: &Pal,
    hits: &mut Vec<CHit>,
) {
    use crate::calendar as cal;
    let (ty, tm, td) = m.today;
    // (on a small screen both ends of the card are a little lower)
    let less = (cal_h(month) - h) / 2.0;
    let head = CAL_HEAD - less;
    paint::draw_text(pix, &fonts.bold, 13.5 * s, (x + PAD) * s, (y + head / 2.0) * s, p.text, &cal::day_title(ty, tm, td));
    hits.push(CHit { rect: (x, y, w - 52.0, head), act: CAct::Today });
    if has_caret {
        let b = (x + w - PAD - 30.0, y + head / 2.0 - 15.0, 30.0, 30.0);
        ground(pix, s, b, over(pointer, b), p);
        // shown: the caret points down (it folds the month away); folded, up
        caret(pix, s, (b.0 + 15.0, b.1 + 15.0), !month, p.text);
        hits.push(CHit { rect: b, act: CAct::Calendar });
    }
    if month {
        paint::fill_rounded(pix, (x + 1.0) * s, (y + head - 1.0) * s, (w - 2.0) * s, s, 0.0, p.border);
        let (yy, mo) = cal::shift_month(ty, tm, st.offset);
        let my = y + head + MONTH_ROW / 2.0;
        let label = format!("{} {}", cal::MONTHS[(mo - 1) as usize], yy);
        paint::draw_text(pix, &fonts.bold, 12.5 * s, (x + PAD) * s, my * s, p.text, &label);
        for (i, by) in [(0.0, -1), (1.0, 1)] {
            let b = (x + w - PAD - 60.0 + i * 30.0, my - 15.0, 30.0, 30.0);
            ground(pix, s, b, over(pointer, b), p);
            caret(pix, s, (b.0 + 15.0, b.1 + 15.0), by < 0, p.text);
            hits.push(CHit { rect: b, act: CAct::Month(by) });
        }
        let faint = if paint::high_contrast() { paint::HC_DIM } else { tones::of(m.dark).faint };
        let grid = (x + PAD, y + head + MONTH_ROW + 8.0, w - 2.0 * PAD);
        crate::shell::paint_month(pix, s, fonts, grid, (yy, mo), m.today, (p.text, faint), m.dark);
    }
    let foot = FOCUS_H - less;
    focus(pix, s, m, (x, y + h - foot, w, foot), pointer, now, fonts, p, hits);
}

/// Focus, at the calendar card's foot: minus, the minutes, plus and the Focus button; while one runs, the minutes left and End
/// focus. A step past the shortest or the longest is not offered (its button is left out).
#[allow(clippy::too_many_arguments)]
fn focus(pix: &mut Pixmap, s: f32, m: &Model, r: Rect, pointer: (f32, f32), now: u64, fonts: &Fonts, p: &Pal, hits: &mut Vec<CHit>) {
    quick::foot(pix, s, p, r);
    let (x, _, w, _) = r;
    let cy = r.1 + r.3 / 2.0;
    match m.conf.focus_left(now) {
        None => {
            let minutes = m.conf.focus_minutes;
            let minus = (x + PAD - 6.0, cy - 15.0, 30.0, 30.0);
            if minutes > FOCUS_STEPS[0] {
                ground(pix, s, minus, over(pointer, minus), p);
                paint::stroke_lines(pix, &[((minus.0 + 9.0) * s, cy * s), ((minus.0 + 21.0) * s, cy * s)], 1.6 * s, p.text);
                hits.push(CHit { rect: minus, act: CAct::Minutes(false) });
            }
            let label = format!("{minutes} min");
            let lw = paint::text_width(&fonts.bold, 13.0 * s, &label) / s;
            let mid = minus.0 + 30.0 + 34.0;
            paint::draw_text(pix, &fonts.bold, 13.0 * s, (mid - lw / 2.0) * s, cy * s, p.text, &label);
            let plus = (mid + 34.0, cy - 15.0, 30.0, 30.0);
            if minutes < FOCUS_STEPS[FOCUS_STEPS.len() - 1] {
                ground(pix, s, plus, over(pointer, plus), p);
                let pc = plus.0 + 15.0;
                paint::stroke_lines(pix, &[((pc - 6.0) * s, cy * s), ((pc + 6.0) * s, cy * s)], 1.6 * s, p.text);
                paint::stroke_lines(pix, &[(pc * s, (cy - 6.0) * s), (pc * s, (cy + 6.0) * s)], 1.6 * s, p.text);
                hits.push(CHit { rect: plus, act: CAct::Minutes(true) });
            }
            let label = "Focus";
            let bw = pill_w(fonts, label, 14.0);
            let b = (x + w - PAD - bw, cy - 15.0, bw, 30.0);
            let ink = pill(pix, s, fonts, b, label, 14.0, true, over(pointer, b), p);
            // a play triangle
            let (tx, ty) = (b.0 + 13.0, cy);
            paint::fill_polygon(pix, &[(tx * s, (ty - 5.0) * s), ((tx + 8.0) * s, ty * s), (tx * s, (ty + 5.0) * s)], ink);
            hits.push(CHit { rect: b, act: CAct::Focus(minutes) });
        }
        Some(left) => {
            let n = minutes_left(left);
            let label = format!("Focus: {n} min left");
            paint::fill_circle(pix, (x + PAD + 5.0) * s, cy * s, 5.0 * s, paint::accent(255));
            paint::draw_text(pix, &fonts.bold, 13.0 * s, (x + PAD + 18.0) * s, cy * s, p.text, &label);
            let label = "End focus";
            let bw = pill_w(fonts, label, 14.0);
            let b = (x + w - PAD - bw, cy - 15.0, bw, 30.0);
            let ink = pill(pix, s, fonts, b, label, 14.0, false, over(pointer, b), p);
            // a stop square
            paint::fill_rounded(pix, (b.0 + 13.0) * s, (cy - 4.5) * s, 9.0 * s, 9.0 * s, 1.5 * s, ink);
            hits.push(CHit { rect: b, act: CAct::EndFocus });
        }
    }
}

fn focus_words(minutes: u32) -> (String, String) {
    (format!("Focus for {minutes} minutes"), "Do not disturb until the time is up".into())
}

/// What a screen reader says for a part of the notification centre at `now`: (a button's name, its description).
pub fn reader_words(a: &CAct, m: &Model, now: u64) -> Option<(String, String)> {
    let groups = || m.notifs.groups();
    let app = |key: &str| groups().into_iter().find(|g| g.key == key).map(|g| g.name);
    Some(match a {
        CAct::N(NAct::Open(id) | NAct::Row(id)) => {
            let n = m.notifs.get(*id)?;
            (format!("{}: {}", n.app, if n.summary.is_empty() { &n.body } else { &n.summary }), n.body.clone())
        }
        CAct::N(NAct::Dismiss(_)) => ("Dismiss notification".into(), String::new()),
        CAct::N(NAct::Whole(id)) => notify::caret_words(m.notifs.get(*id)?, m.notifs.is_whole(*id)?),
        CAct::N(NAct::Toggle(key)) => {
            let groups = groups();
            let at = groups.iter().position(|g| &g.key == key)?;
            let more = rows(&groups, &m.notifs).into_iter().find_map(|r| match r {
                Row::More(g, n) if g == at => Some(n),
                _ => None,
            });
            match more {
                Some(n) => (format!("{}, {}", groups[at].name, more_words(n)), "Shows them all".into()),
                None => (format!("{}, show fewer", groups[at].name), String::new()),
            }
        }
        CAct::N(NAct::ClearGroup(key)) => (format!("Clear {}'s notifications", app(key)?), String::new()),
        CAct::N(NAct::ClearAll) => ("Clear all notifications".into(), String::new()),
        CAct::N(NAct::ToggleDnd) => (
            format!("Do not disturb, {}", if m.conf.notify_dnd { "on" } else { "off" }),
            "Only critical alerts and questions pop up while it's on".into(),
        ),
        CAct::N(NAct::Focus) => focus_words(m.conf.focus_minutes),
        CAct::N(NAct::MoveFocus(later)) => (if *later { "Focus longer" } else { "Focus shorter" }.into(), "By 15 minutes".into()),
        CAct::N(NAct::Button(id, i)) => notify::button_words(m.notifs.get(*id)?, *i)?,
        CAct::N(NAct::Reply(id)) => {
            let n = m.notifs.get(*id)?;
            (format!("Reply to {}", n.app), n.reply_hint().to_string())
        }
        CAct::N(NAct::Send(_)) => ("Send reply".into(), String::new()),
        CAct::Settings => ("Notification settings".into(), "Opens Settings".into()),
        CAct::Calendar => ("Calendar".into(), "Shows or hides the month".into()),
        CAct::Month(by) => (if *by < 0 { "Previous month" } else { "Next month" }.into(), String::new()),
        CAct::Today => {
            let (y, mo, d) = m.today;
            (crate::calendar::day_title(y, mo, d), "Back to this month".into())
        }
        CAct::Minutes(up) => (if *up { "More minutes" } else { "Fewer minutes" }.into(), String::new()),
        CAct::Focus(minutes) => focus_words(*minutes),
        CAct::EndFocus => {
            let left = m.conf.focus_left(now).map(minutes_left).unwrap_or(0);
            (format!("End focus, {left} min left"), String::new())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use yggdrasil_conf::TaskbarEdge;

    fn n(id: u32, app: &str, time: u64) -> Notif {
        Notif {
            id,
            app: app.into(),
            entry: String::new(),
            icon: String::new(),
            summary: format!("Note {id}"),
            body: "Body".into(),
            urgency: 1,
            time,
            actions: vec![],
            link: String::new(),
            image: String::new(),
            sound: String::new(),
            asks: None,
            from: None,
            reply: String::new(),
        }
    }

    fn model_with(list: &[(u32, &str, u64)]) -> Model {
        let mut m = quick::tests_model();
        for (id, app, t) in list {
            m.notifs.add(n(*id, app, *t));
        }
        m
    }

    /// Five from one app and one from another: the newest group first, each showing its newest and "N more notifications"; opened
    /// out, all of them and "Show fewer"; the store's own grouping (notify.rs) decides the groups.
    #[test]
    fn groups_show_their_newest_and_open_out() {
        let mut m = model_with(&[(1, "Mail", 10), (2, "Mail", 20), (3, "Chat", 25), (4, "Mail", 30), (5, "Mail", 40), (6, "Mail", 50)]);
        let groups = m.notifs.groups();
        assert_eq!(
            rows(&groups, &m.notifs),
            vec![Row::Head(0), Row::Item(0, 0), Row::More(0, 4), Row::Head(1), Row::Item(1, 0)],
            "Mail (newest 50) first, folded; Chat with one has nothing more"
        );
        assert_eq!(groups[0].items[0].id, 6, "the newest on top");
        assert_eq!(more_words(4), "4 more notifications");
        assert_eq!(more_words(1), "1 more notification");
        m.notifs.toggle_group("mail");
        let open = rows(&groups, &m.notifs);
        assert_eq!(
            open[..7],
            [Row::Head(0), Row::Item(0, 0), Row::Item(0, 1), Row::Item(0, 2), Row::Item(0, 3), Row::Item(0, 4), Row::Fewer(0)]
        );
        m.notifs.toggle_group("mail");
        assert_eq!(rows(&groups, &m.notifs).len(), 5, "folded again");
        assert!(rows(&[], &Store::default()).is_empty());
    }

    /// YGG-516: a question that waits shows in a folded group too, with room for its buttons, and "N more" counts what is left; once
    /// nobody waits it is folded away like the rest. Drawn, its buttons are in its card, and a reader hears what they answer.
    #[test]
    fn a_waiting_question_shows_its_buttons_in_a_folded_group() {
        let mut m = model_with(&[(2, "Mail", 20), (3, "Mail", 30), (4, "Mail", 40)]);
        let actions = ["Allow", "Deny"].map(|l| (l.to_lowercase(), l.to_string())).to_vec();
        m.notifs.add(Notif { actions, asks: Some(":1.5".into()), ..n(1, "Mail", 10) });
        let list = |m: &Model| rows(&m.notifs.groups(), &m.notifs);
        assert_eq!(list(&m), [Row::Head(0), Row::Item(0, 0), Row::Item(0, 3), Row::More(0, 2)]);
        let heights: Vec<f32> = lines(&list(&m), &m.notifs.groups(), &m.notifs).iter().map(|l| l.height).collect();
        assert_eq!(heights, [GROUP_H, ITEM_H, ITEM_H + notify::BUTTONS_H, MORE_H]);
        let mail = CAct::N(NAct::Toggle("mail".into()));
        assert_eq!(reader_words(&mail, &m, 0).unwrap().0, "Mail, 2 more notifications");
        let words = |i: usize| reader_words(&CAct::N(NAct::Button(1, i)), &m, 0);
        assert_eq!(words(1), Some(("Deny".into(), "Mail: Note 1".into())));
        assert_eq!(words(2), None);
        if let Some(fonts) = Fonts::load() {
            let mut icons = Icons::new();
            m.hang = Some(crate::taskbar::Hang { edge: TaskbarEdge::Bottom, along: 1500.0, inset: 0.0 });
            m.notifs.focus = Some((1, On::Button(0)));
            let mut pix = Pixmap::new(1600, 852).unwrap();
            let hits =
                paint(&mut pix, 1.0, &mut m, &CState::default(), (0.0, 0.0), &Moment { secs: 100, ..Moment::now() }, &fonts, &mut icons)
                    .hits;
            if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
                pix.save_png(std::path::Path::new(&dir).join("centre-question.png")).unwrap();
            }
            let at = |a: NAct| hits.iter().find(|h| h.act == CAct::N(a.clone())).map(|h| h.rect).unwrap_or_else(|| panic!("{a:?}"));
            let (card, allow, deny) = (at(NAct::Row(1)), at(NAct::Button(1, 0)), at(NAct::Button(1, 1)));
            assert!(allow.1 > card.1 + 45.0 && allow.1 + allow.3 < card.1 + card.3, "under its text, in its card: {allow:?} {card:?}");
            assert!(allow.0 + allow.2 < deny.0 && deny.0 + deny.2 < card.0 + card.2);
        }
        m.notifs.sender_gone(":1.5");
        assert_eq!(list(&m), [Row::Head(0), Row::Item(0, 0), Row::More(0, 3)]);
    }

    /// YGG-247: Tab goes through all of the centre's buttons with the list between them, and round; Up and Down go by lines, Left and
    /// Right stay in one; a button that is gone leaves the keyboard on what has its place.
    #[test]
    fn keys_go_through_the_buttons_and_the_list() {
        use crate::fylgja::{DOWN, ENTER, LEFT, RIGHT, SPACE, TAB, UP};
        let hit = |act: CAct| CHit { rect: (0.0, 0.0, 1.0, 1.0), act };
        let (clear, dnd) = (CAct::N(NAct::ClearAll), CAct::N(NAct::ToggleDnd));
        let all = [
            clear.clone(),
            dnd.clone(),
            CAct::Settings,
            CAct::Today,
            CAct::Calendar,
            CAct::Month(-1),
            CAct::Month(1),
            CAct::Minutes(false),
            CAct::Minutes(true),
            CAct::Focus(30),
        ];
        // as they are drawn: in another order, and with the list's own
        let mut hits: Vec<CHit> = all.iter().rev().cloned().map(hit).collect();
        hits.push(hit(CAct::N(NAct::Open(1))));
        let own = own(&hits);
        assert_eq!(own, all);
        let to = |a: &CAct| Go::To(a.clone());
        for (i, a) in all.iter().enumerate() {
            let next = if i == 2 { Go::List { last: false } } else { to(&all[(i + 1) % all.len()]) };
            let before = if i == 3 { Go::List { last: true } } else { to(&all[(i + all.len() - 1) % all.len()]) };
            assert_eq!((step(&own, a, TAB, false, true), step(&own, a, TAB, true, true)), (next, before), "{a:?}");
            assert_eq!(step(&own, a, TAB, false, false), to(&all[(i + 1) % all.len()]), "{a:?} with an empty list");
            assert_eq!((step(&own, a, ENTER, false, true), step(&own, a, SPACE, false, true)), (Go::Press, Go::Press));
            assert_eq!(step(&own, a, 30, false, true), Go::Not);
        }
        let go = |a: &CAct, key| step(&own, a, key, false, true);
        assert_eq!((go(&clear, RIGHT), go(&dnd, RIGHT), go(&dnd, LEFT)), (to(&dnd), Go::Stay, to(&clear)));
        assert_eq!((go(&dnd, DOWN), go(&CAct::Settings, DOWN)), (to(&CAct::Settings), Go::List { last: false }));
        assert_eq!((go(&CAct::Today, UP), go(&clear, UP)), (Go::List { last: true }, Go::Stay));
        assert_eq!((go(&CAct::Month(1), DOWN), go(&CAct::Focus(30), UP)), (to(&CAct::Minutes(true)), to(&CAct::Month(1))));
        assert_eq!((go(&CAct::Focus(30), DOWN), go(&CAct::Focus(30), RIGHT)), (Go::Stay, Go::Stay));
        // out of the list: over it, under it, and where nothing is under it only Tab goes round
        assert_eq!((out(&own, true, true), out(&own, false, false)), (to(&CAct::Settings), to(&CAct::Today)));
        assert_eq!((out(&own[..2], false, true), out(&own[..2], false, false)), (to(&clear), Go::Stay));

        let now = [dnd.clone(), CAct::Today, CAct::Calendar, CAct::Minutes(false), CAct::EndFocus];
        for (on, is) in [
            (CAct::Focus(30), CAct::EndFocus),
            (clear.clone(), dnd.clone()),
            (CAct::Minutes(true), CAct::Minutes(false)),
            (CAct::Settings, dnd.clone()),
            (CAct::Today, CAct::Today),
        ] {
            assert_eq!(still(&now, &on), Some(is), "{on:?}");
        }
        assert_eq!(still(&[clear, dnd.clone()], &CAct::Settings), Some(dnd), "never on Clear all by itself");
    }

    /// YGG-247: in the list the keyboard stops on each notification and on what opens a group out or folds it, and what it is on is
    /// ringed and in view.
    #[test]
    fn the_list_has_a_place_for_every_notification_and_group() {
        use crate::fylgja::{DOWN, ENTER, LEFT, RIGHT, UP};
        use crate::notify::ListKey;
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = model_with(&[(1, "Mail", 10), (2, "Mail", 20), (3, "Chat", 5)]);
        m.hang = Some(crate::taskbar::Hang { edge: TaskbarEdge::Bottom, along: 1500.0, inset: 0.0 });
        let mut draw = |m: &mut Model, st: &CState, name: &str| {
            let mut pix = Pixmap::new(1600, 852).unwrap();
            let out = paint(&mut pix, 1.0, m, st, (0.0, 0.0), &Moment { secs: 100, ..Moment::now() }, &fonts, &mut icons);
            if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
                pix.save_png(std::path::Path::new(&dir).join(format!("centre-keys-{name}.png"))).unwrap();
            }
            (out, pix)
        };
        let (_, plain) = draw(&mut m, &CState::default(), "none");
        let (row, fold) = ((2, On::Row), (1, On::Fold));
        assert_eq!((m.notifs.end(false), m.notifs.end(true)), (Some(row), Some((3, On::Row))));
        m.notifs.go(2, On::Row);
        let (_, ringed) = draw(&mut m, &CState::default(), "row");
        assert!(ringed.data() != plain.data(), "a ring round the notification");
        assert_eq!(m.notifs.key(ENTER, false), ListKey::Press(2, On::Row));
        assert_eq!(m.notifs.key(DOWN, false), ListKey::Focus(fold.0, fold.1));
        m.notifs.go(fold.0, fold.1);
        let (_, folded) = draw(&mut m, &CState::default(), "fold");
        assert!(folded.data() != ringed.data() && folded.data() != plain.data(), "and round 1 more notification");
        assert_eq!(m.notifs.key(ENTER, false), ListKey::Press(1, On::Fold));
        // opened out, "Show fewer" is where the keyboard is, and the oldest notification over it another place
        m.notifs.toggle_group("mail");
        m.notifs.go(1, On::Fold);
        draw(&mut m, &CState::default(), "fewer");
        assert_eq!((m.notifs.focus, m.notifs.key(UP, false)), (Some(fold), ListKey::Focus(1, On::Row)));
        assert_eq!((m.notifs.key(LEFT, false), m.notifs.key(DOWN, false)), (ListKey::Focus(1, On::Fold), ListKey::Focus(3, On::Row)));
        m.notifs.go(1, On::Row);
        assert_eq!(m.notifs.key(RIGHT, false), ListKey::Focus(1, On::Row));
        // a new one in the group leaves the keyboard on what folds it
        m.notifs.go(1, On::Fold);
        m.notifs.add(n(4, "Mail", 60));
        draw(&mut m, &CState::default(), "new");
        assert_eq!(m.notifs.focus, Some(fold));
        // put away: the keyboard goes to what is in its place, at once and once the list is laid out without it
        m.notifs.toggle_group("mail");
        draw(&mut m, &CState::default(), "folded");
        m.notifs.go(4, On::Row);
        let row = m.notifs.row().unwrap();
        m.notifs.remove(4);
        assert!(m.notifs.fall(row));
        assert_eq!(m.notifs.focus, Some(fold), "the first of what was in the list");
        draw(&mut m, &CState::default(), "gone");
        assert_eq!(m.notifs.focus, Some((2, On::Row)), "and the next one, which was folded away");
        let row = m.notifs.row().unwrap();
        [1, 2, 3].iter().for_each(|id| _ = m.notifs.remove(*id));
        assert!(!m.notifs.fall(row) && m.notifs.focus.is_none(), "nothing left");
        [n(1, "Mail", 10), n(2, "Mail", 20), n(3, "Chat", 5)].into_iter().for_each(|n| m.notifs.add(n));
        // the centre's own buttons, each with a ring of its own
        m.notifs.leave();
        let (out, plain) = draw(&mut m, &CState::default(), "again");
        for (i, act) in own(&out.hits).into_iter().enumerate() {
            let (_, pix) = draw(&mut m, &CState { on: Some(act.clone()), ..CState::default() }, &format!("own-{i}"));
            assert!(pix.data() != plain.data(), "no ring round {act:?}");
        }
    }

    /// On a small screen with large text a question that waits still has room, with its buttons, wherever it is in the list: the
    /// month makes way for it, then the calendar card. They are back once nobody waits.
    #[test]
    fn a_waiting_question_has_room_on_every_screen() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        // a screen, the text's size, whether Do not disturb is on (its note takes room too), and what of the calendar card is left:
        // with its month, without, or none; and once nobody waits for the question, when an ordinary notification needs less room
        let on = [
            ((1920.0, 1080.0), 1.0, false, Some(true), true),
            ((1366.0, 768.0), 1.0, false, Some(true), true),
            ((1366.0, 768.0), 1.25, false, Some(false), true),
            ((1366.0, 768.0), 1.5, false, Some(false), false),
            ((1600.0, 900.0), 1.25, false, Some(true), true),
            ((1920.0, 1080.0), 1.75, true, Some(false), false),
            ((1366.0, 768.0), 1.75, true, None, false),
            ((1024.0, 600.0), 1.75, false, None, false),
        ];
        for ((w, h), zoom, dnd, left, month) in on {
            let thick = crate::taskbar::thick_of(TaskbarEdge::Bottom);
            let (w, h): (f32, f32) = (w / zoom, h / zoom - thick);
            let mut m = model_with(&[]);
            m.conf.set_dnd(dnd);
            m.hang = Some(crate::taskbar::Hang { edge: TaskbarEdge::Bottom, along: w - 40.0, inset: 0.0 });
            let actions = ["Allow", "Deny"].map(|l| (l.to_lowercase(), l.to_string())).to_vec();
            m.notifs.add(Notif { actions, asks: Some(":1.5".into()), ..n(1, "Firewall", 1) });
            for id in 2..=20 {
                m.notifs.add(n(id, &format!("App {id}"), id as u64));
            }
            m.notifs.opened();
            let mut draw = |m: &mut Model| {
                let mut pix = Pixmap::new(w as u32, h as u32).unwrap();
                paint(&mut pix, 1.0, m, &CState::default(), (0.0, 0.0), &Moment { secs: 100, ..Moment::now() }, &fonts, &mut icons)
            };
            let out = draw(&mut m);
            let place = |a: NAct| out.hits.iter().find(|h| h.act == CAct::N(a.clone())).map(|h| h.rect);
            let (row, deny) = (place(NAct::Row(1)), place(NAct::Button(1, 1)));
            let (Some(row), Some(deny)) = (row, deny) else { panic!("{w}x{h}: {row:?} {deny:?}") };
            assert!(row.3 == ITEM_H + notify::BUTTONS_H - 6.0 && deny.1 + deny.3 < row.1 + row.3, "{w}x{h}: all of it");
            assert!(out.card.1 >= 0.0 && out.card.1 + out.card.3 <= h, "{w}x{h}: {:?} on the screen", out.card);
            let calendar = |out: &CPaint| out.hits.iter().any(|h| h.act == CAct::Today).then_some(out.month.is_some());
            assert_eq!(calendar(&out), left, "{w}x{h}");
            assert_eq!(out.hits.iter().any(|h| h.act == CAct::Calendar), left == Some(true), "{w}x{h}: its caret only where there is room");
            m.notifs.sender_gone(":1.5");
            assert_eq!(calendar(&draw(&mut m)), Some(month), "{w}x{h}");
        }
    }

    /// On the smallest screen with the largest text the list shows an ordinary notification whole, and the calendar card keeps its date
    /// and Focus; with a little more room the caret brings the month all the same.
    #[test]
    fn an_ordinary_notification_has_room_on_every_screen() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        for ((w, h), zoom, caret) in [((1024.0, 600.0), 1.75, false), ((1366.0, 768.0), 1.3, true)] {
            let (w, h): (f32, f32) = (w / zoom, h / zoom - crate::taskbar::thick_of(TaskbarEdge::Bottom));
            let mut m = model_with(&[(1, "Mail", 1), (2, "Chat", 2), (3, "Files", 3)]);
            m.hang = Some(crate::taskbar::Hang { edge: TaskbarEdge::Bottom, along: w - 40.0, inset: 0.0 });
            let mut draw = |st: &CState| {
                let mut pix = Pixmap::new((w * 2.0) as u32, (h * 2.0) as u32).unwrap();
                let out = paint(&mut pix, 2.0, &mut m, st, (0.0, 0.0), &Moment { secs: 100, ..Moment::now() }, &fonts, &mut icons);
                if let Some(dir) = std::env::var_os("NOTIFY_PNG_DIR") {
                    pix.save_png(std::path::Path::new(&dir).join(format!("centre-small-{zoom}-{}.png", st.month))).unwrap();
                }
                out
            };
            let out = draw(&CState::default());
            let of = |a: CAct| out.hits.iter().find(|h| h.act == a).map(|h| h.rect);
            let row = of(CAct::N(NAct::Open(3))).expect("the newest");
            assert!(row.3 == ITEM_H - 6.0 && row.1 + row.3 <= out.list.1 + out.list.3 + 0.5, "{w}x{h}: {row:?} in {:?}", out.list);
            assert!(out.card.1 >= 0.0 && out.card.1 + out.card.3 <= h, "{w}x{h}: {:?} on the screen", out.card);
            assert!(out.month.is_none() && of(CAct::Today).is_some() && of(CAct::Focus(30)).is_some(), "{w}x{h}: {:?}", out.hits);
            assert_eq!(of(CAct::Calendar).is_some(), caret, "{w}x{h}");
            let asked = draw(&CState { month: true, ..CState::default() });
            assert_eq!(asked.month.is_some(), caret, "{w}x{h}: asked for");
            assert!(asked.card.1 >= 0.0 && asked.card.1 + asked.card.3 <= h, "{w}x{h}: {:?} on the screen", asked.card);
        }
    }

    /// On a screen too low for it: its app's heading goes, then what does not fit of itself, with no press on a button cut off.
    #[test]
    fn a_question_on_a_screen_too_low_for_it_is_cut_off() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = model_with(&[(2, "Mail", 2)]);
        let actions = ["Allow", "Deny"].map(|l| (l.to_lowercase(), l.to_string())).to_vec();
        m.notifs.add(Notif { actions, asks: Some(":1.5".into()), ..n(1, "Firewall", 1) });
        m.notifs.opened();
        let whole = 2.0 * MARGIN + HEAD_H + GROUP_H + ITEM_H + notify::BUTTONS_H + LIST_FOOT;
        for (h, buttons) in [(whole, 2), (whole - GROUP_H, 2), (whole - GROUP_H - 25.0, 0), (whole - GROUP_H - 60.0, 0)] {
            let mut pix = Pixmap::new(500, h.ceil() as u32).unwrap();
            let out =
                paint(&mut pix, 1.0, &mut m, &CState::default(), (0.0, 0.0), &Moment { secs: 9, ..Moment::now() }, &fonts, &mut icons);
            let end = out.card.1 + out.card.3 - LIST_FOOT;
            let row = out.hits.iter().find(|x| x.act == CAct::N(NAct::Row(1))).expect("the question").rect;
            assert!(row.3 > 0.0 && row.1 + row.3 <= end + 0.5, "{h}: {row:?} above {end}");
            assert_eq!(out.hits.iter().filter(|x| matches!(x.act, CAct::N(NAct::Button(..)))).count(), buttons, "{h}");
        }
    }

    /// YGG-550: the caret of a long text is clear of all else that can be pressed, in its row and in the same place there while the row
    /// is closed and while it is open; an opened row is as high as its text, with a question's buttons under it.
    #[test]
    fn a_long_text_opens_out_in_its_row() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = model_with(&[(1, "Mail", 1)]);
        let actions = ["Allow", "Deny"].map(|l| (l.to_lowercase(), l.to_string())).to_vec();
        let long = |id: u32, app: &str| Notif { body: notify::WARNING.into(), actions: actions.clone(), ..n(id, app, id as u64) };
        let title = "This computer may not start again after it is switched off, as an update was cut short";
        m.notifs.add(Notif { summary: title.into(), ..long(2, "Updates") });
        m.notifs.add(Notif { urgency: 2, ..long(3, "Battery") });
        m.notifs.add(Notif { asks: Some(":1.5".into()), ..long(4, "Firewall") });
        let mut draw = |m: &mut Model, pointer: (f32, f32)| {
            let mut pix = Pixmap::new(500, 1600).unwrap();
            let out = paint(&mut pix, 1.0, m, &CState::default(), pointer, &Moment { secs: 9, ..Moment::now() }, &fonts, &mut icons);
            out.hits.into_iter().filter_map(|h| if let CAct::N(a) = h.act { Some((h.rect, a)) } else { None }).collect::<Vec<_>>()
        };
        let row = |hits: &[(Rect, NAct)], id: u32| hits.iter().find(|h| matches!(h.1, NAct::Open(i) | NAct::Row(i) if i == id)).unwrap().0;
        assert!(!draw(&mut m, (0.0, 0.0)).iter().any(|h| h.1 == NAct::Whole(1)), "a short text has none");
        // the lines of its title, beside the time, and of the text, beside the caret and the red dot of a critical one
        let lines = |font, size, text: &str, room: f32| crate::fylgja::wrap(font, size, text, room, 99).0.len();
        let words = |room: f32| lines(&fonts.regular, 11.5, notify::WARNING, room - 22.0);
        for (id, lines) in [
            (2, lines(&fonts.bold, 12.5, title, 316.0 - notify::time_room(&fonts)) + words(316.0)),
            (3, 1 + words(304.0)),
            (4, 1 + words(316.0)),
        ] {
            assert!(lines > 3, "{id}: {lines}");
            // pointed at, so that its x is there
            let closed = row(&draw(&mut m, (0.0, 0.0)), id);
            let hits = draw(&mut m, (closed.0 + 60.0, closed.1 + 10.0));
            assert!(hits.iter().any(|h| h.1 == NAct::Dismiss(id)));
            let caret = notify::clear_caret(&hits, id);
            m.notifs.toggle_whole(id);
            let open = row(&draw(&mut m, (0.0, 0.0)), id);
            let hits = draw(&mut m, (open.0 + 60.0, open.1 + 10.0));
            assert_eq!(notify::clear_caret(&hits, id).1 - open.1, caret.1 - closed.1, "{id}: where it was in its row");
            assert_eq!(open.3, closed.3 + (lines - 2) as f32 * notify::LINE_H, "{id}: all its lines");
            let buttons: Vec<Rect> = hits.iter().filter(|h| matches!(h.1, NAct::Button(..))).map(|h| h.0).collect();
            assert_eq!(buttons.len(), 2, "the question's, whichever row is open");
            if id == 4 {
                let end = open.1 + open.3;
                assert!(buttons.iter().all(|b| b.1 + b.3 < end && b.1 > end - 40.0), "at its foot: {buttons:?} in {open:?}");
            }
            m.notifs.toggle_whole(id);
            assert_eq!(row(&draw(&mut m, (0.0, 0.0)), id), closed, "{id}: closed again");
        }
    }

    /// YGG-550: a row opened out that is higher than the list is cut off where the list ends, and the wheel brings its last line and the
    /// buttons under it; what is cut off takes no press.
    #[test]
    fn a_row_higher_than_the_list_is_scrolled_to_its_end() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let mut m = model_with(&[(2, "Mail", 2)]);
        let actions = ["Allow", "Deny"].map(|l| (l.to_lowercase(), l.to_string())).to_vec();
        m.notifs.add(Notif { body: notify::WARNING.repeat(3), actions, asks: Some(":1.5".into()), ..n(1, "Firewall", 3) });
        let mut draw = |m: &mut Model| {
            let mut pix = Pixmap::new(500, 260).unwrap();
            paint(&mut pix, 1.0, m, &CState::default(), (0.0, 0.0), &Moment { secs: 9, ..Moment::now() }, &fonts, &mut icons)
        };
        let has = |out: &CPaint, a: NAct| out.hits.iter().find(|h| h.act == CAct::N(a.clone())).map(|h| h.rect);
        draw(&mut m);
        m.notifs.toggle_whole(1);
        let out = draw(&mut m);
        let (list, row) = (out.list, has(&out, NAct::Row(1)).unwrap());
        assert_eq!((row.1, row.1 + row.3), (list.1 + GROUP_H, list.1 + list.3), "from under its heading to the list's end");
        assert!(has(&out, NAct::Whole(1)).is_some() && has(&out, NAct::Button(1, 0)).is_none());
        // a step to its top, and on through it until its end shows
        let steps = (1..20).find(|_| {
            m.notifs.wheel(1);
            has(&draw(&mut m), NAct::Button(1, 0)).is_some()
        });
        assert!(steps.is_some_and(|s| s > 1), "{steps:?}");
        let out = draw(&mut m);
        let (row, deny) = (has(&out, NAct::Row(1)).unwrap(), has(&out, NAct::Button(1, 1)).unwrap());
        assert!(row.1 == list.1 && deny.1 + deny.3 <= list.1 + list.3, "{deny:?} in {list:?}");
        assert!(has(&out, NAct::Whole(1)).is_none(), "its top is out of sight");
        m.notifs.wheel(99);
        assert!(has(&draw(&mut m), NAct::Open(2)).is_some(), "and the rows after it");

        // one that has another notification over it as well
        let mut m = model_with(&[(2, "Mail", 9)]);
        m.notifs.add(Notif { body: notify::WARNING.repeat(4), ..n(1, "Updates", 3) });
        let mut draw = |m: &mut Model| {
            let mut pix = Pixmap::new(500, 780).unwrap();
            paint(&mut pix, 1.0, m, &CState::default(), (0.0, 0.0), &Moment { secs: 9, ..Moment::now() }, &fonts, &mut icons)
        };
        draw(&mut m);
        m.notifs.toggle_whole(1);
        let out = draw(&mut m);
        let (over, row) = (has(&out, NAct::Open(2)).unwrap(), has(&out, NAct::Open(1)).unwrap());
        assert!(
            over.1 + over.3 < row.1 && row.1 + row.3 == out.list.1 + out.list.3,
            "as much as there is room for: {row:?} in {:?}",
            out.list
        );
    }

    /// YGG-550: no line of a text reaches under the caret, nor beside the red dot of a critical notification, which is before the text.
    #[test]
    fn no_line_reaches_under_the_caret() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        // (the shortest words there are, so that a line fills its room but for a few pixels)
        let words = "i ".repeat(400);
        let mut m = model_with(&[]);
        for (id, urgency) in [(1, 1), (2, 2)] {
            m.notifs.add(Notif { body: words.clone(), urgency, ..n(id, &format!("App {id}"), 1) });
        }
        for whole in [false, true] {
            let mut pix = Pixmap::new(500, 2400).unwrap();
            let hits =
                paint(&mut pix, 1.0, &mut m, &CState::default(), (0.0, 0.0), &Moment { secs: 9, ..Moment::now() }, &fonts, &mut icons).hits;
            for (id, dot) in [(1, 0.0), (2, DOT)] {
                let at = |a: NAct| hits.iter().find(|h| h.act == CAct::N(a.clone())).unwrap().rect;
                let (row, caret, note) = (at(NAct::Open(id)), at(NAct::Whole(id)), m.notifs.get(id).unwrap());
                let text = m.notifs.text(note, look(note), &fonts);
                assert_eq!(text.text.len() > 1, whole);
                let widest = text.text.iter().map(|l| paint::text_width(&fonts.regular, 11.5, l)).fold(0.0, f32::max);
                let end = row.0 + 12.0 + dot + widest;
                assert!(end <= caret.0 && end > caret.0 - DOT, "{id}, whole {whole}: to {end}, the caret from {}", caret.0);
            }
            [1, 2].into_iter().for_each(|id| m.notifs.toggle_whole(id));
        }
    }

    #[test]
    fn focus_steps_and_countdown() {
        assert_eq!(focus_step(30, true), 45);
        assert_eq!(focus_step(30, false), 25);
        assert_eq!(focus_step(5, false), 5, "the shortest");
        assert_eq!(focus_step(240, true), 240, "the longest");
        assert_eq!(focus_step(33, true), 45, "a length set elsewhere steps to the next one");
        assert_eq!(focus_step(33, false), 30);
        assert_eq!(minutes_left(25 * 60), 25);
        assert_eq!(minutes_left(24 * 60 + 1), 25, "rounded up");
        assert_eq!(minutes_left(1), 1, "the last seconds");
        // the countdown changes when a whole minute is gone, and last at the end
        let until = 1_796_001_500;
        assert_eq!(next_count(until, until - 1500), Some(until - 1440), "25 min shown until 24 are left");
        assert_eq!(next_count(until, until - 1441), Some(until - 1440));
        assert_eq!(next_count(until, until - 1440), Some(until - 1380));
        assert_eq!(next_count(until, until - 30), Some(until), "the end");
        assert_eq!(next_count(until, until), None, "over");
        assert_eq!(next_count(until, until + 5), None);
    }

    /// The note: Do not disturb by hand, a Focus with its end, the quiet hours; nothing while pop-ups show.
    #[test]
    fn the_note_says_what_holds_the_pop_ups_back() {
        let now = 1_796_000_000;
        let mut m = model_with(&[]);
        let mut rules = NotifyRules::default();
        assert_eq!(note(&m, &rules, now, 12 * 60), None);
        m.conf.set_dnd(true);
        assert_eq!(note(&m, &rules, now, 12 * 60), Some(Note::Dnd));
        m.conf.start_focus(now, 25);
        assert_eq!(note(&m, &rules, now, 12 * 60), Some(Note::Focus(now + 1500)));
        m.conf.set_dnd(false);
        rules.quiet = true;
        assert_eq!(note(&m, &rules, now, 23 * 60), Some(Note::Quiet(7 * 60)), "22:00 to 07:00");
        assert_eq!(note(&m, &rules, now, 12 * 60), None);
        let end = now + 1500;
        let focus = format!("Focus until {}. Only critical alerts and questions pop up.", time_of(end, true));
        assert_eq!(note_words(&Note::Focus(end), true).1, focus);
        assert_eq!(note_words(&Note::Quiet(7 * 60), true).1, "Until 07:00, only critical alerts and questions pop up");
        assert_eq!(note_words(&Note::Quiet(19 * 60 + 5), false).1, "Until 7:05 PM, only critical alerts and questions pop up");
        assert_eq!(clock_of(0, false), "12:00 AM");
        assert_eq!(clock_of(12 * 60 + 30, false), "12:30 PM");
    }

    /// Beside the taskbar on every edge: above a bottom one, below a top one, right of a left one, left of a right one, at the
    /// clock's end (it was opened from there), always on the screen. The calendar card is under the notifications card and the
    /// whole fits; a long list scrolls instead of growing past the screen.
    #[test]
    fn the_flyout_hangs_beside_the_taskbar_on_every_edge() {
        let many: Vec<(u32, &str, u64)> = (1..=30).map(|i| (i, if i % 2 == 0 { "Mail" } else { "Chat" }, i as u64)).collect();
        for edge in TaskbarEdge::ALL {
            for inset in [0.0, crate::taskbar::thick_of(edge)] {
                let mut m = model_with(&many);
                m.notifs.toggle_group("mail");
                let area = if edge.vertical() { (1600.0 - 64.0, 900.0) } else { (1600.0, 852.0) };
                let along = if edge.vertical() { 860.0 } else { 1560.0 };
                m.hang = Some(crate::taskbar::Hang { edge, along, inset });
                let groups = m.notifs.groups();
                let l = layout(&mut m, &groups, None, area, false);
                let (x, y, w, h) = l.card;
                assert!(
                    x >= MARGIN - 0.01 && y >= MARGIN - 0.01 && x + w <= area.0 - MARGIN + 0.01 && y + h <= area.1 - MARGIN + 0.01,
                    "{edge:?}: {:?}",
                    l.card
                );
                match edge {
                    TaskbarEdge::Bottom => assert!((y + h - (area.1 - MARGIN - inset)).abs() < 0.01, "above the taskbar"),
                    TaskbarEdge::Top => assert!((y - (MARGIN + inset)).abs() < 0.01, "below the taskbar"),
                    TaskbarEdge::Left => assert!((x - (MARGIN + inset)).abs() < 0.01, "right of the taskbar"),
                    TaskbarEdge::Right => assert!((x + w - (area.0 - MARGIN - inset)).abs() < 0.01, "left of the taskbar"),
                }
                // at the clock's end of the taskbar: the right end of a bottom or top one, the bottom of a side one
                if edge.vertical() {
                    assert!((y + h - (area.1 - MARGIN)).abs() < 0.01, "{edge:?}: down at the clock");
                } else {
                    assert!((x + w - (area.0 - MARGIN)).abs() < 0.01, "{edge:?}: at the clock's end");
                }
                assert_eq!(l.cal.map(|c| c.1), Some(l.top.1 + l.top.3 + GAP), "the calendar under the notifications");
                assert!(l.shown < l.rows.len() && l.start == Scroll::default(), "{edge:?}: more rows than room: they scroll");
                m.notifs.wheel(999);
                let scrolled = layout(&mut m, &groups, None, area, false);
                assert_eq!(scrolled.start.row + scrolled.shown, scrolled.rows.len(), "the last row shown at the foot");
                assert!(scrolled.shown > 1 && scrolled.start.row > 0, "and no further");
            }
        }
    }

    /// The calendar card folds to its date and Focus; a few notifications make a short card, none a word saying so.
    #[test]
    fn the_cards_are_as_tall_as_what_they_hold() {
        let (open, folded) = (cal_h(true), cal_h(false));
        assert_eq!(folded, CAL_HEAD + FOCUS_H);
        assert!(open > folded + crate::shell::MONTH_H);
        let mut m = model_with(&[(1, "Mail", 10)]);
        m.hang = Some(crate::taskbar::Hang { edge: TaskbarEdge::Bottom, along: 1500.0, inset: 0.0 });
        let groups = m.notifs.groups();
        let l = layout(&mut m, &groups, Some(Note::Dnd), (1600.0, 852.0), false);
        assert_eq!(l.top.3, HEAD_H + NOTE_H + GROUP_H + ITEM_H + LIST_FOOT, "one notification and the note");
        assert_eq!((l.start, l.shown), (Scroll::default(), 2));
        let mut empty = model_with(&[]);
        let l = layout(&mut empty, &[], None, (1600.0, 852.0), false);
        assert_eq!(l.top.3, HEAD_H + EMPTY_H + LIST_FOOT);
    }

    /// Drawn: the title's buttons (Clear all only with something to clear), each notification and its group's "+N", the
    /// note's link with Do not disturb on, the calendar's caret and arrows, and Focus's buttons, or End focus while one runs.
    #[test]
    fn what_can_be_clicked() {
        let Some(fonts) = Fonts::load() else { return };
        let mut icons = Icons::new();
        let now = 1_796_000_000;
        let mut m = model_with(&[(1, "Mail", now - 60), (2, "Mail", now - 30)]);
        m.hang = Some(crate::taskbar::Hang { edge: TaskbarEdge::Bottom, along: 1500.0, inset: 0.0 });
        let mut pix = Pixmap::new(1600, 852).unwrap();
        let acts = |p: &CPaint| p.hits.iter().map(|h| h.act.clone()).collect::<Vec<_>>();
        let st = CState::default();
        let got = acts(&paint(&mut pix, 1.0, &mut m, &st, (0.0, 0.0), &Moment { secs: now, ..Moment::now() }, &fonts, &mut icons));
        for a in [
            CAct::N(NAct::ToggleDnd),
            CAct::N(NAct::ClearAll),
            CAct::N(NAct::Open(2)),
            CAct::N(NAct::Toggle("mail".into())),
            CAct::Calendar,
            CAct::Month(-1),
            CAct::Month(1),
            CAct::Minutes(false),
            CAct::Minutes(true),
            CAct::Focus(30),
        ] {
            assert!(got.contains(&a), "{a:?} in {got:?}");
        }
        assert!(!got.contains(&CAct::Settings) && !got.contains(&CAct::EndFocus));
        // nothing to clear: no Clear all; the shortest Focus: no minus
        let mut empty = model_with(&[]);
        empty.hang = m.hang;
        (empty.conf.centre_month, empty.conf.focus_minutes) = (false, 5);
        let got = acts(&paint(&mut pix, 1.0, &mut empty, &st, (0.0, 0.0), &Moment { secs: now, ..Moment::now() }, &fonts, &mut icons));
        assert!(!got.contains(&CAct::N(NAct::ClearAll)) && !got.contains(&CAct::Minutes(false)) && got.contains(&CAct::Minutes(true)));
        assert!(!got.contains(&CAct::Month(1)), "the month folded away: no arrows");
        // a Focus running: the note's link, End focus, no Focus button
        m.conf.start_focus(now, 25);
        let got = acts(&paint(&mut pix, 1.0, &mut m, &st, (0.0, 0.0), &Moment { secs: now, ..Moment::now() }, &fonts, &mut icons));
        assert!(got.contains(&CAct::Settings) && got.contains(&CAct::EndFocus) && !got.contains(&CAct::Focus(30)));
        assert_eq!(reader_words(&CAct::EndFocus, &m, now + 61).unwrap().0, "End focus, 24 min left");
        assert_eq!(reader_words(&CAct::N(NAct::ToggleDnd), &m, now).unwrap().0, "Do not disturb, on");
        assert_eq!(reader_words(&CAct::N(NAct::Toggle("mail".into())), &m, now).unwrap().0, "Mail, 1 more notification");
        assert_eq!(reader_words(&CAct::Focus(30), &m, now).unwrap().0, "Focus for 30 minutes");
    }
}
