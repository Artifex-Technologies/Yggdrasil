//! Quick reminders (YGG-694): a line typed in Fylgja's Today, such as "call mom 6pm" or "tomorrow 15:00 dentist", kept until its time.
//! `understand` reads the line; the card shows what it understood before anything is kept. The reminders are in
//! ~/.local/state/yggdrasil/reminders.json and nowhere else.
//!
//! Nothing looks at them in between: the clock's timer (clock.rs) also fires for the first one, on the wall clock, so it is told of
//! right after a sleep too. One whose time passed while the panel was not running is told of when it starts. Each is told of once,
//! as an ordinary notification (so Do not disturb holds its pop-up back), and is gone from the file then.

use std::path::{Path, PathBuf};

use crate::calendar::{self, days_in_month, shift_month, weekday};
use crate::clock;
use crate::fylgja::{self, over, FAct, FHit, DOWN, ENTER, KP_ENTER, TAB, UP};
use crate::notify::{self, Notif};
use crate::paint::{self, Fonts};
use crate::tones::{self, WHITE};
use resvg::tiny_skia::Pixmap;

/// The longest line the field takes, in characters.
const MAX_LINE: usize = 200;
/// So many are kept at most.
const MOST: usize = 500;
/// How many the card shows at a time.
pub const PAGE: usize = 5;
/// "In 10 minutes", on the pop-up.
const AGAIN: i64 = 600;
/// Told of this much late or more, it says when it was for.
const LATE: i64 = 90;
/// What `Notif::link` says of one.
const LINK: &str = "reminder:";
const ESC: u32 = 1;
const DELETE: u32 = 111;

/// A day: year, month, day of the month.
type Day = (i32, u32, u32);

// ---------------------------------------------------------------- reading a line

/// When a line says, on this computer's wall clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// A day and a minute of it.
    At(Day, u32),
    /// So many seconds from now.
    In(i64),
}

/// Why a line is no reminder yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Not {
    Empty,
    NoTime,
    NoText,
    Past,
    /// As many as there may be are kept already.
    Full,
}

impl Not {
    pub fn words(self) -> &'static str {
        match self {
            Not::Empty => "",
            Not::NoTime => "Add when: 6pm, tomorrow 15:00, in 20 minutes, Friday",
            Not::NoText => "Add what it is about",
            Not::Past => "That time has passed",
            Not::Full => "There are too many reminders: remove some first",
        }
    }
}

/// `days` after `day` (before it when negative).
fn plus((mut y, mut m, d): Day, days: i64) -> Day {
    let mut d = i64::from(d) + days;
    while d < 1 {
        (y, m) = shift_month(y, m, -1);
        d += i64::from(days_in_month(y, m));
    }
    while d > i64::from(days_in_month(y, m)) {
        d -= i64::from(days_in_month(y, m));
        (y, m) = shift_month(y, m, 1);
    }
    (y, m, d as u32)
}

/// A time of day: its minute, and whether it may also be twelve hours later ("at 6", or "6:30" where the clock has AM and PM).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Time {
    minute: u32,
    either: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Date {
    Day(Day),
    /// The next such day of the week that is still to come (today too, when its time is).
    Weekday(u32),
    /// The day of a month in the first year in which it is still to come.
    Yearly(u32, u32),
    /// The next such day of a month.
    Monthly(u32),
}

/// A part of the day, when no time says more: the minute it stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Part(u32);

const MORNING: Part = Part(9 * 60);

fn part(w: &str) -> Option<Part> {
    Some(match w {
        "morning" => MORNING,
        "afternoon" => Part(15 * 60),
        "evening" => Part(19 * 60),
        "night" => Part(20 * 60),
        _ => return None,
    })
}

fn number(w: &str) -> Option<u32> {
    (!w.is_empty() && w.len() <= 4 && w.bytes().all(|b| b.is_ascii_digit())).then(|| w.parse().ok()).flatten()
}

/// "am" or "pm", however it is written.
fn half(w: &str) -> Option<bool> {
    match w {
        "am" | "a.m" => Some(false),
        "pm" | "p.m" => Some(true),
        _ => None,
    }
}

/// "6", "6:30", "18:00", with "pm" right behind it or not.
fn hour(w: &str, pm: Option<bool>, h24: bool) -> Option<Time> {
    let digits = w.find(|c: char| !c.is_ascii_digit() && c != ':').unwrap_or(w.len());
    let (n, tail) = w.split_at(digits);
    let pm = if tail.is_empty() { pm } else { Some(half(tail)?) };
    let (h, m) = match n.split_once(':') {
        Some((h, m)) if m.len() == 2 => (number(h)?, number(m)?),
        Some(_) => return None,
        None => (number(n)?, 0),
    };
    if m > 59 {
        return None;
    }
    if let Some(pm) = pm {
        return (1..=12).contains(&h).then(|| Time { minute: (h % 12 + if pm { 12 } else { 0 }) * 60 + m, either: false });
    }
    let either = (1..=12).contains(&h) && !n.starts_with('0') && !(h24 && n.contains(':'));
    (h < 24).then(|| Time { minute: if either { h % 12 * 60 } else { h * 60 } + m, either })
}

/// A time that starts at the first of `w`: how many words it takes.
fn time(w: &[String], h24: bool) -> Option<(usize, Time)> {
    let after = usize::from(matches!(w.first()?.as_str(), "at" | "by" | "@"));
    let first = w.get(after)?;
    let sharp = |minute| Some((after + 1, Time { minute, either: false }));
    match first.as_str() {
        "noon" => return sharp(720),
        "midnight" => return sharp(1440),
        _ => {}
    }
    if let Some(pm) = w.get(after + 1).and_then(|x| half(x)) {
        if let Some(t) = hour(first, Some(pm), h24) {
            return Some((after + 2, t));
        }
    }
    // (a number alone is a time only behind "at")
    let t = hour(first, None, h24).filter(|_| after == 1 || number(first).is_none())?;
    Some((after + 1, t))
}

