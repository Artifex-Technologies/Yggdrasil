//! Where the sun and the moon stand, with the short formulas of the almanacs: the sun within a hundredth of a degree, which makes a
//! sunrise right to the minute, the moon within half a degree (tests/daylight/almanac.rs holds them against real almanacs).

/// The lights a drawing is lit in, in this order: night (the sun 16 degrees under the horizon), first light (-9), dawn (-4), sunrise
/// (-0.5), early morning (5), morning, noon, afternoon, golden hour (5), sunset (-0.5), dusk (-4), blue hour (-9).
pub(crate) const LIGHTS: usize = 12;

/// A place on the earth. It can only be made of numbers that are one, so nothing in the sky comes out as "not a number".
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    lat: f64,
    lon: f64,
}

impl Place {
    /// Degrees north (south: below 0) and east (west: below 0); None when there is no such place.
    pub fn new(lat: f64, lon: f64) -> Option<Place> {
        ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some(Place { lat, lon })
    }

    pub fn latitude(&self) -> f64 {
        self.lat
    }

    pub fn longitude(&self) -> f64 {
        self.lon
    }
}

/// Where nothing better is known: halfway up the north, where most people live, on the zero meridian.
pub(crate) const MIDDLE: Place = Place { lat: 40.0, lon: 0.0 };

/// Where the sun or the moon stands, in degrees.
#[derive(Clone, Copy, Debug)]
pub struct Body {
    /// Its middle over the horizon (under it: below 0), without what the air bends.
    pub height: f64,
    /// Its direction as an hour angle: 0 where it stands highest, below 0 before (15 degrees an hour), up to 180 after it.
    pub hour: f64,
    /// How far it stands north of the sky's equator (south: below 0).
    pub declination: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Moon {
    pub body: Body,
    /// 0 the new moon, 0.5 the full moon, 1 new again.
    pub age: f64,
}

/// The height at which the sun's upper edge stands on the horizon, with what the air bends: sunrise and sunset.
pub(crate) const EDGE: f64 = -0.833;

/// Days since noon of 2000-01-01, from which the formulas count.
fn days(time: i64) -> f64 {
    time as f64 / 86_400.0 - 10_957.5
}

/// From the sun's path among the stars (length and breadth) to what is seen from a place.
fn seen(length: f64, breadth: f64, d: f64, at: Place) -> Body {
    let (l, b, tilt) = (length.to_radians(), breadth.to_radians(), (23.4393 - 3.563e-7 * d).to_radians());
    let ascension = (l.sin() * tilt.cos() - b.tan() * tilt.sin()).atan2(l.cos()).to_degrees();
    let declination = (b.sin() * tilt.cos() + b.cos() * tilt.sin() * l.sin()).asin();
    let turned = (280.460_618_37 + 360.985_647_366_29 * d + at.lon).rem_euclid(360.0);
    let hour = (turned - ascension + 180.0).rem_euclid(360.0) - 180.0;
    Body { height: height(at.lat, declination.to_degrees(), hour), hour, declination: declination.to_degrees() }
}

/// How high something of this declination stands at this hour angle.
pub(crate) fn height(lat: f64, declination: f64, hour: f64) -> f64 {
    let (lat, dec) = (lat.to_radians(), declination.to_radians());
    // (straight overhead, rounding can bring the sum a hair over 1, which has no arc sine)
    (lat.sin() * dec.sin() + lat.cos() * dec.cos() * hour.to_radians().cos()).clamp(-1.0, 1.0).asin().to_degrees()
}

/// The sun's length on its path, in degrees.
fn sun_length(d: f64) -> f64 {
    let g = (357.529 + 0.985_600_28 * d).to_radians();
    280.459 + 0.985_647_36 * d + 1.915 * g.sin() + 0.020 * (2.0 * g).sin()
}

/// The sun at a time (seconds since 1970).
pub fn sun(time: i64, at: Place) -> Body {
    let d = days(time);
    seen(sun_length(d), 0.0, d, at)
}

/// The moon at a time (seconds since 1970).
pub fn moon(time: i64, at: Place) -> Moon {
    let d = days(time);
    let around = |start: f64, a_day: f64| (start + a_day * d).to_radians();
    // the moon's and the sun's way from their nearest points, the moon's from its path's knot and from the sun
    let (m, s, f, e) =
        (around(134.963, 13.064_993), around(357.529, 0.985_600_28), around(93.272, 13.229_350), around(297.850, 12.190_749));
    let length =
        218.316 + 13.176_396 * d + 6.289 * m.sin() + 1.274 * (2.0 * e - m).sin() + 0.658 * (2.0 * e).sin() + 0.214 * (2.0 * m).sin()
            - 0.186 * s.sin()
            - 0.114 * (2.0 * f).sin();
    let breadth = 5.128 * f.sin() + 0.281 * (m + f).sin() + 0.278 * (m - f).sin();
    let mut body = seen(length, breadth, d, at);
    // it is so near that it stands lower for somebody on the ground than for the middle of the earth
    body.height -= 0.95 * body.height.to_radians().cos();
    Moon { body, age: (length - sun_length(d)).rem_euclid(360.0) / 360.0 }
}

/// The hour angle at which something of this declination stands at `height`: 0 when it never comes so high, 180 when it never
/// goes so low.
pub(crate) fn reach(height: f64, declination: f64, lat: f64) -> f64 {
    let (lat, dec) = (lat.to_radians(), declination.to_radians());
    let c = (height.to_radians().sin() - lat.sin() * dec.sin()) / (lat.cos() * dec.cos()).max(1e-6);
    c.clamp(-1.0, 1.0).acos().to_degrees()
}

/// Sunrise and sunset, in seconds since 1970; None when there is none, as in the far north in summer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Daylight {
    pub rise: Option<i64>,
    pub set: Option<i64>,
}

