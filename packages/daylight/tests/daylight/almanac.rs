use crate::unix;
use yggdrasil_daylight::sky::{self, Body, Place};
use yggdrasil_daylight::Moment;

fn place(lat: f64, lon: f64) -> Place {
    Place::new(lat, lon).unwrap()
}

/// Sunrise and sunset on 2026-03-20, 06-21, 09-23 and 12-21, by the clock that is that many hours ahead of UTC (no summer time);
/// "" where there is none. Source: U.S. Naval Observatory, Astronomical Applications Department, "Rise, Set, and Twilight for One
/// Day" (https://aa.usno.navy.mil/api/rstt/oneday?date=2026-06-21&coords=51.5,-0.12&tz=0), read on 2026-12-24.
type Almanac = (&'static str, f64, f64, i64, [(&'static str, &'static str); 4]);
#[rustfmt::skip]
const DAYS: [Almanac; 10] = [
    ("Tromso", 69.65, 18.96, 1, [("05:44", "18:01"), ("", ""), ("05:28", "17:43"), ("", "")]),
    ("Fairbanks", 64.84, -147.72, -9, [("06:50", "19:08"), ("01:58", "23:48"), ("06:38", "18:47"), ("10:58", "14:40")]),
    // (that sunset belongs to the evening before: midsummer's own comes after midnight)
    ("Reykjavik", 64.15, -21.94, 0, [("07:29", "19:43"), ("02:55", "00:04"), ("07:14", "19:25"), ("11:22", "15:29")]),
    ("London", 51.5, -0.12, 0, [("06:03", "18:13"), ("03:43", "20:21"), ("05:48", "17:57"), ("08:04", "15:53")]),
    ("Tokyo", 35.69, 139.69, 9, [("05:46", "17:53"), ("04:26", "19:00"), ("05:30", "17:37"), ("06:47", "16:31")]),
    ("Quito", -0.18, -78.47, -5, [("06:18", "18:25"), ("06:12", "18:19"), ("06:03", "18:09"), ("06:08", "18:16")]),
    // the two sides of the date line
    ("Pago Pago", -14.28, -170.7, -11, [("06:27", "18:33"), ("06:46", "18:03"), ("06:11", "18:19"), ("05:52", "18:50")]),
    ("Suva", -18.14, 178.44, 12, [("06:10", "18:17"), ("06:37", "17:39"), ("05:56", "18:02"), ("05:27", "18:41")]),
    ("Ushuaia", -54.8, -68.3, -3, [("07:35", "19:46"), ("09:59", "17:11"), ("07:19", "19:33"), ("04:51", "22:11")]),
    ("McMurdo", -77.85, 166.67, 12, [("06:39", "19:19"), ("", ""), ("06:32", "19:04"), ("", "")]),
];

/// Tromso again, a few days from the midnight sun and the polar night, where the sun creeps along the horizon (same source).
const CLOSE: [(i64, i64, &str, &str); 3] = [(5, 16, "00:32", "23:03"), (11, 25, "10:43", "12:18"), (1, 17, "11:02", "12:47")];

/// The almanac's minute as seconds since 1970, on the day that begins at `midnight`.
fn at(midnight: i64, clock: &str) -> Option<i64> {
    let (h, m) = clock.split_once(':')?;
    Some(midnight + h.parse::<i64>().unwrap() * 3600 + m.parse::<i64>().unwrap() * 60)
}

/// Three minutes are asked for; the almanac gives whole minutes, and what is worked out here is within the same one.
#[track_caller]
fn agrees(what: &str, here: Option<i64>, almanac: Option<i64>) {
    match (here, almanac) {
        (Some(a), Some(b)) => assert!((a - b).abs() < 60, "{what}: {} seconds away from the almanac", a - b),
        (a, b) => assert_eq!(a, b, "{what}"),
    }
}

#[test]
fn sunrise_and_sunset_are_those_of_the_almanac() {
    for (name, lat, lon, hours, days) in DAYS {
        for ((month, day), (rise, set)) in [(3, 20), (6, 21), (9, 23), (12, 21)].into_iter().zip(days) {
            let midnight = unix(2026, month, day, 0, 0) - hours * 3600;
            let sun = sky::daylight(midnight, midnight + 86_400, place(lat, lon));
            agrees(&format!("{name}, sunrise of 2026-{month}-{day}"), sun.rise, at(midnight, rise));
            agrees(&format!("{name}, sunset of 2026-{month}-{day}"), sun.set, at(midnight, set));
        }
    }
    for (month, day, rise, set) in CLOSE {
        let midnight = unix(2026, month, day, 0, 0) - 3600;
        let sun = sky::daylight(midnight, midnight + 86_400, place(69.65, 18.96));
        agrees(&format!("Tromso, sunrise of 2026-{month}-{day}"), sun.rise, at(midnight, rise));
        agrees(&format!("Tromso, sunset of 2026-{month}-{day}"), sun.set, at(midnight, set));
    }
}

/// Seconds since 1970, latitude and longitude, then the azimuth (from north over east) and the height of the sun and of the moon.
/// Source: NASA/JPL Horizons (https://ssd.jpl.nasa.gov/horizons/), observer table, quantity 4, without the air's bending, read on
/// 2026-12-24.
type Seen = (i64, f64, f64, [f64; 2], [f64; 2]);
#[rustfmt::skip]
const SEEN: [Seen; 20] = [
    (1791921660, 69.65, 18.96, [318.96, -23.86], [277.54, -29.85]),
    (1801885080, 69.65, 18.96, [76.62, -21.63], [82.72, -22.89]),
    (1770011580, 64.84, -147.72, [287.71, -26.56], [102.83, 24.23]),
    (1812226260, 64.84, -147.72, [147.20, 44.79], [126.66, 43.79]),
    (1772230920, 64.15, -21.94, [304.41, -23.97], [172.11, 49.99]),
    (1791307800, 64.15, -21.94, [243.75, 6.31], [292.79, 3.38]),
    (1778133420, 51.5, -0.12, [79.33, 13.09], [202.62, 8.46]),
    (1803160020, 51.5, -0.12, [310.34, -39.48], [132.07, 38.76]),
    (1791024480, 35.69, 139.69, [288.27, -29.96], [31.84, -20.42]),
    (1804009980, 35.69, 139.69, [66.15, -40.00], [121.42, -3.24]),
    (1777047360, -0.18, -78.47, [45.91, 70.85], [68.59, -25.95]),
    (1822709100, -0.18, -78.47, [251.30, -74.87], [242.67, -12.01]),
    (1768453320, -14.28, -170.7, [250.96, 11.96], [230.70, -24.43]),
    (1791307800, -14.28, -170.7, [94.00, 5.93], [56.44, 40.89]),
    (1784791440, -18.14, 178.44, [284.80, -22.32], [211.14, 84.18]),
    (1806654300, -18.14, 178.44, [263.70, -33.57], [189.86, -56.50]),
    (1782619320, -54.8, -68.3, [194.97, -57.83], [334.32, 60.62]),
    (1804859940, -54.8, -68.3, [48.33, 28.74], [75.23, -15.51]),
    (1780636080, -77.85, 166.67, [299.80, -16.85], [173.75, 7.44]),
    (1826911680, -77.85, 166.67, [82.53, 22.28], [12.50, 11.79]),
];

/// How far apart the two are in the sky, in height and beside it.
fn apart(body: Body, lat: f64, [azimuth, height]: [f64; 2]) -> (f64, f64) {
    let (lat, dec, hour) = (lat.to_radians(), body.declination.to_radians(), body.hour.to_radians());
    let here = (-dec.cos() * hour.sin()).atan2(dec.sin() * lat.cos() - dec.cos() * lat.sin() * hour.cos()).to_degrees();
    let beside = (here - azimuth + 180.0).rem_euclid(360.0) - 180.0;
    ((body.height - height).abs(), beside.abs() * height.to_radians().cos())
}

#[test]
fn sun_and_moon_stand_where_the_almanac_has_them() {
    for (time, lat, lon, sun, moon) in SEEN {
        let (up, beside) = apart(sky::sun(time, place(lat, lon)), lat, sun);
        assert!(up < 0.03 && beside < 0.03, "the sun at {time}, {lat} {lon}: {up} in height, {beside} beside it");
        let (up, beside) = apart(sky::moon(time, place(lat, lon)).body, lat, moon);
        assert!(up < 1.0 && beside < 1.0, "the moon at {time}, {lat} {lon}: {up} in height, {beside} beside it");
    }
}

/// New moon 0, first quarter 0.25, full moon 0.5, last quarter 0.75: the first four of 1965 and of 2050, and 2026 from October on.
/// Source: U.S. Naval Observatory, "Dates of the primary phases of the moon" (https://aa.usno.navy.mil/api/moon/phases/year?year=2026),
/// read on 2026-12-24.
#[rustfmt::skip]
const PHASES: [(i64, f64); 20] = [
    (-157603980, 0.0), (-156913260, 0.25), (-156334980, 0.5), (-155739180, 0.75),
    (1791033900, 0.75), (1791647400, 0.0), (1792339920, 0.25), (1792987920, 0.5), (1793564880, 0.75), (1794207720, 0.0),
    (1794916080, 0.25), (1795531980, 0.5), (1796105280, 0.75), (1796777520, 0.0), (1797486120, 0.25), (1798075680, 0.5),
    (2525218740, 0.5), (2525926620, 0.75), (2526526620, 0.0), (2527102080, 0.25),
];

#[test]
fn the_moon_is_as_old_as_the_almanac_says() {
    for (time, phase) in PHASES {
        let away = (sky::moon(time, place(0.0, 0.0)).age - phase + 0.5).rem_euclid(1.0) - 0.5;
        let days = away.abs() * 29.53;
        assert!(days < 0.5, "at {time} the moon is {days} days away from the almanac's");
    }
}

/// The names of the lights that a day goes through, each once per time that it comes, taken every ten minutes.
fn lights(midnight: i64, at: Place) -> Vec<usize> {
    let mut seen: Vec<usize> = vec![];
    for t in (midnight..midnight + 86_400).step_by(600) {
        let w = sky::weights(&sky::sun(t, at), at);
        assert!((w.iter().sum::<f64>() - 1.0).abs() < 1e-9 && w.iter().all(|w| *w >= 0.0), "{w:?}");
        let most = (0..12).max_by(|a, b| w[*a].total_cmp(&w[*b])).unwrap();
        if seen.last() != Some(&most) {
            seen.push(most);
        }
    }
    seen
}

#[test]
fn a_day_in_quito_in_tromso_and_at_mcmurdo() {
    let (quito, tromso, mcmurdo) = (place(-0.18, -78.47), place(69.65, 18.96), place(-77.85, 166.67));
    let (june, december) = (|hours: i64| unix(2026, 6, 21, 0, 0) - hours * 3600, |hours: i64| unix(2026, 12, 21, 0, 0) - hours * 3600);
    // on the equator every day has all twelve lights, one after the other
    assert_eq!(lights(june(-5), quito), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0]);
    // the midnight sun: the evening's low light goes over into the morning's, and there is neither sunset nor night (the sun stands
    // lowest at 23:46 at Tromso, and at 00:51 at McMurdo)
    assert_eq!(lights(june(1), tromso), [4, 5, 6, 7, 8, 4]);
    assert_eq!(lights(december(12), mcmurdo), [8, 4, 5, 6, 7, 8]);
    // the polar night: at Tromso the noon is a dawn that turns into dusk, at McMurdo not even that
    assert_eq!(lights(december(1), tromso), [0, 1, 2, 10, 11, 0]);
    assert_eq!(lights(june(12), mcmurdo), [0, 1, 11, 0]);
    for (time, at) in [(june(1), tromso), (december(1), tromso), (june(12), mcmurdo), (december(12), mcmurdo)] {
        assert_eq!(sky::daylight(time, time + 86_400, at), sky::Daylight { rise: None, set: None });
    }
}

