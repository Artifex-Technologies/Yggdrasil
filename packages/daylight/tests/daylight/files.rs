use flate2::{bufread::GzDecoder, write::GzEncoder, Compression};
use serde_json::{json, Value};
use std::io::{Read, Write};
use yggdrasil_daylight::{sky::Place, Day, Phase, View};

pub const SMALL: &[u8] = include_bytes!("small.day");

pub fn unpack(file: &[u8]) -> Vec<u8> {
    let mut raw = vec![];
    GzDecoder::new(file).read_to_end(&mut raw).unwrap();
    raw
}

pub fn pack(raw: &[u8]) -> Vec<u8> {
    let mut z = GzEncoder::new(vec![], Compression::fast());
    z.write_all(raw).unwrap();
    z.finish().unwrap()
}

/// A day file in its parts, to be spoiled one at a time.
#[derive(Clone)]
pub struct Draft {
    pub head: Value,
    /// The colours in the twelve lights, the lamps' colours, and of the points the colour's low and high byte, the group, the
    /// lamp's colour and the open sky.
    pub tables: [Vec<u8>; 7],
}

impl Draft {
    /// 16 x 10 points: sky with a cloud over a dark ground, which has a lamp of each of two groups.
    pub fn new() -> Draft {
        let lights = |sky: u8| (0..12u8).flat_map(move |l| [sky / 2 + l * 9, sky + l * 3, sky.saturating_add(l * 10)]);
        let ground = |x: usize, y: usize| y > 6 + x / 8;
        let points = |f: &dyn Fn(usize, usize) -> u8| (0..160).map(|i| f(i % 16, i / 16)).collect::<Vec<u8>>();
        let lamp = |x: usize, y: usize| y == 8 && (x == 3 || x == 12);
        Draft {
            head: json!({"w": 16, "h": 10, "colours": 2, "lamps": 2, "rise": [2, 7], "set": [13, 7], "degree": 0.5, "disc": 2, "moon": 2.5,
                "groups": [{"name": "till late", "on": -1, "off": 24.5}, {"on": 1.5, "off": null, "early": null, "out": 1}]}),
            tables: [
                lights(20).chain(lights(100)).collect(),
                vec![0, 0, 0, 0, 255, 200, 90, 230],
                points(&|x, y| !ground(x, y) as u8),
                vec![0; 160],
                points(&|x, y| if lamp(x, y) { 1 + (x > 8) as u8 } else { 0 }),
                points(&|x, y| lamp(x, y) as u8),
                points(&|x, y| if ground(x, y) { 0 } else { 255 - 100 * (y == 2) as u8 }),
            ],
        }
    }

    pub fn raw(&self) -> Vec<u8> {
        let head = self.head.to_string();
        let mut raw = b"DAY1".to_vec();
        raw.extend((head.len() as u32).to_le_bytes());
        raw.extend(head.as_bytes());
        self.tables.iter().for_each(|t| raw.extend(t));
        raw
    }

    pub fn day(&self) -> Result<Day, String> {
        Day::read(&pack(&self.raw()))
    }

    fn with(&self, change: impl FnOnce(&mut Draft)) -> Draft {
        let mut d = self.clone();
        change(&mut d);
        d
    }
}

#[test]
fn a_day_file_is_read() {
    assert_eq!(Day::read(SMALL).unwrap().size(), (64, 40));
    assert_eq!(Draft::new().day().unwrap().size(), (16, 10));
}

/// What is wrong is said, in a few words.
#[track_caller]
fn refused(file: &[u8], why: &str) {
    let said = Day::read(file).err().expect(why);
    assert!(said.contains(why), "\"{said}\" does not say \"{why}\"");
    assert!(said.chars().count() < 200, "{said}");
}