/// A day of the week, and whether the word is short enough to mean something else ("sun cream", "the cat sat").
fn day_name(w: &str) -> Option<(u32, bool)> {
    let i = calendar::DAYS.iter().position(|d| {
        let d = d.to_lowercase();
        w == d || w == &d[..3] || (w == "tues" && d == "tuesday") || (w == "thurs" && d == "thursday")
    })?;
    Some((i as u32, w.len() == 3))
}

fn month_name(w: &str) -> Option<u32> {
    let i = calendar::MONTHS.iter().position(|m| {
        let m = m.to_lowercase();
        w == m || w == &m[..3] || (w == "sept" && m == "september")
    })?;
    Some(i as u32 + 1)
}

/// "5", "5th", "21st".
fn day_of_month(w: &str) -> Option<u32> {
    let n = ["st", "nd", "rd", "th"].iter().find_map(|e| w.strip_suffix(e)).unwrap_or(w);
    number(n).filter(|d| (1..=31).contains(d))
}

/// A day that starts at the first of `w`: how many words it takes, and the part of it when that is said too.
fn date(w: &[String], today: Day, h24: bool) -> Option<(usize, Date, Option<Part>)> {
    let on = usize::from(matches!(w.first()?.as_str(), "on" | "this" | "next"));
    let next = w[0] == "next";
    let first = w.get(on)?.as_str();
    let get = |i: usize| w.get(on + i).map(String::as_str);
    let with_part = |used: usize, d: Date| match get(used).and_then(part) {
        Some(p) => Some((on + used + 1, d, Some(p))),
        None => Some((on + used, d, None)),
    };
    match first {
        "today" if on == 0 => return with_part(1, Date::Day(today)),
        "tonight" if on == 0 => return Some((1, Date::Day(today), part("night"))),
        "tomorrow" | "tmrw" if on == 0 => return with_part(1, Date::Day(plus(today, 1))),
        "week" if next => return Some((2, Date::Day(plus(today, 7)), None)),
        "month" if next => {
            let (y, m) = shift_month(today.0, today.1, 1);
            return Some((2, Date::Day((y, m, today.2.min(days_in_month(y, m)))), None));
        }
        _ => {}
    }
    if w[0] == "this" {
        if let Some(p) = part(first) {
            return Some((2, Date::Day(today), Some(p)));
        }
    }
    if let Some((d, short)) = day_name(first) {
        let beside_a_time = || time(&w[1..], h24).is_some();
        if on == 1 || !short || beside_a_time() {
            // "next Friday" is never today
            let to = (d + 7 - weekday(today.0, today.1, today.2)) % 7;
            let date = if next && to == 0 { Date::Day(plus(today, 7)) } else { Date::Weekday(d) };
            return with_part(1, date);
        }
    }
    let real = |y: i32, m: u32, d: u32| (1..=12).contains(&m) && (1..=days_in_month(y, m)).contains(&d);
    // 2026-12-31
    if let [y, m, d] = first.split('-').collect::<Vec<_>>()[..] {
        if let (4, Some(y), Some(m), Some(d)) = (y.len(), number(y), number(m), number(d)) {
            return real(y as i32, m, d).then_some((on + 1, Date::Day((y as i32, m, d)), None));
        }
    }
    // "January 5", "Jan 5th 2027", "5 January"
    let named = match (month_name(first), get(1)) {
        (Some(m), Some(d)) => day_of_month(d).map(|d| (m, d)),
        _ => day_of_month(first).and_then(|d| Some((month_name(get(1)?)?, d))),
    };
    if let Some((m, d)) = named {
        if let Some(y) = get(2).and_then(number).filter(|y| (2000..3000).contains(y)) {
            return real(y as i32, m, d).then_some((on + 3, Date::Day((y as i32, m, d)), None));
        }
        // (a leap year always comes again)
        return real(2000, m, d).then(|| with_part(2, Date::Yearly(m, d))).flatten();
    }
    // "on the 5th"
    if on == 1 && first == "the" {
        let d = get(1).filter(|w| number(w).is_none()).and_then(day_of_month)?;
        return Some((3, Date::Monthly(d), None));
    }
    None
}

/// "in 20 minutes", "in an hour", "in 2 days": seconds, or a day.
enum Span {
    Seconds(i64),
    Day(Day),
}

fn span(w: &[String], today: Day) -> Option<(usize, Span)> {
    if w.first()? != "in" {
        return None;
    }
    const WORDS: [&str; 12] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    let first = w.get(1)?.as_str();
    let split = first.find(|c: char| !c.is_ascii_digit()).unwrap_or(first.len());
    let (used, n, unit) = if first == "half" && w.get(2).is_some_and(|x| x == "an") && w.get(3).is_some_and(|x| x == "hour") {
        return Some((4, Span::Seconds(1800)));
    } else if split > 0 && split < first.len() {
        // "in 20min"
        (2, number(&first[..split])?, &first[split..])
    } else {
        let n = match first {
            "a" | "an" => 1,
            _ => number(first).or_else(|| Some(WORDS.iter().position(|x| *x == first)? as u32 + 1))?,
        };
        (3, n, w.get(2)?.as_str())
    };
    let days = |days: i64| Span::Day(plus(today, days));
    let n64 = i64::from(n);
    let to = match unit {
        "m" | "min" | "mins" | "minute" | "minutes" => Span::Seconds(n64 * 60),
        "h" | "hr" | "hrs" | "hour" | "hours" => Span::Seconds(n64 * 3600),
        "d" | "day" | "days" => days(n64),
        "w" | "week" | "weeks" => days(n64 * 7),
        "month" | "months" => {
            let (y, m) = shift_month(today.0, today.1, n as i32);
            Span::Day((y, m, today.2.min(days_in_month(y, m))))
        }
        _ => return None,
    };
    (n > 0).then_some((used, to))
}