#[test]
fn the_day_of_a_clock_change_is_as_long_as_it_is() {
    let berlin = place(52.5, 13.37);
    // 23 hours in spring, 25 in autumn; both times by the clock that holds then (07:00 to 19:45 around the change of March)
    let spring = unix(2026, 3, 29, 0, 0) - 3600;
    let sun = sky::daylight(spring, unix(2026, 3, 30, 0, 0) - 2 * 3600, berlin);
    let clock = |t: i64, hours: i64| (t + hours * 3600).rem_euclid(86_400) / 60;
    assert!((6 * 60 + 45..6 * 60 + 55).contains(&clock(sun.rise.unwrap(), 2)), "{sun:?}");
    assert!((19 * 60 + 30..19 * 60 + 40).contains(&clock(sun.set.unwrap(), 2)), "{sun:?}");
    let autumn = unix(2026, 10, 25, 0, 0) - 2 * 3600;
    let sun = sky::daylight(autumn, unix(2026, 10, 26, 0, 0) - 3600, berlin);
    assert!((6 * 60 + 45..6 * 60 + 55).contains(&clock(sun.rise.unwrap(), 1)), "{sun:?}");
    assert!((16 * 60 + 45..16 * 60 + 55).contains(&clock(sun.set.unwrap(), 1)), "{sun:?}");
}

