use crate::files::{unpack, Draft, SMALL};
use crate::unix;
use serde_json::json;
use yggdrasil_daylight::{sky::Place, Day, Look, Phase, View};

/// Twenty-four moments: seconds since 1970, latitude, longitude, the clock's hours ahead of UTC.
#[rustfmt::skip]
const MOMENTS: [(i64, f64, f64, f64); 24] = [
    (1792789080, 35.7, 139.7, 9.0), // Tokyo, sunrise
    (1792791600, 35.7, 139.7, 9.0), // not an hour later
    (1792809000, 35.7, 139.7, 9.0), // noon
    (1792827900, 35.7, 139.7, 9.0), // the low sun of the evening, a pale moon
    (1792830000, 35.7, 139.7, 9.0), // dusk, the moon in the east
    (1792931400, 35.7, 139.7, 9.0), // a nearly full moon above the picture
    (1792491000, 35.7, 139.7, 9.0), // a moon of nine days, half above the picture
    (1792831800, -33.9, 151.2, 10.0), // Sydney, dusk, the moon as the south sees it
    (1792929600, -33.9, 151.2, 10.0), // late, the moon at the upper edge
    (1792492200, -33.9, 151.2, 10.0), // a night without one
    (1782044400, -54.8, -68.3, -3.0), // Ushuaia, a winter's dawn
    (1774047900, -0.18, -78.47, -5.0), // Quito, the sun before it goes down
    (1774932000, -0.18, -78.47, -5.0), // the first lamps are off
    (1781997000, 69.65, 18.96, 1.0), // Tromso, midnight sun
    (1797849600, 69.65, 18.96, 1.0), // Tromso, a moon in the polar night's noon
    (1797771600, -77.85, 166.67, 12.0), // McMurdo, midnight sun
    (1782609300, -77.85, 166.67, 12.0), // McMurdo, a moonlit noon in June
    (-141854100, 51.5, -0.12, 0.0), // London in 1965
    (4107456900, 28.65, 77.23, 5.5), // Delhi in 2100, the moon after its full
    (1835379600, 28.65, 77.23, 5.5), // the leap day of 2028
    (1789905600, -90.0, 0.0, 0.0), // the south pole before its sunrise, a half moon
    (1773446400, 90.0, 0.0, 0.0), // the north pole before its sunrise
    (1795562400, 51.5, -0.12, 0.0), // London, the last lamps
    (1795462200, 35.7, 139.7, 9.0), // the moon before it goes down in the morning
];

/// The pictures of small.day at those moments, red, green and blue, as the first engine (in Python) makes them.
const FRAMES: &[u8] = include_bytes!("small.frames.gz");

fn place(lat: f64, lon: f64) -> Place {
    Place::new(lat, lon).unwrap()
}

fn tokyo() -> Place {
    place(35.7, 139.7)
}

fn whole(day: &Day, look: &Look) -> Vec<u8> {
    let (w, h) = day.size();
    let mut out = vec![0; w * h * 4];
    day.paint(look, &View::new(1, 0, 0, w, h), &mut out).unwrap();
    out
}

#[test]
fn every_point_is_that_of_the_first_engine() {
    let (day, frames) = (Day::read(SMALL).unwrap(), unpack(FRAMES));
    assert_eq!(frames.len(), MOMENTS.len() * 64 * 40 * 3);
    let mut other = 0;
    for ((time, lat, lon, hours), wanted) in MOMENTS.into_iter().zip(frames.as_chunks::<{ 64 * 40 * 3 }>().0) {
        let out = whole(&day, &day.look(time, place(lat, lon), hours));
        for (i, (is, was)) in out.as_chunks::<4>().0.iter().zip(wanted.as_chunks::<3>().0).enumerate() {
            let steps = [is[2].abs_diff(was[0]), is[1].abs_diff(was[1]), is[0].abs_diff(was[2])];
            let (x, y) = (i % 64, i / 64);
            assert!(
                steps.iter().all(|s| *s <= 1),
                "at {time} ({lat} {lon}) the point {x},{y} is {is:?} (blue, green, red), and was {was:?}"
            );
            assert_eq!(is[3], 255);
            other += steps.iter().filter(|s| **s > 0).count();
        }
    }
    // one step is a mixed colour that is rounded before the glow of the moon, the sun or a lamp lies over it, and once more after
    assert!(other * 20 < frames.len(), "{other} of {} differ by a step", frames.len());
}

