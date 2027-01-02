//! Room for the sign-in. Each design says where its parts go (`Sheet`). Where they lie on each other, on the login screen's power buttons
//! or on its drop-downs, or leave the picture, as they do with large text on a small screen, they go one under the other into the largest
//! part of the picture that is free (`Stack`): closer together and a little smaller first, then without what is only for show,
//! and much smaller only after that.

use super::{at_widest, fitting, power_layout, power_reach, power_scale, Area, PowerButton, Said, Scene, Side, Words, BLACK, POWER_GAP};
use crate::draw;
use crate::osk;

/// What the login screen says while a power button asks, one of the longest lines under the field; and the lock's longest.
const ASKS: &str = "Shut down now? Click again or press Enter to confirm, or Esc to cancel";
const WRONG: &str = "Wrong password. Wait 9999 s";

/// Letters smaller than this are hard to read.
pub const LEAST: f32 = 12.0;
/// From one line of a name to the next, in letter sizes.
const NEXT: f32 = 1.2;
/// The room kept to the picture's edges.
pub const EDGE: f32 = 20.0;

/// The line under the field as it may be at its longest.
pub fn longest(s: &Scene) -> &'static str {
    if s.power.is_empty() {
        WRONG
    } else {
        ASKS
    }
}

fn meet(a: Area, b: Area) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Where a design puts what it writes and shows.
pub struct Sheet<'a> {
    /// The clock and the date, when they stand with the rest of it.
    pub clock: Vec<Words<'a>>,
    /// The greeting and the name.
    pub names: Vec<Words<'a>>,
    /// The picture of the account: its middle and how far it reaches from there.
    pub face: Option<(f32, f32, f32)>,
    pub logo: Option<Area>,
    pub field: Area,
    pub said: Said,
}

impl Sheet<'_> {
    /// From the uppermost line, or the field, down to the field's lower edge.
    pub fn column(&self) -> (f32, f32) {
        let top = self.clock.iter().chain(&self.names).map(|l| l.cy - l.size * 10.0 / 17.0).fold(self.field.1, f32::min);
        (top, self.field.1 + self.field.3)
    }

    /// What is said can be longer than `longest` (a session with a long name): it ends before the keyboard's button and the power
    /// buttons where it stands beside them.
    pub fn keep_apart(&mut self, s: &Scene, room: &Room) {
        let (x, y, long, high) = self.said.at_longest(s);
        let from = if let Side::Left(x) = self.said.at { x } else { self.said.from };
        let button = osk::button_rect(self.field, room.size.0, s.look.text);
        let power = room.power.map(|(x, y)| (x, y, f32::INFINITY, f32::INFINITY));
        let beside = [Some(button), power].into_iter().flatten().filter(|b| b.1 < y + high && y < b.1 + b.3);
        let end = beside.map(|b| b.0 - POWER_GAP).fold(from + self.said.room, f32::min);
        self.said.room = end.max(x + long) - from;
    }

    /// Everything of it with the keyboard's button, in a picture `w` wide.
    pub fn parts(&self, s: &Scene, w: f32) -> Vec<Area> {
        let face = self.face.map(|(x, y, r)| (x - r, y - r, 2.0 * r, 2.0 * r));
        let said = self.said.at_longest(s);
        let button = osk::button_rect(self.field, w, s.look.text);
        // (the clock as wide as any time is, so that nothing moves with the minute)
        let clock = self.clock.iter().map(|l| {
            let (x, y, wide, high) = l.letters();
            let widest = draw::text_width(l.font, l.size, &at_widest(l.font, l.text));
            let middle = matches!(self.said.at, Side::Middle(_));
            (if middle { x - (widest - wide) / 2.0 } else { x }, y, widest, high)
        });
        clock.chain(self.names.iter().map(Words::letters)).chain(face).chain(self.logo).chain([self.field, button, said]).collect()
    }
}

