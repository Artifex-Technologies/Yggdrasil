//! The picture: what there is to see at a time (`Look`), drawn into a buffer of any size, and when it will next look different.

use crate::file::{Colour, Day};
use crate::sky::{self, Body, Moon, Place, EDGE, LIGHTS, MIDDLE};
use std::ops::Range;

/// The hours at which a picture can stand still.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Sunrise,
    Day,
    Sunset,
    Night,
}

impl Phase {
    /// The sun of this hour, and the clock: those of a day in March or September, when day and night are equally long, 40 degrees
    /// north. Sunrise is 1100 seconds after the sun has come up (2.7 degrees high), Sunset 700 seconds before it goes down (1.4),
    /// Day is noon and Night ten minutes to eleven.
    fn stands(self) -> (Body, f64) {
        let half_day = sky::reach(EDGE, 0.0, MIDDLE.latitude());
        // (240 seconds are a degree)
        let hour = match self {
            Phase::Sunrise => 1100.0 / 240.0 - half_day,
            Phase::Day => 0.0,
            Phase::Sunset => half_day - 700.0 / 240.0,
            Phase::Night => (22.0 + 50.0 / 60.0 - 12.0) * 15.0,
        };
        (Body { height: sky::height(MIDDLE.latitude(), 0.0, hour), hour, declination: 0.0 }, 12.0 + hour / 15.0)
    }
}

/// Which part of the enlarged picture is drawn, and into what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    /// How many points of the buffer each point of the picture takes in each direction.
    pub scale: usize,
    /// The first column and row of the enlarged picture that is drawn, and how many are, counted in the buffer's points.
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
    /// How many bytes lie between the beginnings of two rows of the buffer.
    pub stride: usize,
}

impl View {
    /// Into a buffer that is as wide as what is drawn. (For a part of a larger buffer: its `stride`, and the buffer from the
    /// first point on.)
    pub fn new(scale: usize, left: usize, top: usize, width: usize, height: usize) -> View {
        View { scale, left, top, width, height, stride: width.saturating_mul(4) }
    }

    fn check(&self, (w, h): (usize, usize), room: usize) -> Result<(), String> {
        let inside = |from: usize, length: usize, all: usize| Some(from.checked_add(length)? <= all.checked_mul(self.scale)?);
        if self.scale == 0 || inside(self.left, self.width, w) != Some(true) || inside(self.top, self.height, h) != Some(true) {
            return Err(format!("{self:?} lies outside of a picture of {w} x {h} points"));
        }
        // (the last row need not be a whole stride long)
        let needs = || self.stride.checked_mul(self.height.saturating_sub(1))?.checked_add(self.width.checked_mul(4)?);
        if self.stride / 4 < self.width || needs().is_none_or(|n| n > room) {
            return Err(format!("{self:?} has no room in {room} bytes"));
        }
        Ok(())
    }
}

/// What there is to see at a time.
#[derive(Clone, Debug)]
pub struct Look {
    scene: Scene,
    /// The mixed colours, blue, green, red and alpha.
    colours: Vec<[u8; 4]>,
}

#[derive(Clone, Debug)]
struct Scene {
    weights: [f64; LIGHTS],
    /// Which groups of lamps burn.
    lamps: Vec<bool>,
    sun: Option<Disc>,
    moon: Option<Disc>,
}

impl Look {
    /// Whether every point is the same.
    fn same(&self, other: &Look) -> bool {
        let (a, b) = (&self.scene, &other.scene);
        a.lamps == b.lamps && a.sun == b.sun && a.moon == b.moon && self.colours == other.colours
    }
}

/// From how many steps of 255 on a colour looks different: one is less than anybody sees.
const SEEN: f64 = 2.0;

impl Day {
    /// What there is to see at `time` (seconds since 1970) in this place, where the clock is `hours` ahead of UTC (behind it:
    /// below 0). The clock is for the lamps alone; sun and moon go by time and place.
    pub fn look(&self, time: i64, at: Place, hours: f64) -> Look {
        self.mixed(self.scene_at(time, at, hours))
    }

    /// What there is to see in a picture that stays at one hour: its light, its lamps and the sun where it stands then. There is no
    /// moon in it, because the moon's phase belongs to a day.
    pub fn still(&self, phase: Phase) -> Look {
        let (sun, clock) = phase.stands();
        self.mixed(self.scene(sun, None, MIDDLE, clock))
    }