/// Reads `line` at the minute `now` of `today`: what it is about, and when. The first day and the first time in it count; the rest
/// is the text. `h24`: whether the clock shows 24 hours, where "6:30" is the morning's.
pub fn understand(line: &str, (today, now): (Day, u32), h24: bool) -> Result<(String, When), Not> {
    let all: Vec<&str> = line.split_whitespace().collect();
    if all.is_empty() {
        return Err(Not::Empty);
    }
    let mut from = 0;
    let bare = |w: &str| w.trim_matches(|c: char| ",;:!?".contains(c)).trim_end_matches('.').to_lowercase();
    let low: Vec<String> = all.iter().map(|w| bare(w)).collect();
    let starts = |words: &[&str]| low.iter().map(String::as_str).take(words.len()).eq(words.iter().copied());
    if starts(&["remind", "me"]) {
        from = if starts(&["remind", "me", "to"]) { 3 } else { 2 };
    }
    let (mut day, mut at, mut part_of, mut secs) = (None, None, None, None);
    let mut text: Vec<&str> = vec![];
    // the word before was a time
    let mut behind_a_time = false;
    let mut i = from;
    while i < all.len() {
        let rest = &low[i..];
        if secs.is_none() && day.is_none() {
            match span(rest, today) {
                Some((used, Span::Seconds(s))) if at.is_none() => {
                    secs = Some(s);
                    i += used;
                    continue;
                }
                Some((used, Span::Day(d))) => {
                    day = Some(Date::Day(d));
                    i += used;
                    continue;
                }
                _ => {}
            }
            // (a short name of a day counts beside a time, on either side of it)
            let short = || day_name(&rest[0]).map(|(d, _)| (1, Date::Weekday(d), None));
            if let Some((used, d, p)) = date(rest, today, h24).or_else(|| behind_a_time.then(short).flatten()) {
                (day, part_of) = (Some(d), p.or(part_of));
                i += used;
                continue;
            }
        }
        if secs.is_none() && at.is_none() {
            if let Some((used, t)) = time(rest, h24) {
                at = Some(t);
                behind_a_time = true;
                i += used;
                continue;
            }
        }
        if secs.is_none() && part_of.is_none() && rest.len() > 2 && rest[0] == "in" && rest[1] == "the" {
            if let Some(p) = part(&rest[2]) {
                part_of = Some(p);
                i += 3;
                continue;
            }
        }
        text.push(all[i]);
        behind_a_time = false;
        i += 1;
    }
    let text = text.join(" ").trim_matches(|c: char| c.is_whitespace() || ",;:-".contains(c)).to_owned();
    let when = match secs {
        Some(s) => When::In(s),
        None => settle(day, at, part_of, (today, now))?,
    };
    if text.is_empty() {
        return Err(Not::NoText);
    }
    Ok((text, when))
}

/// The day and the minute meant by what a line said of them.
fn settle(day: Option<Date>, at: Option<Time>, part: Option<Part>, (today, now): (Day, u32)) -> Result<When, Not> {
    // "at 6": the afternoon's from 1 to 6, the morning's from 7 on, unless the part of the day says it
    let likely = |t: Time| match part {
        _ if !t.either => t.minute,
        Some(p) => t.minute + if p == MORNING { 0 } else { 720 },
        None => t.minute + if t.minute < 7 * 60 { 720 } else { 0 },
    };
    let minute = match (at, part) {
        (Some(t), _) => likely(t),
        (None, Some(p)) => p.0,
        (None, None) if day.is_none() || day == Some(Date::Day(today)) => return Err(Not::NoTime),
        (None, None) => MORNING.0,
    };
    let of = |d: Day, minute: u32| Ok(When::At(plus(d, i64::from(minute / 1440)), minute % 1440));
    let first_after = |mut days: Box<dyn Iterator<Item = Day>>| days.find(|d| (*d, minute) > (today, now)).ok_or(Not::Past);
    match day {
        None => {
            // the next time the clock shows it
            let mut today_at = match at {
                Some(t) if t.either && part.is_none() => vec![t.minute, t.minute + 720],
                _ => vec![minute],
            };
            today_at.retain(|m| *m > now);
            match today_at.first() {
                Some(m) => of(today, *m),
                None => of(plus(today, 1), minute),
            }
        }
        // "today at 8" in the afternoon is the evening's
        Some(Date::Day(d)) if d == today && minute <= now => match at {
            Some(t) if t.either && part.is_none() && t.minute + 720 > now => of(d, t.minute + 720),
            _ => Err(Not::Past),
        },
        Some(Date::Day(d)) if d < today => Err(Not::Past),
        Some(Date::Day(d)) => of(d, minute),
        Some(Date::Weekday(w)) => {
            of(first_after(Box::new((0..8).map(|n| plus(today, n)).filter(|d| weekday(d.0, d.1, d.2) == w)))?, minute)
        }
        Some(Date::Yearly(m, d)) => {
            of(first_after(Box::new((0..9).map(|n| (today.0 + n, m, d)).filter(|(y, m, d)| *d <= days_in_month(*y, *m))))?, minute)
        }
        Some(Date::Monthly(d)) => {
            let months = (0..13).map(|n| shift_month(today.0, today.1, n)).filter(|(y, m)| d <= days_in_month(*y, *m));
            of(first_after(Box::new(months.map(move |(y, m)| (y, m, d))))?, minute)
        }
    }
}

// ---------------------------------------------------------------- saying a time