impl Said {
    /// Where one line reaches, when it says the longest there is.
    fn at_longest(&self, s: &Scene) -> Area {
        let (font, text) = (&s.fonts.regular, longest(s));
        let size = fitting(font, self.size, text, self.room).max(LEAST.min(self.size));
        let long = draw::text_width(font, size, text);
        let x = match self.at {
            Side::Left(x) => x,
            Side::Middle(cx) => cx - long / 2.0,
        };
        // (as high as a shorter one, which is in its full size)
        let (_, y, _, high) = Words { font, size: self.size, x, cy: self.cy, ink: BLACK, text, least: 0.0 }.letters();
        (x, y, long, high)
    }
}

/// A picture with what the login screen has in two of its corners: from where on to the right and down the power buttons are, and how far
/// to the right and down the drop-downs reach.
pub struct Room {
    size: (f32, f32),
    power: Option<(f32, f32)>,
    drops: Option<(f32, f32)>,
}

impl Room {
    pub fn of(s: &Scene, w: f32, h: f32) -> Room {
        // (`power_reach` keeps a gap to them)
        let power = power_reach(s, w, h).map(|(x, y)| (x + POWER_GAP, y + POWER_GAP));
        Room { size: (w, h), power, drops: (s.drops.1 > 0.0).then_some(s.drops) }
    }

    /// With the power buttons as they are now: a design that makes room for a question only while it is asked.
    pub fn now(&self, s: &Scene) -> Room {
        let (w, h) = self.size;
        let labels: Vec<&str> = s.power.iter().map(PowerButton::says).collect();
        let first = power_layout(s.fonts, w, h, &labels, power_scale(&s.look)).first().map(|b| (b.0, b.1));
        Room { power: first, ..*self }
    }

    /// All of it is in the picture, and in neither corner.
    fn free(&self, a: Area) -> bool {
        let inside = a.0 >= 0.0 && a.1 >= 0.0 && a.0 + a.2 <= self.size.0 && a.1 + a.3 <= self.size.1;
        inside && self.power.is_none_or(|(x, y)| a.0 + a.2 <= x || a.1 + a.3 <= y) && self.drops.is_none_or(|(x, y)| a.0 >= x || a.1 >= y)
    }

    /// It is free, and on none of these.
    pub fn fits(&self, a: Area, others: &[Area]) -> bool {
        self.free(a) && others.iter().all(|b| !meet(a, *b))
    }

    /// Nothing of it lies on anything else. (Bigger text is no smaller anywhere than reads well, either.)
    pub fn holds(&self, s: &Scene, sheet: &Sheet) -> bool {
        let parts = sheet.parts(s, self.size.0);
        let small = |l: &Words| l.size < LEAST && !l.text.is_empty();
        let said = &sheet.said;
        let said = fitting(&s.fonts.regular, said.size, longest(s), said.room) >= said.size.min(LEAST);
        said && parts.iter().enumerate().all(|(i, a)| self.fits(*a, &parts[i + 1..]))
            && (s.look.text <= 1.0 || !sheet.clock.iter().chain(&sheet.names).any(small))
    }

    /// How low something from `from` to `to` can reach, and how high, for the corners' sake.
    pub fn floor(&self, to: f32) -> f32 {
        self.power.filter(|p| to > p.0).map_or(self.size.1, |p| p.1 - POWER_GAP)
    }
    pub fn ceiling(&self, from: f32) -> f32 {
        self.drops.filter(|d| from < d.0).map_or(0.0, |d| d.1 + POWER_GAP)
    }