    /// Draws the picture of a time as `paint` does, when it is another than the one in `shown`; says whether it has. `shown` belongs
    /// to one buffer (None: nothing of this picture is in it yet).
    #[allow(clippy::too_many_arguments)]
    pub fn frame(&self, time: i64, at: Place, hours: f64, view: &View, out: &mut [u8], shown: &mut Option<Look>) -> Result<bool, String> {
        let look = self.look(time, at, hours);
        if shown.as_ref().is_some_and(|s| s.same(&look)) {
            return Ok(false);
        }
        self.paint(&look, view, out)?;
        *shown = Some(look);
        Ok(true)
    }

    /// Draws a part of the enlarged picture into rows of blue, green, red and alpha (always 255).
    pub fn paint(&self, look: &Look, view: &View, out: &mut [u8]) -> Result<(), String> {
        if (look.colours.len(), look.scene.lamps.len()) != (self.colours.len(), self.head.groups.len()) {
            return Err("this look belongs to another picture".into());
        }
        view.check(self.size(), out.len())?;
        if view.width == 0 || view.height == 0 {
            return Ok(());
        }
        let View { scale, left, top, width, height, stride } = *view;
        let columns = left / scale..(left + width).div_ceil(scale);
        let mut row = vec![[0; 4]; columns.len()];
        let mut light = vec![];
        for y in top / scale..(top + height).div_ceil(scale) {
            self.row(look, y, &columns, &mut row, &mut light);
            let first = (y * scale).max(top) - top;
            let last = ((y + 1) * scale).min(top + height) - top;
            let begin = first * stride;
            let mut rest = &mut out[begin..begin + width * 4];
            for (x, point) in columns.clone().zip(&row) {
                let times = ((x + 1) * scale).min(left + width) - (x * scale).max(left);
                let (here, after) = rest.split_at_mut(times * 4);
                here.as_chunks_mut::<4>().0.fill(*point);
                rest = after;
            }
            for next in first + 1..last {
                out.copy_within(begin..begin + width * 4, next * stride);
            }
        }
        Ok(())
    }

    /// When to look again: the first minute, counted from `time`, at which the picture looks different, and an hour later at most.
    /// It does when a group of lamps goes on or off, when a colour has moved by two steps of 255 or more, and when the sun or the
    /// moon has come, gone, or moved by one of the picture's points. `hours` is taken as it is now: a clock that changes in between
    /// is seen at the next look.
    pub fn next(&self, time: i64, at: Place, hours: f64) -> i64 {
        let now = self.look(time, at, hours);
        let minute = |m: i64| time.saturating_add(m * 60);
        (1..60).map(minute).find(|t| self.other(&now, &self.scene_at(*t, at, hours))).unwrap_or(minute(60))
    }

    /// Whether anybody sees that this is another scene.
    fn other(&self, look: &Look, scene: &Scene) -> bool {
        let was = &look.scene;
        if was.lamps != scene.lamps || moved(&was.sun, &scene.sun) || moved(&was.moon, &scene.moon) {
            return true;
        }
        let lights = present(&scene.weights);
        was.weights != scene.weights
            && look.colours.iter().zip(&self.colours).any(|(was, colour)| {
                let is = mix(colour, &lights);
                was.iter().zip(is).any(|(a, b)| a.abs_diff(b) as f64 >= SEEN)
            })
    }

    fn mixed(&self, scene: Scene) -> Look {
        let lights = present(&scene.weights);
        Look { colours: self.colours.iter().map(|c| mix(c, &lights)).collect(), scene }
    }

    fn scene_at(&self, time: i64, at: Place, hours: f64) -> Scene {
        let hours = if hours.is_finite() { hours } else { 0.0 };
        self.scene(sky::sun(time, at), Some(sky::moon(time, at)), at, (time as f64 / 3600.0 + hours).rem_euclid(24.0))
    }

    fn scene(&self, sun: Body, moon: Option<Moon>, at: Place, clock: f64) -> Scene {
        let lamps = self.head.groups.iter().map(|g| {
            let late = g.off.is_none_or(|off| if clock >= 12.0 { clock < off } else { clock + 24.0 < off });
            if sun.hour > 0.0 {
                sun.height < g.on && late
            } else {
                sun.height < g.out && (late || g.early.is_some_and(|early| (early..12.0).contains(&clock)))
            }
        });
        let lamps = lamps.collect();
        Scene { weights: sky::weights(&sun, at), lamps, sun: self.sun(&sun, at), moon: moon.and_then(|m| self.moon(&m, &sun, at)) }
    }