#[test]
fn enlarged_and_cut_is_the_same_picture_enlarged_and_cut() {
    let day = Day::read(SMALL).unwrap();
    let (time, lat, lon, hours) = MOMENTS[4];
    let look = day.look(time, place(lat, lon), hours);
    let small = whole(&day, &look);
    for (scale, left, top, width, height, stride) in [
        (1, 0, 0, 64, 40, 256),
        (1, 7, 3, 20, 30, 90),
        (4, 0, 0, 256, 160, 1024),
        (4, 5, 6, 201, 101, 1000),
        (3, 191, 119, 1, 1, 4),
        (5, 2, 1, 2, 3, 8),
        (7, 13, 0, 435, 280, 1740),
    ] {
        let view = View { scale, left, top, width, height, stride };
        let mut out = vec![7; stride * (height + 1)];
        day.paint(&look, &view, &mut out).unwrap();
        for (y, row) in out.chunks(stride).enumerate() {
            for (x, b) in row.iter().enumerate() {
                let inside = y < height && x < width * 4;
                let from = ((top + y) / scale * 64 + (left + x / 4) / scale) * 4 + x % 4;
                assert_eq!(*b, if inside { small[from] } else { 7 }, "{view:?}, byte {x} of row {y}");
            }
        }
    }
}

#[test]
fn a_view_that_does_not_fit_is_refused_and_nothing_is_drawn() {
    let day = Day::read(SMALL).unwrap();
    let look = day.still(Phase::Day);
    let mut out = vec![7; 64 * 40 * 4];
    let mut refused = |view: View, why: &str| {
        let said = day.paint(&look, &view, &mut out).unwrap_err();
        assert!(said.contains(why), "{view:?}: {said}");
        assert!(out.iter().all(|b| *b == 7));
    };
    for (scale, left, top, width, height) in
        [(0, 0, 0, 1, 1), (1, 1, 0, 64, 40), (1, 0, 40, 64, 1), (2, 100, 0, 29, 5), (1, usize::MAX, 0, 2, 2), (usize::MAX, 0, 0, 1, 1)]
    {
        // (a picture enlarged without end has room for one point, but no program could count its size)
        refused(View::new(scale, left, top, width, height), "outside");
    }
    refused(View::new(2, 0, 0, 64, 41), "room");
    refused(View { stride: 255, ..View::new(1, 0, 0, 64, 40) }, "room");
    refused(View { stride: usize::MAX, ..View::new(1, 0, 0, 64, 40) }, "room");
    day.paint(&look, &View::new(1, 5, 5, 0, 0), &mut []).unwrap();
    // a look at another picture
    assert!(Draft::new().day().unwrap().paint(&look, &View::new(1, 0, 0, 1, 1), &mut out).unwrap_err().contains("another"));
}

#[test]
fn nothing_new_is_said_and_not_drawn() {
    let day = Day::read(SMALL).unwrap();
    let view = View::new(2, 0, 0, 128, 80);
    let mut out = vec![0; 128 * 80 * 4];
    let mut shown = None;
    // a night around new moon: 2026-11-09, from 23:40 on
    let night = unix(2026, 11, 9, 14, 40);
    assert!(day.frame(night, tokyo(), 9.0, &view, &mut out, &mut shown).unwrap(), "the first picture is drawn");
    let first = out.clone();
    out.fill(7);
    assert!(!day.frame(night + 3600, tokyo(), 9.0, &view, &mut out, &mut shown).unwrap(), "an hour of the same night");
    assert!(out.iter().all(|b| *b == 7), "and the picture is left alone");
    // at one o'clock a lamp goes off
    assert!(day.frame(night + 4860, tokyo(), 9.0, &view, &mut out, &mut shown).unwrap());
    assert!(out != first, "the lamp is gone");
    // whoever has a new buffer forgets what was shown
    shown = None;
    assert!(day.frame(night + 4860, tokyo(), 9.0, &view, &mut out, &mut shown).unwrap());
    // a picture that is not drawn for a reason is not taken as shown
    let morning = night + 6 * 3600;
    assert!(day.frame(morning, tokyo(), 9.0, &view, &mut out[..9], &mut shown).is_err());
    assert!(day.frame(morning, tokyo(), 9.0, &view, &mut out, &mut shown).unwrap());
}