    /// The largest free parts of `within`: each corner is left out to its side, or above or below.
    fn rooms(&self, (x, y, w, h): Area) -> Vec<Area> {
        let all = (x.max(EDGE), y.max(EDGE / 2.0), (x + w).min(self.size.0 - EDGE), (y + h).min(self.size.1 - EDGE / 2.0));
        let mut rooms = vec![all];
        if let Some((dx, dy)) = self.drops {
            let split = |r: (f32, f32, f32, f32)| [(r.0.max(dx + POWER_GAP), r.1, r.2, r.3), (r.0, r.1.max(dy + POWER_GAP), r.2, r.3)];
            rooms = rooms.into_iter().flat_map(split).collect();
        }
        if let Some((px, py)) = self.power {
            let split = |r: (f32, f32, f32, f32)| [(r.0, r.1, r.2, r.3.min(py - POWER_GAP)), (r.0, r.1, r.2.min(px - POWER_GAP), r.3)];
            rooms = rooms.into_iter().flat_map(split).collect();
        }
        rooms.into_iter().map(|(x0, y0, x1, y1)| (x0, y0, x1 - x0, y1 - y0)).filter(|r| r.2 > 0.0 && r.3 > 0.0).collect()
    }
}

/// What a row above the field is. In the order in which they are left out.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// The account's picture, or the logo.
    Picture,
    Greeting,
    Clock,
    Name,
}

pub struct Row<'a> {
    pub kind: Kind,
    /// How much of the height it takes, with the gap to the next.
    pub high: f32,
    /// What is written in it, its place not yet known; None: a picture.
    pub line: Option<Words<'a>>,
}

/// The parts of a sign-in from top to bottom, in their size at the usual text. The clock's rows do not grow with the text.
pub struct Stack<'a> {
    pub rows: Vec<Row<'a>>,
    /// The field's width and height.
    pub field: (f32, f32),
    pub text: f32,
    /// As much bigger as the text is wanted.
    pub scale: f32,
    /// Where the design has the field by itself (its left end, or its middle), and its upper edge.
    pub near: (Side, f32),
}

/// How a name is written that is too long to be read in one line.
#[derive(Clone, Copy, PartialEq)]
enum Name {
    OneLine,
    TwoLines,
    /// In one line, as small as it has to be.
    Small,
}

/// A name in two lines, as even as its words allow; None: it is one word.
fn halves<'a>(font: &ab_glyph::FontVec, name: &'a str) -> Option<[&'a str; 2]> {
    let wide = |lines: &[&str; 2]| lines.iter().map(|l| draw::text_width(font, 100.0, l)).fold(0.0, f32::max);
    let all = name.match_indices(' ').map(|(i, _)| [name[..i].trim_end(), name[i..].trim_start()]);
    all.filter(|lines| lines.iter().all(|l| !l.is_empty())).min_by(|a, b| wide(a).total_cmp(&wide(b)))
}