#[test]
fn the_leap_day_lies_between_its_neighbours() {
    let paris = place(48.85, 2.35);
    let rise = |y, m, d| {
        let midnight = unix(y, m, d, 0, 0);
        sky::daylight(midnight, midnight + 86_400, paris).rise.unwrap() - midnight
    };
    for year in [1968, 2000, 2028, 2096] {
        let (before, leap, after) = (rise(year, 2, 28), rise(year, 2, 29), rise(year, 3, 1));
        assert!(before > leap && leap > after && before - after < 300, "{year}: {before} {leap} {after}");
    }
}

#[test]
fn nothing_in_the_sky_is_ever_not_a_number() {
    let times =
        [0, -1, 59, i64::MIN, i64::MAX, unix(1, 1, 1, 0, 0), unix(1900, 3, 1, 6, 0), unix(2026, 3, 20, 14, 46), unix(9999, 12, 31, 23, 59)];
    let more = (0..400).map(|k| unix(2026, 1, 1, 0, 0) + k * 78_901);
    for time in times.into_iter().chain(more) {
        for lat in [-90.0, -89.999_999, -66.56, -0.0, 0.0, 23.44, 66.56, 89.999_999, 90.0] {
            for lon in [-180.0, -0.0, 13.0, 180.0] {
                let at = place(lat, lon);
                let (sun, moon) = (sky::sun(time, at), sky::moon(time, at));
                let numbers = [sun.height, sun.hour, sun.declination, moon.body.height, moon.body.hour, moon.body.declination, moon.age];
                assert!(numbers.iter().all(|n| n.is_finite()), "{time} {lat} {lon}: {numbers:?}");
                assert!(sun.height.abs() <= 90.0 && sun.hour.abs() <= 180.0 && (0.0..=1.0).contains(&moon.age), "{numbers:?}");
                let w = sky::weights(&sun, at);
                assert!((w.iter().sum::<f64>() - 1.0).abs() < 1e-9 && w.iter().all(|w| *w >= 0.0), "{time} {lat} {lon}: {w:?}");
            }
        }
    }
    // the pole has one sunrise a year, and a day's end far away is an end all the same
    let pole = place(90.0, 0.0);
    assert_eq!(sky::daylight(unix(2026, 6, 1, 0, 0), i64::MAX, pole), sky::Daylight { rise: None, set: None });
    assert!(sky::daylight(unix(2026, 3, 18, 0, 0), unix(2026, 3, 20, 0, 0), pole).rise.is_some());
    assert_eq!(sky::daylight(i64::MAX - 5, i64::MAX, pole), sky::daylight(5, 0, pole));
}