#[test]
fn what_is_called_the_same_is_the_same_in_every_point() {
    let day = Day::read(SMALL).unwrap();
    let (mut same, mut new) = (0, 0);
    for start in [unix(2026, 11, 9, 9, 0), unix(2026, 10, 24, 20, 0), unix(2026, 6, 21, 2, 0)] {
        let (mut shown, mut on_screen) = (None, vec![]);
        for minute in 0..700 {
            let time = start + minute * 60;
            let mut out = vec![0; 64 * 40 * 4];
            let drawn = day.frame(time, tokyo(), 9.0, &View::new(1, 0, 0, 64, 40), &mut out, &mut shown).unwrap();
            if drawn {
                on_screen = out;
                new += 1;
            } else {
                assert!(on_screen == whole(&day, &day.look(time, tokyo(), 9.0)), "minute {minute} from {start}");
                same += 1;
            }
        }
    }
    assert!(same > 400 && new > 400, "{same} the same, {new} new");
}

/// The mean of blue, green and red over the picture's points where `f` holds.
fn mean(out: &[u8], f: impl Fn(usize, usize) -> bool) -> [f64; 3] {
    let (mut sum, mut n) = ([0.0; 3], 0.0);
    for (_, p) in out.as_chunks::<4>().0.iter().enumerate().filter(|(i, _)| f(i % 64, i / 64)) {
        n += 1.0;
        (0..3).for_each(|c| sum[c] += p[c] as f64);
    }
    sum.map(|s| s / n)
}

#[test]
fn the_four_phases_stand_still_at_the_hours_of_the_websites_buttons() {
    let day = Day::read(SMALL).unwrap();
    let [rise, noon, set, night] = [Phase::Sunrise, Phase::Day, Phase::Sunset, Phase::Night].map(|p| whole(&day, &day.still(p)));
    // the same light as at an equinox, 40 degrees north, on the zero meridian: 1100 s after sunrise, at noon, 700 s before sunset
    // and at 22:50
    let at = place(40.0, 0.0);
    let midnight = unix(2026, 9, 23, 0, 0);
    let sun = yggdrasil_daylight::sky::daylight(midnight, midnight + 86_400, at);
    let (up, down) = (sun.rise.unwrap(), sun.set.unwrap());
    let land = |x: usize, y: usize| y > 34 && x > 24;
    for (what, still, time) in
        [("sunrise", &rise, up + 1100), ("day", &noon, (up + down) / 2), ("sunset", &set, down - 700), ("night", &night, midnight + 82_200)]
    {
        // (the clock of that place runs some minutes beside the sun, which no lamp here minds)
        let real = whole(&day, &day.look(time, at, 0.0));
        let (a, b) = (mean(still, land), mean(&real, land));
        assert!((0..3).all(|c| (a[c] - b[c]).abs() < 1.5), "{what}: {a:?} and {b:?}");
    }
    // the sun stands low over the hills, in the east and in the west; at noon and at night it is not in the picture, nor is a moon
    let low = |out: &[u8], x: usize| mean(out, |px, py| (px as i64 - x as i64).abs() < 3 && (18..24).contains(&py));
    assert!(low(&rise, 10)[1] > low(&rise, 54)[1] + 20.0, "{:?} {:?}", low(&rise, 10), low(&rise, 54));
    assert!(low(&set, 54)[1] > low(&set, 10)[1] + 20.0, "{:?} {:?}", low(&set, 54), low(&set, 10));
    let row = |out: &[u8], y: usize| out[y * 256..y * 256 + 256].to_vec();
    let few =
        |out: &[u8]| (0..20).map(|y| row(out, y).chunks(4).map(|p| p[2]).collect::<std::collections::BTreeSet<_>>().len()).max().unwrap();
    assert!(few(&night) < 12 && few(&noon) < 12, "{} {}", few(&night), few(&noon));
    // the lamps: at sunset only the one that burns all day long, at ten to eleven all of them
    let lamp = |out: &[u8], x: usize, y: usize| out[(y * 64 + x) * 4 + 2];
    assert!(lamp(&night, 8, 31) > 150 && lamp(&night, 20, 33) > 150 && lamp(&night, 33, 32) > 150 && lamp(&night, 46, 34) > 150);
    assert!(lamp(&set, 46, 34) > 200 && lamp(&set, 33, 32) < 120 && lamp(&noon, 46, 34) < 120, "{}", lamp(&set, 33, 32));
}