#[test]
fn what_is_no_day_file_is_refused_with_its_reason() {
    let good = Draft::new();
    let head = |key: &str, value: Value| pack(&good.with(|d| d.head[key] = value).raw());
    refused(b"", "not a day file");
    refused(b"\x89PNG\r\n\x1a\n and so on", "not a day file");
    refused(&pack(b"DAY2\0\0\0\0"), "not a day file");
    refused(&pack(b"DAY1"), "not a day file");
    refused(&pack(b"DAY1\xff\xff\xff\xff{}"), "head is too long");
    refused(&pack(b"DAY1\x09\0\0\0{}"), "ends too early");
    refused(&pack(b"DAY1\x02\0\0\0{}"), "missing field");
    refused(&pack(b"DAY1\x02\0\0\0\xff\xfe"), "head cannot be read");
    // a head that is wrong at great length is not repeated at great length
    refused(&head("w", json!("x".repeat(100_000))), "head cannot be read");
    for (w, h) in [(0u32, 10u32), (16, 0), (4097, 1), (1, 4097), (4_000_000_000, 4_000_000_000)] {
        refused(&pack(&good.with(|d| (d.head["w"], d.head["h"]) = (json!(w), json!(h))).raw()), "4096 x 4096 points");
    }
    // 4096 x 4096 points are 80 MB
    refused(&pack(&good.with(|d| (d.head["w"], d.head["h"]) = (json!(4096), json!(4096))).raw()), "32 MB");
    refused(&head("colours", json!(0)), "colors");
    refused(&head("colours", json!(65_537)), "colors");
    refused(&head("lamps", json!(0)), "lamp colors");
    refused(&head("lamps", json!(257)), "lamp colors");
    refused(&head("groups", json!(vec![json!({"on": 0}); 256])), "groups of lamps");
    refused(&head("groups", json!([{"on": 0}])), "a group of lamps that is not there");
    refused(&head("groups", json!([{"off": 3}, {"on": 0}])), "missing field `on`");
    refused(&head("colours", json!(1)), "a point");
    refused(&pack(&good.with(|d| d.tables[2][5] = 2).raw()), "a color that is not there");
    refused(&pack(&good.with(|d| d.tables[3][5] = 1).raw()), "a color that is not there");
    refused(&pack(&good.with(|d| d.tables[5][5] = 2).raw()), "a lamp color that is not there");
    for key in ["rise", "set", "degree", "disc", "moon", "w", "h", "colours", "lamps", "groups"] {
        refused(&head(key, json!("much")), "head cannot be read");
    }
    for (key, value) in [
        ("rise", json!([1e9, 0])),
        ("set", json!([0, -1e300])),
        ("degree", json!(1e6)),
        ("degree", json!(-1)),
        ("disc", json!(0)),
        ("moon", json!(1e5)),
    ] {
        refused(&head(key, value), key);
    }
    refused(&pack(good.with(|d| d.head["degree"] = json!(7.5)).raw_with("7.5", "NaN").as_slice()), "head cannot be read");
    refused(&pack(good.with(|d| d.head["degree"] = json!(7.5)).raw_with("7.5", "1e999").as_slice()), "head cannot be read");
    for colour in ["red", "#12345", "#1234567", "#12345g", "#ééé", "123456"] {
        refused(&head("lowsun", json!(colour)), "#rrggbb");
    }
}

impl Draft {
    /// The unpacked file with a piece of its head written in another way of the same length or not.
    fn raw_with(&self, old: &str, new: &str) -> Vec<u8> {
        let head = self.head.to_string().replace(old, new);
        let mut raw = b"DAY1".to_vec();
        raw.extend((head.len() as u32).to_le_bytes());
        raw.extend(head.as_bytes());
        self.tables.iter().for_each(|t| raw.extend(t));
        raw
    }
}

#[test]
fn a_file_that_is_too_short_or_too_long_is_refused() {
    let raw = Draft::new().raw();
    refused(&pack(&raw[..raw.len() - 1]), "ends too early");
    refused(&pack(&[&raw[..], b"x"].concat()), "goes on after its end");
    // packed very small, unpacked very large: nothing after the tables is unpacked
    refused(&pack(&[&raw[..], &vec![0; 40 << 20]].concat()), "goes on after its end");
    let file = pack(&raw);
    refused(&file[..file.len() - 9], "ends too early");
    refused(&[&file[..], b"x"].concat(), "goes on after its end");
    refused(&[&file[..], &file[..]].concat(), "goes on after its end");
    // the sum over everything, at the end of the file
    let mut spoiled = file.clone();
    let sum = spoiled.len() - 6;
    spoiled[sum] ^= 1;
    refused(&spoiled, "damaged");
}

