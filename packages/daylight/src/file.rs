//! Reading a day file. It can come from anywhere (a person's own folder), so nothing in it is believed: every length is checked
//! before anything is taken, no more is unpacked than the tables need, and every number that a point names has to be there.

use crate::sky::LIGHTS;
use flate2::bufread::GzDecoder;
use serde::Deserialize;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// The most a file may be, unpacked (and, all the more, packed).
const MOST_BYTES: usize = 32 << 20;
const MOST_POINTS: usize = 4096;
/// The head: a few facts and texts. Those of my own pictures have up to 5 KB.
const MOST_HEAD: usize = 1 << 20;

/// What the head has to say. Keys that are not named here are passed over.
#[derive(Deserialize)]
pub(crate) struct Head {
    pub w: usize,
    pub h: usize,
    colours: usize,
    lamps: usize,
    pub groups: Vec<Group>,
    /// The points of the skyline where the sun's upper edge comes up and goes down.
    pub rise: [f64; 2],
    pub set: [f64; 2],
    /// How many points are a degree of height.
    pub degree: f64,
    /// The sun's and the moon's radius.
    #[serde(default = "twelve")]
    pub disc: f64,
    #[serde(default = "eleven")]
    pub moon: f64,
    pub mooncolour: Option<Colour>,
    /// The glow around the moon: the moon's own colour when it is not named.
    pub moonhalo: Option<Colour>,
    pub lowsun: Option<Colour>,
    /// The low sun of the evening: that of the morning when it is not named.
    pub lowset: Option<Colour>,
}

fn twelve() -> f64 {
    12.0
}

fn eleven() -> f64 {
    11.0
}

/// A group of lamps, and when it burns.
#[derive(Deserialize)]
pub(crate) struct Group {
    /// The height of the evening's sun at which it goes on.
    pub on: f64,
    /// The hour of the clock at which it goes off (24.5: half past midnight); None: it burns until the morning.
    pub off: Option<f64>,
    /// The hour of the morning at which it goes on again.
    pub early: Option<f64>,
    /// The height of the morning's sun at which it goes off.
    #[serde(default)]
    pub out: f64,
}

/// A colour of the head ("#rrggbb"): red, green and blue from 0 to 1.
#[derive(Clone, Copy, Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct Colour(pub [f64; 3]);

impl TryFrom<String> for Colour {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Colour, &'static str> {
        let digits = text.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()));
        let number = digits.and_then(|d| u32::from_str_radix(d, 16).ok()).ok_or("a color is written #rrggbb")?;
        Ok(Colour([16, 8, 0].map(|shift| (number >> shift & 255) as f64 / 255.0)))
    }
}

/// A point on which a lamp shines.
pub(crate) struct Lamp {
    pub x: u16,
    /// Its place in the head's groups.
    pub group: u8,
    /// Its place in the lamps' colours.
    pub shade: u8,
}

/// A drawing in twelve lights, read from its file. It does not change; any number of screens and threads can draw from one.
pub struct Day {
    pub(crate) head: Head,
    /// Every colour in the twelve lights, in Oklab, where a mixture of two looks like what lies between them.
    pub(crate) colours: Vec<[[f32; 3]; LIGHTS]>,
    /// The number of each point's colour, row by row.
    pub(crate) points: Vec<u16>,
    /// How much open sky each point has: 0 none, 255 nothing else.
    pub(crate) sky: Vec<u8>,
    /// The points with a lamp, row by row, and where each row begins among them (one more than there are rows).
    pub(crate) lamps: Vec<Lamp>,
    pub(crate) lamp_rows: Vec<u32>,
    /// The lamps' colours, red, green and blue, and how much of a point they cover, all from 0 to 1.
    pub(crate) shades: Vec<[f64; 4]>,
}

impl Day {
    /// Reads the file at `path`, which has to be a plain file (or a link to one).
    pub fn open(path: &Path) -> Result<Day, String> {
        Day::from(path, 0)
    }

    /// The day that a picture's text file names (`day = himeji.day`, `yggdrasil_conf::wallfacts`): an ordinary file in the same
    /// folder, no path and no link, with as many points as the picture, which is a PNG.
    pub fn beside(picture: &Path, name: &str) -> Result<Day, String> {
        if name.contains('/') || ["", ".", ".."].contains(&name) {
            return Err("it is no plain file name".into());
        }
        let day = Day::from(&picture.with_file_name(name), libc::O_NOFOLLOW)?;
        let (w, h) = png_size(picture).ok_or("its picture is no PNG")?;
        let (own_w, own_h) = day.size();
        if (own_w, own_h) != (w, h) {
            return Err(format!("it has {own_w} x {own_h} points, and the picture {w} x {h}"));
        }
        Ok(day)
    }

    fn from(path: &Path, flags: i32) -> Result<Day, String> {
        let why = |e: std::io::Error| if e.raw_os_error() == Some(libc::ELOOP) { "it is a link".into() } else { e.to_string() };
        let file = plain(path, flags).map_err(why)?.ok_or("it is not a file")?;
        let mut packed = vec![];
        file.take(MOST_BYTES as u64 + 1).read_to_end(&mut packed).map_err(|e| e.to_string())?;
        Day::read(&packed)
    }