/// The first sunrise and the first sunset between two times: from midnight to midnight for a day by the clock, which lasts 23 or 25
/// hours when the clock changes. No more than two days are looked at.
pub fn daylight(from: i64, to: i64, at: Place) -> Daylight {
    let up = |t: i64| sun(t, at).height >= EDGE;
    let mut found = Daylight { rise: None, set: None };
    let (mut before, mut was) = (from, up(from));
    // (minute by minute: near the polar night the sun is up for a few minutes only)
    for t in (from..=to.min(from.saturating_add(2 * 86_400))).step_by(60).skip(1) {
        let is = up(t);
        let event = if is { &mut found.rise } else { &mut found.set };
        if is != was && event.is_none() {
            // the second in between
            let (mut a, mut b) = (before, t);
            while b - a > 1 {
                let middle = a + (b - a) / 2;
                *if up(middle) == is { &mut b } else { &mut a } = middle;
            }
            *event = Some(b);
        }
        (before, was) = (t, is);
    }
    found
}

/// How much of each of the twelve lights there is; together they are 1. Up to 5 degrees the sun's height counts, on each side of the
/// day by itself; from there on the hour does, so a low winter's sun has a noon too.
pub fn weights(sun: &Body, at: Place) -> [f64; LIGHTS] {
    const HEIGHTS: [f64; 5] = [-16.0, -9.0, -4.0, -0.5, 5.0];
    const MORNING: [usize; 5] = [0, 1, 2, 3, 4];
    const EVENING: [usize; 5] = [0, 11, 10, 9, 8];
    let mut w = [0.0; LIGHTS];
    let half_day = reach(5.0, sun.declination, at.lat);
    let to_midnight = 180.0 - sun.hour.abs();
    if sun.height >= 5.0 {
        // from the early morning (4) over noon (6) to the golden hour (8)
        let along = ((sun.hour / half_day.max(1e-6) + 1.0) * 2.0).clamp(0.0, 4.0 - 1e-9);
        let (i, t) = (along as usize, along.fract());
        w[4 + i] = 1.0 - t;
        w[5 + i] = t;
        // where the sun does not go down, the evening goes over into the morning around midnight
        let k = 0.5 - 0.5 * (to_midnight / 12.0).min(1.0);
        (w[4], w[8]) = (w[4] * (1.0 - k) + w[8] * k, w[8] * (1.0 - k) + w[4] * k);
    } else {
        // so do dusk and dawn, also around a noon at which the sun does not climb to 5 degrees
        let turn = if half_day == 0.0 { to_midnight.min(sun.hour.abs()) } else { to_midnight };
        let k = 0.5 - 0.5 * (turn / 12.0).min(1.0);
        let i = (1..4).rev().find(|i| sun.height >= HEIGHTS[*i]).unwrap_or(0);
        let t = ((sun.height - HEIGHTS[i]) / (HEIGHTS[i + 1] - HEIGHTS[i])).clamp(0.0, 1.0);
        let (this, other) = if sun.hour < 0.0 { (MORNING, EVENING) } else { (EVENING, MORNING) };
        for (side, k) in [(this, 1.0 - k), (other, k)] {
            w[side[i]] += k * (1.0 - t);
            w[side[i + 1]] += k * t;
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_overhead_and_straight_below_are_heights_too() {
        for hundredths in -9000..=9000 {
            let lat = hundredths as f64 / 100.0;
            assert!((height(lat, lat, 0.0) - 90.0).abs() < 1e-5, "{lat}: {}", height(lat, lat, 0.0));
            assert!((height(lat, -lat, 180.0) + 90.0).abs() < 1e-5, "{lat}: {}", height(lat, -lat, 180.0));
        }
    }
}