/// "Today, 18:00", "Tomorrow, 6:00 PM", "Fri, Jan 1, 9:00"; with the year when it is another one.
pub fn said(at: i64, now: i64, h24: bool) -> String {
    let (day, _) = clock::local_minute(at);
    let (today, _) = clock::local_minute(now);
    let time = clock::Shown::at(at, h24).clock;
    let name = if day == today {
        "Today".into()
    } else if day == plus(today, 1) {
        "Tomorrow".into()
    } else if day == plus(today, -1) {
        "Yesterday".into()
    } else {
        let (d, m) = (&calendar::DAYS[weekday(day.0, day.1, day.2) as usize][..3], &calendar::MONTHS[day.1 as usize - 1][..3]);
        let year = if day.0 == today.0 { String::new() } else { format!(" {}", day.0) };
        format!("{d}, {m} {}{year}", day.2)
    };
    format!("{name}, {time}")
}

// ---------------------------------------------------------------- what is kept

#[derive(Clone, Debug, PartialEq)]
pub struct Reminder {
    pub id: u64,
    pub text: String,
    /// Seconds since 1970.
    pub at: i64,
}

/// Where the keyboard is in the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum On {
    Field,
    Row(u64),
}

/// What a key did (`Reminders::key`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Something of it: the card is drawn again.
    Took,
    /// The keyboard goes back to the section's title.
    Title,
    /// It was not for the reminders.
    Not,
}

#[derive(Debug, Default)]
pub struct Reminders {
    file: PathBuf,
    /// The first to come first.
    all: Vec<Reminder>,
    /// What is typed, and the reminder it changes when it is not a new one.
    pub line: String,
    pub changes: Option<u64>,
    pub on: Option<On>,
    pub page: usize,
    /// The file could not be written: they are only in memory.
    pub unsaved: bool,
}

pub fn file() -> PathBuf {
    yggdrasil_conf::dirs::state().join("reminders.json")
}

impl Reminders {
    /// Those in `file`. One that cannot be read is put aside, not written over.
    pub fn load(file: PathBuf) -> Reminders {
        let mut all: Vec<Reminder> = vec![];
        if let Ok(text) = std::fs::read(&file) {
            match read(&text) {
                Some(kept) => all = kept,
                None => _ = std::fs::rename(&file, file.with_extension("json.broken")),
            }
        }
        all.sort_by_key(|r| (r.at, r.id));
        Reminders { file, all, ..Default::default() }
    }

    fn save(&mut self) {
        self.unsaved = write(&self.file, &self.all).is_err();
    }

    #[cfg(test)]
    pub fn all(&self) -> &[Reminder] {
        &self.all
    }

    pub fn pages(&self) -> usize {
        self.all.len().div_ceil(PAGE).max(1)
    }

    /// The page shown now: the last one when there are fewer than before.
    pub fn page(&self) -> usize {
        self.page.min(self.pages() - 1)
    }

    pub fn shown(&self) -> &[Reminder] {
        self.all.chunks(PAGE).nth(self.page()).unwrap_or(&[])
    }

    /// When the first one is told of; the clock wakes for it.
    pub fn next(&self) -> Option<i64> {
        self.all.first().map(|r| r.at)
    }

    /// Takes out those whose time has come.
    pub fn due(&mut self, now: i64) -> Vec<Reminder> {
        let n = self.all.iter().take_while(|r| r.at <= now).count();
        self.all.drain(..n).collect()
    }

    /// They were told of: a panel that starts again does not tell of them once more.
    pub fn told(&mut self) {
        self.save();
        self.settle_focus();
    }

    fn add(&mut self, text: String, at: i64) {
        let id = self.all.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        self.put(Reminder { id, text, at });
    }

    /// The same once more, a little later ("In 10 minutes" on the pop-up).
    pub fn again(&mut self, text: String, now: i64) {
        self.add(text, now + AGAIN);
    }

    fn put(&mut self, r: Reminder) {
        let id = r.id;
        self.all.push(r);
        self.all.sort_by_key(|r| (r.at, r.id));
        self.page = self.all.iter().position(|r| r.id == id).unwrap_or(0) / PAGE;
        self.save();
    }

    pub fn remove(&mut self, id: u64) {
        let row = self.shown().iter().position(|r| r.id == id);
        self.all.retain(|r| r.id != id);
        if self.changes == Some(id) {
            self.drop_line();
        }
        // the keyboard goes to the one that took its place
        if self.on == Some(On::Row(id)) {
            let shown = self.shown();
            self.on = Some(shown.get(row.unwrap_or(0)).or(shown.last()).map_or(On::Field, |r| On::Row(r.id)));
        }
        self.save();
    }

    fn drop_line(&mut self) {
        self.line.clear();
        self.changes = None;
    }

    /// The keyboard is on no row that has gone, and no line changes one that has.
    fn settle_focus(&mut self) {
        let there = |id: u64| self.all.iter().any(|r| r.id == id);
        if self.changes.is_some_and(|id| !there(id)) {
            // (what was typed becomes a new one)
            self.changes = None;
        }
        if matches!(self.on, Some(On::Row(id)) if !there(id)) {
            self.on = Some(On::Field);
        }
    }

    pub fn typing(&self) -> bool {
        self.on == Some(On::Field)
    }

    /// The typed line as it is understood now, and its time in seconds since 1970.
    pub fn understood(&self, now: i64, h24: bool) -> Result<(String, i64), Not> {
        let (text, when) = understand(&self.line, clock::local_minute(now), h24)?;
        let at = match when {
            When::In(s) => now + s,
            When::At(day, minute) => clock::at(day, minute),
        };
        // (an hour that the clocks skip, or a minute that began meanwhile)
        if at <= now {
            return Err(Not::Past);
        }
        if self.changes.is_none() && self.all.len() >= MOST {
            return Err(Not::Full);
        }
        Ok((text, at))
    }

    /// Keeps the typed line, as it is understood now. Whether it was one.
    pub fn keep(&mut self, now: i64, h24: bool) -> bool {
        let Ok((text, at)) = self.understood(now, h24) else { return false };
        match self.changes.filter(|id| self.all.iter().any(|r| r.id == *id)) {
            Some(id) => {
                self.all.retain(|r| r.id != id);
                self.put(Reminder { id, text, at });
            }
            None => self.add(text, at),
        }
        self.drop_line();
        true
    }