#[test]
fn a_place_is_made_of_numbers_on_the_earth() {
    assert_eq!(Place::new(-90.0, 180.0).map(|p| (p.latitude(), p.longitude())), Some((-90.0, 180.0)));
    for (lat, lon) in [(90.1, 0.0), (0.0, -180.1), (f64::NAN, 0.0), (0.0, f64::NAN), (f64::INFINITY, 0.0), (0.0, f64::NEG_INFINITY)] {
        assert_eq!(Place::new(lat, lon), None, "{lat} {lon}");
    }
}

#[test]
fn a_day_of_a_few_minutes_is_a_day_and_the_first_of_two_counts() {
    // at the edge of the polar night on 2026-12-21, where noon is no round hour
    let midnight = unix(2026, 12, 21, 0, 0);
    let mut short = 0;
    for lat in (6700..6760).map(|l| l as f64 / 100.0) {
        let up = (0..=1440).filter(|m| sky::sun(midnight + m * 60, place(lat, 2.5)).height >= -0.833).count();
        let sun = sky::daylight(midnight, midnight + 86_400, place(lat, 2.5));
        assert_eq!((sun.rise.is_some(), sun.set.is_some()), (up > 0, up > 0), "{lat}: {up} minutes");
        short += (1..20).contains(&up) as i32;
    }
    assert!(short > 0);
    let tokyo = place(35.69, 139.69);
    let night = unix(2026, 6, 20, 15, 0);
    assert_eq!(sky::daylight(night, night + 2 * 86_400, tokyo), sky::daylight(night, night + 86_400, tokyo));
}