    /// The sun, as long as something of it is in the picture.
    fn sun(&self, sun: &Body, at: Place) -> Option<Disc> {
        if sun.height <= -3.0 {
            return None;
        }
        let head = &self.head;
        let low = smooth(14.0, 0.0, sun.height);
        let evening = (0.5 + sun.hour / 24.0).clamp(0.0, 1.0);
        let morning = colour(head.lowsun, [255, 180, 94]);
        let sunset = head.lowset.map_or(morning, |c| c.0);
        let noon = colour(None, [255, 251, 230]);
        let colour = std::array::from_fn(|c| noon[c] * (1.0 - low) + (morning[c] * (1.0 - evening) + sunset[c] * evening) * low);
        let halo = head.disc * (5.0 + 2.0 * low);
        self.disc(sun, at, Disc { radius: head.disc, colour, cover: 1.0, halo, glow: 0.55, glow_colour: colour, ..Disc::default() })
    }

    /// The moon, as long as something of it is in the picture: by day it is not, and in the dusk it is only light on top of the sky.
    fn moon(&self, moon: &Moon, sun: &Body, at: Place) -> Option<Disc> {
        let dark = smooth(4.0, -7.0, sun.height);
        if moon.body.height <= -4.0 || dark <= 0.0 {
            return None;
        }
        let head = &self.head;
        let north = at.latitude() >= 0.0;
        let full = 1.0 - (2.0 * moon.age - 1.0).abs();
        let radius = head.moon;
        let colour = colour(head.mooncolour, [238, 243, 223]);
        let face = Face {
            lit: if (moon.age < 0.5) == north { 1.0 } else { -1.0 },
            edge: (2.0 * std::f64::consts::PI * moon.age).cos(),
            up: if north { 1.0 } else { -1.0 },
        };
        let glow_colour = head.moonhalo.map_or(colour, |c| c.0);
        let glow = 0.42 * dark * full * full;
        let disc = Disc { radius, colour, cover: 0.97 * dark, halo: 5.0 * radius, glow, glow_colour, face: Some(face), ..Disc::default() };
        self.disc(&moon.body, at, disc)
    }

    /// Puts it where it stands: from the point where the sun comes up to the one where it goes down, as high as its height. None when
    /// nothing of it falls into the picture.
    fn disc(&self, body: &Body, at: Place, mut disc: Disc) -> Option<Disc> {
        let head = &self.head;
        let along = (body.hour / sky::reach(EDGE, body.declination, at.latitude()).max(1.0) + 1.0) / 2.0;
        disc.x = head.rise[0] + (head.set[0] - head.rise[0]) * along;
        disc.y = head.rise[1] + (head.set[1] - head.rise[1]) * along + disc.radius - head.degree * (body.height - EDGE);
        // above the picture its glow goes with it
        disc.glow *= (1.0 + disc.y / (2.0 * disc.radius)).clamp(0.0, 1.0);
        let r = disc.reach();
        let inside = |v: f64, size: usize| v + r > 0.0 && v - r < size as f64;
        (inside(disc.x, head.w) && inside(disc.y, head.h)).then_some(disc)
    }