    /// Puts a reminder into the field, to be changed: its day and time in front, so that they are the first ones in the line.
    pub fn change(&mut self, id: u64) {
        let Some(r) = self.all.iter().find(|r| r.id == id) else { return };
        let ((y, m, d), minute) = clock::local_minute(r.at);
        self.line = format!("{y}-{m:02}-{d:02} {:02}:{:02} {}", minute / 60, minute % 60, r.text);
        self.changes = Some(id);
        self.on = Some(On::Field);
    }

    /// A key while Today shows. From the section's title Down goes to the field, and so does a letter, which is typed.
    pub fn key(&mut self, key: u32, typed: &str, now: i64, h24: bool) -> Key {
        let ids: Vec<u64> = self.shown().iter().map(|r| r.id).collect();
        match (self.on, key) {
            (None, DOWN) => self.on = Some(On::Field),
            (None, _) if typed.chars().any(char::is_alphanumeric) => {
                self.on = Some(On::Field);
                self.type_key(key, typed);
            }
            (None, _) => return Key::Not,
            (Some(On::Field), ENTER | KP_ENTER) => _ = self.keep(now, h24),
            (Some(On::Field), ESC) if !self.line.is_empty() => self.drop_line(),
            (Some(On::Field), ESC | UP | TAB) => return self.leave(),
            (Some(On::Field), DOWN) => self.on = ids.first().map_or(self.on, |id| Some(On::Row(*id))),
            (Some(On::Field), _) => return if self.type_key(key, typed) { Key::Took } else { Key::Not },
            (Some(On::Row(_)), ESC | TAB) => return self.leave(),
            (Some(On::Row(id)), ENTER | KP_ENTER) => self.change(id),
            (Some(On::Row(id)), DELETE) => self.remove(id),
            (Some(On::Row(id)), UP | DOWN) => {
                let i = ids.iter().position(|x| *x == id).unwrap_or(0);
                self.on = match (key, i) {
                    (UP, 0) => Some(On::Field),
                    (UP, _) => Some(On::Row(ids[i - 1])),
                    _ => Some(On::Row(ids.get(i + 1).copied().unwrap_or(id))),
                };
            }
            (Some(On::Row(_)), _) => return Key::Not,
        }
        Key::Took
    }

    fn leave(&mut self) -> Key {
        self.on = None;
        Key::Title
    }

    fn type_key(&mut self, key: u32, typed: &str) -> bool {
        notify::type_into(&mut self.line, key, typed, MAX_LINE)
    }
}

fn read(text: &[u8]) -> Option<Vec<Reminder>> {
    let v: serde_json::Value = serde_json::from_slice(text).ok()?;
    let one = |r: &serde_json::Value| Some(Reminder { id: r["id"].as_u64()?, text: r["text"].as_str()?.to_owned(), at: r["at"].as_i64()? });
    v.as_array()?.iter().map(one).collect()
}

fn write(file: &Path, all: &[Reminder]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    let all: Vec<_> = all.iter().map(|r| serde_json::json!({"id": r.id, "text": r.text, "at": r.at})).collect();
    f.write_all(serde_json::Value::from(all).to_string().as_bytes())?;
    // (whole after a power cut too)
    f.sync_all()?;
    std::fs::rename(&tmp, file)
}

// ---------------------------------------------------------------- telling

/// The notification of `r`. It stays until it is answered: a question with two buttons, as `updated`'s about the restart.
pub fn notice(r: &Reminder, now: i64, h24: bool) -> Notif {
    let was = said(r.at, now, h24).replacen("Today, ", "", 1).replacen("Yesterday", "yesterday", 1);
    let body = if now - r.at >= LATE { format!("This was for {was}.") } else { String::new() };
    let (id, asks) = notify::own_question();
    Notif {
        id,
        app: "Reminders".into(),
        entry: String::new(),
        icon: "alarm-symbolic".into(),
        summary: r.text.clone(),
        body,
        urgency: 1,
        time: now.max(0) as u64,
        actions: vec![("done".into(), "Done".into()), ("again".into(), "In 10 minutes".into())],
        link: LINK.into(),
        image: String::new(),
        sound: String::new(),
        asks,
        from: None,
        reply: String::new(),
    }
}

/// Whether `n` is one of these.
pub fn is_one(n: &Notif) -> bool {
    n.link == LINK
}

/// Whether button `i` of one is "In 10 minutes".
pub fn is_again(i: usize) -> bool {
    i == 1
}

// ---------------------------------------------------------------- the card

/// Something of the reminders in the card was clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Field,
    Keep,
    Change(u64),
    Remove(u64),
    /// -1 back, +1 on.
    Page(i32),
}

const FIELD_H: f32 = 26.0;
const ROW_H: f32 = 34.0;

/// How high the reminders are in the card.
pub fn height(r: &Reminders) -> f32 {
    let rows = r.shown().len() as f32 * ROW_H + if r.pages() > 1 { 26.0 } else { 0.0 };
    FIELD_H + 30.0 + rows
}

/// What stands under the field, and whether it is a warning.
pub fn words(r: &Reminders, now: i64, h24: bool) -> (String, bool) {
    if r.unsaved {
        return ("These could not be saved and are gone after a restart".into(), true);
    }
    match r.understood(now, h24) {
        Ok((text, at)) => (format!("{}: {text}", said(at, now, h24)), false),
        Err(Not::Empty) if r.all.is_empty() => ("Such as \"call mom 6pm\" or \"tomorrow 15:00 dentist\"".into(), false),
        Err(not) => (not.words().into(), false),
    }
}