    /// Reads a day file that is in memory already. What is wrong with it is said in a few words that go on after its name.
    pub fn read(packed: &[u8]) -> Result<Day, String> {
        if packed.len() > MOST_BYTES {
            return Err("it has more than 32 MB".into());
        }
        let mut file = Unpacking(GzDecoder::new(packed));
        let not_one = |_| "it is not a day file";
        if file.array().map_err(not_one)? != *b"DAY1" {
            return Err("it is not a day file".into());
        }
        let length = u32::from_le_bytes(file.array().map_err(not_one)?) as usize;
        if length > MOST_HEAD {
            return Err("its head is too long".into());
        }
        let head: Head = serde_json::from_slice(&file.take(length)?).map_err(|e| {
            // (the reason can quote what stands there, however long that is)
            format!("its head cannot be read: {}", e.to_string().chars().take(120).collect::<String>())
        })?;
        head.check()?;
        let size = head.w * head.h;
        if 8 + length + head.colours * LIGHTS * 3 + head.lamps * 4 + size * 5 > MOST_BYTES {
            return Err("unpacked it has more than 32 MB".into());
        }
        let colours: Vec<_> = {
            let linear = std::array::from_fn(|i| linear(i as f32 / 255.0));
            let bytes = file.take(head.colours * LIGHTS * 3)?;
            bytes.as_chunks::<3>().0.as_chunks().0.iter().map(|lights: &[[u8; 3]; LIGHTS]| lights.map(|c| oklab(c, &linear))).collect()
        };
        let shades: Vec<_> = file.take(head.lamps * 4)?.as_chunks::<4>().0.iter().map(|c| c.map(|b| b as f64 / 255.0)).collect();
        let (low, high) = (file.take(size)?, file.take(size)?);
        let points: Vec<u16> = low.into_iter().zip(high).map(|(low, high)| u16::from_le_bytes([low, high])).collect();
        if points.iter().any(|p| *p as usize >= colours.len()) {
            return Err("a point has a color that is not there".into());
        }
        let (group, shade) = (file.take(size)?, file.take(size)?);
        if group.iter().any(|g| *g as usize > head.groups.len()) {
            return Err("a point belongs to a group of lamps that is not there".into());
        }
        if shade.iter().any(|s| *s as usize >= shades.len()) {
            return Err("a point has a lamp color that is not there".into());
        }
        let sky = file.take(size)?;
        file.end()?;
        let (mut lamps, mut lamp_rows) = (vec![], vec![0]);
        for (groups, shades) in group.chunks_exact(head.w).zip(shade.chunks_exact(head.w)) {
            let row = groups.iter().zip(shades).enumerate().filter(|(_, (group, _))| **group > 0);
            lamps.extend(row.map(|(x, (group, shade))| Lamp { x: x as u16, group: group - 1, shade: *shade }));
            lamp_rows.push(lamps.len() as u32);
        }
        Ok(Day { head, colours, points, sky, lamps, lamp_rows, shades })
    }

    /// Its width and height in points.
    pub fn size(&self) -> (usize, usize) {
        (self.head.w, self.head.h)
    }
}

/// An ordinary file, or None. (Opening a pipe the usual way would wait for whoever writes into it.)
pub(crate) fn plain(path: &Path, flags: i32) -> std::io::Result<Option<File>> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | flags).open(path)?;
    Ok(file.metadata()?.is_file().then_some(file))
}

/// The size that stands at the head of a PNG.
fn png_size(picture: &Path) -> Option<(usize, usize)> {
    let mut head = [0; 24];
    plain(picture, 0).ok()??.read_exact(&mut head).ok()?;
    let number = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize;
    (head[..8] == *b"\x89PNG\r\n\x1a\n" && head[12..16] == *b"IHDR").then(|| (number(16), number(20)))
}

impl Head {
    /// Sizes that the tables can have, and numbers from which nothing without end can be worked out.
    fn check(&self) -> Result<(), String> {
        let near = |p: [f64; 2]| p.iter().all(|v| v.abs() <= 1e5);
        let radius = |v: f64| (0.5..=4096.0).contains(&v);
        for (fine, what) in [
            ((1..=MOST_POINTS).contains(&self.w) && (1..=MOST_POINTS).contains(&self.h), "1 x 1 to 4096 x 4096 points"),
            ((1..=1 << 16).contains(&self.colours), "1 to 65536 colors"),
            ((1..=1 << 8).contains(&self.lamps), "1 to 256 lamp colors"),
            (self.groups.len() < 1 << 8, "up to 255 groups of lamps"),
            (near(self.rise) && near(self.set), "\"rise\" and \"set\" within 100000 points"),
            ((0.0..=4096.0).contains(&self.degree), "a \"degree\" of 0 to 4096 points"),
            (radius(self.disc) && radius(self.moon), "a \"disc\" and a \"moon\" of 0.5 to 4096 points"),
        ] {
            if !fine {
                return Err(format!("a day file has {what}"));
            }
        }
        Ok(())
    }
}

/// The file as it is unpacked: only what is asked for, piece by piece.
struct Unpacking<'a>(GzDecoder<&'a [u8]>);

impl Unpacking<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut bytes = [0; N];
        self.0.read_exact(&mut bytes).map_err(why)?;
        Ok(bytes)
    }

    fn take(&mut self, length: usize) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0; length];
        self.0.read_exact(&mut bytes).map_err(why)?;
        Ok(bytes)
    }

    /// Nothing may follow, neither in the packed file nor after it; that is also when gzip compares its sum of everything.
    fn end(mut self) -> Result<(), String> {
        if self.0.read(&mut [0]).map_err(why)? > 0 || !self.0.into_inner().is_empty() {
            return Err("it goes on after its end".into());
        }
        Ok(())
    }
}

fn why(e: std::io::Error) -> String {
    if e.kind() == ErrorKind::UnexpectedEof {
        "it ends too early".into()
    } else {
        "it is damaged".into()
    }
}

/// What a screen's number from 0 to 1 is in light.
fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn oklab(colour: [u8; 3], linear: &[f32; 256]) -> [f32; 3] {
    let [r, g, b] = colour.map(|c| linear[c as usize]);
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_993 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}