    /// One row of the picture. `light` is room for the points on which the moon, the sun or a lamp lies: they are worked out in full
    /// and rounded once.
    fn row(&self, look: &Look, y: usize, columns: &Range<usize>, row: &mut [[u8; 4]], light: &mut Vec<[f64; 3]>) {
        let begin = y * self.head.w;
        let here = begin + columns.start..begin + columns.end;
        for (to, point) in row.iter_mut().zip(&self.points[here.clone()]) {
            *to = look.colours[*point as usize];
        }
        let full = |c: [u8; 4]| [c[2], c[1], c[0]].map(|v| v as f64 / 255.0);
        let bytes = |c: [f64; 3]| {
            let [r, g, b] = c.map(|v| (v * 255.0 + 0.5) as u8);
            [b, g, r, 255]
        };
        // the moon, over it the sun, and the lamps over both
        let discs = [&look.scene.moon, &look.scene.sun].map(|d| d.as_ref().map(|d| (d, d.span(y, columns))));
        let discs = || discs.iter().flatten().filter(|(_, span)| !span.is_empty());
        let from = discs().map(|(_, s)| s.start).min().unwrap_or(0);
        let lit = from..discs().map(|(_, s)| s.end).max().unwrap_or(0);
        light.clear();
        light.extend(row[lit.clone()].iter().map(|c| full(*c)));
        for (disc, span) in discs() {
            let sky = &self.sky[here.clone()][span.clone()];
            disc.shine(columns.start + span.start, y, sky, &mut light[span.start - from..span.end - from]);
        }
        let lamps = &self.lamps[self.lamp_rows[y] as usize..self.lamp_rows[y + 1] as usize];
        for lamp in lamps.iter().filter(|l| columns.contains(&(l.x as usize)) && look.scene.lamps[l.group as usize]) {
            let x = lamp.x as usize - columns.start;
            let [r, g, b, cover] = self.shades[lamp.shade as usize];
            let under = if lit.contains(&x) { light[x - from] } else { full(row[x]) };
            let over = [r, g, b];
            let point = std::array::from_fn(|c| under[c] + (over[c] - under[c]) * cover);
            if lit.contains(&x) {
                light[x - from] = point;
            } else {
                row[x] = bytes(point);
            }
        }
        for (to, point) in row[lit].iter_mut().zip(light) {
            *to = bytes(*point);
        }
    }
}

/// The lights that there are something of.
fn present(weights: &[f64; LIGHTS]) -> Vec<(usize, f32)> {
    weights.iter().enumerate().filter(|(_, w)| **w > 0.0).map(|(i, w)| (i, *w as f32)).collect()
}