#[test]
fn what_is_not_known_is_passed_over_and_what_is_missing_has_its_value() {
    let at = Place::new(35.69, 139.69).unwrap();
    let picture = |d: &Draft, time| {
        let (day, mut out) = (d.day().unwrap(), vec![0; 640]);
        day.paint(&day.look(time, at, 9.0), &View::new(1, 0, 0, 16, 10), &mut out).unwrap();
        out
    };
    let least = Draft::new().with(|d| {
        let head = d.head.as_object_mut().unwrap();
        head.remove("disc");
        head.remove("moon");
        head["degree"] = json!(0.2);
    });
    let full = least.with(|d| {
        for (key, value) in [
            ("disc", json!(12)),
            ("moon", json!(11)),
            ("mooncolour", json!("#eef3df")),
            ("moonhalo", json!("#eef3df")),
            ("lowsun", json!("#ffb45e")),
            ("lowset", json!("#ffb45e")),
        ] {
            d.head[key] = value;
        }
        d.head["groups"][0]["early"] = Value::Null;
        d.head["groups"][0]["out"] = json!(0);
        d.head["keys"] = json!(["night"]);
        d.head["phases"] = json!({"day": {"tint": "#14384c"}, "deep": [[[1, {"a": null}]]]});
        d.head["facts"] = json!([{"says": "ü"}]);
    });
    // sunrise, noon, sunset, and an evening with a moon of ten days
    for time in [1_792_789_080, 1_792_809_000, 1_792_827_900, 1_792_831_800] {
        assert!(picture(&least, time) == picture(&full, time), "at {time}");
    }
    // each of them is seen, so that the comparison says something: the halves of the day differ in the evening's sun alone
    let evening = full.with(|d| d.head["lowset"] = json!("#ff0000"));
    assert!(picture(&evening, 1_792_827_900) != picture(&full, 1_792_827_900));
    let moon = full.with(|d| d.head["moonhalo"] = json!("#ff0000"));
    assert!(picture(&moon, 1_792_831_800) != picture(&full, 1_792_831_800));
}

/// A small random number machine (xorshift), so that every run tries the same files.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below.max(1) as u64) as usize
    }

    /// The bytes with one to three places cut out, added to or, most often, changed.
    fn spoil(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut b = bytes.to_vec();
        for n in 0..=self.roll(3) {
            let at = self.roll(b.len());
            match self.roll(20) {
                0 => b.truncate(at),
                1 => drop(b.drain(at..(at + self.roll(40)).min(b.len()))),
                2 => {
                    let more: Vec<u8> = (0..self.roll(60)).map(|_| self.roll(256) as u8).collect();
                    b.splice(at..at, more);
                }
                // the head's numbers and signs are the most telling place
                3..=6 if b.len() > 20 => {
                    let at = 4 + self.roll(b.len().min(500) - 4);
                    b[at] = b"0123456789-+.eE\"[]{},:x"[self.roll(23)];
                }
                // (half of them small, as most of a file's numbers are, so that enough files are day files still)
                _ if at < b.len() => b[at] = self.roll([3, 256][n % 2]) as u8,
                _ => {}
            }
        }
        b
    }
}

#[test]
fn thousands_of_spoiled_files_do_no_harm() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let raw = Draft::new().raw();
    let file = pack(&raw);
    let at = Place::new(-33.9, 151.2).unwrap();
    let mut out = vec![0; 3 * 16 * 3 * 10 * 4];
    let (mut taken, mut left) = (0, 0);
    for n in 0..6000 {
        // two thirds are spoiled before they are packed: otherwise gzip's own sum finds nearly all of it
        let bytes = if n % 3 == 0 { dice.spoil(&file) } else { pack(&dice.spoil(&raw)) };
        let Ok(day) = Day::read(&bytes) else {
            left += 1;
            continue;
        };
        taken += 1;
        let (w, h) = day.size();
        let view = View::new(1 + dice.roll(3), 0, 0, w.min(16), h.min(10));
        let look = day.look(1_792_789_080 + dice.roll(40_000_000) as i64, at, 10.0);
        day.paint(&look, &view, &mut out).unwrap();
        day.paint(&day.still(Phase::Sunrise), &view, &mut out).unwrap();
        if n % 10 == 0 {
            day.next(1_792_789_080, at, 10.0);
        }
    }
    assert!(taken > 500 && left > 2000, "{taken} were day files still, {left} were not");
}

#[test]
fn only_a_file_is_opened() {
    let why = |path: &std::path::Path| Day::open(path).err().unwrap();
    let dir = std::env::temp_dir().join(format!("ygg-daylight-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("small.day"), SMALL).unwrap();
    assert_eq!(Day::open(&dir.join("small.day")).unwrap().size(), (64, 40));
    std::os::unix::fs::symlink(dir.join("small.day"), dir.join("link.day")).unwrap();
    assert!(Day::open(&dir.join("link.day")).is_ok(), "a link to one is one");
    assert!(why(&dir).contains("not a file"));
    assert!(Day::open(&dir.join("none.day")).is_err());
    // a pipe that nobody writes into, and a device without an end: neither is waited for
    let pipe = dir.join("pipe.day");
    let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
    // SAFETY: a name that ends with a zero
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(why(&pipe).contains("not a file"));
    assert!(why("/dev/zero".as_ref()).contains("not a file"));
    // too long to be one: nothing of it is read
    std::fs::File::create(dir.join("long.day")).unwrap().set_len(33 << 20).unwrap();
    assert!(why(&dir.join("long.day")).contains("32 MB"));
    std::fs::remove_dir_all(dir).unwrap();
}