#[test]
fn the_phases_have_their_lamps_by_the_clock() {
    let burn = |phase: Phase, first: serde_json::Value, second: serde_json::Value| {
        let mut draft = Draft::new();
        draft.head["groups"] = json!([first, second]);
        let (day, mut out) = (draft.day().unwrap(), vec![0; 640]);
        day.paint(&day.still(phase), &View::new(1, 0, 0, 16, 10), &mut out).unwrap();
        [3, 12].map(|x| out[(8 * 16 + x) * 4 + 2] > 200)
    };
    // 22:50 at night, 06:14 at sunrise, 17:53 at sunset
    assert_eq!(burn(Phase::Night, json!({"on": 0, "off": 22.8}), json!({"on": 0, "off": 22.9})), [false, true]);
    let early = |hour: f64| json!({"on": 0, "off": 20, "early": hour, "out": 5});
    assert_eq!(burn(Phase::Sunrise, early(6.3), early(6.2)), [false, true]);
    assert_eq!(burn(Phase::Sunset, json!({"on": 5, "off": 17.8}), json!({"on": 5, "off": 17.9})), [false, true]);
    assert_eq!(burn(Phase::Day, json!({"on": 45}), json!({"on": 55, "out": 55})), [false, true]);
}

/// small.day without any sky that sun and moon could stand in.
fn no_sky() -> Day {
    let mut raw = unpack(SMALL);
    let from = raw.len() - 64 * 40;
    raw[from..].fill(0);
    Day::read(&crate::files::pack(&raw)).unwrap()
}

#[test]
fn between_two_pictures_nobody_misses_one() {
    // a day each in Tokyo in autumn, in Tromso's polar night and at McMurdo in spring
    let day = no_sky();
    for (start, at, hours) in [
        (unix(2026, 10, 24, 0, 0), tokyo(), 9.0),
        (unix(2026, 12, 21, 0, 0), place(69.65, 18.96), 1.0),
        (unix(2026, 9, 23, 0, 0), place(-77.85, 166.67), 12.0),
    ] {
        let (mut time, mut pictures) = (start, 0);
        while time < start + 86_400 {
            let next = day.next(time, at, hours);
            assert!((60..=3600).contains(&(next - time)), "{} seconds", next - time);
            let shown = whole(&day, &day.look(time, at, hours));
            // until the minute before, no point is three steps away from what is shown (one with a lamp that goes on or off is)
            for t in [(time + next) / 2 / 60 * 60, next - 60] {
                let now = whole(&day, &day.look(t, at, hours));
                let most = now.iter().zip(&shown).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(most < 3, "{at:?}: {} s after {time} a point is {most} steps away", t - time);
            }
            time = next;
            pictures += 1;
        }
        assert!((24..700).contains(&pictures), "{at:?}: {pictures} pictures a day");
    }
}

#[test]
fn it_looks_again_seldom_at_night_and_each_minute_at_sunrise() {
    let day = Day::read(SMALL).unwrap();
    let wait = |time| day.next(time, tokyo(), 9.0) - time;
    // 01:40 without a moon: the next that happens is a lamp at 03:30, so the hour is up first
    assert_eq!(wait(unix(2026, 11, 9, 16, 40)), 3600);
    // 02:45: that lamp goes on at 03:30
    assert_eq!(wait(unix(2026, 11, 9, 17, 45)), 45 * 60);
    // the sun comes up, and by day the light goes on slowly
    assert_eq!(wait(1_792_789_080), 60);
    assert!(wait(1_792_809_000) >= 180, "{}", wait(1_792_809_000));
    // the moon in this small picture moves on by a point every six minutes
    let moon = wait(1_795_462_200);
    assert!((300..=420).contains(&moon), "{moon}");
    // the end of time is no reason to stumble
    assert_eq!(day.next(i64::MAX, tokyo(), 9.0), i64::MAX);
}