/// A colour in a mixture of lights, blue, green, red and alpha.
fn mix(colour: &[[f32; 3]; LIGHTS], lights: &[(usize, f32)]) -> [u8; 4] {
    let mut lab = [0.0; 3];
    for (light, weight) in lights {
        (0..3).for_each(|c| lab[c] += colour[*light][c] * weight);
    }
    let [light, a, b] = lab;
    let l = (light + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (light - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (light - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let red = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
    let green = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
    let blue = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;
    let screen = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let c = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (c * 255.0 + 0.5) as u8
    };
    [screen(blue), screen(green), screen(red), 255]
}

fn colour(named: Option<Colour>, otherwise: [u8; 3]) -> [f64; 3] {
    named.map_or(otherwise.map(|c| c as f64 / 255.0), |c| c.0)
}

/// 0 at `a`, 1 at `b`, and gently from one to the other.
fn smooth(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The sun or the moon in the picture, in its points.
#[derive(Clone, Debug, Default, PartialEq)]
struct Disc {
    x: f64,
    y: f64,
    radius: f64,
    colour: [f64; 3],
    /// How much of the sky behind it covers it: what is missing to 1 is light on top of the sky, as the moon has it by day.
    cover: f64,
    /// How far the glow around it goes, how strong it is, and its colour.
    halo: f64,
    glow: f64,
    glow_colour: [f64; 3],
    /// The moon's.
    face: Option<Face>,
}

#[derive(Clone, Debug, PartialEq)]
struct Face {
    /// The side that is lit: 1 the right one, -1 the left one.
    lit: f64,
    /// Half as wide as the ellipse that is the edge of its shadow: 1 at new moon, 0 at half, -1 at full moon.
    edge: f64,
    /// 1 as it is seen from the north, -1 from the south, where it stands on its head.
    up: f64,
}

/// Whether anybody sees that it stands elsewhere or shines in another way.
fn moved(was: &Option<Disc>, is: &Option<Disc>) -> bool {
    let (Some(a), Some(b)) = (was, is) else { return was.is_some() != is.is_some() };
    let far = |a: f64, b: f64| (a - b).abs() * 255.0 >= SEEN;
    (a.x - b.x).hypot(a.y - b.y) >= 1.0
        || far(a.cover, b.cover)
        || far(a.glow, b.glow)
        || a.colour.iter().zip(b.colour).any(|(a, b)| far(*a, b))
}

/// The moon's seas as they are seen from the north: their middle (from the moon's own, in its radii), their size, how dark they are.
const SEAS: [[f64; 5]; 10] = [
    [-0.30, -0.44, 0.36, 0.30, 1.1],
    [0.20, -0.38, 0.24, 0.22, 1.0],
    [0.40, -0.08, 0.28, 0.24, 1.1],
    [0.76, -0.30, 0.12, 0.16, 0.9],
    [0.64, 0.18, 0.17, 0.24, 0.8],
    [0.38, 0.28, 0.15, 0.14, 0.7],
    [-0.66, -0.06, 0.27, 0.50, 1.0],
    [-0.44, 0.16, 0.30, 0.24, 0.8],
    [-0.54, 0.48, 0.16, 0.15, 0.9],
    [-0.16, 0.42, 0.28, 0.20, 0.9],
];

/// How much red, green and blue a sea takes away.
const SEA: [f64; 3] = [0.24, 0.19, 0.14];

/// The pattern of 8 x 8 thresholds between 0 and 1 in which a soft edge becomes points, as in the drawings themselves.
const PATTERN: [[f64; 8]; 8] = {
    let mut p = [[0.0; 8]; 8];
    let mut i = 0;
    while i < 64 {
        let (x, y) = (i % 8, i / 8);
        let (mut v, mut bit) = (0, 0);
        while bit < 3 {
            // of four neighbours: 0 2 over 3 1
            v = 4 * v + [[0, 2], [3, 1]][y >> bit & 1][x >> bit & 1];
            bit += 1;
        }
        p[y][x] = (v as f64 + 0.5) / 64.0;
        i += 1;
    }
    p
};

impl Disc {
    /// How far from its middle there is something of it.
    fn reach(&self) -> f64 {
        if self.glow > 0.0 {
            self.halo
        } else {
            self.radius
        }
    }

    /// The part of a row it can touch, counted from the first of the columns.
    fn span(&self, y: usize, columns: &Range<usize>) -> Range<usize> {
        let away = y as f64 + 0.5 - self.y;
        let half = (self.reach() * self.reach() - away * away).max(0.0).sqrt();
        let column = |x: f64| (x.max(0.0) as usize).clamp(columns.start, columns.end) - columns.start;
        if half > 0.0 {
            column(self.x - half - 1.0)..column(self.x + half + 1.0)
        } else {
            0..0
        }
    }

    /// Lays it over the points of row `y` from column `x` on, as much as each has open sky.
    fn shine(&self, x: usize, y: usize, sky: &[u8], light: &mut [[f64; 3]]) {
        let v = y as f64 + 0.5 - self.y;
        let r = self.radius;
        // half as wide as the disc is in this row
        let half = (r * r - v * v).max(0.0).sqrt();
        for (i, (point, sky)) in light.iter_mut().zip(sky).enumerate().filter(|(_, (_, sky))| **sky > 0) {
            let u = (x + i) as f64 + 0.5 - self.x;
            let away = (u * u + v * v).sqrt();
            let threshold = PATTERN[y % 8][(x + i) % 8];
            let sky = *sky as f64 / 255.0;
            if away < r && self.face.as_ref().is_none_or(|f| u * f.lit >= f.edge * half) {
                let sea = self.face.as_ref().map_or(0.0, |f| sea(u / r * f.up, v / r * f.up, threshold));
                let share = self.cover.powf(0.6) * sky;
                for c in 0..3 {
                    // the seas darken the moon's own light before it is laid on the sky: by day it only adds to it
                    let own = self.colour[c] * (1.0 - sea * SEA[c]);
                    let by_day = 1.0 - (1.0 - point[c]) * (1.0 - 0.62 * own);
                    point[c] += (by_day + (own - by_day) * self.cover * self.cover - point[c]) * share;
                }
            } else if away < self.halo {
                let near = 1.0 - away / self.halo;
                let share = (near * near * self.glow * 28.0 + threshold).floor() / 28.0 * sky;
                (0..3).for_each(|c| point[c] += (self.glow_colour[c] - point[c]) * share);
            }
        }
    }
}

/// How dark the moon is at a place of its face (from its middle, in its radii): none, a third, two thirds or all of a sea.
fn sea(u: f64, v: f64, threshold: f64) -> f64 {
    let (u, v) = (u + 0.05 * (9.0 * v + 1.0).sin() + 0.03 * (17.0 * v).sin(), v + 0.05 * (8.0 * u + 2.0).sin() + 0.03 * (19.0 * u).sin());
    let depth: f64 = SEAS.iter().map(|[x, y, w, h, dark]| dark * (-1.15 * (((u - x) / w).powi(2) + ((v - y) / h).powi(2))).exp()).sum();
    ((1.9 * depth - 0.62).clamp(0.0, 1.0) * 3.0 + 0.5 + (threshold - 0.5) * 0.55).floor() / 3.0
}