/// A name's two lines and their size, `scale` times its own or as much smaller as they have to be.
fn in_two<'a>(name: &Words<'a>, scale: f32, across: f32) -> Option<(f32, [&'a str; 2])> {
    let lines = halves(name.font, name.text)?;
    Some((lines.iter().fold(name.size * scale, |size, text| fitting(name.font, size, text, across)), lines))
}

/// A stack in one of the free parts of the picture.
struct Fit {
    name: Name,
    room: Area,
    scale: f32,
    clock: f32,
    two: bool,
    /// Between the clock and what is under it, where there is room to spare.
    air: f32,
    high: f32,
}

/// From left to right in such a part: where the field begins, its middle where the rest stands in the middle over it, and its width.
struct Across {
    left: f32,
    middle: Option<f32>,
    wide: f32,
    /// What is written over the field is no wider than this.
    across: f32,
}

impl<'a> Stack<'a> {
    /// Where its parts go within a part of the picture; None: there is no room for even the field and what is said.
    pub fn put(mut self, s: &Scene, within: Area, room: &Room) -> Option<Sheet<'a>> {
        // (a row of little text can be left out before the text gets smaller than this; and the picture and the greeting before the
        // clock with the date gets much smaller)
        let least = |next: Option<Kind>| if next == Some(Kind::Name) { 0.75 } else { (self.scale * 0.85).max(1.0) };
        let rooms = room.rooms(within);
        // (where it is too long for all of them it gets as small as it has to)
        let can = |name: &Name| rooms.iter().any(|r| self.names_fit(s, self.scale, *r, *name));
        let mut name = [Name::OneLine, Name::TwoLines].into_iter().find(can).unwrap_or(Name::Small);
        let fit = loop {
            let fits = rooms.iter().filter_map(|r| self.fit(s, *r, name));
            let best = fits.reduce(|a, b| {
                // (of two as good the one that is nearer to the design's own place)
                let away = |f: &Fit| (f.room.1 - self.near.1).max(self.near.1 - f.room.1 - f.room.3).max(0.0);
                let same = (b.scale - a.scale).abs() <= 0.01;
                if (same && away(&b) < away(&a)) || (!same && b.scale > a.scale) {
                    b
                } else {
                    a
                }
            });
            let next = self.rows.iter().map(|r| r.kind).min();
            match (best, next) {
                (Some(fit), _) if fit.scale >= least(next) && (fit.clock >= 0.75 || next >= Some(Kind::Clock)) => break fit,
                (best, None) => break best?,
                // (a name in two lines is better than one that is hard to read, and that is better than none)
                (_, Some(Kind::Name)) if name == Name::OneLine => name = Name::TwoLines,
                (_, Some(Kind::Name)) if name == Name::TwoLines => name = Name::Small,
                (_, Some(kind)) => self.rows.retain(|r| r.kind != kind),
            }
        };
        Some(self.place(s, fit))
    }

    /// The button beside the field takes this.
    fn button(&self, s: &Scene, scale: f32) -> f32 {
        let high = self.field.1 * scale;
        let b = osk::button_rect((0.0, 0.0, 0.0, high), f32::INFINITY, s.look.text);
        b.0 + b.2
    }

    /// Under the field: the gap, and one line or two.
    fn said(&self, scale: f32, two: bool) -> f32 {
        self.text * scale * if two { 3.1 } else { 1.9 }
    }

    /// The name can be read in this part of the picture: a long one gets smaller than the rest, down to `LEAST`.
    fn names_fit(&self, s: &Scene, scale: f32, room: Area, name: Name) -> bool {
        let across = self.across(s, scale, room).across;
        let fits = |l: &Words, text: &str| draw::text_width(l.font, LEAST.min(l.size * scale), text) <= across;
        self.names().all(|l| match name {
            Name::OneLine => fits(l, l.text),
            Name::TwoLines => halves(l.font, l.text).is_some_and(|lines| lines.iter().all(|text| fits(l, text))),
            Name::Small => true,
        })
    }

    fn names(&self) -> impl Iterator<Item = &Words<'a>> {
        self.rows.iter().filter(|r| r.kind == Kind::Name).filter_map(|r| r.line.as_ref())
    }

    /// The second line of a name takes this.
    fn second(&self, s: &Scene, scale: f32, room: Area, name: Name) -> f32 {
        if name != Name::TwoLines {
            return 0.0;
        }
        let across = self.across(s, scale, room).across;
        self.names().filter_map(|l| in_two(l, scale, across)).map(|(size, _)| NEXT * size).sum()
    }

    /// Only where the name can be written like this.
    fn fit(&self, s: &Scene, room: Area, name: Name) -> Option<Fit> {
        let high = |clock: bool| self.rows.iter().filter(|r| (r.kind == Kind::Clock) == clock).map(|r| r.high).sum::<f32>();
        let (clock, others) = (high(true), high(false));
        // the clock gets smaller, down to half its size, as long as the date can be read
        let dates = self.rows.iter().filter(|r| r.kind == Kind::Clock).filter_map(|r| r.line.as_ref()).map(|l| LEAST / l.size);
        let half = dates.fold(0.5, f32::max).min(1.0);
        let long = draw::text_width(&s.fonts.regular, self.text, longest(s));
        let mut scale = self.scale;
        while scale >= 0.4 {
            let two = long * scale > room.2;
            let rest = (others + self.field.1) * scale + self.said(scale, two) + self.second(s, scale, room, name);
            let wide = (self.field.0.min(170.0) * scale) + self.button(s, scale);
            if rest + half * clock <= room.3 && wide <= room.2 && self.names_fit(s, scale, room, name) {
                let of_clock = if clock > 0.0 { ((room.3 - rest) / clock).min(1.0) } else { 1.0 };
                let high = rest + of_clock * clock;
                let air = if clock > 0.0 { (room.3 - high).min(0.5 * self.field.1 * scale) } else { 0.0 };
                return Some(Fit { name, room, scale, clock: of_clock, two, air, high: high + air });
            }
            scale -= 0.02;
        }
        None
    }

    /// Where the field goes from left to right, as near as can be to where the design has it, at `scale` in a part of the picture.
    fn across(&self, s: &Scene, scale: f32, (x, _, w, _): Area) -> Across {
        let button = self.button(s, scale);
        let wide = (self.field.0 * scale).min(w - button);
        let (left, middle) = match self.near.0 {
            Side::Left(at) => (at.min(x + w - wide - button).max(x), None),
            Side::Middle(at) => {
                let cx = at.min(x + w - button - wide / 2.0).max(x + wide / 2.0);
                (cx - wide / 2.0, Some(cx))
            }
        };
        Across { left, middle, wide, across: middle.map_or(x + w - left, |cx| 2.0 * (cx - x).min(x + w - cx)) }
    }

    fn place(self, s: &Scene, fit: Fit) -> Sheet<'a> {
        let (k, (x, y, w, h)) = (fit.scale, fit.room);
        let Across { left, middle, wide, across } = self.across(s, k, fit.room);
        let high = self.field.1 * k;
        let said = self.said(k, fit.two);
        // as near as can be to where the design has it
        let above = fit.high - high - said;
        let top = (self.near.1 - above).min(y + h - fit.high).max(y);
        let (mut clock, mut names, mut picture, mut at) = (vec![], vec![], None, top);
        let mut air = fit.air;
        for row in self.rows {
            if !clock.is_empty() && row.kind != Kind::Clock {
                at += std::mem::take(&mut air);
            }
            let scale = if row.kind == Kind::Clock { fit.clock } else { k };
            let high = row.high * scale;
            let two = row.line.as_ref().filter(|_| row.kind == Kind::Name && fit.name == Name::TwoLines);
            if let Some((line, (size, lines))) = two.and_then(|l| Some((l, in_two(l, scale, across)?))) {
                for (i, text) in lines.into_iter().enumerate() {
                    let x = middle.map_or(left, |cx| cx - draw::text_width(line.font, size, text) / 2.0);
                    names.push(Words { size, x, cy: at + high / 2.0 + i as f32 * NEXT * size, text, ..line.clone() });
                }
                at += high + NEXT * size;
                continue;
            }
            match row.line {
                Some(line) => {
                    // (the clock does not change its size with the minute)
                    let widest = if row.kind == Kind::Clock { at_widest(line.font, line.text) } else { line.text.into() };
                    let size = fitting(line.font, line.size * scale, &widest, across);
                    let x = middle.map_or(left, |cx| cx - draw::text_width(line.font, size, line.text) / 2.0);
                    let line = Words { size, x, cy: at + high / 2.0, ..line };
                    if row.kind == Kind::Clock { &mut clock } else { &mut names }.push(line);
                }
                None => picture = Some((left, at, high)),
            }
            at += high;
        }
        at += air;
        // (a picture is as high as its row, but for the gap)
        let face = picture.map(|(left, at, high)| {
            let r = high * 0.43;
            (middle.unwrap_or(left + r), at + r, r)
        });
        let field = (left, at, wide, high);
        let said = Said {
            at: middle.map_or(Side::Left(left), Side::Middle),
            cy: at + high + self.text * k * 1.2,
            size: self.text * k,
            from: x,
            room: x + w - if middle.is_some() { x } else { left },
            two: fit.two,
            help: false,
        };
        Sheet { clock, names, face, logo: None, field, said }
    }
}