#[test]
fn lamps_go_by_the_clock_also_in_the_night_in_which_it_changes() {
    // one group that goes off at half past two in the night
    let mut draft = Draft::new();
    draft.head["groups"] = json!([{"on": 0, "off": 26.5}, {"on": -89.9}]);
    let day = draft.day().unwrap();
    let berlin = place(52.5, 13.37);
    let on = |time: i64, hours: f64| {
        let mut out = vec![0; 640];
        day.paint(&day.look(time, berlin, hours), &View::new(1, 0, 0, 16, 10), &mut out).unwrap();
        out[(8 * 16 + 3) * 4 + 2] > 150
    };
    // spring, 2026-03-29: after 01:59 comes 03:00
    let spring = unix(2026, 3, 29, 1, 0);
    assert!(on(spring - 60, 1.0) && !on(spring, 2.0));
    // autumn, 2026-10-25: after 02:59 comes 02:00 once more, and what the clock says holds
    let autumn = unix(2026, 10, 25, 1, 0);
    assert!(on(autumn - 32 * 60, 2.0) && !on(autumn - 29 * 60, 2.0));
    assert!(on(autumn + 29 * 60, 1.0) && !on(autumn + 31 * 60, 1.0));
    // a clock that nobody can read is taken as UTC
    assert_eq!(on(autumn, f64::NAN), on(autumn, 0.0));
}