/// Who goes from one `Moment::sun` to the next finds each sunrise and each sunset, at most two changes in a day.
#[test]
fn the_sun_is_up_from_sunrise_to_sunset() {
    for (name, lat, lon, ..) in DAYS {
        let (mut time, end) = (unix(2026, 1, 1, 0, 0), unix(2027, 1, 1, 0, 0));
        let at = |time| Moment { time, place: place(lat, lon), hours: 0.0 }.sun();
        let (mut up, mut again) = at(time);
        let mut changes = vec![];
        while again < end {
            assert!(again > time && again <= time + 2 * 86_400, "{name}");
            assert_eq!(at(again - 1).0, up, "{name}: nothing before its time");
            time = again;
            let was = up;
            (up, again) = at(time);
            if up != was {
                changes.push(time);
            } else {
                // (two days on: there was none)
                let sun = sky::daylight(time - 2 * 86_400, time, place(lat, lon));
                assert_eq!((sun.rise, sun.set), (None, None), "{name}");
            }
        }
        let a_day = changes.windows(3).map(|c| c[2] - c[0]).min().unwrap();
        assert!(a_day > 23 * 3600, "{name}: three changes in {a_day} seconds");
        let never = matches!(name, "Tromso" | "McMurdo");
        assert!(if never { changes.len() < 660 } else { (728..=732).contains(&changes.len()) }, "{name}: {}", changes.len());
    }
    // midsummer and midwinter in the far north
    let tromso = |month, day| Moment { time: unix(2026, month, day, 0, 0), place: place(69.65, 18.96), hours: 1.0 }.sun().0;
    assert_eq!((tromso(6, 21), tromso(12, 21)), (true, false));
}