/// Draws the field, what it is understood as, and the reminders, from `y` on.
#[allow(clippy::too_many_arguments)] // drawing: the pixmap, scale and fonts, then what to draw and where
pub fn draw(
    pix: &mut Pixmap,
    s: f32,
    r: &Reminders,
    (now, h24): (i64, bool),
    (x, y, w): (f32, f32, f32),
    pointer: (f32, f32),
    fonts: &Fonts,
    hits: &mut Vec<FHit>,
) {
    let mut hit = |rect, act| hits.push(FHit { rect, act: FAct::Remind(act) });
    let dim = fylgja::dim();
    let (says, bad) = words(r, now, h24);
    let field = notify::Field {
        text: &r.line,
        hint: "Remind me to ...",
        typing: r.typing(),
        button: if r.changes.is_some() { "Save" } else { "Add" },
        ready: r.understood(now, h24).is_ok(),
    };
    let look = notify::ReplyLook::on_toast();
    let [f, b] = notify::paint_field(pix, s, fonts, &field, (x, y), x + w, &look, |_, rect| over(pointer, rect), false);
    hit(f, Act::Field);
    hit(b, Act::Keep);
    let ink = if bad { WHITE } else { dim };
    let says = fylgja::fit(&fonts.regular, 11.5 * s, &says, (w - 24.0) * s);
    paint::draw_text(pix, &fonts.regular, 11.5 * s, (x + 12.0) * s, (y + FIELD_H + 13.0) * s, ink, &says);
    let mut y = y + FIELD_H + 26.0;
    for one in r.shown() {
        let row = (x, y, w, ROW_H - 4.0);
        let away = (x + w - 30.0, y, 30.0, ROW_H - 4.0);
        let lit = over(pointer, row) && !over(pointer, away);
        paint::fill_rounded(pix, row.0 * s, row.1 * s, row.2 * s, row.3 * s, 10.0 * s, tones::white(if lit { 34 } else { 14 }));
        if r.on == Some(On::Row(one.id)) || r.changes == Some(one.id) {
            let line = 1.5;
            paint::stroke_rounded(
                pix,
                (row.0 + line / 2.0) * s,
                (row.1 + line / 2.0) * s,
                (row.2 - line) * s,
                (row.3 - line) * s,
                10.0 * s,
                line * s,
                paint::night_accent(255),
            );
        }
        let mid = (y + row.3 / 2.0) * s;
        let when = said(one.at, now, h24);
        let ww = paint::text_width(&fonts.regular, 11.5 * s, &when);
        let wx = away.0 * s - ww - 4.0 * s;
        paint::draw_text(pix, &fonts.regular, 11.5 * s, wx, mid, dim, &when);
        let text = fylgja::fit(&fonts.regular, 12.5 * s, &one.text, wx - (x + 24.0) * s);
        paint::draw_text(pix, &fonts.regular, 12.5 * s, (x + 12.0) * s, mid, WHITE, &text);
        hit(row, Act::Change(one.id));
        let xw = paint::text_width(&fonts.regular, 14.0 * s, "×");
        let ink = if over(pointer, away) { WHITE } else { dim };
        paint::draw_text(pix, &fonts.regular, 14.0 * s, (away.0 + 15.0) * s - xw / 2.0, mid, ink, "×");
        hit(away, Act::Remove(one.id));
        y += ROW_H;
    }
    if r.pages() > 1 {
        let count = format!("{} of {}", r.page() + 1, r.pages());
        paint::draw_text(pix, &fonts.regular, 11.5 * s, (x + 12.0) * s, (y + 11.0) * s, dim, &count);
        for (i, (label, by)) in [("›", 1), ("‹", -1)].into_iter().enumerate() {
            let rect = (x + w - 24.0 - 26.0 * i as f32, y - 2.0, 24.0, 26.0);
            let lw = paint::text_width(&fonts.bold, 16.0 * s, label);
            let ink = if over(pointer, rect) { WHITE } else { dim };
            paint::draw_text(pix, &fonts.bold, 16.0 * s, (rect.0 + 12.0) * s - lw / 2.0, (rect.1 + 13.0) * s, ink, label);
            hit(rect, Act::Page(by));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wednesday, December 30, 2026, 13:20.
    const NOW: (Day, u32) = ((2026, 12, 30), 13 * 60 + 20);

    fn read_at(line: &str, now: (Day, u32), h24: bool) -> String {
        match understand(line, now, h24) {
            Ok((text, When::In(s))) => format!("{text} | in {s}"),
            Ok((text, When::At((y, m, d), at))) => format!("{text} | {y}-{m}-{d} {}:{:02}", at / 60, at % 60),
            Err(not) => format!("{not:?}"),
        }
    }

    #[test]
    fn a_line_says_what_and_when() {
        for (line, meant) in [
            ("call mom 6pm", "call mom | 2026-12-30 18:00"),
            ("tomorrow 15:00 dentist", "dentist | 2026-12-31 15:00"),
            ("Remind me to call Mom at 6 PM.", "call Mom | 2026-12-30 18:00"),
            ("call mom 6 p.m.", "call mom | 2026-12-30 18:00"),
            ("remind me tomorrow: water the plants", "water the plants | 2026-12-31 9:00"),
            // a time that has passed today is tomorrow's; one without am or pm is the next the clock shows
            ("pills 9am", "pills | 2026-12-31 9:00"),
            ("pills at 9", "pills | 2026-12-30 21:00"),
            ("pills at 1", "pills | 2026-12-31 13:00"),
            ("lunch at 12", "lunch | 2026-12-31 12:00"),
            ("tomorrow at 6 run", "run | 2026-12-31 18:00"),
            ("tomorrow at 8 run", "run | 2026-12-31 8:00"),
            ("tomorrow morning at 6 run", "run | 2026-12-31 6:00"),
            ("tomorrow at 8 in the evening film", "film | 2026-12-31 20:00"),
            ("take out the trash tonight", "take out the trash | 2026-12-30 20:00"),
            ("tomorrow evening trash", "trash | 2026-12-31 19:00"),
            ("tomorrow milk", "milk | 2026-12-31 9:00"),
            ("milk at noon", "milk | 2026-12-31 12:00"),
            ("fireworks tomorrow midnight", "fireworks | 2027-1-1 0:00"),
            // days
            ("friday 10:00 standup", "standup | 2027-1-1 10:00"),
            ("standup 10:00 fri", "standup | 2027-1-1 10:00"),
            ("standup on fri", "standup | 2027-1-1 9:00"),
            ("wednesday 14:00 a", "a | 2026-12-30 14:00"),
            ("wednesday 13:00 a", "a | 2027-1-6 13:00"),
            ("next wednesday 14:00 a", "a | 2027-1-6 14:00"),
            ("next week pay rent", "pay rent | 2027-1-6 9:00"),
            ("january 5 taxes", "taxes | 2027-1-5 9:00"),
            ("taxes 5th Jan 14:30", "taxes | 2027-1-5 14:30"),
            ("Dec 24 gifts", "gifts | 2027-12-24 9:00"),
            ("Feb 29 leap", "leap | 2028-2-29 9:00"),
            ("Jan 5 2028 far", "far | 2028-1-5 9:00"),
            ("on the 3rd rent", "rent | 2027-1-3 9:00"),
            ("on the 31st rent", "rent | 2026-12-31 9:00"),
            ("2027-03-04 07:05 plane", "plane | 2027-3-4 7:05"),
            // spans
            ("in 20 minutes tea", "tea | in 1200"),
            ("tea in 20min", "tea | in 1200"),
            ("tea in an hour", "tea | in 3600"),
            ("tea in half an hour", "tea | in 1800"),
            ("tea in two hours", "tea | in 7200"),
            ("in 3 days 18:00 bins", "bins | 2027-1-2 18:00"),
            ("in 2 weeks bins", "bins | 2027-1-13 9:00"),
            ("in 2 months bins", "bins | 2027-2-28 9:00"),
            // words that only look like a time
            ("sun cream 6pm", "sun cream | 2026-12-30 18:00"),
            ("buy 6 eggs tomorrow", "buy 6 eggs | 2026-12-31 9:00"),
            ("meet at school 6pm", "meet at school | 2026-12-30 18:00"),
            ("move the 7pm call 6pm", "move the call 6pm | 2026-12-30 19:00"),
            ("gate 5a 18:00", "gate 5a | 2026-12-30 18:00"),
            // not yet one
            ("", "Empty"),
            ("   ", "Empty"),
            ("call mom", "NoTime"),
            ("call mom today", "NoTime"),
            ("6pm", "NoText"),
            ("today 9am call", "Past"),
            ("2026-12-29 call", "Past"),
            ("2026-13-40 call", "NoTime"),
            ("call 25:00", "NoTime"),
            ("call 13pm", "NoTime"),
        ] {
            assert_eq!(read_at(line, NOW, true), meant, "{line:?}");
        }
        // where the clock has AM and PM, "6:30" may be either; "06:30" is the morning's
        assert_eq!(read_at("run 6:30", NOW, false), "run | 2026-12-30 18:30");
        assert_eq!(read_at("run 6:30", NOW, true), "run | 2026-12-31 6:30");
        assert_eq!(read_at("run 06:30", NOW, false), "run | 2026-12-31 6:30");
        assert_eq!(read_at("run 13:30", NOW, false), "run | 2026-12-30 13:30");
    }

    #[test]
    fn no_line_stops_the_panel() {
        // every line of up to four of these words, at the turn of a year and on a leap day
        let words = [
            "at", "in", "on", "the", "next", "this", "6", "31", "29", "99999", "pm", "6pm", ":", "12:", "fri", "feb", "5th", "a", "day",
            "week", "é", "0", "tomorrow", "midnight", "--", "half", "an",
        ];
        for now in [((2026, 12, 31), 1439), ((2028, 2, 29), 0)] {
            for a in words {
                for b in words {
                    for c in words {
                        for d in ["", "hours", "2027"] {
                            if let Ok((text, When::At(day, minute))) = understand(&format!("{a} {b} {c} {d}"), now, true) {
                                assert!(!text.is_empty() && minute < 1440 && (day, minute) > now, "{a} {b} {c} {d}");
                            }
                        }
                    }
                }
            }
        }
    }

    fn at(day: Day, h: u32, m: u32) -> i64 {
        clock::at(day, h * 60 + m)
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ygg-reminders-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn typed(r: &mut Reminders, line: &str, now: i64) {
        for c in line.chars() {
            r.key(30, &c.to_string(), now, true);
        }
    }

    #[test]
    fn times_are_said_as_people_say_them() {
        let now = at((2026, 12, 30), 13, 20);
        let says = |day, h24| said(at(day, 18, 0), now, h24);
        assert_eq!(says((2026, 12, 30), true), "Today, 18:00");
        assert_eq!(says((2026, 12, 31), false), "Tomorrow, 6:00 PM");
        assert_eq!(says((2026, 12, 29), true), "Yesterday, 18:00");
        assert_eq!(says((2027, 1, 1), true), "Fri, Jan 1 2027, 18:00");
        assert_eq!(said(at((2026, 1, 9), 9, 5), at((2026, 1, 5), 0, 0), true), "Fri, Jan 9, 09:05");
        // back and forth through the wall clock, and "24:00"
        for h in 0..24 {
            assert_eq!(clock::local_minute(at((2026, 8, 6), h, 59)), ((2026, 8, 6), h * 60 + 59));
        }
    }

    #[test]
    fn a_reminder_is_typed_kept_changed_and_removed_with_the_keyboard() {
        let dir = folder("keys");
        let now = at((2026, 12, 30), 13, 20);
        let mut r = Reminders::load(dir.join("state/reminders.json"));
        assert_eq!(r.key(fylgja::RIGHT, "", now, true), Key::Not, "the arrows still move along the titles");
        assert_eq!(r.key(fylgja::SPACE, " ", now, true), Key::Not, "Space still opens a section");
        typed(&mut r, "dentist 18:00", now);
        assert!(r.typing());
        assert_eq!(words(&r, now, true).0, "Today, 18:00: dentist");
        assert!(r.all().is_empty(), "shown before it is kept");
        r.key(ENTER, "\r", now, true);
        assert_eq!(r.all(), [Reminder { id: 1, text: "dentist".into(), at: at((2026, 12, 30), 18, 0) }]);
        assert!(r.line.is_empty() && r.typing(), "ready for the next one");
        typed(&mut r, "call mom", now);
        r.key(ENTER, "\r", now, true);
        assert_eq!((r.all().len(), r.line.as_str()), (1, "call mom"), "without a time nothing is kept, and nothing lost");
        assert_eq!(words(&r, now, true).0, Not::NoTime.words());
        typed(&mut r, " 15:00", now);
        r.key(ENTER, "\r", now, true);
        assert_eq!(r.next(), Some(at((2026, 12, 30), 15, 0)), "the first to come first");
        // a new start of the panel has the same ones
        assert_eq!(Reminders::load(dir.join("state/reminders.json")).all(), r.all());
        // changed: down to the second, Enter, another time in the line
        r.key(DOWN, "", now, true);
        r.key(DOWN, "", now, true);
        assert_eq!(r.on, Some(On::Row(1)));
        r.key(ENTER, "\r", now, true);
        assert_eq!((r.line.as_str(), r.changes), ("2026-12-30 18:00 dentist", Some(1)));
        typed(&mut r, " with x-rays at 7pm", now);
        r.key(ENTER, "\r", now, true);
        assert_eq!(r.all()[1], Reminder { id: 1, text: "dentist with x-rays at 7pm".into(), at: at((2026, 12, 30), 18, 0) });
        assert_eq!(r.changes, None);
        // Escape gives a change up, then the field
        r.change(1);
        r.key(ESC, "", now, true);
        assert_eq!((r.line.as_str(), r.changes, r.typing()), ("", None, true));
        assert_eq!((r.key(ESC, "", now, true), r.on), (Key::Title, None));
        // removed: the keyboard is on the one that is left, then in the field
        r.on = Some(On::Row(2));
        r.key(DELETE, "", now, true);
        assert_eq!((r.all().len(), r.on), (1, Some(On::Row(1))));
        r.key(DELETE, "", now, true);
        assert_eq!((r.all().len(), r.on), (0, Some(On::Field)));
        assert_eq!(Reminders::load(dir.join("state/reminders.json")).all(), []);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_is_told_of_once_also_when_its_time_passed_meanwhile() {
        let dir = folder("due");
        let file = dir.join("reminders.json");
        let now = at((2026, 12, 30), 13, 20);
        let mut r = Reminders::load(file.clone());
        for (text, h) in [("a", 14), ("b", 15), ("c", 16)] {
            r.add(text.into(), at((2026, 12, 30), h, 0));
        }
        assert!(r.due(now).is_empty() && r.due(at((2026, 12, 30), 13, 59)).is_empty());
        assert_eq!(r.next(), Some(at((2026, 12, 30), 14, 0)));
        let due = r.due(at((2026, 12, 30), 14, 0));
        assert_eq!(due.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["a"]);
        r.told();
        let on_time = notice(&due[0], due[0].at + 1, true);
        assert_eq!((on_time.summary.as_str(), on_time.body.as_str(), on_time.urgency), ("a", "", 1));
        assert!(is_one(&on_time) && on_time.asks.is_some(), "it stays until it is answered");
        // the computer was off until the next day
        let next_day = at((2026, 12, 31), 8, 0);
        let mut r = Reminders::load(file.clone());
        let due = r.due(next_day);
        assert_eq!(due.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(notice(&due[0], next_day, true).body, "This was for yesterday, 15:00.");
        assert_eq!(notice(&due[0], due[0].at + 600, true).body, "This was for 15:00.");
        r.told();
        let mut r = Reminders::load(file);
        assert!(r.due(next_day).is_empty() && r.next().is_none());
        // "In 10 minutes"
        r.again("b".into(), next_day);
        assert_eq!(r.next(), Some(next_day + 600));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_read_is_put_aside_and_one_that_cannot_be_written_is_said() {
        let dir = folder("broken");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("reminders.json");
        std::fs::write(&file, "[{\"id\": 1, \"te").unwrap();
        let mut r = Reminders::load(file.clone());
        assert!(r.all().is_empty());
        assert_eq!(std::fs::read_to_string(dir.join("reminders.json.broken")).unwrap(), "[{\"id\": 1, \"te");
        let now = at((2026, 12, 30), 13, 20);
        r.add("a".into(), now + 60);
        assert!(!r.unsaved);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "nobody else reads them");
        // (a folder in its place: not even root can write there)
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("x")).unwrap();
        r.add("b".into(), now + 90);
        assert!(r.unsaved && words(&r, now, true).1);
        assert_eq!(r.all().len(), 2, "still told of while the panel runs");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_card_shows_five_at_a_time() {
        let dir = folder("pages");
        let now = at((2026, 12, 30), 13, 20);
        let mut r = Reminders::load(dir.join("reminders.json"));
        assert_eq!((r.pages(), r.shown().len()), (1, 0));
        let empty = height(&r);
        for i in 0..11 {
            r.add(format!("n{i}"), now + 60 * (i + 1));
        }
        assert_eq!((r.pages(), r.page(), r.shown().len()), (3, 2, 1), "the page with the new one");
        assert!(height(&r) > empty);
        r.remove(11);
        assert_eq!((r.pages(), r.page(), r.shown().len()), (2, 1, 5));
        // a row that was due while the keyboard was on it
        r.on = Some(On::Row(1));
        r.change(1);
        r.on = Some(On::Row(1));
        r.due(now + 60);
        r.told();
        assert_eq!((r.on, r.changes), (Some(On::Field), None));
        assert!(!r.line.is_empty(), "what was typed is not lost");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