#[test]
fn a_picture_of_any_time_and_place_can_be_drawn() {
    let day = Day::read(SMALL).unwrap();
    for time in
        [i64::MIN, unix(1, 1, 1, 0, 0), unix(1900, 2, 28, 12, 0), -1, unix(2028, 2, 29, 12, 0), unix(9999, 12, 31, 23, 59), i64::MAX]
    {
        for (lat, lon) in [(90.0, 0.0), (-90.0, 180.0), (0.0, -180.0), (66.56, 25.7)] {
            for hours in [-12.0, 5.75, 14.0, f64::INFINITY] {
                let out = whole(&day, &day.look(time, place(lat, lon), hours));
                assert!(out.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
                assert!(day.next(time, place(lat, lon), hours) >= time);
            }
        }
    }
}

/// Draft::new() without lamps, in the same colours in every light, so that only sun and moon change the picture.
fn only_sun_and_moon() -> Draft {
    let mut draft = Draft::new();
    draft.head["groups"] = json!([]);
    draft.tables[4].fill(0);
    draft.tables[0] = [[40u8, 60, 90]; 12].concat().into_iter().chain([[20, 30, 20]; 12].concat()).collect();
    draft
}

/// The first minute after `time` at which some point is `steps` or more away from what is shown at `time`.
fn first_change(day: &Day, time: i64, steps: u8) -> i64 {
    let shown = whole(day, &day.look(time, tokyo(), 9.0));
    let other = |t: i64| whole(day, &day.look(t, tokyo(), 9.0)).iter().zip(&shown).any(|(a, b)| a.abs_diff(*b) >= steps);
    (1..=60).map(|m| time + m * 60).find(|t| other(*t)).unwrap_or(time + 3600)
}

#[test]
fn the_moon_and_the_sun_are_not_missed_when_they_come() {
    let day = only_sun_and_moon().day().unwrap();
    let bare = whole(&day, &day.look(unix(2026, 11, 9, 16, 0), tokyo(), 9.0));
    // the moon of 2026-10-31 comes up late in the evening, in the dark; the sun of 2026-11-10 brings its glow before it is up itself
    for (what, from) in [("the moon", unix(2026, 10, 31, 11, 30)), ("the sun", unix(2026, 11, 9, 20, 20))] {
        assert!(whole(&day, &day.look(from, tokyo(), 9.0)) == bare, "{what} is there already");
        let comes = first_change(&day, from, 1);
        assert!(comes < from + 3600, "{what} does not come");
        assert!(day.next(from, tokyo(), 9.0) <= comes, "{what} came {} s earlier", day.next(from, tokyo(), 9.0) - comes);
    }
    let height = |t| yggdrasil_daylight::sky::sun(t, tokyo()).height;
    let glows = (0..120).map(|m| unix(2026, 11, 9, 20, 0) + m * 60).find(|t| whole(&day, &day.look(*t, tokyo(), 9.0)) != bare);
    assert!((-3.0..-2.7).contains(&height(glows.unwrap())), "{}", height(glows.unwrap()));
}

#[test]
fn a_moon_that_gets_brighter_where_it_stands_is_looked_at_again() {
    let mut draft = only_sun_and_moon();
    (draft.head["degree"], draft.head["set"]) = (json!(0), draft.head["rise"].clone());
    let day = draft.day().unwrap();
    // the dusk of 2026-10-24, the sun 3.5 degrees under the horizon, the moon nearly full
    assert_eq!(day.next(1_792_829_400, tokyo(), 9.0), 1_792_829_460);
}

#[test]
fn a_color_that_moves_by_two_steps_is_the_measure() {
    let mut draft = Draft::new();
    draft.head["groups"] = json!([]);
    draft.tables[4].fill(0);
    // sun and moon stand far beside the picture
    (draft.head["rise"], draft.head["set"]) = (json!([-9000, 0]), json!([-9000, 0]));
    let day = draft.day().unwrap();
    for start in [unix(2026, 10, 23, 20, 0), unix(2026, 10, 24, 1, 0), unix(2026, 10, 24, 3, 7), unix(2026, 10, 24, 8, 30)] {
        assert_eq!(day.next(start, tokyo(), 9.0), first_change(&day, start, 2), "{start}");
    }
}

#[test]
fn by_day_the_moon_only_adds_light_to_the_sky() {
    // a large moon, and one of half a point, which nobody sees: what is under the large one has the sky of the other
    let day = |radius: f64| {
        let mut draft = Draft::new();
        draft.head["groups"] = json!([]);
        draft.tables[4].fill(0);
        (draft.head["w"], draft.head["h"]) = (json!(32), json!(20));
        (draft.head["rise"], draft.head["set"], draft.head["degree"]) = (json!([4, 19]), json!([28, 19]), json!(0.4));
        // the sun stands far beside the picture's middle when the moon is up; its own glow is the same in both
        (draft.head["disc"], draft.head["moon"]) = (json!(0.5), json!(radius));
        // (the glow around it is a colour laid over the sky, not light added to it: here it is white)
        draft.head["moonhalo"] = json!("#ffffff");
        let all = |v: u8| vec![v; 640];
        // a blue sky as bright as a real one, in each of the lights a little other
        draft.tables[0] = [(0..12u8).flat_map(|l| [140 + l, 190 + l, 235]).collect::<Vec<u8>>(), vec![30; 36]].concat();
        for table in [2, 3, 4, 5] {
            draft.tables[table] = all(0);
        }
        draft.tables[6] = all(255);
        draft.day().unwrap()
    };
    let (with, without) = (day(6.0), day(0.5));
    let (mut seen, mut brightest) = (0, 0);
    // a waxing half moon, a nearly full one and a waning one, over a day each
    for start in [unix(2026, 10, 18, 0, 0), unix(2026, 10, 25, 0, 0), unix(2026, 11, 2, 0, 0)] {
        for time in (start..start + 86_400).step_by(300) {
            if yggdrasil_daylight::sky::sun(time, tokyo()).height < 0.0 {
                continue;
            }
            let (a, b) = (whole(&with, &with.look(time, tokyo(), 9.0)), whole(&without, &without.look(time, tokyo(), 9.0)));
            for (i, (a, b)) in a.iter().zip(&b).enumerate() {
                assert!(a >= b, "{time}: byte {i} is {a} under the moon, and the sky {b}");
                seen += (a > b) as usize;
                brightest = brightest.max(a.saturating_sub(*b));
            }
        }
    }
    assert!(seen > 1000 && brightest > 10, "the moon is there: {seen} brighter, by up to {brightest}");
}
